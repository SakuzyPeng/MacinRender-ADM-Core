//! Native SOFA preparation, outside the audio thread. Original FIR gain and
//! support are retained; the two causal guards are explicit in HrirData.
mod layers;
use super::{
    collection::{self, Collection, Layer, SourceGeometry},
    resources::{HrirData, sha256},
};
use crate::{
    Error, Result,
    geometry::{Vec3, cross, dot, scale, sub},
};
use serde_json::Value;
use sofar::hdf::{DataObject, ParsedHdf};

const RATE: usize = 48000;
const MAX_BYTES: usize = 256 * 1024 * 1024;
/// Single-file distance collections may contain several complete FIR banks.
pub const MAX_FILE_BYTES: usize = 512 * 1024 * 1024;
fn invalid(message: &'static str) -> Error {
    Error::InvalidArgument(message)
}
fn attribute<'a>(object: &'a DataObject, name: &str) -> Option<&'a str> {
    object
        .parsed_attributes
        .iter()
        .find(|a| a.name == name)
        .and_then(|a| a.value.as_deref())
}
fn child(file: &ParsedHdf<'_>, name: &str) -> Result<Option<DataObject>> {
    file.get_child(name)
        .map(|v| v.map_err(|_| invalid("SOFA 数据集损坏或 HDF5 编码不受支持")))
        .transpose()
}
fn required(file: &ParsedHdf<'_>, name: &str) -> Result<DataObject> {
    child(file, name)?.ok_or(invalid("SOFA 缺少必要数据集"))
}
fn shape(object: &DataObject) -> Vec<u64> {
    object.ds.dimension_size.to_vec()
}
fn number_count(object: &DataObject, budget: usize) -> Result<usize> {
    let count = object
        .ds
        .dimension_size
        .iter()
        .try_fold(1usize, |n, v| {
            usize::try_from(*v).ok().and_then(|v| n.checked_mul(v))
        })
        .filter(|n| *n > 0 && *n <= budget / 8)
        .ok_or(invalid("SOFA 数组超过准备预算"))?;
    let width = object.dt.size as usize;
    let class = object.dt.class_and_version & 15;
    if !matches!(class, 0 | 1)
        || !matches!(width, 1 | 2 | 4 | 8)
        || (class == 1 && !matches!(width, 4 | 8))
        || count.checked_mul(width) != Some(object.data.len())
    {
        return Err(invalid("SOFA 数组必须包含实数，且形状与字节数一致"));
    }
    Ok(count)
}

fn numbers(object: &DataObject) -> Result<Vec<f64>> {
    let mut result = Vec::with_capacity(number_count(object, MAX_BYTES)?);
    append_numbers(object, &object.data, &mut result)?;
    Ok(result)
}

// Decode only the selected ear/measurement rows. A multi-distance input never
// needs a second full-size f64 copy of the HDF5 array.
fn append_numbers(object: &DataObject, data: &[u8], result: &mut Vec<f64>) -> Result<()> {
    let width = object.dt.size as usize;
    let class = object.dt.class_and_version & 15;
    let big = object.dt.class_bit_field & 1 != 0;
    let signed = object.dt.class_bit_field & 8 != 0;
    for bytes in data.chunks_exact(width) {
        let mut word = 0u64;
        for i in 0..width {
            word |= u64::from(bytes[if big { width - 1 - i } else { i }]) << (8 * i);
        }
        let value = if class == 1 {
            if width == 4 {
                f64::from(f32::from_bits(word as u32))
            } else {
                f64::from_bits(word)
            }
        } else if signed {
            (((word << (64 - width * 8)) as i64) >> (64 - width * 8)) as f64
        } else {
            word as f64
        };
        if !value.is_finite() {
            return Err(invalid("SOFA 包含非有限值"));
        }
        result.push(value);
    }
    Ok(())
}
fn positions(file: &ParsedHdf<'_>, name: &str, default: Option<&[Vec3]>) -> Result<Vec<Vec3>> {
    let Some(object) = child(file, name)? else {
        return default
            .map(<[Vec3]>::to_vec)
            .ok_or(invalid("SOFA 缺少坐标数据"));
    };
    let dims = shape(&object);
    let valid = if name == "ReceiverPosition" {
        dims == [2, 3, 1] || dims == [2, 3]
    } else {
        dims.len() == 2 && dims[1] == 3
    };
    if !valid {
        return Err(invalid("SOFA 坐标形状不受支持"));
    }
    let values = numbers(&object)?;
    let kind = attribute(&object, "Type")
        .unwrap_or("cartesian")
        .to_ascii_lowercase();
    let units = attribute(&object, "Units")
        .unwrap_or("metre")
        .to_ascii_lowercase();
    let units: Vec<_> = units.split(',').map(str::trim).collect();
    let metres = |s: &str| matches!(s, "metre" | "meter" | "metres" | "meters" | "m");
    let degrees = |s: &str| matches!(s, "degree" | "degrees" | "deg");
    if kind == "cartesian" && matches!(units.len(), 1 | 3) && units.iter().all(|u| metres(u)) {
        return Ok(values.as_chunks::<3>().0.to_vec());
    }
    if kind != "spherical"
        || units.len() != 3
        || !degrees(units[0])
        || !degrees(units[1])
        || !metres(units[2])
    {
        return Err(invalid("SOFA 坐标必须使用米或角度、角度、米"));
    }
    values
        .as_chunks::<3>()
        .0
        .iter()
        .map(|p| {
            if p[2] < 0. {
                return Err(invalid("SOFA 球坐标半径不能为负"));
            }
            let (sa, ca) = libm::sincos(p[0].to_radians());
            let (se, ce) = libm::sincos(p[1].to_radians());
            Ok([ca * ce * p[2], sa * ce * p[2], se * p[2]])
        })
        .collect()
}
fn fixed(values: &[Vec3]) -> Result<Vec3> {
    let first = *values.first().ok_or(invalid("SOFA 监听者坐标为空"))?;
    if values
        .iter()
        .any(|v| (0..3).any(|i| (v[i] - first[i]).abs() > 1e-10))
    {
        return Err(invalid("房间 SOFA 仅支持固定的单个监听点"));
    }
    Ok(first)
}
fn unit(v: Vec3) -> Result<Vec3> {
    let length = libm::sqrt(dot(v, v));
    if length < 1e-9 || !length.is_finite() {
        return Err(invalid("SOFA 坐标或方向无效"));
    }
    Ok(scale(v, 1. / length))
}

fn sampling_rate(file: &ParsedHdf<'_>) -> Result<f64> {
    let rate = required(file, "Data.SamplingRate")?;
    if !matches!(
        attribute(&rate, "Units")
            .unwrap_or("hertz")
            .to_ascii_lowercase()
            .as_str(),
        "hertz" | "hz"
    ) {
        return Err(invalid("SOFA 采样率必须使用 Hz"));
    }
    let rates = numbers(&rate)?;
    let rate = rates[0];
    if !(1. ..=384000.).contains(&rate)
        || rate != libm::floor(rate)
        || rates.iter().any(|r| *r != rate)
    {
        return Err(invalid("SOFA 必须提供一个一致的整数采样率"));
    }
    Ok(rate)
}

fn measurement_grid(file: &ParsedHdf<'_>) -> Result<layers::Grid> {
    if let Some(emitter) = child(file, "EmitterPosition")? {
        let values = numbers(&emitter)?;
        if values.len() != 3 || values.iter().any(|v| *v != 0.) {
            return Err(Error::Unsupported(
                "房间 SOFA 仅支持 SourcePosition 上的单个发射点",
            ));
        }
    }
    let listener = fixed(&positions(file, "ListenerPosition", Some(&[[0., 0., 0.]]))?)?;
    let forward = unit(fixed(&positions(
        file,
        "ListenerView",
        Some(&[[1., 0., 0.]]),
    )?)?)?;
    let up = unit(fixed(&positions(
        file,
        "ListenerUp",
        Some(&[[0., 0., 1.]]),
    )?)?)?;
    if dot(forward, up).abs() > 1e-6 {
        return Err(invalid("SOFA ListenerView 与 ListenerUp 必须正交"));
    }
    let left = unit(cross(up, forward))?;
    let up = cross(forward, left);
    let sources = positions(file, "SourcePosition", None)?;
    let count = sources.len();
    if !(4..=65536).contains(&count) {
        return Err(invalid("SOFA 测量数必须在 4 至 65536 之间"));
    }
    let mut points = Vec::with_capacity(count);
    for source in sources {
        let relative = sub(source, listener);
        let point = [
            dot(relative, forward),
            dot(relative, left),
            dot(relative, up),
        ];
        let distance = libm::sqrt(dot(point, point));
        if distance <= 1e-6 || !distance.is_finite() {
            return Err(invalid("SOFA 测量半径必须为有限正数"));
        }
        points.push((distance, scale(point, 1. / distance)));
    }
    layers::grid(&file.root, &points)
}

fn data_delays(
    file: &ParsedHdf<'_>,
    count: usize,
    rate: f64,
    target_rate: u32,
) -> Result<Vec<f64>> {
    if let Some(object) = child(file, "Data.Delay")? {
        let factor = match attribute(&object, "Units")
            .unwrap_or("samples")
            .to_ascii_lowercase()
            .as_str()
        {
            "sample" | "samples" => 1.,
            "second" | "seconds" | "s" => rate,
            _ => return Err(invalid("SOFA Data.Delay 必须使用样本或秒")),
        };
        if ![vec![2], vec![1, 2], vec![count as u64, 2]].contains(&shape(&object)) {
            return Err(invalid("SOFA Data.Delay 必须为 I×R 或 M×R"));
        }
        Ok(numbers(&object)?
            .into_iter()
            .map(|v| v * factor * f64::from(target_rate) / rate)
            .collect())
    } else {
        Ok(vec![0.; 2])
    }
}

// Keep IR samples and their delay on the same source row through both permutations.
fn layer_rows(
    ir: &DataObject,
    taps: usize,
    order: [usize; 2],
    rows: &[usize],
    delays: &[f64],
) -> Result<(Vec<f64>, Vec<f64>)> {
    let row_bytes = taps * ir.dt.size as usize;
    let mut ordered = Vec::with_capacity(rows.len() * 2 * taps);
    let mut ordered_delays = Vec::with_capacity(rows.len() * 2);
    for &row in rows {
        let delay_row = if delays.len() == 2 { 0 } else { row };
        for ear in order {
            let offset = (row * 2 + ear) * row_bytes;
            append_numbers(ir, &ir.data[offset..offset + row_bytes], &mut ordered)?;
            ordered_delays.push(delays[delay_row * 2 + ear]);
        }
    }
    Ok((ordered, ordered_delays))
}

pub fn prepare(bytes: &[u8]) -> Result<HrirData> {
    prepare_at_rate(bytes, RATE as u32)
}

pub fn prepare_at_rate(bytes: &[u8], target_rate: u32) -> Result<HrirData> {
    prepare_inner(bytes, target_rate, None, false)
}

pub(super) fn prepare_inner(
    bytes: &[u8],
    target_rate: u32,
    authenticated_hash: Option<String>,
    indexed_layer: bool,
) -> Result<HrirData> {
    super::validate_sample_rate(target_rate)?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err(invalid("SOFA 文件超过 512 MiB"));
    }
    let file =
        sofar::hdf::parse_with_children(bytes).map_err(|_| invalid("无法解析 SOFA/HDF5 文件"))?;
    let convention = attribute(&file.root, "SOFAConventions");
    if attribute(&file.root, "Conventions") != Some("SOFA")
        || !matches!(convention, Some("SimpleFreeFieldHRIR" | "GeneralFIR"))
        || attribute(&file.root, "DataType") != Some("FIR")
    {
        return Err(Error::Unsupported(
            "房间仅支持 SimpleFreeFieldHRIR／适用的 GeneralFIR SOFA",
        ));
    }
    let rate = sampling_rate(&file)?;
    let grid = measurement_grid(&file)?;
    let count = grid.directions.len() * grid.layers.len();
    let multi = grid.layers.len() > 1;
    if indexed_layer && multi {
        return Err(invalid("距离索引的每个 SOFA 必须只包含一个距离层"));
    }
    if !multi && bytes.len() > MAX_BYTES {
        return Err(invalid("单半径 SOFA 文件超过 256 MiB"));
    }
    let faces = mesh(&grid.directions)?;
    let default_ears = [[0., 0.09, 0.], [0., -0.09, 0.]];
    let ears = positions(
        &file,
        "ReceiverPosition",
        if convention == Some("SimpleFreeFieldHRIR") {
            Some(&default_ears)
        } else {
            None
        },
    )?;
    let order = if ears[0][1] > 1e-6 && ears[1][1] < -1e-6 {
        [0, 1]
    } else if ears[1][1] > 1e-6 && ears[0][1] < -1e-6 {
        [1, 0]
    } else {
        return Err(invalid("SOFA ReceiverPosition 无法明确识别左右耳"));
    };
    let mut delays = data_delays(&file, count, rate, target_rate)?;
    let delay_guard = delay_guard(&mut delays)?;
    let origins = point_origins(&file, count, &grid.layers)?;
    let budget = if multi { MAX_FILE_BYTES } else { MAX_BYTES };
    let ir = file
        .get_child_with_limit("Data.IR", budget)
        .ok_or(invalid("SOFA 缺少 Data.IR"))?
        .map_err(|_| invalid("SOFA Data.IR 损坏、编码不受支持或超过解码预算"))?;
    let dims = shape(&ir);
    if dims.len() != 3 || dims[0] != count as u64 || dims[1] != 2 || !(1..=4096).contains(&dims[2])
    {
        return Err(invalid("SOFA Data.IR 必须为与测量数一致的 M×2×N 双耳 FIR"));
    }
    let taps = dims[2] as usize;
    number_count(&ir, budget)?;
    let layer_samples = grid.directions.len() * 2 * taps;
    if layer_samples > MAX_BYTES / 8 {
        return Err(invalid("SOFA 单层响应超过准备预算"));
    }
    let source_hash = authenticated_hash.unwrap_or_else(|| sha256(bytes));
    let mut layers = Vec::with_capacity(grid.layers.len());
    let mut decoded_bytes = 0;
    for (measurements, origins) in grid.layers.into_iter().zip(origins) {
        let (ordered, ordered_delays) = layer_rows(&ir, taps, order, &measurements.rows, &delays)?;
        let (resampled, taps, resample_guard) =
            resample(ordered, taps, rate as usize, target_rate as usize)?;
        let (impulses, taps) = apply_delays(&resampled, taps, &ordered_delays, delay_guard)?;
        let delays = estimate_delays(&impulses, taps, target_rate as usize)?;
        let lo = delays.iter().copied().fold(f64::INFINITY, f64::min);
        let hi = delays.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let spread = libm::ceil(hi - lo) as usize;
        let guard = 96.max(40 + spread);
        let output_taps = (taps + 40 + guard + spread).div_ceil(64) * 64;
        if guard > 4096 || output_taps > 8192 {
            return Err(invalid("SOFA 完整插值响应超过 v1 支持预算"));
        }
        let radius = measurements.radius;
        let data = HrirData {
            sample_rate: target_rate,
            source_sample_rate: Some(rate as u32),
            collection: None,
            source_geometry: Some(SourceGeometry {
                radius,
                sample_rate: rate as u32,
                receivers: [ears[0], ears[1]],
                order,
                origins: origins.clone(),
            }),
            identity: if multi {
                sha256(
                    format!("mradm-sofa-layer-v1:{target_rate}:{source_hash}:{radius}").as_bytes(),
                )
            } else if target_rate == RATE as u32 {
                sha256(format!("mradm-native-sofa-v1:{source_hash}").as_bytes())
            } else {
                sha256(format!("mradm-native-sofa-v2:{target_rate}:{source_hash}").as_bytes())
            },
            source_sofa_sha256: Some(source_hash.clone()),
            impulses,
            taps,
            directions: grid.directions.clone(),
            faces: faces.clone(),
            delays: delays.as_chunks::<2>().0.to_vec(),
            guard,
            preprocessing_guard: resample_guard + delay_guard,
            output_taps,
        };
        if !multi {
            return Ok(data);
        }
        collection::account_layer(&mut decoded_bytes, &data)?;
        layers.push(Layer {
            radius,
            data: Some(data),
            quality: origins,
        });
    }
    collection::assemble(
        Collection {
            name: "Multi-distance SOFA".into(),
            variant: "FIR",
            reference: grid.reference,
            layers,
            reviews: Value::Null,
        },
        sha256(format!("mradm-multidistance-sofa-v1:{target_rate}:{source_hash}").as_bytes()),
    )
}

fn point_origins(
    file: &ParsedHdf<'_>,
    count: usize,
    layers: &[layers::Measurements],
) -> Result<Vec<Value>> {
    let mut result = vec![serde_json::json!({}); layers.len()];
    for (name, band) in [
        ("MRADMPointOrigin", "low_band"),
        ("MRADMPointOriginHighBand", "high_band"),
    ] {
        if let Some(object) = child(file, name)? {
            if shape(&object) != [count as u64] {
                return Err(invalid("SOFA 来源标记与方向数不一致"));
            }
            let codes = numbers(&object)?;
            for (layer, summary) in layers.iter().zip(&mut result) {
                let mut counts = std::collections::BTreeMap::<String, usize>::new();
                for &row in &layer.rows {
                    *counts.entry(codes[row].to_string()).or_default() += 1;
                }
                summary[band] = serde_json::json!(counts);
            }
        }
    }
    Ok(result)
}

fn mesh(directions: &[Vec3]) -> Result<Vec<[u32; 3]>> {
    let faces = crate::geometry::hull(directions)?;
    let mut result = Vec::with_capacity(faces.len());
    for f in faces {
        let [a, b, c] = f.map(|i| directions[i]);
        let normal = cross(sub(b, a), sub(c, a));
        // Test the original geometry, not the deterministic tie-breaking jitter.
        if dot(normal, a) / libm::sqrt(dot(normal, normal)) <= 1e-8
            || dot(a, cross(b, c)).abs() < 1e-12
        {
            return Err(invalid("SOFA 方向覆盖不足或网格退化"));
        }
        let mut face = f.map(|i| i as u32);
        face.sort_unstable();
        result.push(face);
    }
    result.sort_unstable();
    if result.len() != 2 * directions.len() - 4 {
        return Err(invalid("SOFA 无法生成完整闭合网格"));
    }
    Ok(result)
}
fn sinc(x: f64) -> f64 {
    if x == 0. {
        1.
    } else {
        let p = std::f64::consts::PI * x;
        libm::sin(p) / p
    }
}
fn i0(x: f64) -> f64 {
    let mut term = 1.;
    let mut sum = 1.;
    for k in 1..100 {
        term *= x * x / (4. * f64::from(k * k));
        sum += term;
        if term < sum * 1e-16 {
            break;
        }
    }
    sum
}
fn resample(
    ir: Vec<f64>,
    taps: usize,
    rate: usize,
    target: usize,
) -> Result<(Vec<f64>, usize, usize)> {
    if rate == target {
        return Ok((ir, taps, 0));
    }
    let mut a = target;
    let mut b = rate;
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    let up = target / a;
    let down = rate / a;
    let half = (10 * up.max(down)).div_ceil(down) * down;
    if 2 * half + 1 > 1_000_001 {
        return Err(invalid("SOFA 重采样比率超过预算"));
    }
    let length = ((taps - 1) * up + 2 * half) / down + 1;
    let rows = ir.len() / taps;
    if length > 4096 || rows * length > MAX_BYTES / 8 {
        return Err(invalid("SOFA 完整重采样响应超过预算"));
    }
    let cutoff = 1. / up.max(down) as f64;
    let mut filter: Vec<_> = (0..=2 * half)
        .map(|i| {
            let t = (i as f64 - half as f64) / half as f64;
            cutoff
                * sinc(cutoff * (i as f64 - half as f64))
                * i0(8.6 * libm::sqrt((1. - t * t).max(0.)))
                / i0(8.6)
        })
        .collect();
    let sum: f64 = filter.iter().sum();
    for x in &mut filter {
        *x = *x / sum * down as f64;
    }
    let mut out = vec![0.; rows * length];
    for (input, output) in ir.chunks_exact(taps).zip(out.chunks_exact_mut(length)) {
        for (j, y) in output.iter_mut().enumerate() {
            let time = j * down;
            let start = time.saturating_sub(2 * half).div_ceil(up);
            let end = (time / up + 1).min(taps);
            for i in start..end {
                *y += input[i] * filter[time - i * up];
            }
        }
    }
    Ok((out, length, half / down))
}
// One common causal origin, even if only a non-reference layer needs
// negative or fractional Data.Delay. Preserve each layer's complete tail.
fn delay_guard(delays: &mut [f64]) -> Result<usize> {
    let mut guard = 0;
    let mut fractional = false;
    for delay in delays {
        let n = libm::round(*delay);
        if (*delay - n).abs() < 1e-10 {
            *delay = n;
        }
        if !delay.is_finite() || delay.abs() > 4096. {
            return Err(invalid("SOFA Data.Delay 超过完整响应预算"));
        }
        fractional |= *delay != libm::floor(*delay);
        guard = guard.max((-libm::floor(*delay)).max(0.) as usize);
    }
    Ok(guard + if fractional { 40 } else { 0 })
}
fn apply_delays(
    ir: &[f64],
    taps: usize,
    delays: &[f64],
    guard: usize,
) -> Result<(Vec<f32>, usize)> {
    let high = delays.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let fractional = delays.iter().any(|v| *v != libm::floor(*v));
    let extra = if fractional { 40 } else { 0 };
    let length = (libm::ceil(high) as i64 + guard as i64 + taps as i64 + extra as i64) as usize;
    if length == 0 || length > 4096 || delays.len() * length > MAX_BYTES / 8 {
        return Err(invalid("SOFA 完整时延响应超过预算"));
    }
    let mut out = vec![0f32; delays.len() * length];
    let mut work = vec![0.; length];
    for ((input, output), delay) in ir
        .chunks_exact(taps)
        .zip(out.chunks_exact_mut(length))
        .zip(delays.iter().copied())
    {
        work.fill(0.);
        let integer = libm::floor(delay);
        let fraction = delay - integer;
        if fraction == 0. {
            let start = (integer as i64 + guard as i64) as usize;
            work[start..start + taps].copy_from_slice(input);
        } else {
            let mut kernel = [0.; 81];
            for (i, k) in kernel.iter_mut().enumerate() {
                *k = sinc(i as f64 - 40. - fraction)
                    * (0.5 - 0.5 * libm::cos(std::f64::consts::TAU * i as f64 / 80.));
            }
            let sum: f64 = kernel.iter().sum();
            for k in &mut kernel {
                *k /= sum;
            }
            let start = (integer as i64 + guard as i64 - 40) as usize;
            for (i, x) in input.iter().enumerate() {
                for (j, k) in kernel.iter().enumerate() {
                    work[start + i + j] += x * k;
                }
            }
        }
        for (o, x) in output.iter_mut().zip(&work) {
            *o = *x as f32;
            if !o.is_finite() {
                return Err(invalid("SOFA 幅度超出 float32 范围"));
            }
        }
    }
    Ok((out, length))
}

// Preparation-only f64 radix-2 FFT. Portable libm twiddles avoid platform C
// trigonometry in the excess-phase estimate; runtime FFT plans are unchanged.
struct Fft {
    twiddles: Vec<[f64; 2]>,
    reverse: Vec<usize>,
}
impl Fft {
    fn new(n: usize) -> Self {
        let twiddles = (0..n / 2)
            .map(|k| {
                let (s, c) = libm::sincos(-std::f64::consts::TAU * k as f64 / n as f64);
                [c, s]
            })
            .collect();
        let reverse = (0..n)
            .map(|i| i.reverse_bits() >> (usize::BITS - n.trailing_zeros()))
            .collect();
        Self { twiddles, reverse }
    }
    fn run(&self, data: &mut [[f64; 2]], inverse: bool) {
        let n = data.len();
        for (i, &j) in self.reverse.iter().enumerate() {
            if i < j {
                data.swap(i, j);
            }
        }
        let mut width = 2;
        while width <= n {
            let half = width / 2;
            let step = n / width;
            for block in data.chunks_exact_mut(width) {
                let (a, b) = block.split_at_mut(half);
                for (k, (a, b)) in a.iter_mut().zip(b).enumerate() {
                    let [wr, mut wi] = self.twiddles[k * step];
                    if inverse {
                        wi = -wi;
                    }
                    let re = b[0] * wr - b[1] * wi;
                    let im = b[0] * wi + b[1] * wr;
                    *b = [a[0] - re, a[1] - im];
                    *a = [a[0] + re, a[1] + im];
                }
            }
            width *= 2;
        }
        if inverse {
            for v in data {
                v[0] /= n as f64;
                v[1] /= n as f64;
            }
        }
    }
}
struct DelayPlan {
    fft: Fft,
    n: usize,
    first: usize,
    last: usize,
    x: Vec<f64>,
    mean: f64,
    denominator: f64,
}
impl DelayPlan {
    fn new(taps: usize, target: usize) -> Self {
        let n = (4 * taps).next_power_of_two().max(2048);
        let first = (300 * n).div_ceil(target);
        let last = 1500 * n / target;
        let x: Vec<_> = (first..=last)
            .map(|k| std::f64::consts::TAU * k as f64 / n as f64)
            .collect();
        let mean = x.iter().sum::<f64>() / x.len() as f64;
        let denominator = x.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>();
        Self {
            fft: Fft::new(n),
            n,
            first,
            last,
            x,
            mean,
            denominator,
        }
    }
    fn estimate(&self, ir: &[f32], taps: usize, delays: &mut [f64]) -> Result<()> {
        let Self {
            fft,
            n,
            first,
            last,
            x,
            mean,
            denominator,
        } = self;
        let (n, first, last, mean, denominator) = (*n, *first, *last, *mean, *denominator);
        let mut original = vec![[0.; 2]; n];
        let mut work = original.clone();
        for (row, destination) in ir.chunks_exact(taps).zip(delays) {
            original.fill([0.; 2]);
            for (v, x) in original.iter_mut().zip(row) {
                v[0] = f64::from(*x);
            }
            fft.run(&mut original, false);
            let peak = original[..=n / 2]
                .iter()
                .map(|v| libm::hypot(v[0], v[1]))
                .fold(0., f64::max);
            if peak == 0. {
                return Err(invalid("SOFA 每个方向的每只耳都必须有非零响应"));
            }
            for k in 0..=n / 2 {
                let value =
                    libm::log(libm::hypot(original[k][0], original[k][1]).max(peak * 1e-12));
                work[k] = [value, 0.];
                if k > 0 && k < n / 2 {
                    work[n - k] = [value, 0.];
                }
            }
            fft.run(&mut work, true);
            for (k, v) in work.iter_mut().enumerate() {
                *v = [
                    v[0] * if k == 0 || k == n / 2 {
                        1.
                    } else if k < n / 2 {
                        2.
                    } else {
                        0.
                    },
                    0.,
                ];
            }
            fft.run(&mut work, false);
            let mut previous = 0.;
            let mut offset = 0.;
            let mut numerator = 0.;
            for k in 0..=last {
                let phase = libm::atan2(original[k][1], original[k][0]) - work[k][1];
                if k > 0 {
                    let diff = phase - previous;
                    if diff.abs() >= std::f64::consts::PI {
                        let mut wrapped = diff
                            - std::f64::consts::TAU
                                * libm::floor(
                                    (diff + std::f64::consts::PI) / std::f64::consts::TAU,
                                );
                        if wrapped == -std::f64::consts::PI && diff > 0. {
                            wrapped = std::f64::consts::PI;
                        }
                        offset += wrapped - diff;
                    }
                }
                previous = phase;
                if k >= first {
                    numerator += (phase + offset) * (x[k - first] - mean);
                }
            }
            let delay = -numerator / denominator;
            if !delay.is_finite() || delay.abs() > taps as f64 {
                return Err(invalid("SOFA 超额相位时延超出完整响应长度"));
            }
            *destination = delay;
        }
        Ok(())
    }
}

fn estimate_delays_with_workers(
    ir: &[f32],
    taps: usize,
    target: usize,
    workers: usize,
) -> Result<Vec<f64>> {
    let plan = DelayPlan::new(taps, target);
    let count = ir.len() / taps;
    let mut delays = vec![0.; count];
    let workers = workers.clamp(1, 4).min(count.max(1));
    if workers == 1 {
        plan.estimate(ir, taps, &mut delays)?;
    } else {
        use rayon::prelude::*;
        // One private pool bounds preparation concurrency across simultaneous
        // loads as well as within a layer. Audio workers never enter this pool.
        // Each task owns its scratch; indexed collection keeps first-row errors.
        static POOL: std::sync::Mutex<Option<std::sync::Arc<rayon::ThreadPool>>> =
            std::sync::Mutex::new(None);
        let pool = {
            let mut slot = POOL
                .lock()
                .map_err(|_| Error::RenderFailed("HRIR preparation pool failed"))?;
            if let Some(pool) = &*slot {
                pool.clone()
            } else {
                // A transient thread-creation error must not become a cached
                // failure for every subsequent load in this process.
                let pool = rayon::ThreadPoolBuilder::new()
                    .num_threads(
                        std::thread::available_parallelism()
                            .map_or(1, usize::from)
                            .min(4),
                    )
                    .thread_name(|i| format!("mradm-hrir-prepare-{i}"))
                    .build()
                    .map_err(|_| Error::RenderFailed("Cannot start HRIR preparation workers"))?;
                let pool = std::sync::Arc::new(pool);
                *slot = Some(pool.clone());
                pool
            }
        };
        let chunk = count.div_ceil(workers);
        let results: Vec<Result<()>> = pool.install(|| {
            ir.par_chunks(chunk * taps)
                .zip(delays.par_chunks_mut(chunk))
                .map(|(input, output)| plan.estimate(input, taps, output))
                .collect()
        });
        for result in results {
            result?;
        }
    }
    Ok(delays)
}

fn estimate_delays(ir: &[f32], taps: usize, target: usize) -> Result<Vec<f64>> {
    let workers = if ir.len() / taps >= 128 {
        std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(4)
    } else {
        1
    };
    estimate_delays_with_workers(ir, taps, target, workers)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preparation_workers_preserve_every_delay_bit_and_first_error() {
        let taps = 128;
        let mut ir = vec![0.; taps * 133];
        for (index, row) in ir.chunks_exact_mut(taps).enumerate() {
            row[3 + index % 47] = 0.8;
            row[70 + index % 31] = -0.03;
        }
        for rate in [48000, 96000] {
            let expected = estimate_delays_with_workers(&ir, taps, rate, 1).unwrap();
            for workers in [2, 3, 4] {
                let actual = estimate_delays_with_workers(&ir, taps, rate, workers).unwrap();
                assert!(
                    expected
                        .iter()
                        .zip(actual)
                        .all(|(a, b)| a.to_bits() == b.to_bits())
                );
            }
        }
        ir[taps * 11..taps * 12].fill(0.);
        ir[taps * 100..taps * 101].fill(0.);
        let expected = estimate_delays_with_workers(&ir, taps, 96000, 1)
            .unwrap_err()
            .to_string();
        for workers in [2, 3, 4] {
            assert_eq!(
                estimate_delays_with_workers(&ir, taps, 96000, workers)
                    .unwrap_err()
                    .to_string(),
                expected
            );
        }
    }
    #[test]
    fn complete_resampling_and_fractional_delay_keep_gain_and_time() {
        for target in [48000, 96000] {
            for rate in [44100, 48000, 96000] {
                let mut ir = vec![0.; 64];
                ir[2] = 0.8;
                ir[32 + 4] = 0.6;
                let (resampled, n, resample_guard) = resample(ir, 32, rate, target).unwrap();
                let mut d = [
                    -0.25 * target as f64 / rate as f64,
                    2.5 * target as f64 / rate as f64,
                ];
                let delay_guard = delay_guard(&mut d).unwrap();
                let (output, n) = apply_delays(&resampled, n, &d, delay_guard).unwrap();
                for ear in 0..2 {
                    let row = &output[ear * n..(ear + 1) * n];
                    let sum = row.iter().map(|v| f64::from(*v)).sum::<f64>();
                    let moment = row
                        .iter()
                        .enumerate()
                        .map(|(i, v)| i as f64 * f64::from(*v))
                        .sum::<f64>()
                        / sum;
                    assert!((sum - [0.8, 0.6][ear]).abs() < 1e-4);
                    let expected = ([2., 4.][ear] + [-0.25, 2.5][ear]) * target as f64
                        / rate as f64
                        + (resample_guard + delay_guard) as f64;
                    assert!(
                        (moment - expected).abs() < 0.002,
                        "{rate}: {moment} != {expected}"
                    );
                }
            }
        }
    }
    #[test]
    fn portable_cepstrum_recovers_unscaled_integer_delay() {
        let mut ir = vec![0.; 2 * 128];
        ir[35] = 0.8;
        ir[128 + 51] = 0.6;
        let delays = estimate_delays(&ir, 128, RATE).unwrap();
        assert!((delays[0] - 35.).abs() < 1e-10);
        assert!((delays[1] - 51.).abs() < 1e-10);
    }
    #[test]
    fn per_measurement_delays_follow_row_and_ear_permutations_with_one_guard() {
        let bytes = include_bytes!("../../../../../tests/fixtures/sofa/distance/multi.sofa");
        let file = sofar::hdf::parse_with_children(bytes).unwrap();
        let grid = measurement_grid(&file).unwrap();
        let ir = required(&file, "Data.IR").unwrap();
        let mut delays = vec![0.; 24];
        // Near front is row 11, with the right ear stored first.
        delays[22] = -2.25;
        delays[23] = 3.;
        let guard = delay_guard(&mut delays).unwrap();
        assert_eq!(guard, 43);
        for (i, layer) in grid.layers.iter().enumerate() {
            let (samples, times) = layer_rows(&ir, 16, [1, 0], &layer.rows, &delays).unwrap();
            assert_eq!(&times[..2], if i == 0 { &[3., -2.25] } else { &[0., 0.] });
            assert!(times[2..].iter().all(|v| *v == 0.));
            let (out, taps) = apply_delays(&samples, 16, &times, guard).unwrap();
            assert_eq!(
                out[guard + if i == 0 { 9 } else { 2 }],
                if i == 0 { 0.25 } else { 0.125 }
            );
            let right = &out[taps..2 * taps];
            let moment = right
                .iter()
                .enumerate()
                .map(|(k, &v)| k as f64 * f64::from(v))
                .sum::<f64>()
                / right.iter().map(|&v| f64::from(v)).sum::<f64>();
            assert!((moment - guard as f64 - if i == 0 { 5.75 } else { 4. }).abs() < 0.002);
            let (_, common) = layer_rows(&ir, 16, [1, 0], &layer.rows, &[4., 2.]).unwrap();
            assert!(common.as_chunks::<2>().0.iter().all(|t| *t == [2., 4.]));
        }
    }

    #[test]
    fn multilevel_chunk_index_reassembles_rows_and_obeys_the_dataset_limit() {
        let bytes = include_bytes!("../../../../../tests/fixtures/sofa/distance/multi.sofa");
        let file = sofar::hdf::parse_with_children(bytes).unwrap();
        assert_eq!(
            attribute(&file.root, "MRADMReferenceRadiusMetres"),
            Some("1.5")
        );
        let size = 12 * 2 * 16 * 8;
        assert!(
            file.get_child_with_limit("Data.IR", size - 1)
                .unwrap()
                .is_err()
        );
        let ir = numbers(&required(&file, "Data.IR").unwrap()).unwrap();
        for (i, row) in ir.as_chunks::<32>().0.iter().enumerate() {
            let mut expected = [0.; 32];
            let index = i / 2;
            if i % 2 == 0 {
                expected[4] = (6 - index) as f64 / 8.;
                expected[16 + 2] = (index + 1) as f64 / 8.;
            } else {
                expected[8] = (index + 1) as f64 / 4.;
                expected[16 + 6] = (6 - index) as f64 / 4.;
            }
            assert_eq!(*row, expected);
        }
        // Redirect the first internal pointer back to its own node.
        let mut cyclic = bytes.to_vec();
        let root = cyclic
            .windows(6)
            .position(|v| v == b"TREE\x01\x01")
            .unwrap();
        let pointer = root + 24 + 40;
        cyclic[pointer..pointer + 8].copy_from_slice(&(root as u64).to_le_bytes());
        let file = sofar::hdf::parse_with_children(&cyclic).unwrap();
        assert!(required(&file, "Data.IR").is_err());
    }
    #[test]
    fn hdf_filters_preserve_samples_coordinates_and_rate() {
        let original = prepare(include_bytes!(
            "../../../../../tests/fixtures/sofa/simple.sofa"
        ))
        .unwrap();
        let expected: Vec<_> = original.impulses.iter().map(|v| v + 0.125).collect();
        for (name, bytes) in [
            (
                "chunked",
                &include_bytes!("../../../../../tests/fixtures/sofa/filters-chunked.sofa")[..],
            ),
            (
                "shuffle",
                &include_bytes!("../../../../../tests/fixtures/sofa/filters-shuffle.sofa")[..],
            ),
            (
                "deflate",
                &include_bytes!("../../../../../tests/fixtures/sofa/filters-deflate.sofa")[..],
            ),
            (
                "shuffle-deflate",
                &include_bytes!("../../../../../tests/fixtures/sofa/filters-shuffle-deflate.sofa")
                    [..],
            ),
            (
                "skipped",
                &include_bytes!("../../../../../tests/fixtures/sofa/filters-skipped.sofa")[..],
            ),
        ] {
            let data = prepare(bytes).unwrap_or_else(|error| panic!("{name}: {error}"));
            assert_eq!(data.impulses, expected, "{name}");
            assert_eq!(data.directions, original.directions, "{name}");
            assert_eq!(data.taps, original.taps, "{name}");
            assert_eq!(data.preprocessing_guard, 0, "{name}");
        }
        assert!(
            prepare(include_bytes!(
                "../../../../../tests/fixtures/sofa/filters-unsupported.sofa"
            ))
            .is_err()
        );
    }
    #[test]
    fn native_loader_works_without_optional_binaural_sofa_feature() {
        let data = prepare(include_bytes!(
            "../../../../../tests/fixtures/sofa/simple.sofa"
        ))
        .unwrap();
        assert_eq!(data.directions.len(), 6);
        assert_eq!(data.taps, 16);
        assert_eq!(data.preprocessing_guard, 0);
        for node in 0..6 {
            assert_eq!(data.impulses[node * 32 + 2], (node + 1) as f32 / 8.);
            assert_eq!(data.impulses[node * 32 + 16 + 4], (6 - node) as f32 / 8.);
        }
        let bank = std::sync::Arc::new(
            super::super::hrir::HrirBank::new(std::sync::Arc::new(data), 256).unwrap(),
        );
        let mut query = super::super::hrir::TimeQuery::new(bank.clone()).unwrap();
        let mut output = vec![0.; bank.data.output_taps * 2];
        for (node, d) in bank.data.directions.iter().enumerate() {
            let mut face = usize::MAX;
            query.query(*d, &mut face, &mut output).unwrap();
            assert!((output[bank.data.guard + 2] - (node + 1) as f32 / 8.).abs() < 2e-5);
        }
        let converted = prepare(include_bytes!(
            "../../../../../tests/fixtures/sofa/room-delayed.sofa"
        ))
        .unwrap();
        assert_eq!(converted.directions.len(), 6);
        assert_eq!(converted.preprocessing_guard, 52);
        assert!(converted.taps > 16);
        let seconds = prepare(include_bytes!(
            "../../../../../tests/fixtures/sofa/room-seconds.sofa"
        ))
        .unwrap();
        assert_eq!(seconds.preprocessing_guard, converted.preprocessing_guard);
        assert_eq!(seconds.impulses, converted.impulses);
        let high_rate = prepare(include_bytes!(
            "../../../../../tests/fixtures/sofa/room-96k.sofa"
        ))
        .unwrap();
        assert_eq!(high_rate.preprocessing_guard, 51);
        for (node, direction) in converted.directions.iter().enumerate() {
            let original = [
                [1., 0., 0.],
                [0., 1., 0.],
                [-1., 0., 0.],
                [0., -1., 0.],
                [0., 0., 1.],
                [0., 0., -1.],
            ][node];
            assert_eq!(*direction, original);
            for ear in 0..2 {
                let row = &converted.impulses
                    [(node * 2 + ear) * converted.taps..(node * 2 + ear + 1) * converted.taps];
                let gain = if ear == 0 {
                    (node + 1) as f64 / 8.
                } else {
                    (6 - node) as f64 / 8.
                };
                let energy = row.iter().map(|x| f64::from(*x)).sum::<f64>();
                assert!((energy - gain - 0.015625).abs() < 1e-4);
                let centre = row
                    .iter()
                    .enumerate()
                    .map(|(i, x)| i as f64 * f64::from(*x))
                    .sum::<f64>()
                    / energy;
                let expected = (([2., 4.][ear] * gain + 15. * 0.015625) / (gain + 0.015625)
                    + [-0.25, 2.5][ear])
                    * 48000.
                    / 44100.
                    + 52.;
                assert!((centre - expected).abs() < 0.002);
            }
        }
    }
    #[test]
    fn invalid_files_and_uncovered_sphere_are_rejected() {
        assert!(prepare(b"not a SOFA").is_err());
        let points = [[1., 0., 0.], [0., 1., 0.], [-1., 0., 0.], [0., 0., 1.]];
        assert!(mesh(&points).is_err());
        assert!(delay_guard(&mut [-5000., 0.]).is_err());
        assert!(estimate_delays(&[0.; 32], 16, RATE).is_err());
    }
}
