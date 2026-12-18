//! Collection storage is fixed at preparation. All time rows stay available.
//! Prefer the reference layer (late field) and the outer radii (reflections)
//! when the full set of zero-padded spectra would exceed the preparation limit.
use super::{HrirBank, PHASES, PlanarRow};
use crate::{
    Complex32, Error, Result,
    fft::RealFft,
    room::{quality::Quality, resources::HrirData, spectral::PlanarBank},
};
use realfft::RealToComplex;
use sha2::{Digest, Sha256};
use std::sync::Arc;

pub(super) enum LayerSpectra {
    Reference,
    Resident(PlanarBank),
    OnDemand(RowFft),
}

#[derive(Clone, Copy)]
pub(super) struct StoragePlan {
    pub(super) resident: usize,
    pub(super) bytes: usize,
}

impl StoragePlan {
    pub(super) fn for_collection(
        data: &HrirData,
        rotations: usize,
        fft_length: usize,
        short_length: Option<usize>,
        limit: usize,
    ) -> Result<Option<Self>> {
        let Some(collection) = &data.collection else {
            return Ok(None);
        };
        let layers = collection.layers.len();
        let mut raw = 0u128;
        // Validate deferred rows at preparation too, before the first query.
        for (i, layer) in collection.layers.iter().enumerate() {
            let source = data.layer(i);
            if layer.data.is_none() != (i == collection.reference)
                || source.directions.len() != data.directions.len()
                || source.delays.len() != data.directions.len()
                || source.taps == 0
                || source.taps > data.output_taps
                || source.taps.checked_mul(2 * data.directions.len()) != Some(source.impulses.len())
            {
                return Err(Error::InvalidArgument(
                    "距离 HRTF 层与参考网格或响应长度不一致",
                ));
            }
            raw += source.decoded_bytes() as u128;
        }
        Self::for_arrays(
            raw,
            data.directions.len(),
            data.faces.len(),
            rotations,
            layers,
            fft_length,
            short_length,
            limit,
        )
        .map(Some)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn for_arrays(
        raw: u128,
        directions: usize,
        faces: usize,
        rotations: usize,
        layers: usize,
        fft_length: usize,
        short_length: Option<usize>,
        limit: usize,
    ) -> Result<Self> {
        let directions = directions as u128;
        let faces = faces as u128;
        let phases = (PHASES + 1 + rotations) as u128;
        let row_bytes = |n: usize| (n / 2 + 1).next_multiple_of(16) as u128 * 8;
        let layer = |n| directions * 2 * row_bytes(n);
        let fixed = |n| phases * row_bytes(n) + faces * 256 + n as u128 * 8;
        // The short decoder is finished first. Main preparation stages one complex
        // row at a time. Include temporary phase tables, FFT work and coefficients.
        let scratch =
            phases * row_bytes(fft_length) + fft_length as u128 * 24 + row_bytes(fft_length);
        let base =
            raw + fixed(fft_length) + scratch + short_length.map_or(0, |n| fixed(n) + layer(n));
        let per_layer = layer(fft_length);
        let resident = (limit as u128)
            .saturating_sub(base)
            .checked_div(per_layer)
            .ok_or(Error::InvalidArgument("空的距离 HRTF 方向网格"))?;
        let resident = resident.min(layers as u128) as usize;
        if resident == 0 || (resident < layers && fft_length > MAX_ROW_FFT) {
            return Err(Error::Unsupported("距离 HRTF 准备资源超过 1 GiB 预算"));
        }
        Ok(Self {
            resident,
            bytes: (base + resident as u128 * per_layer) as usize,
        })
    }
}

// The largest supported HRIR including interpolation guards is 8192 samples.
// Bound the row workspace even when a room requests a larger material FFT.
// Larger room FFTs remain supported when all spectra fit.
const MAX_ROW_FFT: usize = 8192;

pub(super) struct RowFft {
    plan: Arc<dyn RealToComplex<f32>>,
    quality: Quality,
}

impl RowFft {
    pub(super) fn new(fft: &RealFft, quality: Quality) -> Result<Self> {
        let plan = fft.forward_plan();
        if plan.len() > MAX_ROW_FFT || plan.get_scratch_len() > MAX_ROW_FFT / 2 {
            return Err(Error::Unsupported("HRIR 单行 FFT 超出工作区限制"));
        }
        Ok(Self { plan, quality })
    }

    fn transform(
        &self,
        data: &HrirData,
        row: usize,
        time: &mut [f32],
        output: &mut [Complex32],
        scratch: &mut [Complex32],
    ) -> Result<()> {
        let samples = &data.impulses[row * data.taps..(row + 1) * data.taps];
        if self.quality == Quality::Light {
            HrirBank::write_light_row(data, row, samples, time);
        } else {
            time[..samples.len()].copy_from_slice(samples);
            time[samples.len()..].fill(0.);
        }
        self.plan
            .process_with_scratch(time, output, scratch)
            .map_err(|_| Error::RenderFailed("HRIR 单行 FFT 失败"))
    }

    /// Standalone spectral queries and diagnostics do not own a voice workspace.
    /// Keep their temporary row bounded and off the resident query's stack.
    #[inline(never)]
    pub(super) fn with_row(
        &self,
        data: &HrirData,
        row: usize,
        consume: impl FnOnce(PlanarRow<'_>),
    ) -> Result<()> {
        let n = self.plan.len();
        let bins = n / 2 + 1;
        let stride = bins.next_multiple_of(16);
        let mut work = [0.; MAX_ROW_FFT + 32];
        let mut output = [Complex32::default(); MAX_ROW_FFT / 2 + 1];
        let mut scratch = [Complex32::default(); MAX_ROW_FFT / 2];
        self.transform(data, row, &mut work[..n], &mut output[..bins], &mut scratch)?;
        // Reuse the destroyed time input for the padded real and imaginary planes.
        let (re, im) = work[..2 * stride].split_at_mut(stride);
        for (i, bin) in output[..bins].iter().enumerate() {
            re[i] = bin.re;
            im[i] = bin.im;
        }
        re[bins..].fill(0.);
        im[bins..].fill(0.);
        consume((re, im));
        Ok(())
    }

    pub(super) fn fingerprint(&self, data: &HrirData) -> String {
        let bins = self.plan.len() / 2 + 1;
        let mut hash = Sha256::new();
        for row in 0..data.directions.len() * 2 {
            self.with_row(data, row, |(re, im)| {
                for i in 0..bins {
                    hash.update(re[i].to_le_bytes());
                    hash.update(im[i].to_le_bytes());
                }
            })
            .expect("validated forward FFT dimensions");
        }
        format!("{:x}", hash.finalize())
    }
}

// A complete interpolation uses at most two triangles, three vertices and two
// ears. Keep their unweighted rows local to each voice, never in the shared bank.
const CACHE_ROWS: usize = 2 * 3 * 2;

pub(in crate::room) struct RowCache {
    keys: [Option<(usize, usize)>; CACHE_ROWS],
    next: usize,
    spectra: PlanarBank,
    time: Vec<f32>,
    output: Vec<Complex32>,
    scratch: Vec<Complex32>,
}

impl RowCache {
    pub(super) fn new(bank: &HrirBank) -> Option<Box<Self>> {
        let fft = bank.radial_spectra.iter().find_map(|l| match l {
            LayerSpectra::OnDemand(fft) => Some(fft),
            _ => None,
        })?;
        let bins = bank.fft_length / 2 + 1;
        let mut result = Box::new(Self {
            keys: [None; CACHE_ROWS],
            next: 0,
            spectra: PlanarBank::zeros(CACHE_ROWS, bins),
            time: vec![0.; bank.fft_length],
            output: vec![Complex32::default(); bins],
            scratch: vec![Complex32::default(); fft.plan.get_scratch_len()],
        });
        result.spectra.touch_pages();
        crate::room::touch_pages(&mut result.time);
        crate::room::touch_pages(&mut result.output);
        crate::room::touch_pages(&mut result.scratch);
        Some(result)
    }

    pub(super) fn row(
        &mut self,
        fft: &RowFft,
        data: &HrirData,
        layer: usize,
        row: usize,
    ) -> Result<PlanarRow<'_>> {
        let key = Some((layer, row));
        if let Some(slot) = self.keys.iter().position(|&stored| stored == key) {
            return Ok(self.spectra.row(slot));
        }
        let slot = self.next;
        fft.transform(
            data,
            row,
            &mut self.time,
            &mut self.output,
            &mut self.scratch,
        )?;
        self.spectra.write_row(slot, &self.output);
        self.keys[slot] = key;
        self.next = (slot + 1) % CACHE_ROWS;
        Ok(self.spectra.row(slot))
    }
}
