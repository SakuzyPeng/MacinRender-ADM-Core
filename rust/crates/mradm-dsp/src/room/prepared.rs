//! Immutable room preparation and reusable short-response construction.
use super::{
    geometry::{self, Image, Position, Rotation, WeightedPosition},
    hrir::{FRACTIONAL_TAPS, FractionalBank, HrirBank, PHASES},
    partition::LongFilters,
    quality::Quality,
    resources::{HrirData, RoomProfile},
    spectral::PlanarBank,
};
use crate::{Complex32, Error, Result, fft::RealFft};
use std::sync::Arc;

pub struct PreparedRoom {
    pub quality: Quality,
    pub profile: Arc<RoomProfile>,
    pub hrir: Arc<HrirBank>,
    pub decoder_hrir: Arc<HrirBank>,
    pub images: Vec<Image>,
    pub fft_length: usize,
    pub short_taps: usize,
    pub path_bucket_stride: usize,
    pub send_taps: usize,
    pub band_taps: usize,
    pub band_shift: usize,
    pub field_inputs: usize,
    pub late_taps: usize,
    pub late_level_db: f64,
    pub source_levels: Arc<super::source_levels::SourceLevels>,
    late_gain: f32,
    pub eq_scalar: Option<f32>,
    pub eq: Arc<LongFilters>,
    pub late: Vec<Arc<LongFilters>>,
    material: Vec<Complex32>,
    material_planar: Option<PlanarBank>,
    band_basis: Vec<Complex32>,
    band_basis_planar: Option<PlanarBank>,
    propagation: FractionalBank,
}

impl PreparedRoom {
    #[cfg(feature = "room-gpu-experiment")]
    pub fn gpu_material(&self) -> &[Complex32] {
        &self.material
    }
    #[cfg(feature = "room-gpu-experiment")]
    pub fn gpu_propagation_row(&self, phase: usize) -> Result<&[Complex32]> {
        if phase > PHASES {
            return Err(Error::InvalidArgument("Invalid GPU propagation phase"));
        }
        let (a, b, _) = self.propagation.rows(phase as f64 / PHASES as f64);
        Ok(if phase == PHASES { b } else { a })
    }
    /// Preparation-only stage checksums for room-scoped cross-platform replay.
    pub fn fingerprint(&self) -> serde_json::Value {
        let mut value = serde_json::json!({"hrir":self.hrir.fingerprint(),"decoder_hrir":self.decoder_hrir.fingerprint(),
            "materials":super::resources::hash_complex(&self.material),
            "propagation":self.propagation.fingerprint(),"eq":self.eq.fingerprint(),
            "late":self.late.iter().map(|v|v.fingerprint()).collect::<Vec<_>>(),
            "short_taps":self.short_taps,"path_bucket_stride":self.path_bucket_stride,"send_taps":self.send_taps});
        if self.profile.surfaces.is_some() {
            value["surface_profile"] = self.profile.identity.clone().into();
            value["material_band_basis"] = super::resources::hash_complex(&self.band_basis).into();
        }
        value
    }
    fn effective_band_window(profile: &RoomProfile, quality: Quality) -> (usize, usize) {
        if quality != Quality::Light {
            return (profile.band_taps, 0);
        }
        let scale = (profile.sample_rate / super::SAMPLE_RATE).max(1) as usize;
        let target_half = 48 * scale;
        let avail = profile
            .band_offset
            .min(profile.band_taps.saturating_sub(1 + profile.band_offset));
        if avail > target_half && 2 * target_half + 1 < profile.band_taps {
            (2 * target_half + 1, profile.band_offset - target_half)
        } else {
            (profile.band_taps, 0)
        }
    }
    fn band_window_weight(sample: usize, band_taps: usize, band_shift: usize) -> f64 {
        if band_shift == 0 {
            return 1.;
        }
        let half = band_taps / 2;
        let flat = half / 2;
        let dist = sample.abs_diff(half);
        if dist <= flat {
            1.
        } else {
            let u = ((dist - flat) as f64 / (half - flat).max(1) as f64).clamp(0., 1.);
            0.5 * (1. + libm::cos(std::f64::consts::PI * u))
        }
    }
    pub fn required_fft(profile: &RoomProfile, hrir: &HrirData) -> Result<(usize, usize, usize)> {
        Self::required_fft_for_quality(profile, hrir, Quality::Exact)
    }
    pub fn required_fft_for_quality(
        profile: &RoomProfile,
        hrir: &HrirData,
        quality: Quality,
    ) -> Result<(usize, usize, usize)> {
        super::validate_sample_rate(profile.sample_rate)?;
        if hrir.sample_rate != profile.sample_rate {
            return Err(Error::InvalidArgument("房间与 HRIR 处理采样率不一致"));
        }
        let output_taps = HrirBank::effective_output_taps(hrir, quality);
        Self::required_fft_with_taps(profile, output_taps, quality)
    }
    fn required_fft_with_taps(
        profile: &RoomProfile,
        hrir_output_taps: usize,
        quality: Quality,
    ) -> Result<(usize, usize, usize)> {
        let (band_taps, band_shift) = Self::effective_band_window(profile, quality);
        let farthest = std::array::from_fn::<_, 3, _>(|i| {
            (profile.listener[i] - profile.clearance)
                .max(profile.dimensions[i] - profile.clearance - profile.listener[i])
        });
        let distance = crate::geometry::norm(farthest);
        let arrival =
            (distance / profile.speed + profile.early_fade[1]) * f64::from(profile.sample_rate);
        let short_taps =
            libm::ceil(arrival) as usize + hrir_output_taps + FRACTIONAL_TAPS + band_taps - 2
                + profile.alignment_guard
                + band_shift;
        let send_taps = libm::ceil(
            (distance / profile.speed + profile.late_predelay) * f64::from(profile.sample_rate),
        ) as usize
            + FRACTIONAL_TAPS
            + profile.alignment_guard
            + profile.band_offset;
        // Synthesize paths in delay buckets. A bucket contains a complete HRIR,
        // propagation/material FIR and at most bucket_stride-1 local delay.
        // Absolute propagation delay is added after the inverse FFT, so its
        // size does not force every HRIR query to use a room-length transform.
        let kernel_taps = hrir_output_taps + FRACTIONAL_TAPS + band_taps - 2;
        let fft_length = (kernel_taps + super::BLOCK - 1).next_power_of_two();
        if fft_length > 32768 {
            return Err(Error::Unsupported(
                "Room short-path support exceeds the v1 resource budget",
            ));
        }
        Ok((fft_length, short_taps, send_taps))
    }

    pub fn new(profile: Arc<RoomProfile>, hrir: Arc<HrirBank>) -> Result<Self> {
        Self::with_quality(profile, hrir, Quality::Exact)
    }
    pub fn with_quality(
        profile: Arc<RoomProfile>,
        hrir: Arc<HrirBank>,
        quality: Quality,
    ) -> Result<Self> {
        Self::with_levels(profile, hrir, quality, 0., Arc::default())
    }

    pub(super) fn with_levels(
        profile: Arc<RoomProfile>,
        hrir: Arc<HrirBank>,
        quality: Quality,
        late_level_db: f64,
        source_levels: Arc<super::source_levels::SourceLevels>,
    ) -> Result<Self> {
        if hrir.quality != quality || hrir.policy != quality.fft() {
            return Err(Error::InvalidArgument(
                "Room and HRIR quality policies differ",
            ));
        }
        if hrir.is_reference_only() {
            return Err(Error::InvalidArgument(
                "Room direct sound requires all HRIR distance layers",
            ));
        }
        super::validate_sample_rate(profile.sample_rate)?;
        if hrir.data.sample_rate != profile.sample_rate {
            return Err(Error::InvalidArgument("房间与 HRIR 处理采样率不一致"));
        }
        let (fft_length, short_taps, send_taps) =
            Self::required_fft_with_taps(&profile, hrir.output_taps, quality)?;
        if hrir.fft_length != fft_length {
            return Err(Error::InvalidArgument(
                "Room and HRIR prepared FFT sizes differ",
            ));
        }
        let (band_taps, band_shift) = Self::effective_band_window(&profile, quality);
        let images = geometry::images(profile.reflection_order.min(quality.max_reflection_order()));
        let bins = fft_length / 2 + 1;
        let static_count = if profile.surfaces.is_some() {
            1
        } else {
            images.len()
        };
        let mut material = vec![Complex32::default(); static_count * bins];
        let mut fft = RealFft::with_policy(fft_length, quality.fft())?;
        let mut time = vec![0.; fft_length];
        for (index, image) in images.iter().take(static_count).enumerate() {
            let mut band_gain = [1f32; 8];
            for (wall, count) in image.walls.iter().enumerate() {
                for (band, gain) in band_gain.iter_mut().enumerate() {
                    let reflection = (1. - profile.absorption[wall][band]).sqrt() as f32;
                    for _ in 0..*count {
                        *gain *= reflection;
                    }
                }
            }
            time.fill(0.);
            for (sample, destination) in time[..band_taps].iter_mut().enumerate() {
                let mut value = 0.;
                let weight = Self::band_window_weight(sample, band_taps, band_shift);
                for (band, gain) in band_gain.iter().enumerate() {
                    value += profile.bands[band * profile.band_taps + band_shift + sample]
                        * f64::from(*gain);
                }
                *destination = (value * weight) as f32;
            }
            fft.forward(&time, &mut material[index * bins..(index + 1) * bins])?;
        }
        let mut band_basis = Vec::new();
        if profile.surfaces.is_some() {
            band_basis.resize(8 * bins, Complex32::default());
            for (band, row) in band_basis.chunks_exact_mut(bins).enumerate() {
                time.fill(0.);
                let start = band * profile.band_taps + band_shift;
                for (sample, (out, &value)) in time[..band_taps]
                    .iter_mut()
                    .zip(&profile.bands[start..start + band_taps])
                    .enumerate()
                {
                    *out = (value * Self::band_window_weight(sample, band_taps, band_shift)) as f32;
                }
                fft.forward(&time, row)?;
            }
        }
        let mut propagation = FractionalBank::from_impulses_with_policy(
            fft_length,
            &profile.propagation_phases,
            quality.fft(),
        )?;
        let (material_planar, band_basis_planar) = if quality.is_deferred() {
            propagation.enable_planar();
            let mp = Some(PlanarBank::new(&material, bins));
            let bp = if band_basis.is_empty() {
                None
            } else {
                Some(PlanarBank::new(&band_basis, bins))
            };
            (mp, bp)
        } else {
            (None, None)
        };
        let scale = (profile.sample_rate / super::SAMPLE_RATE).max(1) as usize;
        let eq_scalar = if quality.is_deferred() && profile.eq.len() == 1 {
            Some(profile.eq[0])
        } else {
            None
        };
        let eq = if quality == Quality::Light && profile.eq.len() > 4096 * scale {
            let max_eq = 4096 * scale;
            let fade = 256 * scale;
            let mut trimmed = profile.eq[..max_eq].to_vec();
            for (i, v) in trimmed[max_eq - fade..].iter_mut().enumerate() {
                let u = (i + 1) as f64 / fade as f64;
                let w = 0.5 * (1. + libm::cos(std::f64::consts::PI * u));
                *v = (f64::from(*v) * w) as f32;
            }
            LongFilters::with_policy(1, &trimmed, quality.fft())?
        } else {
            LongFilters::with_policy(1, &profile.eq, quality.fft())?
        };
        // A zero trim follows the manifest arithmetic exactly. Spatial rooms apply the gain
        // before adding early scatter; unanchored rooms apply it on the source send.
        let late_energy = if late_level_db == 0. {
            profile.late_energy
        } else {
            profile.late_energy * libm::pow(10., late_level_db / 10.)
        };
        let late_gain = (late_energy / profile.late_directions.len() as f64).sqrt() as f32;
        let (late, field_inputs, late_taps) =
            Self::prepare_late(&profile, quality, late_gain, source_levels.independent())?;
        let kernel_taps = hrir.output_taps + FRACTIONAL_TAPS + band_taps - 2;
        let path_bucket_stride = (fft_length - kernel_taps + 1) / super::BLOCK * super::BLOCK;
        Ok(Self {
            quality,
            profile,
            decoder_hrir: hrir.short.clone().unwrap_or_else(|| hrir.clone()),
            hrir,
            images,
            fft_length,
            short_taps,
            path_bucket_stride,
            send_taps,
            band_taps,
            band_shift,
            field_inputs,
            late_taps,
            late_level_db,
            source_levels,
            late_gain,
            eq_scalar,
            eq,
            late,
            material,
            material_planar,
            band_basis,
            band_basis_planar,
            propagation,
        })
    }

    pub(super) fn same_acoustics(&self, other: &Self) -> bool {
        self.profile.identity == other.profile.identity
            && self.source_levels == other.source_levels
            && self.late_level_db.to_bits() == other.late_level_db.to_bits()
    }

    /// Collapse anchor-major FIRs to one field with the mean anchor energy.
    fn mix_anchors(anchors: &[f32], field: &mut [f32], gain: f32) {
        let width = field.len();
        let inverse_count = 1. / (anchors.len() / width) as f64;
        let mut target_energy = 0.;
        let mut field_energy = 0.;
        for (i, out) in field.iter_mut().enumerate() {
            let mut sum = 0.;
            for anchor in anchors.chunks_exact(width) {
                let v = f64::from(anchor[i]);
                sum += v;
                target_energy += v * v;
            }
            *out = (sum * inverse_count) as f32;
            field_energy += f64::from(*out).powi(2);
        }
        target_energy *= inverse_count;
        if target_energy == 0. {
            return;
        }
        // At cancellation the mean has no reliable waveform to amplify. Use
        // the strongest complete anchor to retain directional and temporal cues.
        if field_energy <= target_energy * f64::from(f32::EPSILON).powi(2) {
            let mut strongest = 0.;
            for anchor in anchors.chunks_exact(width) {
                let energy = anchor.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>();
                if energy > strongest {
                    strongest = energy;
                    field.copy_from_slice(anchor);
                }
            }
            field_energy = strongest;
        }
        let scale = (f64::from(gain) * (target_energy / field_energy).sqrt()) as f32;
        for v in field {
            *v *= scale;
        }
    }

    fn prepare_late(
        profile: &RoomProfile,
        quality: Quality,
        late_gain: f32,
        independent_levels: bool,
    ) -> Result<(Vec<Arc<LongFilters>>, usize, usize)> {
        let inputs = profile.field_inputs();
        let directions = profile.late_directions.len();
        let scatter_taps = profile.early_scatter.len() / (inputs * directions);
        // A spatial field usually pre-sums scattering and reverberation into the same FIR.
        // Distinct source sends need separate histories for these two independent signals.
        let split = independent_levels && scatter_taps != 0;
        if quality != Quality::Light {
            let mut late = Vec::with_capacity(inputs * directions);
            let mut mixed = vec![
                0.;
                if scatter_taps == 0 {
                    0
                } else {
                    profile.late_taps
                }
            ];
            for (i, row) in profile.late.chunks_exact(profile.late_taps).enumerate() {
                let impulse = if scatter_taps == 0 {
                    row
                } else {
                    for (out, v) in mixed.iter_mut().zip(row) {
                        *out = v * late_gain;
                    }
                    if !split {
                        for (out, v) in mixed
                            .iter_mut()
                            .zip(&profile.early_scatter[i * scatter_taps..(i + 1) * scatter_taps])
                        {
                            *out += v;
                        }
                    }
                    &mixed
                };
                late.push(LongFilters::with_policy(1, impulse, quality.fft())?);
            }
            if split {
                for row in profile.early_scatter.chunks_exact(scatter_taps) {
                    late.push(LongFilters::with_policy(1, row, quality.fft())?);
                }
            }
            return Ok((late, inputs, profile.late_taps));
        }
        let mut combined = vec![0f32; directions * profile.late_taps];
        let mut scatter = vec![0.; directions * scatter_taps];
        if inputs > 1 {
            Self::mix_anchors(&profile.late, &mut combined, late_gain);
            if scatter_taps > 0 {
                Self::mix_anchors(&profile.early_scatter, &mut scatter, 1.);
            }
        } else {
            combined.copy_from_slice(&profile.late);
            if scatter_taps > 0 {
                for v in &mut combined {
                    *v *= late_gain;
                }
                scatter.copy_from_slice(&profile.early_scatter);
            }
        }
        // The calibrated mix owns the Light trim and the unity-send response.
        if scatter_taps > 0 {
            for (row, early) in combined
                .chunks_exact_mut(profile.late_taps)
                .zip(scatter.chunks_exact(scatter_taps))
            {
                for (out, v) in row.iter_mut().zip(early) {
                    *out += v;
                }
            }
        }
        // Trim sub--60 dB trailing tail when the room IR carries long near-silent padding.
        let mut sample_energy = vec![0f64; profile.late_taps];
        for row in combined.chunks_exact(profile.late_taps) {
            for (e, &v) in sample_energy.iter_mut().zip(row) {
                let x = f64::from(v);
                *e += x * x;
            }
        }
        let total_energy: f64 = sample_energy.iter().sum();
        let mut effective_taps = profile.late_taps;
        let mut scatter_support = scatter_taps;
        if total_energy > 0. && profile.late_taps > 2048 {
            let threshold = total_energy * 1e-6;
            let mut tail_sum = 0f64;
            let mut cut = profile.late_taps;
            while cut > super::BLOCK {
                let next = tail_sum + sample_energy[cut - 1];
                if next > threshold {
                    break;
                }
                tail_sum = next;
                cut -= 1;
            }
            let aligned = cut.div_ceil(super::BLOCK) * super::BLOCK;
            if aligned < profile.late_taps {
                effective_taps = aligned;
                // Only samples at and after cut are within the energy budget.
                let fade = (profile.sample_rate as usize / 200).min(aligned - cut);
                let fade_start = aligned - fade;
                let weights: Vec<_> = (1..=fade)
                    .map(|i| {
                        let u = i as f64 / fade as f64;
                        0.5 * (1. + libm::cos(std::f64::consts::PI * u))
                    })
                    .collect();
                if split {
                    scatter_support = Self::trim_light_scatter(
                        &mut scatter,
                        scatter_taps,
                        &combined,
                        profile.late_taps,
                        fade_start,
                        &weights,
                    );
                }
                for row in combined.chunks_exact_mut(profile.late_taps) {
                    for (v, w) in row[fade_start..aligned].iter_mut().zip(&weights) {
                        *v = (f64::from(*v) * w) as f32;
                    }
                }
            }
        }
        let mut late = Vec::with_capacity(directions);
        for row in combined.chunks_exact(profile.late_taps) {
            late.push(LongFilters::with_policy(
                1,
                &row[..effective_taps],
                quality.fft(),
            )?);
        }
        if split {
            for row in scatter.chunks_exact(scatter_taps) {
                late.push(LongFilters::with_policy(
                    1,
                    &row[..scatter_support],
                    quality.fft(),
                )?);
            }
            effective_taps = effective_taps.max(scatter_support);
        }
        Ok((late, 1, effective_taps))
    }

    // Fade the audible part of the scatter with the calibrated mix. Opposite-signed
    // late and scatter can cancel, even past the cut. Preserve that cancelled pair
    // so changing their relative gain still reveals the individual arrivals.
    fn trim_light_scatter(
        scatter: &mut [f32],
        scatter_taps: usize,
        mix: &[f32],
        mix_taps: usize,
        fade_start: usize,
        weights: &[f64],
    ) -> usize {
        if scatter_taps <= fade_start {
            return scatter_taps;
        }
        let mut support = fade_start;
        for (early, mixed) in scatter
            .chunks_exact_mut(scatter_taps)
            .zip(mix.chunks_exact(mix_taps))
        {
            for i in fade_start..scatter_taps {
                let sum = mixed[i];
                let audible = early[i].clamp(sum.min(0.), sum.max(0.));
                let cancelled = f64::from(early[i]) - f64::from(audible);
                let weight = weights.get(i - fade_start).copied().unwrap_or(0.);
                early[i] = (cancelled + f64::from(audible) * weight) as f32;
                if early[i] != 0. {
                    support = support.max(i + 1);
                }
            }
        }
        support
    }

    /// The Light field already includes the calibrated scatter in its first bus.
    pub(super) fn scatter_send_gain(&self, gains: super::source_levels::Gains) -> f32 {
        if self.quality == Quality::Light {
            gains.early - gains.late
        } else {
            gains.early
        }
    }

    pub fn history_frames(&self) -> usize {
        self.eq.taps - 1
            + (self.short_taps - 1)
                .max(self.send_taps - 1 + self.late_taps - 1 + self.decoder_hrir.output_taps - 1)
    }
    /// Exact preroll covers the stored FFT windows, not just mathematically
    /// nonzero FIR taps. Large-tail partition alignment is 2048 samples.
    pub fn preroll_frames(&self) -> usize {
        let short = self.short_taps.div_ceil(super::BLOCK) * super::BLOCK;
        let send = self.send_taps.div_ceil(super::BLOCK) * super::BLOCK;
        let hrir = self.decoder_hrir.output_taps.div_ceil(super::BLOCK) * super::BLOCK;
        // Directions within each bus have the same support. Cancelled scatter
        // can outlast the calibrated Light mix.
        let field_history = self
            .late
            .iter()
            .step_by(self.field_channels())
            .map(|filter| filter.history_frames())
            .max()
            .unwrap();
        super::filter_fade(self.profile.sample_rate)
            + self
                .quality
                .reflection_history_frames_at(self.profile.sample_rate)
            + self.eq.history_frames()
            + short.max(send + field_history + hrir)
            + super::BLOCK
    }

    /// The frozen PRA propagation table is intentionally separate from the
    /// normalized Hann-sinc HRIR table. Their historical contracts differ.
    pub fn propagation_kernel(
        &self,
        fraction: f64,
        normalize: bool,
        output: &mut [f32; FRACTIONAL_TAPS],
    ) {
        let position = fraction.clamp(0., 1.) * PHASES as f64;
        let low = (position as usize).min(PHASES - 1);
        let alpha = (position - low as f64) as f32;
        let table = &self.profile.propagation_phases;
        for (i, value) in output.iter_mut().enumerate() {
            let a = table[low * FRACTIONAL_TAPS + i];
            let b = table[(low + 1) * FRACTIONAL_TAPS + i];
            *value = a + (b - a) * alpha;
        }
        if normalize {
            let sum = output.iter().sum::<f32>();
            for value in output {
                *value /= sum;
            }
        }
    }

    /// Channel count of the prepared early-field representation.
    pub fn early_channels(&self) -> usize {
        2
    }
    pub(crate) fn field_buses(&self) -> usize {
        self.late.len() / self.field_channels()
    }
    pub(crate) fn field_channels(&self) -> usize {
        self.profile.late_directions.len()
    }
    pub(crate) fn experimental_delay(&self) -> usize {
        0
    }

    pub fn late_send(&self, position: Position, output: &mut [f32]) -> Result<()> {
        self.late_send_many(
            &[WeightedPosition {
                position,
                weight: 1.,
            }],
            output,
        )
    }
    pub fn late_send_many(&self, sources: &[WeightedPosition], output: &mut [f32]) -> Result<()> {
        if output.len() != self.send_taps * self.field_inputs {
            return Err(Error::InvalidArgument("Invalid late-send FIR buffer"));
        }
        output.fill(0.);
        for source in sources {
            let position = source.position;
            let anchors = &self.profile.field_anchors;
            // Anchored banks store early scatter and late arrivals relative to direct sound.
            let offset = if anchors.is_empty() {
                self.profile.late_predelay
            } else {
                0.
            };
            let time = (position.distance / self.profile.speed + offset)
                * f64::from(self.profile.sample_rate);
            let integer = libm::floor(time) as usize;
            let mut kernel = [0.; FRACTIONAL_TAPS];
            self.propagation_kernel(f64::from((time - integer as f64) as f32), true, &mut kernel);
            let gain = if anchors.is_empty() {
                self.late_gain
            } else {
                1.
            };
            let start = integer + self.profile.alignment_guard + self.profile.band_offset;
            if self.field_inputs == 1 {
                for (value, k) in output[start..start + FRACTIONAL_TAPS]
                    .iter_mut()
                    .zip(kernel)
                {
                    *value += k * (gain * source.weight);
                }
                continue;
            }
            let mut weights = [0.; 64];
            {
                let mut total = 0.;
                for (i, &point) in anchors.iter().enumerate() {
                    let delta = crate::geometry::sub(position.point, point);
                    let squared = crate::geometry::dot(delta, delta);
                    if squared < 1e-16 {
                        weights.fill(0.);
                        weights[i] = 1.;
                        total = 1.;
                        break;
                    }
                    weights[i] = 1. / squared;
                    total += weights[i];
                }
                for w in &mut weights[..anchors.len()] {
                    *w /= total;
                }
            }
            for (row, w) in output.chunks_exact_mut(self.send_taps).zip(weights) {
                let amplitude = (gain * source.weight) * w as f32;
                for (value, k) in row[start..start + FRACTIONAL_TAPS].iter_mut().zip(&kernel) {
                    *value += k * amplitude;
                }
            }
        }
        Ok(())
    }
}

/// Geometry changes select rows by the complete multiset of materials hit. Scratch is
/// owned by a worker and never grows on a miss. Head rotation cannot change this key.
#[derive(Clone, Copy, PartialEq)]
enum MaterialKey {
    Materials([u8; 8]),
    Footprint([u32; 8]),
}
struct MaterialWork {
    keys: Vec<Option<MaterialKey>>,
    spectra: Vec<Complex32>,
    planar: Vec<f32>,
    stride: usize,
    next: usize,
}
impl MaterialWork {
    fn new(room: &PreparedRoom) -> Self {
        let slots = if room.profile.surfaces.is_some() {
            32
        } else {
            0
        };
        let stride = room.hrir.stride();
        let use_planar = room.band_basis_planar.is_some();
        Self {
            keys: vec![None; slots],
            spectra: vec![
                Complex32::default();
                if use_planar {
                    0
                } else {
                    slots * (room.fft_length / 2 + 1)
                }
            ],
            planar: vec![0.; if use_planar { slots * stride * 2 } else { 0 }],
            stride,
            next: 0,
        }
    }
    fn lookup_key(room: &PreparedRoom, index: usize, position: Position) -> Option<MaterialKey> {
        let surfaces = room.profile.surfaces.as_ref()?;
        let image = room.images[index];
        if image.order == 0 {
            return None;
        }
        Some(
            if surfaces.uses_footprints() && room.quality != Quality::Light {
                MaterialKey::Footprint(
                    surfaces
                        .footprint_gains(
                            room.profile.dimensions,
                            room.profile.listener,
                            position,
                            image,
                            room.profile.speed,
                        )
                        .map(f32::to_bits),
                )
            } else {
                MaterialKey::Materials(surfaces.key(
                    room.profile.dimensions,
                    room.profile.listener,
                    position,
                    image,
                ))
            },
        )
    }
    fn row_planar<'a>(
        &'a mut self,
        room: &'a PreparedRoom,
        index: usize,
        position: Position,
    ) -> (&'a [f32], &'a [f32]) {
        let Some(key) = Self::lookup_key(room, index, position) else {
            let planar = room.material_planar.as_ref().unwrap();
            return planar.row(if room.profile.surfaces.is_some() {
                0
            } else {
                index
            });
        };
        let stride = self.stride;
        let slot = if let Some(slot) = self.keys.iter().position(|stored| *stored == Some(key)) {
            slot
        } else {
            let slot = self.next;
            self.next = (slot + 1) % self.keys.len();
            self.keys[slot] = Some(key);
            let surfaces = room.profile.surfaces.as_ref().unwrap();
            let gains = match key {
                MaterialKey::Footprint(bits) => bits.map(f32::from_bits),
                MaterialKey::Materials(ids) => surfaces.gains(&ids),
            };
            let basis = room.band_basis_planar.as_ref().unwrap();
            let slice = &mut self.planar[slot * stride * 2..(slot + 1) * stride * 2];
            super::spectral::combine_bands_fma(slice.split_at_mut(stride), basis, gains);
            slot
        };
        self.planar[slot * stride * 2..(slot + 1) * stride * 2].split_at(stride)
    }
    fn row<'a>(
        &'a mut self,
        room: &'a PreparedRoom,
        index: usize,
        position: Position,
    ) -> &'a [Complex32] {
        let bins = room.fft_length / 2 + 1;
        let Some(key) = Self::lookup_key(room, index, position) else {
            let row_idx = if room.profile.surfaces.is_some() {
                0
            } else {
                index
            };
            return &room.material[row_idx * bins..(row_idx + 1) * bins];
        };
        let surfaces = room.profile.surfaces.as_ref().unwrap();
        let slot = if let Some(slot) = self.keys.iter().position(|stored| *stored == Some(key)) {
            slot
        } else {
            let slot = self.next;
            self.next = (slot + 1) % self.keys.len();
            self.keys[slot] = Some(key);
            let row = &mut self.spectra[slot * bins..(slot + 1) * bins];
            row.fill(Complex32::default());
            let gains = match key {
                MaterialKey::Footprint(bits) => bits.map(f32::from_bits),
                MaterialKey::Materials(ids) => surfaces.gains(&ids),
            };
            for (gain, basis) in gains.into_iter().zip(room.band_basis.chunks_exact(bins)) {
                for (out, &v) in row.iter_mut().zip(basis) {
                    *out += v * gain;
                }
            }
            slot
        };
        &self.spectra[slot * bins..(slot + 1) * bins]
    }
}

pub struct ResponseWork {
    material_work: MaterialWork,
    fft: RealFft,
    query: Vec<f32>,
    direct: Vec<f32>,
    early: Vec<f32>,
    spectrum: Vec<Complex32>,
    direct_buckets: Vec<bool>,
    early_buckets: Vec<bool>,
    time: Vec<f32>,
    faces: Vec<usize>,
    pub impulse: Vec<f32>,
    pub direct_support: usize,
    pub early_support: usize,
    pub query_cache: Option<Arc<std::sync::Mutex<super::hrir::QueryCache>>>,
    decoder: super::hrir::TimeQuery,
    // Path and transfer caches per branch: a direct-only update (ADR 0020)
    // leaves the reflection entries for the next full update.
    cached_direct: Option<WeightedPosition>,
    cached_early: Option<WeightedPosition>,
    cached_paths: Vec<geometry::Path>,
    cached_transfers: Vec<f32>,
    transfer_scratch: Vec<f32>,
}

impl ResponseWork {
    // Only buckets marked below ever receive spectral accumulation. Clear those
    // buckets before reusing a branch; inactive branches keep their own scratch.
    fn clear_buckets(spectrum: &mut [f32], used: &mut [bool], stride: usize) {
        for (bucket, active) in used.iter_mut().enumerate() {
            if *active {
                spectrum[bucket * stride..(bucket + 1) * stride].fill(0.);
                *active = false;
            }
        }
    }

    pub fn new(room: &PreparedRoom) -> Result<Self> {
        let bins = room.fft_length / 2 + 1;
        let transfer_len = room
            .material_planar
            .as_ref()
            .map_or(0, |bank| bank.stride() * 2);
        let mut result = Self {
            material_work: MaterialWork::new(room),
            fft: RealFft::with_policy(room.fft_length, room.quality.fft())?,
            query: vec![0.; room.hrir.stride() * 4],
            direct: vec![
                0.;
                room.hrir.stride() * 4 * room.short_taps.div_ceil(room.path_bucket_stride)
            ],
            early: vec![
                0.;
                room.hrir.stride() * 4 * room.short_taps.div_ceil(room.path_bucket_stride)
            ],
            direct_buckets: vec![false; room.short_taps.div_ceil(room.path_bucket_stride)],
            early_buckets: vec![false; room.short_taps.div_ceil(room.path_bucket_stride)],
            spectrum: vec![Complex32::default(); bins],
            time: vec![0.; room.fft_length],
            faces: vec![usize::MAX; room.images.len()],
            impulse: vec![0.; room.short_taps * 4],
            direct_support: 1,
            early_support: 1,
            query_cache: None,
            decoder: super::hrir::TimeQuery::new(if room.quality == Quality::Light {
                room.hrir.clone()
            } else {
                room.decoder_hrir.clone()
            })?,
            cached_direct: None,
            cached_early: None,
            cached_paths: vec![
                geometry::Path {
                    direction: [1., 0., 0.],
                    distance: 0.,
                    samples: 0.,
                    gain: 0.
                };
                room.images.len()
            ],
            cached_transfers: vec![0.; room.images.len() * room.hrir.stride() * 2],
            transfer_scratch: vec![0.; transfer_len],
        };
        super::touch_pages(&mut result.query);
        super::touch_pages(&mut result.direct);
        super::touch_pages(&mut result.early);
        super::touch_pages(&mut result.time);
        super::touch_pages(&mut result.impulse);
        super::touch_pages(&mut result.cached_transfers);
        super::touch_pages(&mut result.transfer_scratch);
        super::touch_pages(&mut result.material_work.spectra);
        super::touch_pages(&mut result.material_work.planar);
        Ok(result)
    }

    /// Write channel-major [direct L, direct R, early L, early R]. EQ is an
    /// independent source filter; including it here would make pose updates long.
    pub fn build(
        &mut self,
        room: &PreparedRoom,
        source: Position,
        rotation: &Rotation,
    ) -> Result<()> {
        self.build_many(
            room,
            &[WeightedPosition {
                position: source,
                weight: 1.,
            }],
            rotation,
        )
    }
    pub fn build_many(
        &mut self,
        room: &PreparedRoom,
        sources: &[WeightedPosition],
        rotation: &Rotation,
    ) -> Result<()> {
        self.build_branches(room, sources, rotation, true, true)
    }
    pub fn build_branches(
        &mut self,
        room: &PreparedRoom,
        sources: &[WeightedPosition],
        rotation: &Rotation,
        direct: bool,
        early: bool,
    ) -> Result<()> {
        let _profile = super::profile::Guard::new(super::profile::Stage::SourceResponse);
        let bins = room.fft_length / 2 + 1;
        let stride = room.hrir.stride();
        if direct {
            Self::clear_buckets(&mut self.direct, &mut self.direct_buckets, stride * 4);
        }
        if early {
            Self::clear_buckets(&mut self.early, &mut self.early_buckets, stride * 4);
        }
        // Preserve the public output contract: unrequested planes are zero.
        self.impulse.fill(0.);
        self.direct_support = 1;
        self.early_support = 1;
        // geometry::images sorts by order, with the sole direct path first.
        // A direct-only update therefore visits one image, not every reflection.
        let images = match (direct, early) {
            (true, true) => 0..room.images.len(),
            (true, false) => 0..1,
            (false, true) => 1..room.images.len(),
            (false, false) => 0..0,
        };
        let cache = sources.len() == 1;
        let stale = |last: Option<WeightedPosition>| {
            last.is_none_or(|last| {
                last.position.point != sources[0].position.point
                    || last.position.direction != sources[0].position.direction
                    || last.weight != sources[0].weight
            })
        };
        let fill_direct = cache && direct && stale(self.cached_direct);
        let fill_early = cache && early && stale(self.cached_early);
        if fill_direct || fill_early {
            let _profile = super::profile::Guard::new(super::profile::Stage::PathTransfers);
            let source = sources[0];
            for index in images.clone() {
                let image = room.images[index];
                if (image.order == 0 && !fill_direct) || (image.order != 0 && !fill_early) {
                    continue;
                }
                let mut path = geometry::path(&room.profile, source.position, image);
                if room.quality == Quality::Light && image.order > 0 && path.gain < 1e-3 {
                    path.gain = 0.;
                }
                self.cached_paths[index] = path;
                if path.gain == 0. {
                    continue;
                }
                let integer = libm::floor(path.samples);
                let fraction = f64::from((path.samples - integer) as f32);
                let absolute = integer as usize + room.profile.alignment_guard + room.band_shift;
                let start = absolute % room.path_bucket_stride;
                let gain = path.gain as f32 * source.weight;
                if let Some((low, high, alpha)) = room.propagation.planar_rows(fraction) {
                    let material = self.material_work.row_planar(room, index, source.position);
                    let dst =
                        &mut self.cached_transfers[index * stride * 2..(index + 1) * stride * 2];
                    super::spectral::fill_path_transfer_fma(
                        dst.split_at_mut(stride),
                        low,
                        high,
                        material,
                        room.hrir.integer_phases(),
                        start,
                        alpha,
                        gain,
                    );
                } else {
                    let (low, high, alpha) = room.propagation.rows(fraction);
                    let material = self.material_work.row(room, index, source.position);
                    for band in 0..bins {
                        let fractional = low[band] + (high[band] - low[band]) * alpha;
                        let phase = room.hrir.integer_phase(start as i64, band);
                        let value = ((fractional * phase) * material[band]) * gain;
                        self.cached_transfers[index * stride * 2 + band] = value.re;
                        self.cached_transfers[index * stride * 2 + stride + band] = value.im;
                    }
                }
            }
            if fill_direct {
                self.cached_direct = Some(source);
            }
            if fill_early {
                self.cached_early = Some(source);
            }
        }
        for source in sources {
            for index in images.clone() {
                let image = room.images[index];
                let mut path = if cache {
                    self.cached_paths[index]
                } else {
                    geometry::path(&room.profile, source.position, image)
                };
                if !cache && room.quality == Quality::Light && image.order > 0 && path.gain < 1e-3 {
                    path.gain = 0.;
                }
                if path.gain == 0. {
                    continue;
                }
                let direction = rotation.apply(path.direction);
                // Preserve the direct radius arithmetic. Reflections use their
                // complete virtual-source distance, except in Light quality
                // where early reflections query the single reference layer.
                let distance = if image.order == 0 {
                    Some(source.position.distance)
                } else if room.quality == Quality::Light {
                    None
                } else {
                    room.hrir.data.collection.as_ref().map(|_| path.distance)
                };
                let rows = self.decoder.rows_for(&room.hrir);
                if let Some(cache) = self.query_cache.as_ref().filter(|_| sources.len() == 1) {
                    cache.lock().unwrap().query_with_rows(
                        &room.hrir,
                        direction,
                        distance,
                        &mut self.faces[index],
                        &mut self.query,
                        rows,
                    )?;
                } else {
                    room.hrir.query_with_rows(
                        direction,
                        distance,
                        &mut self.faces[index],
                        &mut self.query,
                        rows,
                    )?;
                }
                let absolute = libm::floor(path.samples) as usize
                    + room.profile.alignment_guard
                    + room.band_shift;
                let bucket = absolute / room.path_bucket_stride;
                if image.order == 0 {
                    self.direct_buckets[bucket] = true;
                } else {
                    self.early_buckets[bucket] = true;
                }
                let support =
                    absolute + room.hrir.output_taps + FRACTIONAL_TAPS + room.band_taps - 2;
                if image.order == 0 {
                    self.direct_support = self.direct_support.max(support);
                } else {
                    self.early_support = self.early_support.max(support);
                }
                if cache {
                    let destination = if image.order == 0 {
                        &mut self.direct
                    } else {
                        &mut self.early
                    };
                    let transfer = self.cached_transfers
                        [index * stride * 2..(index + 1) * stride * 2]
                        .split_at(stride);
                    for ear in 0..2 {
                        let dst = destination
                            [(bucket * 2 + ear) * stride * 2..(bucket * 2 + ear + 1) * stride * 2]
                            .split_at_mut(stride);
                        let src =
                            self.query[ear * stride * 2..(ear + 1) * stride * 2].split_at(stride);
                        if room.quality.is_deferred() {
                            super::spectral::product_add_fma(dst, src, transfer);
                        } else {
                            super::spectral::product_add(dst, src, transfer);
                        }
                    }
                    continue;
                }
                let integer = libm::floor(path.samples);
                let fraction = f64::from((path.samples - integer) as f32);
                let start = absolute % room.path_bucket_stride;
                let gain = path.gain as f32 * source.weight;
                let destination = if image.order == 0 {
                    &mut self.direct
                } else {
                    &mut self.early
                };
                if let Some((low, high, alpha)) = room.propagation.planar_rows(fraction) {
                    let material = self.material_work.row_planar(room, index, source.position);
                    super::spectral::fill_path_transfer_fma(
                        self.transfer_scratch.split_at_mut(stride),
                        low,
                        high,
                        material,
                        room.hrir.integer_phases(),
                        start,
                        alpha,
                        gain,
                    );
                    let transfer = self.transfer_scratch.split_at(stride);
                    for ear in 0..2 {
                        super::spectral::product_add_fma(
                            destination[(bucket * 2 + ear) * stride * 2
                                ..(bucket * 2 + ear + 1) * stride * 2]
                                .split_at_mut(stride),
                            self.query[ear * stride * 2..(ear + 1) * stride * 2].split_at(stride),
                            transfer,
                        );
                    }
                    continue;
                }
                let (low, high, alpha) = room.propagation.rows(fraction);
                let material = self.material_work.row(room, index, source.position);
                for band in 0..bins {
                    let fractional = low[band] + (high[band] - low[band]) * alpha;
                    let rotation = room.hrir.integer_phase(start as i64, band);
                    let transfer = ((fractional * rotation) * material[band]) * gain;
                    for ear in 0..2 {
                        let base = ear * stride * 2;
                        let value = Complex32::new(
                            self.query[base + band],
                            self.query[base + stride + band],
                        ) * transfer;
                        let target = (bucket * 2 + ear) * stride * 2;
                        destination[target + band] += value.re;
                        destination[target + stride + band] += value.im;
                    }
                }
            }
        }
        let _transform_profile =
            super::profile::Guard::new(super::profile::Stage::ResponseTransform);
        for (branch, (spectrum, used)) in [
            (&self.direct, &self.direct_buckets),
            (&self.early, &self.early_buckets),
        ]
        .into_iter()
        .enumerate()
        {
            if (branch == 0 && !direct) || (branch == 1 && !early) {
                continue;
            }
            // Bucket index is the declared, platform-independent accumulation
            // order. Skip only buckets containing no participating image path.
            for (bucket, active) in used.iter().enumerate() {
                if !active {
                    continue;
                }
                let offset = bucket * room.path_bucket_stride;
                let count = room.fft_length.min(room.short_taps - offset);
                for ear in 0..2 {
                    let base = (bucket * 2 + ear) * stride * 2;
                    for (band, value) in self.spectrum.iter_mut().enumerate() {
                        *value =
                            Complex32::new(spectrum[base + band], spectrum[base + stride + band]);
                    }
                    self.fft.inverse(&self.spectrum, &mut self.time)?;
                    let start = (branch * 2 + ear) * room.short_taps + offset;
                    for (destination, value) in self.impulse[start..start + count]
                        .iter_mut()
                        .zip(&self.time[..count])
                    {
                        *destination += *value;
                    }
                }
            }
        }
        Ok(())
    }

    pub fn hrir(
        &mut self,
        room: &PreparedRoom,
        direction: [f64; 3],
        previous_face: &mut usize,
        output: &mut [f32],
    ) -> Result<()> {
        if output.len() != room.hrir.output_taps * 2
            && output.len() != room.hrir.data.output_taps * 2
        {
            return Err(Error::InvalidArgument("Invalid HRIR time buffer"));
        }
        self.decoder.query(direction, previous_face, output)
    }

    pub fn direct_hrir(
        &mut self,
        room: &PreparedRoom,
        direction: [f64; 3],
        distance: f64,
        previous_face: &mut usize,
        output: &mut [f32],
    ) -> Result<()> {
        if output.len() != room.hrir.output_taps * 2
            && output.len() != room.hrir.data.output_taps * 2
        {
            return Err(Error::InvalidArgument("Invalid HRIR time buffer"));
        }
        self.decoder
            .query_distance(direction, Some(distance), previous_face, output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::room::loading;

    #[test]
    fn transfer_scratch_is_allocated_only_for_planar_processing() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../tests/fixtures/room/synthetic/room.json"
        );
        let package = loading::load_package(path.as_bytes()).unwrap();
        for quality in [Quality::Exact, Quality::Realtime, Quality::Light] {
            let set = loading::prepare(&package, &[], &[], None, quality).unwrap();
            let work = ResponseWork::new(&set.room).unwrap();
            if quality == Quality::Exact {
                assert_eq!(work.transfer_scratch.capacity(), 0);
            } else {
                assert_eq!(work.transfer_scratch.len(), set.room.hrir.stride() * 2);
            }
        }
    }
}
