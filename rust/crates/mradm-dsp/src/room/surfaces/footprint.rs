//! Area-averaged specular reflection over a first-Fresnel-zone ellipse.
use super::{Face, invalid};
use crate::Result;
use std::f64::consts::PI;

type P = [f64; 2];
fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1]]
}
fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
fn cross(a: P, b: P) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

#[derive(Clone, Copy)]
struct Segment {
    a: P,
    b: P,
}
impl Segment {
    fn y(self, x: f64) -> f64 {
        self.a[1] + (x - self.a[0]) * (self.b[1] - self.a[1]) / (self.b[0] - self.a[0])
    }
}

/// Area of the unit disk intersected by one oriented triangle (origin, a, b).
fn disk_triangle(a: P, b: P) -> f64 {
    let v = sub(b, a);
    let vv = dot(v, v);
    if vv == 0. {
        return 0.;
    }
    let av = dot(a, v);
    let discriminant = av * av - vv * (dot(a, a) - 1.);
    let mut cuts = [0., 1., 1., 1.];
    let mut n = 1;
    if discriminant > 0. {
        let d = discriminant.sqrt();
        for t in [(-av - d) / vv, (-av + d) / vv] {
            if t > 0. && t < 1. {
                cuts[n] = t;
                n += 1;
            }
        }
    }
    let at = |t: f64| [a[0] + v[0] * t, a[1] + v[1] * t];
    let mut area = 0.;
    for s in cuts[..=n].windows(2) {
        let p = at(s[0]);
        let q = at(s[1]);
        let m = at((s[0] + s[1]) * 0.5);
        area += if dot(m, m) < 1. {
            cross(p, q)
        } else {
            libm::atan2(cross(p, q), dot(p, q))
        };
    }
    0.5 * area
}

#[derive(Clone)]
struct Cell {
    vertices: [P; 4],
    material: u8,
    lo: P,
    hi: P,
}
#[derive(Clone)]
pub(super) struct FootprintMap {
    cells: Vec<Cell>,
    base: u8,
    limits: P,
}
impl FootprintMap {
    /// Partition the visible material into disjoint vertical trapezoids once.
    /// Region edges can cross only at slab boundaries, including for concave
    /// polygons. Classifying each open interval preserves last-region priority.
    pub(super) fn new(face: &Face, limits: P) -> Result<Self> {
        let mut cuts = vec![0., limits[0]];
        let mut edges = vec![];
        for r in &face.regions {
            let mut a = r.points.last().unwrap().map(|v| v as f64 / 1e6);
            for &p in &r.points {
                let b = p.map(|v| v as f64 / 1e6);
                cuts.push(b[0]);
                if a[0] != b[0] {
                    edges.push(if a[0] < b[0] {
                        Segment { a, b }
                    } else {
                        Segment { a: b, b: a }
                    });
                }
                a = b;
            }
        }
        for (i, a) in edges.iter().enumerate() {
            for b in &edges[..i] {
                let lo = a.a[0].max(b.a[0]);
                let hi = a.b[0].min(b.b[0]);
                if lo >= hi {
                    continue;
                }
                let dl = a.y(lo) - b.y(lo);
                let dr = a.y(hi) - b.y(hi);
                if (dl > 0. && dr < 0.) || (dl < 0. && dr > 0.) {
                    cuts.push(lo + (hi - lo) * dl / (dl - dr));
                }
            }
        }
        cuts.sort_unstable_by(f64::total_cmp);
        cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-12);
        let mut cells = vec![];
        for slab in cuts.windows(2) {
            let (l, r) = (slab[0], slab[1]);
            let x = 0.5 * (l + r);
            let mut crossings: Vec<_> = edges
                .iter()
                .filter(|e| e.a[0] < x && x < e.b[0])
                .copied()
                .collect();
            crossings.sort_unstable_by(|a, b| a.y(x).total_cmp(&b.y(x)));
            for pair in crossings.windows(2) {
                let (bottom, top) = (pair[0], pair[1]);
                if top.y(x) - bottom.y(x) < 1e-12 {
                    continue;
                }
                let y = 0.5 * (bottom.y(x) + top.y(x));
                let material = face
                    .regions
                    .iter()
                    .rev()
                    .find(|zone| {
                        // The interval midpoint is strictly inside or outside a polygon.
                        let (u, v) = (x * 1e6, y * 1e6);
                        let mut inside = false;
                        let mut a = *zone.points.last().unwrap();
                        for &b in &zone.points {
                            let (ay, by) = (a[1] as f64, b[1] as f64);
                            if (ay > v) != (by > v)
                                && u < a[0] as f64 + (v - ay) * (b[0] - a[0]) as f64 / (by - ay)
                            {
                                inside = !inside;
                            }
                            a = b;
                        }
                        inside
                    })
                    .map_or(face.base, |zone| zone.material);
                if material == face.base {
                    continue;
                }
                let vertices = [
                    [l, bottom.y(l)],
                    [r, bottom.y(r)],
                    [r, top.y(r)],
                    [l, top.y(l)],
                ];
                // Bound the derived geometry just like the other prepared ROOM assets.
                if cells.len() >= 1_000_000 {
                    return Err(invalid());
                }
                cells.push(Cell {
                    lo: [l, vertices[0][1].min(vertices[1][1])],
                    hi: [r, vertices[2][1].max(vertices[3][1])],
                    vertices,
                    material,
                });
            }
        }
        Ok(Self {
            cells,
            base: face.base,
            limits,
        })
    }

    pub(super) fn gains(
        &self,
        hit: P,
        tangent: P,
        cosine: f64,
        speed_distance: f64,
        reflection: &[[f32; 8]],
    ) -> [f32; 8] {
        let base = reflection[self.base as usize];
        if self.cells.is_empty() {
            return base;
        }
        let len = dot(tangent, tangent).sqrt();
        let along = if len > 0. {
            [tangent[0] / len, tangent[1] / len]
        } else {
            [1., 0.]
        };
        let transform = |p: P| {
            let v = sub(p, hit);
            [dot(along, v) * cosine, cross(along, v)]
        };
        let [w, h] = self.limits;
        let wall = [[0., 0.], [w, 0.], [w, h], [0., h]].map(transform);
        let scale = [0, 1].map(|i| {
            (along[i] * along[i] / (cosine * cosine) + along[1 - i] * along[1 - i]).sqrt()
        });
        let area = |vertices: [P; 4], radius: f64| {
            let v = vertices.map(|p| [p[0] / radius, p[1] / radius]);
            (0..4)
                .map(|i| disk_triangle(v[i], v[(i + 1) % 4]))
                .sum::<f64>()
                .clamp(0., PI)
        };
        let mut radii = [0.; 8];
        let mut bounds = [[0.; 2]; 8];
        let mut totals = [0.; 8];
        let mut gains = base.map(f64::from);
        for band in 0..8 {
            let hz = (125u32 << band) as f64;
            let radius = (speed_distance / hz).sqrt();
            radii[band] = radius;
            if radius <= 0. {
                continue;
            }
            let b = [radius * scale[0], radius * scale[1]];
            bounds[band] = b;
            totals[band] =
                if hit[0] >= b[0] && w - hit[0] >= b[0] && hit[1] >= b[1] && h - hit[1] >= b[1] {
                    PI
                } else {
                    area(wall, radius)
                };
        }
        let max_bounds = bounds[0];
        if radii[0] > 0. {
            for c in &self.cells {
                // 125 Hz has the largest Fresnel radius; skip cells outside it for all 8 bands.
                if hit[0] + max_bounds[0] <= c.lo[0]
                    || hit[0] - max_bounds[0] >= c.hi[0]
                    || hit[1] + max_bounds[1] <= c.lo[1]
                    || hit[1] - max_bounds[1] >= c.hi[1]
                {
                    continue;
                }
                let transformed = c.vertices.map(transform);
                let material = reflection[c.material as usize];
                for band in 0..8 {
                    let total = totals[band];
                    if total <= 0. {
                        continue;
                    }
                    let b = bounds[band];
                    if band != 0
                        && (hit[0] + b[0] <= c.lo[0]
                            || hit[0] - b[0] >= c.hi[0]
                            || hit[1] + b[1] <= c.lo[1]
                            || hit[1] - b[1] >= c.hi[1])
                    {
                        continue;
                    }
                    let fraction = area(transformed, radii[band]) / total;
                    gains[band] += fraction * f64::from(material[band] - base[band]);
                }
            }
        }
        gains.map(|g| g.clamp(0., 1.) as f32)
    }
}
