//! Independent frequency bins in planar storage with safe SIMD dispatch. The scalar expression
//! tree and vertex/source accumulation order remain unchanged (no FMA).
use crate::Complex32;
use pulp::{Arch, Simd, WithSimd};

pub struct PlanarBank {
    bins: usize,
    stride: usize,
    values: Vec<f32>,
}
impl PlanarBank {
    pub fn new(input: &[Complex32], bins: usize) -> Self {
        let mut bank = Self::zeros(input.len() / bins, bins);
        for (row, spectrum) in input.chunks_exact(bins).enumerate() {
            bank.write_row(row, spectrum);
        }
        bank
    }
    pub(super) fn zeros(rows: usize, bins: usize) -> Self {
        let stride = bins.next_multiple_of(16);
        Self {
            bins,
            stride,
            values: vec![0.; rows * stride * 2],
        }
    }
    pub(super) fn write_row(&mut self, row: usize, spectrum: &[Complex32]) {
        debug_assert_eq!(spectrum.len(), self.bins);
        let start = row * self.stride * 2;
        let (re, im) = self.values[start..start + self.stride * 2].split_at_mut(self.stride);
        for (bin, value) in spectrum.iter().enumerate() {
            re[bin] = value.re;
            im[bin] = value.im;
        }
    }
    pub(super) fn touch_pages(&mut self) {
        super::touch_pages(&mut self.values);
    }
    pub fn stride(&self) -> usize {
        self.stride
    }
    pub fn row(&self, index: usize) -> (&[f32], &[f32]) {
        self.values[index * self.stride * 2..(index + 1) * self.stride * 2].split_at(self.stride)
    }
    pub fn storage_bytes(&self) -> usize {
        self.values.len() * size_of::<f32>()
    }
    pub fn fingerprint(&self) -> String {
        super::resources::hash_f32((0..self.values.len() / (self.stride * 2)).flat_map(|row| {
            let (re, im) = self.row(row);
            (0..self.bins).flat_map(move |i| [re[i], im[i]])
        }))
    }
}
type Pair<'a> = (&'a [f32], &'a [f32]);
fn rows<S: Simd>((r, i): Pair<'_>) -> impl Iterator<Item = (&S::f32s, &S::f32s)> {
    S::as_simd_f32s(r).0.iter().zip(S::as_simd_f32s(i).0)
}
struct AlignedAdd<'a> {
    destination: (&'a mut [f32], &'a mut [f32]),
    source: Pair<'a>,
    low: Pair<'a>,
    high: Pair<'a>,
    phase: Pair<'a>,
    alpha: f32,
    weight: f32,
}
impl WithSimd for AlignedAdd<'_> {
    type Output = ();
    #[inline(always)]
    fn with_simd<S: Simd>(self, simd: S) {
        let output = S::as_mut_simd_f32s(self.destination.0)
            .0
            .iter_mut()
            .zip(S::as_mut_simd_f32s(self.destination.1).0);
        let alpha = simd.splat_f32s(self.alpha);
        let weight = simd.splat_f32s(self.weight);
        for (((((dr, di), source), low), high), phase) in output
            .zip(rows::<S>(self.source))
            .zip(rows::<S>(self.low))
            .zip(rows::<S>(self.high))
            .zip(rows::<S>(self.phase))
        {
            let kr = simd.add_f32s(*low.0, simd.mul_f32s(simd.sub_f32s(*high.0, *low.0), alpha));
            let ki = simd.add_f32s(*low.1, simd.mul_f32s(simd.sub_f32s(*high.1, *low.1), alpha));
            let br = simd.sub_f32s(simd.mul_f32s(*source.0, kr), simd.mul_f32s(*source.1, ki));
            let bi = simd.add_f32s(simd.mul_f32s(*source.0, ki), simd.mul_f32s(*source.1, kr));
            *dr = simd.add_f32s(
                *dr,
                simd.mul_f32s(
                    simd.sub_f32s(simd.mul_f32s(br, *phase.0), simd.mul_f32s(bi, *phase.1)),
                    weight,
                ),
            );
            *di = simd.add_f32s(
                *di,
                simd.mul_f32s(
                    simd.add_f32s(simd.mul_f32s(br, *phase.1), simd.mul_f32s(bi, *phase.0)),
                    weight,
                ),
            );
        }
    }
}
#[inline(always)]
fn arch() -> Arch {
    static ARCH: std::sync::OnceLock<Arch> = std::sync::OnceLock::new();
    *ARCH.get_or_init(Arch::new)
}

pub fn aligned_add(
    destination: (&mut [f32], &mut [f32]),
    source: Pair<'_>,
    low: Pair<'_>,
    high: Pair<'_>,
    phase: Pair<'_>,
    alpha: f32,
    weight: f32,
) {
    arch().dispatch(AlignedAdd {
        destination,
        source,
        low,
        high,
        phase,
        alpha,
        weight,
    });
}

struct AlignedAddFma<'a> {
    destination: (&'a mut [f32], &'a mut [f32]),
    source: Pair<'a>,
    low: Pair<'a>,
    high: Pair<'a>,
    phase: Pair<'a>,
    alpha: f32,
    weight: f32,
}
impl WithSimd for AlignedAddFma<'_> {
    type Output = ();
    #[inline(always)]
    fn with_simd<S: Simd>(self, simd: S) {
        let output = S::as_mut_simd_f32s(self.destination.0)
            .0
            .iter_mut()
            .zip(S::as_mut_simd_f32s(self.destination.1).0);
        let alpha = simd.splat_f32s(self.alpha);
        let weight = simd.splat_f32s(self.weight);
        for (((((dr, di), source), low), high), phase) in output
            .zip(rows::<S>(self.source))
            .zip(rows::<S>(self.low))
            .zip(rows::<S>(self.high))
            .zip(rows::<S>(self.phase))
        {
            let kr = simd.mul_add_e_f32s(simd.sub_f32s(*high.0, *low.0), alpha, *low.0);
            let ki = simd.mul_add_e_f32s(simd.sub_f32s(*high.1, *low.1), alpha, *low.1);
            let br =
                simd.mul_add_e_f32s(*source.0, kr, simd.neg_f32s(simd.mul_f32s(*source.1, ki)));
            let bi = simd.mul_add_e_f32s(*source.0, ki, simd.mul_f32s(*source.1, kr));
            let rr = simd.mul_add_e_f32s(br, *phase.0, simd.neg_f32s(simd.mul_f32s(bi, *phase.1)));
            let ri = simd.mul_add_e_f32s(br, *phase.1, simd.mul_f32s(bi, *phase.0));
            *dr = simd.mul_add_e_f32s(rr, weight, *dr);
            *di = simd.mul_add_e_f32s(ri, weight, *di);
        }
    }
}
pub(crate) fn aligned_add_fma(
    destination: (&mut [f32], &mut [f32]),
    source: Pair<'_>,
    low: Pair<'_>,
    high: Pair<'_>,
    phase: Pair<'_>,
    alpha: f32,
    weight: f32,
) {
    arch().dispatch(AlignedAddFma {
        destination,
        source,
        low,
        high,
        phase,
        alpha,
        weight,
    });
}

/// Fused 3-vertex accumulation for one HRIR triangle in one pass over `destination`.
/// Only used by Realtime/Light (`FftPolicy::Native`), where ADR 0020 allows FMA.
#[derive(Clone, Copy)]
pub(crate) struct VertexTerm<'a> {
    pub source: Pair<'a>,
    pub low: Pair<'a>,
    pub high: Pair<'a>,
    pub phase: Pair<'a>,
    pub alpha: f32,
    pub weight: f32,
}
struct AlignedAdd3Fma<'a> {
    destination: (&'a mut [f32], &'a mut [f32]),
    terms: [VertexTerm<'a>; 3],
}
impl WithSimd for AlignedAdd3Fma<'_> {
    type Output = ();
    #[inline(always)]
    fn with_simd<S: Simd>(self, simd: S) {
        let (dr_slice, _) = S::as_mut_simd_f32s(self.destination.0);
        let (di_slice, _) = S::as_mut_simd_f32s(self.destination.1);
        let [t0, t1, t2] = self.terms;
        let (s0r, s0i) = (
            S::as_simd_f32s(t0.source.0).0,
            S::as_simd_f32s(t0.source.1).0,
        );
        let (l0r, l0i) = (S::as_simd_f32s(t0.low.0).0, S::as_simd_f32s(t0.low.1).0);
        let (h0r, h0i) = (S::as_simd_f32s(t0.high.0).0, S::as_simd_f32s(t0.high.1).0);
        let (p0r, p0i) = (S::as_simd_f32s(t0.phase.0).0, S::as_simd_f32s(t0.phase.1).0);
        let (s1r, s1i) = (
            S::as_simd_f32s(t1.source.0).0,
            S::as_simd_f32s(t1.source.1).0,
        );
        let (l1r, l1i) = (S::as_simd_f32s(t1.low.0).0, S::as_simd_f32s(t1.low.1).0);
        let (h1r, h1i) = (S::as_simd_f32s(t1.high.0).0, S::as_simd_f32s(t1.high.1).0);
        let (p1r, p1i) = (S::as_simd_f32s(t1.phase.0).0, S::as_simd_f32s(t1.phase.1).0);
        let (s2r, s2i) = (
            S::as_simd_f32s(t2.source.0).0,
            S::as_simd_f32s(t2.source.1).0,
        );
        let (l2r, l2i) = (S::as_simd_f32s(t2.low.0).0, S::as_simd_f32s(t2.low.1).0);
        let (h2r, h2i) = (S::as_simd_f32s(t2.high.0).0, S::as_simd_f32s(t2.high.1).0);
        let (p2r, p2i) = (S::as_simd_f32s(t2.phase.0).0, S::as_simd_f32s(t2.phase.1).0);
        let a0 = simd.splat_f32s(t0.alpha);
        let w0 = simd.splat_f32s(t0.weight);
        let a1 = simd.splat_f32s(t1.alpha);
        let w1 = simd.splat_f32s(t1.weight);
        let a2 = simd.splat_f32s(t2.alpha);
        let w2 = simd.splat_f32s(t2.weight);
        for i in 0..dr_slice.len() {
            let mut ar = dr_slice[i];
            let mut ai = di_slice[i];
            {
                let kr = simd.mul_add_e_f32s(simd.sub_f32s(h0r[i], l0r[i]), a0, l0r[i]);
                let ki = simd.mul_add_e_f32s(simd.sub_f32s(h0i[i], l0i[i]), a0, l0i[i]);
                let br = simd.mul_add_e_f32s(s0r[i], kr, simd.neg_f32s(simd.mul_f32s(s0i[i], ki)));
                let bi = simd.mul_add_e_f32s(s0r[i], ki, simd.mul_f32s(s0i[i], kr));
                let rr = simd.mul_add_e_f32s(br, p0r[i], simd.neg_f32s(simd.mul_f32s(bi, p0i[i])));
                let ri = simd.mul_add_e_f32s(br, p0i[i], simd.mul_f32s(bi, p0r[i]));
                ar = simd.mul_add_e_f32s(rr, w0, ar);
                ai = simd.mul_add_e_f32s(ri, w0, ai);
            }
            {
                let kr = simd.mul_add_e_f32s(simd.sub_f32s(h1r[i], l1r[i]), a1, l1r[i]);
                let ki = simd.mul_add_e_f32s(simd.sub_f32s(h1i[i], l1i[i]), a1, l1i[i]);
                let br = simd.mul_add_e_f32s(s1r[i], kr, simd.neg_f32s(simd.mul_f32s(s1i[i], ki)));
                let bi = simd.mul_add_e_f32s(s1r[i], ki, simd.mul_f32s(s1i[i], kr));
                let rr = simd.mul_add_e_f32s(br, p1r[i], simd.neg_f32s(simd.mul_f32s(bi, p1i[i])));
                let ri = simd.mul_add_e_f32s(br, p1i[i], simd.mul_f32s(bi, p1r[i]));
                ar = simd.mul_add_e_f32s(rr, w1, ar);
                ai = simd.mul_add_e_f32s(ri, w1, ai);
            }
            {
                let kr = simd.mul_add_e_f32s(simd.sub_f32s(h2r[i], l2r[i]), a2, l2r[i]);
                let ki = simd.mul_add_e_f32s(simd.sub_f32s(h2i[i], l2i[i]), a2, l2i[i]);
                let br = simd.mul_add_e_f32s(s2r[i], kr, simd.neg_f32s(simd.mul_f32s(s2i[i], ki)));
                let bi = simd.mul_add_e_f32s(s2r[i], ki, simd.mul_f32s(s2i[i], kr));
                let rr = simd.mul_add_e_f32s(br, p2r[i], simd.neg_f32s(simd.mul_f32s(bi, p2i[i])));
                let ri = simd.mul_add_e_f32s(br, p2i[i], simd.mul_f32s(bi, p2r[i]));
                ar = simd.mul_add_e_f32s(rr, w2, ar);
                ai = simd.mul_add_e_f32s(ri, w2, ai);
            }
            dr_slice[i] = ar;
            di_slice[i] = ai;
        }
    }
}
pub(crate) fn aligned_add3_fma(destination: (&mut [f32], &mut [f32]), terms: [VertexTerm<'_>; 3]) {
    arch().dispatch(AlignedAdd3Fma { destination, terms });
}

struct ProductAdd<'a> {
    destination: (&'a mut [f32], &'a mut [f32]),
    source: Pair<'a>,
    transfer: Pair<'a>,
}
impl WithSimd for ProductAdd<'_> {
    type Output = ();
    #[inline(always)]
    fn with_simd<S: Simd>(self, simd: S) {
        let output = S::as_mut_simd_f32s(self.destination.0)
            .0
            .iter_mut()
            .zip(S::as_mut_simd_f32s(self.destination.1).0);
        for (((dr, di), (xr, xi)), (hr, hi)) in output
            .zip(rows::<S>(self.source))
            .zip(rows::<S>(self.transfer))
        {
            *dr = simd.add_f32s(
                *dr,
                simd.sub_f32s(simd.mul_f32s(*xr, *hr), simd.mul_f32s(*xi, *hi)),
            );
            *di = simd.add_f32s(
                *di,
                simd.add_f32s(simd.mul_f32s(*xr, *hi), simd.mul_f32s(*xi, *hr)),
            );
        }
    }
}
/// Planes are padded to a multiple of 16 bins. Each path retains its original
/// addition order; SIMD only runs independent frequencies together.
pub fn product_add(destination: (&mut [f32], &mut [f32]), source: Pair<'_>, transfer: Pair<'_>) {
    arch().dispatch(ProductAdd {
        destination,
        source,
        transfer,
    });
}

struct ProductAddFma<'a> {
    destination: (&'a mut [f32], &'a mut [f32]),
    source: Pair<'a>,
    transfer: Pair<'a>,
}
impl WithSimd for ProductAddFma<'_> {
    type Output = ();
    #[inline(always)]
    fn with_simd<S: Simd>(self, simd: S) {
        let output = S::as_mut_simd_f32s(self.destination.0)
            .0
            .iter_mut()
            .zip(S::as_mut_simd_f32s(self.destination.1).0);
        for (((dr, di), (xr, xi)), (hr, hi)) in output
            .zip(rows::<S>(self.source))
            .zip(rows::<S>(self.transfer))
        {
            let pr = simd.mul_add_e_f32s(*xr, *hr, *dr);
            *dr = simd.mul_add_e_f32s(simd.neg_f32s(*xi), *hi, pr);
            let pi = simd.mul_add_e_f32s(*xr, *hi, *di);
            *di = simd.mul_add_e_f32s(*xi, *hr, pi);
        }
    }
}
pub(crate) fn product_add_fma(
    destination: (&mut [f32], &mut [f32]),
    source: Pair<'_>,
    transfer: Pair<'_>,
) {
    arch().dispatch(ProductAddFma {
        destination,
        source,
        transfer,
    });
}

struct AccumulatePartitionsFma<'a> {
    sum: &'a mut [Complex32],
    ring: &'a [Complex32],
    head: usize,
    partitions: usize,
    spectrum: &'a [Complex32],
    used_partitions: usize,
    bins: usize,
}
impl WithSimd for AccumulatePartitionsFma<'_> {
    type Output = ();
    #[inline(always)]
    fn with_simd<S: Simd>(self, simd: S) {
        let bins = self.bins;
        let (sum_head, sum_tail) = S::as_mut_simd_c32s(self.sum);
        let mut part = 0;
        while part + 4 <= self.used_partitions {
            let h0 = (self.head + self.partitions - part) % self.partitions;
            let h1 = (self.head + self.partitions - (part + 1)) % self.partitions;
            let h2 = (self.head + self.partitions - (part + 2)) % self.partitions;
            let h3 = (self.head + self.partitions - (part + 3)) % self.partitions;
            let (x0h, x0t) = S::as_simd_c32s(&self.ring[h0 * bins..(h0 + 1) * bins]);
            let (x1h, x1t) = S::as_simd_c32s(&self.ring[h1 * bins..(h1 + 1) * bins]);
            let (x2h, x2t) = S::as_simd_c32s(&self.ring[h2 * bins..(h2 + 1) * bins]);
            let (x3h, x3t) = S::as_simd_c32s(&self.ring[h3 * bins..(h3 + 1) * bins]);
            let (f0h, f0t) = S::as_simd_c32s(&self.spectrum[part * bins..(part + 1) * bins]);
            let (f1h, f1t) = S::as_simd_c32s(&self.spectrum[(part + 1) * bins..(part + 2) * bins]);
            let (f2h, f2t) = S::as_simd_c32s(&self.spectrum[(part + 2) * bins..(part + 3) * bins]);
            let (f3h, f3t) = S::as_simd_c32s(&self.spectrum[(part + 3) * bins..(part + 4) * bins]);
            for i in 0..sum_head.len() {
                let mut acc = sum_head[i];
                acc = simd.mul_add_e_c32s(x0h[i], f0h[i], acc);
                acc = simd.mul_add_e_c32s(x1h[i], f1h[i], acc);
                acc = simd.mul_add_e_c32s(x2h[i], f2h[i], acc);
                acc = simd.mul_add_e_c32s(x3h[i], f3h[i], acc);
                sum_head[i] = acc;
            }
            for i in 0..sum_tail.len() {
                let mut acc = sum_tail[i];
                acc += x0t[i] * f0t[i];
                acc += x1t[i] * f1t[i];
                acc += x2t[i] * f2t[i];
                acc += x3t[i] * f3t[i];
                sum_tail[i] = acc;
            }
            part += 4;
        }
        while part < self.used_partitions {
            let history = (self.head + self.partitions - part) % self.partitions;
            let (xh, xt) = S::as_simd_c32s(&self.ring[history * bins..(history + 1) * bins]);
            let (fh, ft) = S::as_simd_c32s(&self.spectrum[part * bins..(part + 1) * bins]);
            for ((s, &xv), &fv) in sum_head.iter_mut().zip(xh).zip(fh) {
                *s = simd.mul_add_e_c32s(xv, fv, *s);
            }
            for ((s, &xv), &fv) in sum_tail.iter_mut().zip(xt).zip(ft) {
                *s += xv * fv;
            }
            part += 1;
        }
    }
}
/// SIMD FMA complex multiply-accumulate over partitioned convolution history.
/// Preserves deterministic partition order `0..used_partitions`.
pub(crate) fn accumulate_partitions_fma(
    sum: &mut [Complex32],
    ring: &[Complex32],
    head: usize,
    partitions: usize,
    spectrum: &[Complex32],
    used_partitions: usize,
) {
    let bins = sum.len();
    arch().dispatch(AccumulatePartitionsFma {
        sum,
        ring,
        head,
        partitions,
        spectrum,
        used_partitions,
        bins,
    });
}

struct CombineBandsFma<'a> {
    dst: (&'a mut [f32], &'a mut [f32]),
    basis: &'a PlanarBank,
    gains: [f32; 8],
}
impl WithSimd for CombineBandsFma<'_> {
    type Output = ();
    #[inline(always)]
    fn with_simd<S: Simd>(self, simd: S) {
        let g = self.gains.map(|v| simd.splat_f32s(v));
        let (r0, i0) = self.basis.row(0);
        let (r1, i1) = self.basis.row(1);
        let (r2, i2) = self.basis.row(2);
        let (r3, i3) = self.basis.row(3);
        let (r4, i4) = self.basis.row(4);
        let (r5, i5) = self.basis.row(5);
        let (r6, i6) = self.basis.row(6);
        let (r7, i7) = self.basis.row(7);
        for (dst_plane, src_planes) in [
            (self.dst.0, [r0, r1, r2, r3, r4, r5, r6, r7]),
            (self.dst.1, [i0, i1, i2, i3, i4, i5, i6, i7]),
        ] {
            let (out, _) = S::as_mut_simd_f32s(dst_plane);
            let s0 = S::as_simd_f32s(src_planes[0]).0;
            let s1 = S::as_simd_f32s(src_planes[1]).0;
            let s2 = S::as_simd_f32s(src_planes[2]).0;
            let s3 = S::as_simd_f32s(src_planes[3]).0;
            let s4 = S::as_simd_f32s(src_planes[4]).0;
            let s5 = S::as_simd_f32s(src_planes[5]).0;
            let s6 = S::as_simd_f32s(src_planes[6]).0;
            let s7 = S::as_simd_f32s(src_planes[7]).0;
            for i in 0..out.len() {
                let mut acc = simd.mul_f32s(s0[i], g[0]);
                acc = simd.mul_add_e_f32s(s1[i], g[1], acc);
                acc = simd.mul_add_e_f32s(s2[i], g[2], acc);
                acc = simd.mul_add_e_f32s(s3[i], g[3], acc);
                acc = simd.mul_add_e_f32s(s4[i], g[4], acc);
                acc = simd.mul_add_e_f32s(s5[i], g[5], acc);
                acc = simd.mul_add_e_f32s(s6[i], g[6], acc);
                acc = simd.mul_add_e_f32s(s7[i], g[7], acc);
                out[i] = acc;
            }
        }
    }
}
pub(crate) fn combine_bands_fma(
    dst: (&mut [f32], &mut [f32]),
    basis: &PlanarBank,
    gains: [f32; 8],
) {
    arch().dispatch(CombineBandsFma { dst, basis, gains });
}

struct FillPathTransferFma<'a> {
    dst: (&'a mut [f32], &'a mut [f32]),
    low: Pair<'a>,
    high: Pair<'a>,
    material: Pair<'a>,
    integer_phases: &'a [Complex32],
    start: usize,
    alpha: f32,
    gain: f32,
}
impl WithSimd for FillPathTransferFma<'_> {
    type Output = ();
    #[inline(always)]
    fn with_simd<S: Simd>(self, simd: S) {
        let (out_r, _) = S::as_mut_simd_f32s(self.dst.0);
        let (out_i, _) = S::as_mut_simd_f32s(self.dst.1);
        let (lr, li) = (S::as_simd_f32s(self.low.0).0, S::as_simd_f32s(self.low.1).0);
        let (hr, hi) = (
            S::as_simd_f32s(self.high.0).0,
            S::as_simd_f32s(self.high.1).0,
        );
        let (mr, mi) = (
            S::as_simd_f32s(self.material.0).0,
            S::as_simd_f32s(self.material.1).0,
        );
        let w = size_of::<S::f32s>() / size_of::<f32>();
        let mask = self.integer_phases.len() - 1;
        let step = self.integer_phases[(w * self.start) & mask];
        let step_r = simd.splat_f32s(step.re);
        let step_i = simd.splat_f32s(step.im);
        let alpha = simd.splat_f32s(self.alpha);
        let gain = simd.splat_f32s(self.gain);
        let mut buf_r = [0f32; 16];
        let mut buf_i = [0f32; 16];
        let mut pr = simd.splat_f32s(1.);
        let mut pi = simd.splat_f32s(0.);
        for idx in 0..out_r.len() {
            if (idx & 15) == 0 {
                let base_bin = idx * w;
                for k in 0..w {
                    let p = self.integer_phases[((base_bin + k) * self.start) & mask];
                    buf_r[k] = p.re;
                    buf_i[k] = p.im;
                }
                pr = S::as_simd_f32s(&buf_r[..w]).0[0];
                pi = S::as_simd_f32s(&buf_i[..w]).0[0];
            } else {
                let npr = simd.mul_add_e_f32s(pr, step_r, simd.neg_f32s(simd.mul_f32s(pi, step_i)));
                let npi = simd.mul_add_e_f32s(pr, step_i, simd.mul_f32s(pi, step_r));
                pr = npr;
                pi = npi;
            }
            let fr = simd.mul_add_e_f32s(simd.sub_f32s(hr[idx], lr[idx]), alpha, lr[idx]);
            let fi = simd.mul_add_e_f32s(simd.sub_f32s(hi[idx], li[idx]), alpha, li[idx]);
            let tr = simd.mul_add_e_f32s(fr, pr, simd.neg_f32s(simd.mul_f32s(fi, pi)));
            let ti = simd.mul_add_e_f32s(fr, pi, simd.mul_f32s(fi, pr));
            let mgr = simd.mul_f32s(mr[idx], gain);
            let mgi = simd.mul_f32s(mi[idx], gain);
            out_r[idx] = simd.mul_add_e_f32s(tr, mgr, simd.neg_f32s(simd.mul_f32s(ti, mgi)));
            out_i[idx] = simd.mul_add_e_f32s(tr, mgi, simd.mul_f32s(ti, mgr));
        }
    }
}
#[allow(clippy::too_many_arguments)]
pub(crate) fn fill_path_transfer_fma(
    dst: (&mut [f32], &mut [f32]),
    low: Pair<'_>,
    high: Pair<'_>,
    material: Pair<'_>,
    integer_phases: &[Complex32],
    start: usize,
    alpha: f32,
    gain: f32,
) {
    arch().dispatch(FillPathTransferFma {
        dst,
        low,
        high,
        material,
        integer_phases,
        start,
        alpha,
        gain,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn independent_bins_match_scalar_operations_bit_for_bit() {
        for count in [1usize, 3, 4, 5, 257, 513, 2049] {
            let values = |seed| {
                (0..count)
                    .map(|i| {
                        Complex32::new(
                            (((i * 73 + seed) % 157) as f32 - 78.) / 32.,
                            (((i * 13 + seed) % 59) as f32 - 29.) / 16.,
                        )
                    })
                    .collect::<Vec<_>>()
            };
            let source = values(3);
            let low = values(5);
            let high = values(7);
            let phase = values(11);
            let mut expected = values(13);
            let original = expected.clone();
            for i in 0..count {
                let kernel = low[i] + (high[i] - low[i]) * 0.37;
                expected[i] += ((source[i] * kernel) * phase[i]) * 0.29;
            }
            let a = PlanarBank::new(&source, count);
            let b = PlanarBank::new(&low, count);
            let c = PlanarBank::new(&high, count);
            let d = PlanarBank::new(&phase, count);
            let mut output = PlanarBank::new(&original, count);
            let stride = output.stride;
            aligned_add(
                output.values.split_at_mut(stride),
                a.row(0),
                b.row(0),
                c.row(0),
                d.row(0),
                0.37,
                0.29,
            );
            let (re, im) = output.row(0);
            for i in 0..count {
                assert_eq!(
                    [re[i].to_bits(), im[i].to_bits()],
                    [expected[i].re.to_bits(), expected[i].im.to_bits()]
                );
            }
            assert_eq!(
                output.fingerprint(),
                super::super::resources::hash_complex(&expected)
            );
            for i in 0..count {
                expected[i] += source[i] * phase[i];
            }
            product_add(output.values.split_at_mut(stride), a.row(0), d.row(0));
            assert_eq!(
                output.fingerprint(),
                super::super::resources::hash_complex(&expected)
            );
        }
    }

    #[test]
    fn realtime_fma_kernels_match_scalar_reference() {
        for count in [1usize, 3, 5, 257, 1025, 2049] {
            let values = |seed| {
                (0..count)
                    .map(|i| {
                        Complex32::new(
                            (((i * 73 + seed) % 157) as f32 - 78.) / 64.,
                            (((i * 13 + seed) % 59) as f32 - 29.) / 32.,
                        )
                    })
                    .collect::<Vec<_>>()
            };
            // 1) accumulate_partitions_fma
            let partitions = 9;
            let used = 7;
            let head = 3;
            let ring: Vec<Complex32> = (0..partitions).flat_map(|p| values(p * 7 + 1)).collect();
            let spectrum: Vec<Complex32> = (0..used).flat_map(|p| values(p * 11 + 3)).collect();
            let mut scalar = vec![Complex32::default(); count];
            for part in 0..used {
                let h = (head + partitions - part) % partitions;
                for i in 0..count {
                    scalar[i] += ring[h * count + i] * spectrum[part * count + i];
                }
            }
            let mut simd_sum = vec![Complex32::default(); count];
            accumulate_partitions_fma(&mut simd_sum, &ring, head, partitions, &spectrum, used);
            for i in 0..count {
                assert!(
                    (simd_sum[i] - scalar[i]).norm() < 1e-4,
                    "count={count}, i={i}: {:?} vs {:?}",
                    simd_sum[i],
                    scalar[i]
                );
            }
            // 2) aligned_add3_fma vs 3x aligned_add
            let sources = [
                PlanarBank::new(&values(1), count),
                PlanarBank::new(&values(2), count),
                PlanarBank::new(&values(3), count),
            ];
            let lows = [
                PlanarBank::new(&values(4), count),
                PlanarBank::new(&values(5), count),
                PlanarBank::new(&values(6), count),
            ];
            let highs = [
                PlanarBank::new(&values(7), count),
                PlanarBank::new(&values(8), count),
                PlanarBank::new(&values(9), count),
            ];
            let phases = [
                PlanarBank::new(&values(10), count),
                PlanarBank::new(&values(11), count),
                PlanarBank::new(&values(12), count),
            ];
            let alphas = [0.21f32, 0.57, 0.89];
            let weights = [0.4f32, 0.35, 0.25];
            let mut ref_out = PlanarBank::new(&vec![Complex32::default(); count], count);
            let mut fma_out = PlanarBank::new(&vec![Complex32::default(); count], count);
            let stride = ref_out.stride;
            for k in 0..3 {
                aligned_add(
                    ref_out.values.split_at_mut(stride),
                    sources[k].row(0),
                    lows[k].row(0),
                    highs[k].row(0),
                    phases[k].row(0),
                    alphas[k],
                    weights[k],
                );
            }
            aligned_add3_fma(
                fma_out.values.split_at_mut(stride),
                [0, 1, 2].map(|k| VertexTerm {
                    source: sources[k].row(0),
                    low: lows[k].row(0),
                    high: highs[k].row(0),
                    phase: phases[k].row(0),
                    alpha: alphas[k],
                    weight: weights[k],
                }),
            );
            let (rr, ri) = ref_out.row(0);
            let (fr, fi) = fma_out.row(0);
            for i in 0..count {
                assert!((rr[i] - fr[i]).abs() < 1e-5 && (ri[i] - fi[i]).abs() < 1e-5);
            }
            // 3) combine_bands_fma
            let basis_raw: Vec<Complex32> = (0..8).flat_map(|b| values(b * 17 + 5)).collect();
            let basis = PlanarBank::new(&basis_raw, count);
            let gains = [0.91f32, 0.85, 0.78, 0.72, 0.65, 0.58, 0.49, 0.41];
            let mut comb = vec![0f32; stride * 2];
            combine_bands_fma(comb.split_at_mut(stride), &basis, gains);
            for i in 0..count {
                let mut expect = Complex32::default();
                for (b, &g) in gains.iter().enumerate() {
                    expect += basis_raw[b * count + i] * g;
                }
                assert!(
                    (comb[i] - expect.re).abs() < 1e-5
                        && (comb[stride + i] - expect.im).abs() < 1e-5
                );
            }
            // 4) fill_path_transfer_fma
            let fft_len = (count.saturating_sub(1) * 2).next_power_of_two().max(64);
            let integer_phases: Vec<Complex32> = (0..fft_len)
                .map(|idx| {
                    let (s, c) =
                        libm::sincos(-2. * std::f64::consts::PI * idx as f64 / fft_len as f64);
                    Complex32::new(c as f32, s as f32)
                })
                .collect();
            let low_v = values(21);
            let high_v = values(22);
            let mat_v = values(23);
            let low_b = PlanarBank::new(&low_v, count);
            let high_b = PlanarBank::new(&high_v, count);
            let mat_b = PlanarBank::new(&mat_v, count);
            let start = 37usize;
            let alpha = 0.63f32;
            let gain = 0.42f32;
            let mut dst = vec![0f32; stride * 2];
            fill_path_transfer_fma(
                dst.split_at_mut(stride),
                low_b.row(0),
                high_b.row(0),
                mat_b.row(0),
                &integer_phases,
                start,
                alpha,
                gain,
            );
            for i in 0..count {
                let frac = low_v[i] + (high_v[i] - low_v[i]) * alpha;
                let phase = integer_phases[(i * start) & (fft_len - 1)];
                let expect = ((frac * phase) * mat_v[i]) * gain;
                assert!(
                    (dst[i] - expect.re).abs() < 2e-5 && (dst[stride + i] - expect.im).abs() < 2e-5,
                    "count={count}, i={i}: ({}, {}) vs {:?}",
                    dst[i],
                    dst[stride + i],
                    expect
                );
            }
        }
    }
}
