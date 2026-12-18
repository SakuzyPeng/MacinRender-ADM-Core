//! Delay-aligned HRIR interpolation on the original spherical triangles.
//! The phase table linearly interpolates 1024 fractional intervals; it does not
//! quantize directions or bulk delays. Full linear-convolution support is kept.
mod storage;
use super::{quality::Quality, resources::HrirData, spectral::PlanarBank};
use crate::{
    Complex32, Error, Result,
    fft::{FftPolicy, RealFft},
    geometry::{Vec3, dot, inverse_columns, norm, scale},
};
use std::sync::Arc;
use storage::{LayerSpectra, RowCache, RowFft, StoragePlan};

pub const PHASES: usize = 1024;
pub const FRACTIONAL_TAPS: usize = 81;

pub struct FractionalBank {
    pub fft_length: usize,
    spectra: Vec<Complex32>,
    planar: Option<PlanarBank>,
}

pub(crate) type PlanarRow<'a> = (&'a [f32], &'a [f32]);

impl FractionalBank {
    pub(crate) fn fingerprint(&self) -> String {
        super::resources::hash_complex(&self.spectra)
    }
    pub fn normalized(fft_length: usize) -> Result<Self> {
        Self::normalized_with_policy(fft_length, FftPolicy::Exact)
    }
    pub fn normalized_with_policy(fft_length: usize, policy: FftPolicy) -> Result<Self> {
        let mut impulses = vec![0.; (PHASES + 1) * FRACTIONAL_TAPS];
        for phase in 0..=PHASES {
            let fraction = phase as f64 / PHASES as f64;
            let mut taps = [0.; FRACTIONAL_TAPS];
            for (i, value) in taps.iter_mut().enumerate() {
                let x = i as f64 - 40. - fraction;
                let sinc = if x.abs() < 1e-14 {
                    1.
                } else {
                    libm::sin(std::f64::consts::PI * x) / (std::f64::consts::PI * x)
                };
                let window = 0.5 - 0.5 * libm::cos(2. * std::f64::consts::PI * i as f64 / 80.);
                *value = sinc * window;
            }
            let sum = taps.iter().sum::<f64>();
            for (i, value) in taps.into_iter().enumerate() {
                impulses[phase * FRACTIONAL_TAPS + i] = (value / sum) as f32;
            }
        }
        let mut bank = Self::from_impulses_with_policy(fft_length, &impulses, policy)?;
        bank.planar = Some(PlanarBank::new(&bank.spectra, fft_length / 2 + 1));
        Ok(bank)
    }
    pub fn from_impulses(fft_length: usize, impulses: &[f32]) -> Result<Self> {
        Self::from_impulses_with_policy(fft_length, impulses, FftPolicy::Exact)
    }
    pub fn from_impulses_with_policy(
        fft_length: usize,
        impulses: &[f32],
        policy: FftPolicy,
    ) -> Result<Self> {
        if impulses.len() != (PHASES + 1) * FRACTIONAL_TAPS || fft_length < FRACTIONAL_TAPS {
            return Err(Error::InvalidArgument(
                "Invalid room fractional-delay table",
            ));
        }
        let mut fft = RealFft::with_policy(fft_length, policy)?;
        let bins = fft.bins();
        let mut time = vec![0.; fft_length];
        let mut spectra = vec![Complex32::default(); (PHASES + 1) * bins];
        for phase in 0..=PHASES {
            time[..FRACTIONAL_TAPS]
                .copy_from_slice(&impulses[phase * FRACTIONAL_TAPS..(phase + 1) * FRACTIONAL_TAPS]);
            fft.forward(&time, &mut spectra[phase * bins..(phase + 1) * bins])?;
        }
        Ok(Self {
            fft_length,
            spectra,
            planar: None,
        })
    }
    pub(crate) fn enable_planar(&mut self) {
        if self.planar.is_none() {
            self.planar = Some(PlanarBank::new(&self.spectra, self.fft_length / 2 + 1));
        }
    }
    pub(crate) fn planar_rows(&self, fraction: f64) -> Option<(PlanarRow<'_>, PlanarRow<'_>, f32)> {
        let planar = self.planar.as_ref()?;
        let position = fraction.clamp(0., 1.) * PHASES as f64;
        let low = (position as usize).min(PHASES - 1);
        let alpha = (position - low as f64) as f32;
        Some((planar.row(low), planar.row(low + 1), alpha))
    }
    pub fn rows(&self, fraction: f64) -> (&[Complex32], &[Complex32], f32) {
        let position = fraction.clamp(0., 1.) * PHASES as f64;
        let low = (position as usize).min(PHASES - 1);
        let alpha = (position - low as f64) as f32;
        let bins = self.fft_length / 2 + 1;
        (
            &self.spectra[low * bins..(low + 1) * bins],
            &self.spectra[(low + 1) * bins..(low + 2) * bins],
            alpha,
        )
    }
}

struct Triangle {
    vertices: [usize; 3],
    inverse: [Vec3; 3],
    center: Vec3,
    low: Vec3,
    high: Vec3,
}

struct Node {
    low: Vec3,
    high: Vec3,
    begin: usize,
    end: usize,
    children: Option<[usize; 2]>,
}

pub struct HrirBank {
    pub(crate) quality: Quality,
    pub policy: FftPolicy,
    pub data: Arc<HrirData>,
    pub output_taps: usize,
    pub fft_length: usize,
    fractions: PlanarBank,
    spectra: PlanarBank,
    radial_spectra: Vec<LayerSpectra>,
    storage: Option<StoragePlan>,
    triangles: Vec<Triangle>,
    integer_phases: Vec<Complex32>,
    hrir_integer_min: i64,
    hrir_rotations: PlanarBank,
    order: Vec<usize>,
    nodes: Vec<Node>,
    pub short: Option<Arc<HrirBank>>,
}

/// Prepared per-source workspace used only during a two-room transition. An
/// exact direction/effective-radius/FFT key reuses HRIR evaluation across rooms;
/// a miss computes the full response. There is no angular quantization.
pub struct QueryCache {
    identity: String,
    quality: Quality,
    fft_length: usize,
    stride: usize,
    keys: Vec<Option<[u64; 4]>>,
    values: Vec<f32>,
    next: usize,
}
impl QueryCache {
    pub fn new(bank: &HrirBank, count: usize) -> Self {
        let count = count.min(32);
        let mut result = Self {
            identity: bank.data.identity.clone(),
            quality: bank.quality,
            fft_length: bank.fft_length,
            stride: bank.stride() * 4,
            keys: vec![None; count],
            values: vec![0.; count * bank.stride() * 4],
            next: 0,
        };
        super::touch_pages(&mut result.values);
        result
    }
    pub fn query(
        &mut self,
        bank: &HrirBank,
        _index: usize,
        direction: Vec3,
        distance: Option<f64>,
        face: &mut usize,
        out: &mut [f32],
    ) -> Result<()> {
        self.query_with_rows(bank, direction, distance, face, out, None)
    }

    pub(super) fn query_with_rows(
        &mut self,
        bank: &HrirBank,
        direction: Vec3,
        distance: Option<f64>,
        face: &mut usize,
        out: &mut [f32],
        rows: Option<&mut RowCache>,
    ) -> Result<()> {
        if self.identity != bank.data.identity
            || self.quality != bank.quality
            || bank.is_reference_only()
            || out.len() != self.stride
            || self.fft_length != bank.fft_length
            || self.keys.is_empty()
        {
            return bank.query_with_rows(direction, distance, face, out, rows);
        }
        let distance = if let (Some(collection), Some(radius)) = (&bank.data.collection, distance) {
            if !radius.is_finite() || radius < 0. {
                return Err(Error::InvalidArgument("无效的 HRTF 查询距离"));
            }
            Some(radius.clamp(
                collection.layers[0].radius,
                collection.layers.last().unwrap().radius,
            ))
        } else {
            distance
        };
        let key = [
            direction[0].to_bits(),
            direction[1].to_bits(),
            direction[2].to_bits(),
            distance.map_or(u64::MAX, f64::to_bits),
        ];
        if let Some(index) = self.keys.iter().position(|stored| *stored == Some(key)) {
            out.copy_from_slice(&self.values[index * self.stride..(index + 1) * self.stride]);
            return Ok(());
        }
        bank.query_with_rows(direction, distance, face, out, rows)?;
        let index = self.next;
        self.values[index * self.stride..(index + 1) * self.stride].copy_from_slice(out);
        self.keys[index] = Some(key);
        self.next = (index + 1) % self.keys.len();
        Ok(())
    }
}

pub struct TimeQuery {
    bank: Arc<HrirBank>,
    rows: Option<Box<RowCache>>,
    fft: RealFft,
    spectrum: Vec<Complex32>,
    planar: Vec<f32>,
    time: Vec<f32>,
}
impl TimeQuery {
    pub fn new(bank: Arc<HrirBank>) -> Result<Self> {
        let mut query = Self::reference(bank)?;
        query.rows = RowCache::new(&query.bank);
        Ok(query)
    }

    /// Late field directions always use the resident reference layer.
    pub(super) fn reference(bank: Arc<HrirBank>) -> Result<Self> {
        Ok(Self {
            rows: None,
            fft: RealFft::with_policy(bank.fft_length, bank.policy)?,
            spectrum: vec![Complex32::default(); bank.fft_length + 2],
            planar: vec![0.; bank.spectra.stride() * 4],
            time: vec![0.; bank.fft_length],
            bank,
        })
    }
    // Reuse the decoder's voice-local rows only for its own immutable bank.
    pub(super) fn rows_for(&mut self, bank: &HrirBank) -> Option<&mut RowCache> {
        self.rows
            .as_deref_mut()
            .filter(|_| std::ptr::eq(bank, self.bank.as_ref()))
    }
    pub fn query(&mut self, direction: Vec3, face: &mut usize, output: &mut [f32]) -> Result<()> {
        self.query_distance(direction, None, face, output)
    }
    pub fn query_distance(
        &mut self,
        direction: Vec3,
        distance: Option<f64>,
        face: &mut usize,
        output: &mut [f32],
    ) -> Result<()> {
        let taps = self.bank.output_taps;
        let full_taps = self.bank.data.output_taps;
        let stride_taps = if output.len() == 2 * taps {
            taps
        } else if output.len() == 2 * full_taps {
            full_taps
        } else {
            return Err(Error::InvalidArgument("Invalid HRIR output"));
        };
        let bins = self.bank.fft_length / 2 + 1;
        self.bank.query_with_rows(
            direction,
            distance,
            face,
            &mut self.planar,
            self.rows.as_deref_mut(),
        )?;
        let stride = self.bank.spectra.stride();
        for ear in 0..2 {
            for bin in 0..bins {
                self.spectrum[ear * bins + bin] = Complex32::new(
                    self.planar[ear * stride * 2 + bin],
                    self.planar[ear * stride * 2 + stride + bin],
                );
            }
        }
        for ear in 0..2 {
            self.fft
                .inverse(&self.spectrum[ear * bins..(ear + 1) * bins], &mut self.time)?;
            output[ear * stride_taps..ear * stride_taps + taps].copy_from_slice(&self.time[..taps]);
            output[ear * stride_taps + taps..(ear + 1) * stride_taps].fill(0.);
        }
        Ok(())
    }
}

impl HrirBank {
    /// Budgeted collection arrays, including temporary space, and the number
    /// of fully precomputed distance layers in the main bank.
    pub fn collection_storage(&self) -> Option<(usize, usize)> {
        self.storage.map(|s| (s.bytes, s.resident))
    }

    /// Fill one bounded upload window, reconstructing missing rows from memory.
    #[cfg(feature = "room-gpu-experiment")]
    pub fn gpu_copy_rows(&self, first: usize, output: &mut [f32]) -> Result<()> {
        let bins = self.fft_length / 2 + 1;
        let rows_per_layer = self.data.directions.len() * 2;
        let layers = self.radial_spectra.len().max(1);
        let count = output.len() / (bins * 2);
        if count == 0
            || !output.len().is_multiple_of(bins * 2)
            || first
                .checked_add(count)
                .is_none_or(|end| end > rows_per_layer * layers)
        {
            return Err(Error::InvalidArgument("Invalid GPU HRIR upload window"));
        }
        for (offset, row) in output.chunks_exact_mut(bins * 2).enumerate() {
            let index = first + offset;
            let layer = index / rows_per_layer;
            let source = index % rows_per_layer;
            let mut copy = |(real, imaginary): PlanarRow<'_>| {
                for (bin, pair) in row.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                    pair.copy_from_slice(&[real[bin], imaginary[bin]]);
                }
            };
            match self.radial_spectra.get(layer) {
                Some(LayerSpectra::OnDemand(fft)) => {
                    fft.with_row(self.data.layer(layer), source, copy)?
                }
                Some(LayerSpectra::Resident(bank)) => copy(bank.row(source)),
                Some(LayerSpectra::Reference) | None => copy(self.spectra.row(source)),
            }
        }
        Ok(())
    }
    #[cfg(feature = "room-gpu-experiment")]
    pub fn gpu_copy_fractions(&self, first: usize, output: &mut [f32]) -> Result<()> {
        let bins = self.fft_length / 2 + 1;
        let count = output.len() / (bins * 2);
        if count == 0
            || !output.len().is_multiple_of(bins * 2)
            || first.checked_add(count).is_none_or(|end| end > PHASES + 1)
        {
            return Err(Error::InvalidArgument(
                "Invalid GPU fractional upload window",
            ));
        }
        for (offset, row) in output.chunks_exact_mut(bins * 2).enumerate() {
            let (real, imaginary) = self.fractions.row(first + offset);
            for (bin, pair) in row.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                pair.copy_from_slice(&[real[bin], imaginary[bin]]);
            }
        }
        Ok(())
    }
    pub fn fingerprint(&self) -> serde_json::Value {
        use super::resources::{hash_complex, hash_f64};
        let mut value = serde_json::json!({"fft_length":self.fft_length,"spectra":self.spectra.fingerprint(),
            "fractional":self.fractions.fingerprint(),"phase_rows":self.hrir_rotations.fingerprint(),
            "integer_phases":hash_complex(&self.integer_phases),
            "mesh_inverse":hash_f64(self.triangles.iter().flat_map(|t|t.inverse.into_iter().flatten())),
            "bvh":hash_f64(self.nodes.iter().flat_map(|n|n.low.into_iter().chain(n.high)))});
        if let Some(collection) = &self.data.collection {
            value["distance_layers"] = serde_json::json!({"identity":self.data.identity,
                "radii":collection.layers.iter().map(|l|l.radius).collect::<Vec<_>>(),
                "spectra":self.radial_spectra.iter().enumerate().map(|(index, layer)| match layer {
                    LayerSpectra::Reference => self.spectra.fingerprint(),
                    LayerSpectra::Resident(bank) => bank.fingerprint(),
                    LayerSpectra::OnDemand(fft) => fft.fingerprint(self.data.layer(index)),
                }).collect::<Vec<_>>()});
        }
        value
    }
    pub fn effective_output_taps(data: &HrirData, quality: Quality) -> usize {
        if quality != Quality::Light {
            return data.output_taps;
        }
        let scale = (data.sample_rate / super::SAMPLE_RATE).max(1) as usize;
        let keep = 224 * scale;
        let max_taps = data.collection.as_ref().map_or(data.taps, |c| {
            (0..c.layers.len())
                .map(|i| data.layer(i).taps)
                .max()
                .unwrap_or(data.taps)
                .max(data.taps)
        });
        if max_taps <= keep {
            return data.output_taps;
        }
        // Windows start at max(row_delay, 0), while alignment shifts a row by
        // target_delay - row_delay. Negative delays can shift the whole window right.
        let (low, high) = data.delay_bounds();
        let max_delay = libm::ceil(high - low.min(0.)) as usize;
        ((data.guard + max_delay + keep + 42).div_ceil(64) * 64).min(data.output_taps)
    }
    pub fn new(data: Arc<HrirData>, fft_length: usize) -> Result<Self> {
        Self::with_quality(data, fft_length, Quality::Exact)
    }
    /// Prepare full-support HRIRs using the selected FFT backend.
    pub fn with_policy(data: Arc<HrirData>, fft_length: usize, policy: FftPolicy) -> Result<Self> {
        let quality = match policy {
            FftPolicy::Exact => Quality::Exact,
            FftPolicy::Native => Quality::Realtime,
        };
        Self::with_quality(data, fft_length, quality)
    }
    pub fn with_quality(data: Arc<HrirData>, fft_length: usize, quality: Quality) -> Result<Self> {
        Self::with_limit(data, fft_length, quality, super::collection::MAX_BYTES)
    }
    fn with_limit(
        data: Arc<HrirData>,
        fft_length: usize,
        quality: Quality,
        limit: usize,
    ) -> Result<Self> {
        let output_taps = Self::effective_output_taps(&data, quality);
        if fft_length < output_taps || fft_length > 32768 || !fft_length.is_power_of_two() {
            return Err(Error::InvalidArgument("Invalid room HRIR FFT support"));
        }
        let short_length = output_taps.next_power_of_two();
        let use_short =
            short_length < fft_length && (data.collection.is_none() || quality == Quality::Light);
        let (low, high) = data.delay_bounds();
        let extent = libm::ceil(high - low) as i64 + 1;
        let storage = StoragePlan::for_collection(
            &data,
            (2 * extent + 1) as usize,
            fft_length,
            use_short.then_some(short_length),
            limit,
        )?;
        // Finish the reference decoder before allocating the main bank's scratch.
        let short = if use_short {
            Some(Arc::new(Self::prepare_bank(
                data.clone(),
                short_length,
                quality,
                output_taps,
                extent,
                None,
            )?))
        } else {
            None
        };
        let mut main = Self::prepare_bank(data, fft_length, quality, output_taps, extent, storage)?;
        main.short = short;
        Ok(main)
    }
    fn write_light_impulse(
        impulse: &[f32],
        onset: f64,
        keep: usize,
        fade: usize,
        time: &mut [f32],
    ) {
        time.fill(0.);
        let onset = onset.max(0.);
        let end = (libm::ceil(onset) as usize + keep)
            .min(impulse.len())
            .min(time.len());
        let flat_end = onset + (keep - fade) as f64;
        for (sample, (&value, out)) in impulse[..end]
            .iter()
            .zip(time[..end].iter_mut())
            .enumerate()
        {
            if (sample as f64) <= flat_end {
                *out = value;
            } else {
                let u = ((sample as f64 - flat_end) / fade as f64).clamp(0., 1.);
                let w = 0.5 * (1. + libm::cos(std::f64::consts::PI * u));
                *out = (f64::from(value) * w) as f32;
            }
        }
    }
    fn write_light_row(data: &HrirData, row: usize, impulse: &[f32], time: &mut [f32]) {
        let scale = (data.sample_rate / super::SAMPLE_RATE).max(1) as usize;
        Self::write_light_impulse(
            impulse,
            data.delays[row / 2][row % 2],
            224 * scale,
            48 * scale,
            time,
        );
    }
    fn prepare_layer(
        data: &HrirData,
        quality: Quality,
        fft: &mut RealFft,
        time: &mut [f32],
    ) -> Result<PlanarBank> {
        let bins = fft.bins();
        let length = data
            .directions
            .len()
            .checked_mul(2)
            .and_then(|n| n.checked_mul(bins))
            .filter(|n| *n <= 1 << 26)
            .ok_or(Error::InvalidArgument(
                "Prepared room HRIR bank exceeds memory budget",
            ))?;
        let mut spectra = PlanarBank::zeros(length / bins, bins);
        let mut row = vec![Complex32::default(); bins];
        for (index, impulse) in data.impulses.chunks_exact(data.taps).enumerate() {
            if quality == Quality::Light {
                Self::write_light_row(data, index, impulse, time);
                fft.forward(time, &mut row)?;
            } else {
                fft.forward_padded(impulse, &mut row)?;
            }
            spectra.write_row(index, &row);
        }
        Ok(spectra)
    }

    fn prepare_bank(
        data: Arc<HrirData>,
        fft_length: usize,
        quality: Quality,
        output_taps: usize,
        extent: i64,
        storage: Option<StoragePlan>,
    ) -> Result<Self> {
        let policy = quality.fft();
        if data.faces.len() != 2 * data.directions.len() - 4 {
            return Err(Error::InvalidArgument(
                "HRIR mesh is not a closed spherical triangulation",
            ));
        }
        let mut faces = std::collections::BTreeSet::new();
        let mut edges = std::collections::BTreeMap::<(u32, u32), (usize, i32)>::new();
        let mut used = vec![false; data.directions.len()];
        for face in &data.faces {
            let mut key = *face;
            key.sort_unstable();
            if key[0] == key[1] || key[1] == key[2] || !faces.insert(key) {
                return Err(Error::InvalidArgument("Repeated/degenerate HRIR face"));
            }
            let p = face.map(|i| data.directions[i as usize]);
            let sign = if dot(p[0], crate::geometry::cross(p[1], p[2])) > 0. {
                1
            } else {
                -1
            };
            for (a, b) in [(face[0], face[1]), (face[1], face[2]), (face[2], face[0])] {
                used[a as usize] = true;
                let edge = edges.entry((a.min(b), a.max(b))).or_default();
                edge.0 += 1;
                edge.1 += if a < b { sign } else { -sign };
            }
        }
        if used.iter().any(|v| !*v) || edges.values().any(|v| *v != (2, 0)) {
            return Err(Error::InvalidArgument(
                "HRIR mesh has a hole or inconsistent spherical faces",
            ));
        }
        let fractions = FractionalBank::normalized_with_policy(fft_length, policy)?
            .planar
            .unwrap();
        let mut fft = RealFft::with_policy(fft_length, policy)?;
        let bins = fft.bins();
        let mut time = vec![0.; fft_length];
        let spectra = Self::prepare_layer(&data, quality, &mut fft, &mut time)?;
        let mut triangles = Vec::with_capacity(data.faces.len());
        for face in &data.faces {
            let vertices = face.map(|i| i as usize);
            let points = vertices.map(|i| data.directions[i]);
            let inverse = inverse_columns(points[0], points[1], points[2])
                .ok_or(Error::InvalidArgument("Degenerate room HRIR triangle"))?;
            let mean = std::array::from_fn(|i| points[0][i] + points[1][i] + points[2][i]);
            let center = scale(mean, 1. / norm(mean));
            let minimum = points.iter().map(|v| dot(center, *v)).fold(1., f64::min);
            if !minimum.is_finite() || minimum <= 0. {
                return Err(Error::InvalidArgument(
                    "HRIR triangle is not contained in a hemisphere",
                ));
            }
            let radius = (2. - 2. * minimum).max(0.).sqrt() + 1e-12;
            triangles.push(Triangle {
                vertices,
                inverse,
                center,
                low: center.map(|v| v - radius),
                high: center.map(|v| v + radius),
            });
        }
        if triangles.len() < 4 {
            return Err(Error::InvalidArgument("Incomplete room HRIR mesh"));
        }
        let count = triangles.len();
        let integer_phases: Vec<_> = (0..fft_length)
            .map(|index| {
                let (sin, cos) =
                    libm::sincos(-2. * std::f64::consts::PI * index as f64 / fft_length as f64);
                Complex32::new(cos as f32, sin as f32)
            })
            .collect();
        let hrir_integer_min = data.guard as i64 - 40 - extent;
        let rotation_count = (2 * extent + 1) as usize;
        let rotation_length = rotation_count
            .checked_mul(bins)
            .filter(|v| *v <= 1 << 26)
            .ok_or(Error::InvalidArgument(
                "Room HRIR phase workspace exceeds budget",
            ))?;
        let mut hrir_rotations = vec![Complex32::default(); rotation_length];
        for (index, row) in hrir_rotations.chunks_exact_mut(bins).enumerate() {
            let shift = (hrir_integer_min + index as i64).rem_euclid(fft_length as i64) as usize;
            for (band, value) in row.iter_mut().enumerate() {
                *value = integer_phases[(band * shift) & (fft_length - 1)];
            }
        }
        let mut radial_spectra = Vec::new();
        if let (Some(storage), Some(collection)) = (storage, &data.collection) {
            let mut remaining = storage.resident - 1;
            for layer in collection.layers.iter().rev() {
                let source = match &layer.data {
                    None => LayerSpectra::Reference,
                    Some(data) if remaining > 0 => {
                        remaining -= 1;
                        LayerSpectra::Resident(Self::prepare_layer(
                            data, quality, &mut fft, &mut time,
                        )?)
                    }
                    Some(_) => LayerSpectra::OnDemand(RowFft::new(&fft, quality)?),
                };
                radial_spectra.push(source);
            }
            radial_spectra.reverse();
        }
        let mut result = Self {
            quality,
            policy,
            output_taps,
            data,
            fft_length,
            fractions,
            spectra,
            radial_spectra,
            storage,
            triangles,
            integer_phases,
            hrir_integer_min,
            hrir_rotations: PlanarBank::new(&hrir_rotations, bins),
            order: (0..count).collect(),
            nodes: Vec::new(),
            short: None,
        };
        result.build(0, count);
        Ok(result)
    }

    fn build(&mut self, begin: usize, end: usize) -> usize {
        let mut low = [f64::INFINITY; 3];
        let mut high = [f64::NEG_INFINITY; 3];
        for index in &self.order[begin..end] {
            for axis in 0..3 {
                low[axis] = low[axis].min(self.triangles[*index].low[axis]);
                high[axis] = high[axis].max(self.triangles[*index].high[axis]);
            }
        }
        let index = self.nodes.len();
        self.nodes.push(Node {
            low,
            high,
            begin,
            end,
            children: None,
        });
        if end - begin > 8 {
            let mut axis = 0;
            for next in 1..3 {
                if high[next] - low[next] > high[axis] - low[axis] {
                    axis = next;
                }
            }
            self.order[begin..end].sort_unstable_by(|a, b| {
                self.triangles[*a].center[axis]
                    .total_cmp(&self.triangles[*b].center[axis])
                    .then(a.cmp(b))
            });
            let middle = begin + (end - begin) / 2;
            let left = self.build(begin, middle);
            let right = self.build(middle, end);
            self.nodes[index].children = Some([left, right]);
        }
        index
    }

    fn coefficients(&self, face: usize, direction: Vec3) -> ([f64; 3], f64) {
        let w = self.triangles[face].inverse.map(|row| dot(row, direction));
        (w, w[0].min(w[1]).min(w[2]))
    }

    pub fn weights(
        &self,
        direction: Vec3,
        previous_face: &mut usize,
    ) -> Result<([usize; 3], [f64; 3])> {
        let length = norm(direction);
        if !length.is_finite() || length < 1e-15 {
            return Err(Error::InvalidArgument("Invalid room HRIR query direction"));
        }
        let direction = scale(direction, 1. / length);
        let mut selected = *previous_face;
        let mut weights = [0.; 3];
        let mut best = f64::NEG_INFINITY;
        if selected < self.triangles.len() {
            (weights, best) = self.coefficients(selected, direction);
        }
        if best <= 1e-10 {
            // Shared edges/vertices must pick the same face after seek or cache
            // eviction. A previous face is only a hint in the strict interior.
            best = f64::NEG_INFINITY;
            selected = usize::MAX;
            let mut stack = [0usize; 128];
            let mut length = 1;
            while length != 0 {
                length -= 1;
                let node = &self.nodes[stack[length]];
                if (0..3).any(|axis| {
                    direction[axis] < node.low[axis] || direction[axis] > node.high[axis]
                }) {
                    continue;
                }
                if let Some(children) = node.children {
                    stack[length] = children[1];
                    stack[length + 1] = children[0];
                    length += 2;
                } else {
                    for face in &self.order[node.begin..node.end] {
                        let (w, score) = self.coefficients(*face, direction);
                        if score > best || (score == best && *face < selected) {
                            selected = *face;
                            weights = w;
                            best = score;
                        }
                    }
                }
            }
        }
        if best < -1e-9 || selected >= self.triangles.len() {
            return Err(Error::InvalidArgument(
                "Query is outside the room HRIR spherical mesh",
            ));
        }
        weights = weights.map(|v| v.max(0.));
        let sum = weights.iter().sum::<f64>();
        weights = weights.map(|v| v / sum);
        *previous_face = selected;
        Ok((self.triangles[selected].vertices, weights))
    }

    fn vertex_term<'a>(
        &'a self,
        source: PlanarRow<'a>,
        shift: f64,
        weight: f64,
    ) -> super::spectral::VertexTerm<'a> {
        let integer = libm::floor(shift);
        let fraction = shift - integer;
        let position = fraction.clamp(0., 1.) * PHASES as f64;
        let lo = (position as usize).min(PHASES - 1);
        let alpha = (position - lo as f64) as f32;
        let start = self.data.guard as f64 + integer - 40.;
        super::spectral::VertexTerm {
            source,
            low: self.fractions.row(lo),
            high: self.fractions.row(lo + 1),
            phase: self
                .hrir_rotations
                .row((start as i64 - self.hrir_integer_min) as usize),
            alpha,
            weight: weight as f32,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn accumulate_layer(
        &self,
        destination: (&mut [f32], &mut [f32]),
        index: Option<usize>,
        mut rows: Option<&mut RowCache>,
        vertices: [usize; 3],
        weights: [f64; 3],
        radial: f64,
        ear: usize,
        delay: f64,
    ) -> Result<()> {
        let (data, layer) = match index {
            Some(i) => (self.data.layer(i), &self.radial_spectra[i]),
            None => (self.data.as_ref(), &LayerSpectra::Reference),
        };
        let spectra = match layer {
            LayerSpectra::Reference => &self.spectra,
            LayerSpectra::Resident(bank) => bank,
            LayerSpectra::OnDemand(fft) => {
                for (vertex, base) in vertices.into_iter().zip(weights) {
                    let weight = base * radial;
                    if weight <= 0. {
                        continue;
                    }
                    let shift = delay - data.delays[vertex][ear];
                    let row = vertex * 2 + ear;
                    let mut add = |source: PlanarRow<'_>| {
                        let term = self.vertex_term(source, shift, weight);
                        self.add_term((destination.0, destination.1), term);
                    };
                    if let (Some(cache), Some(i)) = (rows.as_deref_mut(), index) {
                        add(cache.row(fft, data, i, row)?);
                    } else {
                        fft.with_row(data, row, add)?;
                    }
                }
                return Ok(());
            }
        };
        let make_term = |vertex: usize, weight: f64| {
            let index = vertices[vertex];
            self.vertex_term(
                spectra.row(index * 2 + ear),
                delay - data.delays[index][ear],
                weight,
            )
        };
        let weights = weights.map(|w| w * radial);
        if self.policy == FftPolicy::Native && weights.iter().all(|&w| w > 0.) {
            super::spectral::aligned_add3_fma(
                destination,
                std::array::from_fn(|i| make_term(i, weights[i])),
            );
        } else {
            for (vertex, weight) in weights.into_iter().enumerate() {
                if weight > 0. {
                    self.add_term((destination.0, destination.1), make_term(vertex, weight));
                }
            }
        }
        Ok(())
    }

    #[inline]
    fn add_term(
        &self,
        destination: (&mut [f32], &mut [f32]),
        term: super::spectral::VertexTerm<'_>,
    ) {
        if self.policy == FftPolicy::Native {
            super::spectral::aligned_add_fma(
                destination,
                term.source,
                term.low,
                term.high,
                term.phase,
                term.alpha,
                term.weight,
            );
        } else {
            super::spectral::aligned_add(
                destination,
                term.source,
                term.low,
                term.high,
                term.phase,
                term.alpha,
                term.weight,
            );
        }
    }

    /// Channel-major L/R spectrum, with the declared common interpolation guard.
    pub fn query(
        &self,
        direction: Vec3,
        previous_face: &mut usize,
        output: &mut [f32],
    ) -> Result<()> {
        let _profile = super::profile::Guard::new(super::profile::Stage::HrirQuery);
        let bins = self.fft_length / 2 + 1;
        let stride = self.spectra.stride();
        if output.len() != 4 * stride {
            return Err(Error::InvalidArgument("Invalid room HRIR spectrum buffer"));
        }
        let (vertices, weights) = self.weights(direction, previous_face)?;
        output.fill(0.);
        for ear in 0..2 {
            let mut delay = 0.;
            for vertex in 0..3 {
                delay += self.data.delays[vertices[vertex]][ear] * weights[vertex];
            }
            let destination = &mut output[ear * stride * 2..(ear + 1) * stride * 2];
            self.accumulate_layer(
                destination.split_at_mut(stride),
                None,
                None,
                vertices,
                weights,
                1.,
                ear,
                delay,
            )?;
            destination[stride] = 0.;
            destination[stride + bins - 1] = 0.;
        }
        Ok(())
    }

    /// True for a collection's short decoder, which holds only the reference layer.
    pub fn is_reference_only(&self) -> bool {
        self.data.collection.is_some() && self.radial_spectra.is_empty()
    }

    /// None selects the fixed reference for late decoding. A finite
    /// distance selects up to six samples using the same angular mesh and guard.
    pub fn query_distance(
        &self,
        direction: Vec3,
        distance: Option<f64>,
        previous_face: &mut usize,
        output: &mut [f32],
    ) -> Result<()> {
        self.query_with_rows(direction, distance, previous_face, output, None)
    }

    pub(super) fn query_with_rows(
        &self,
        direction: Vec3,
        distance: Option<f64>,
        previous_face: &mut usize,
        output: &mut [f32],
        mut rows: Option<&mut RowCache>,
    ) -> Result<()> {
        let (Some(collection), Some(radius)) = (&self.data.collection, distance) else {
            return self.query(direction, previous_face, output);
        };
        if !radius.is_finite() || radius < 0. || output.len() != 4 * self.stride() {
            return Err(Error::InvalidArgument("无效的 HRTF 距离或输出缓冲"));
        }
        if self.is_reference_only() {
            return Err(Error::Unsupported(
                "Reference-only room decoder does not support distance interpolation",
            ));
        }
        let _profile = super::profile::Guard::new(super::profile::Stage::HrirQuery);
        let (vertices, weights) = self.weights(direction, previous_face)?;
        let (low, high, alpha) = collection.bracket(radius);
        let layers = [
            (low, 1. - alpha),
            (high, if low == high { 0. } else { alpha }),
        ];
        let stride = self.stride();
        let bins = self.fft_length / 2 + 1;
        output.fill(0.);
        for ear in 0..2 {
            let mut delay = 0.;
            for (index, radial) in layers {
                if radial == 0. {
                    continue;
                }
                let data = self.data.layer(index);
                for vertex in 0..3 {
                    delay += data.delays[vertices[vertex]][ear] * (weights[vertex] * radial);
                }
            }
            let destination = &mut output[ear * stride * 2..(ear + 1) * stride * 2];
            for (index, radial) in layers {
                if radial == 0. {
                    continue;
                }
                self.accumulate_layer(
                    destination.split_at_mut(stride),
                    Some(index),
                    rows.as_deref_mut(),
                    vertices,
                    weights,
                    radial,
                    ear,
                    delay,
                )?;
            }
            destination[stride] = 0.;
            destination[stride + bins - 1] = 0.;
        }
        Ok(())
    }

    pub(crate) fn integer_phases(&self) -> &[Complex32] {
        &self.integer_phases
    }
    pub fn stride(&self) -> usize {
        self.spectra.stride()
    }
    fn spectral_bytes(&self) -> usize {
        self.spectra.storage_bytes()
            + self.hrir_rotations.storage_bytes()
            + self.integer_phases.len() * size_of::<Complex32>()
            + self.fractions.storage_bytes()
            + self
                .radial_spectra
                .iter()
                .map(|layer| match layer {
                    LayerSpectra::Resident(bank) => bank.storage_bytes(),
                    LayerSpectra::Reference | LayerSpectra::OnDemand(_) => 0,
                })
                .sum::<usize>()
    }
    pub fn storage_bytes(&self) -> usize {
        self.spectral_bytes()
            + self.short.as_ref().map_or(0, |bank| bank.spectral_bytes())
            + self.data.impulses.len() * size_of::<f32>()
            + self.data.collection.as_ref().map_or(0, |c| {
                c.layers
                    .iter()
                    .filter_map(|l| l.data.as_ref())
                    .map(|d| d.impulses.len() * size_of::<f32>())
                    .sum::<usize>()
            })
    }

    pub fn integer_phase(&self, shift: i64, band: usize) -> Complex32 {
        let shift = shift.rem_euclid(self.fft_length as i64) as usize;
        self.integer_phases[(band * shift) & (self.fft_length - 1)]
    }
}

#[cfg(test)]
mod tests;
