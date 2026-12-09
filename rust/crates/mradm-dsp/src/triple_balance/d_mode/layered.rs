//! Three-layer D-mode integration on the layout’s full-band nodes. Bed routing is independent.
use super::{
    Gains, Layout, Position, RADIUS_STEP, canonical, normalize, pair, panner, quantize_axis,
    repeated,
};
use std::sync::OnceLock;

struct Kernel<const N: usize> {
    room: &'static panner::LayeredRoom,
    nodes: OnceLock<[[f32; 3]; N]>,
    lattice: OnceLock<Box<[[f32; N]]>>,
}
static ROOM_222: Kernel<22> = Kernel::new(&panner::ROOM_222);
static BED_8144: Kernel<16> = Kernel::new(&panner::BED_8144);
pub(super) fn prepare(layout: Layout) {
    match layout {
        Layout::Room222 => {
            ROOM_222.lattice();
        }
        Layout::Bed8144 => {
            BED_8144.lattice();
        }
        _ => unreachable!(),
    }
}
pub(super) fn gains(p: Position, size: f32, layout: Layout) -> Gains {
    match layout {
        Layout::Room222 => ROOM_222.gains(p, size),
        Layout::Bed8144 => BED_8144.gains(p, size),
        _ => unreachable!(),
    }
}
fn weights(value: f32, knots: &[f32]) -> [f32; 4] {
    // cos(pi/2) can round slightly below zero at an exact row/layer endpoint.
    pair(value, knots).map(|gain| gain.max(0.))
}

impl<const N: usize> Kernel<N> {
    const fn new(room: &'static panner::LayeredRoom) -> Self {
        Self {
            room,
            nodes: OnceLock::new(),
            lattice: OnceLock::new(),
        }
    }
    fn nodes(&self) -> &[[f32; 3]; N] {
        self.nodes.get_or_init(|| {
            std::array::from_fn(|i| {
                let p = self.room.nodes[i].position;
                [
                    quantize_axis((p.x + 1.) * 0.5, 310),
                    quantize_axis((1. - p.y) * 0.5, 310),
                    quantize_axis((p.z + 1.) * 0.5, 150),
                ]
            })
        })
    }

    fn basis(&self, axis: usize, value: f32) -> [f32; N] {
        let nodes = self.nodes();
        let mut result = [0.; N];
        match axis {
            0 => {
                for rows in self.room.layers {
                    for &(a, b) in rows {
                        let mut knots = [0.; 3];
                        for i in a..b {
                            knots[i - a] = nodes[i][0];
                        }
                        result[a..b].copy_from_slice(&weights(value, &knots[..b - a])[..b - a]);
                    }
                }
            }
            1 => {
                // Internal Y increases towards the rear; the room table is rear-to-front.
                for rows in self.room.layers {
                    let mut knots = [0.; 4];
                    for (j, &(a, _)) in rows.iter().rev().enumerate() {
                        knots[j] = nodes[a][1];
                    }
                    let levels = weights(value, &knots[..rows.len()]);
                    for (j, &(a, b)) in rows.iter().rev().enumerate() {
                        result[a..b].fill(levels[j]);
                    }
                }
            }
            _ => {
                let knots = self.room.layers.map(|rows| nodes[rows[0].0][2]);
                let levels = weights(value, &knots);
                for (rows, gain) in self.room.layers.iter().zip(levels) {
                    for &(a, b) in *rows {
                        result[a..b].fill(gain);
                    }
                }
            }
        }
        result
    }
    fn quadrature(&self, axis: usize, p: usize, r: usize) -> [f32; N] {
        let count = if axis == 2 { 15 } else { 20 };
        let center = repeated(if axis == 2 { 1. / 6. } else { 1. / 34. }, p);
        let radius = repeated(RADIUS_STEP, r);
        let exponent = panner::exponent(radius);
        let mut result = [0.; N];
        for sample in 0..count {
            let position = sample as f32 / (count - 1) as f32;
            let mut weight = panner::kernel(position, center, radius, 0);
            if axis == 2 {
                // Reflect the height weighting about the middle layer for the added floor.
                weight *= libm::cosf(((position * 2. - 1.).abs() * 0.341_477_48) * 4.);
            }
            let gains = self.basis(axis, position);
            for i in 0..N {
                result[i] += panner::power(gains[i] * weight, exponent);
            }
        }
        result
    }

    fn lattice(&self) -> &[[f32; N]] {
        self.lattice.get_or_init(|| {
            let mut values = Vec::with_capacity(1540);
            for axis in 0..3 {
                for p in 0..if axis == 2 { 7 } else { 35 } {
                    for r in 0..20 {
                        values.push(self.quadrature(axis, p, r));
                    }
                }
            }
            values.into_boxed_slice()
        })
    }

    fn extent(&self, axis: usize, p: f32, r: f32) -> [f32; N] {
        let steps = if axis == 2 { 6 } else { 34 };
        let step = 1. / steps as f32;
        let a = (libm::floorf(p * steps as f32) as usize).min(steps);
        let b = (a + 1).min(steps);
        let x = if a == b {
            0.
        } else {
            ((p - step * a as f32) / step).max(0.)
        };
        let c = (libm::floorf(r / 0.7 * 19.) as usize).min(19);
        let d = (c + 1).min(19);
        let y = if c == d {
            0.
        } else {
            ((r - RADIUS_STEP * c as f32) / RADIUS_STEP).max(0.)
        };
        let weights = [
            1. - x.max(y),
            1. - (1. - x).max(y),
            1. - x.max(1. - y),
            1. - (1. - x).max(1. - y),
        ];
        let sum = weights.iter().sum::<f32>();
        let offsets = [a * 20 + c, b * 20 + c, a * 20 + d, b * 20 + d];
        let table = self.lattice();
        std::array::from_fn(|i| {
            let mut value = 0.;
            for k in 0..4 {
                value += table[axis * 700 + offsets[k]][i] * (weights[k] / sum);
            }
            value
        })
    }

    fn gains(&self, p: Position, size: f32) -> Gains {
        let ([x, y, _], size) = canonical(p, size);
        // 75 position intervals per half-room, with z=0 exactly on the middle layer.
        let z = quantize_axis(p.z, 150);
        let axes = [self.basis(0, x), self.basis(1, y), self.basis(2, z)];
        let point: [f32; N] = normalize(std::array::from_fn(|i| {
            (axes[0][i] * axes[1][i]) * axes[2][i]
        }));
        let radius = panner::radius(size);
        let spatial = if size == 0. || radius < 2.5e-5 {
            point
        } else {
            let power = panner::exponent(radius);
            let axes = [
                self.extent(0, x, radius),
                self.extent(1, y, radius),
                self.extent(2, z, radius),
            ];
            let volume: [f32; N] = normalize(std::array::from_fn(|i| {
                (axes[0][i] * axes[1][i]) * axes[2][i]
            }));
            let walls = [
                panner::kernel(0., x, radius, 0),
                panner::kernel(1., x, radius, 0),
                panner::kernel(0., y, radius, 0),
                panner::kernel(1., y, radius, 0),
                panner::kernel(1., z, radius, 0) * 0.203_455_92,
                panner::kernel(0., z, radius, 0) * 0.203_455_92,
            ];
            let faces = [
                self.basis(0, 0.),
                self.basis(0, 1.),
                self.basis(1, 0.),
                self.basis(1, 1.),
                self.basis(2, 1.),
                self.basis(2, 0.),
            ];
            let boundary: [f32; N] = normalize(std::array::from_fn(|i| {
                let w: [f32; 6] =
                    std::array::from_fn(|j| panner::power(walls[j] * faces[j][i], power));
                let [a, b, c] = [axes[0][i], axes[1][i], axes[2][i]];
                ((((w[4] * (a * b) + (b * c) * w[0]) + (b * c) * w[1]) + (a * c) * w[2])
                    + (a * c) * w[3])
                    + w[5] * (a * b)
            }));
            let distance = x.min(1. - x).min(y).min(1. - y).min(z).min(1. - z);
            let weight = if distance * 0.25 > radius && distance * 0.25 > 0.05 {
                1.
            } else {
                distance / (radius * 4.) * ((distance * 5.) * (distance * 5.))
            };
            let spread: [f32; N] = normalize(std::array::from_fn(|i| {
                panner::power(
                    ((boundary[i] + weight * volume[i]) * 0.5) * 0.0625,
                    1. / power,
                )
            }));
            let amount = ((radius * 4.) * 0.625) * 8.;
            if radius > 0.05 || amount >= super::ROOM_MAX {
                spread
            } else {
                let angle = (amount * std::f32::consts::FRAC_PI_8) * 4.;
                let direct = libm::cosf(angle) * 0.5;
                let size = libm::sinf(angle) * 0.5;
                normalize(std::array::from_fn(|i| {
                    direct * point[i] + size * spread[i]
                }))
            }
        };
        let mut result = [0.; 24];
        for (node, gain) in self.room.nodes.iter().zip(spatial) {
            result[node.channel] = gain;
        }
        result
    }
}
