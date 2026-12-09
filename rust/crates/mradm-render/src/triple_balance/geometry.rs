//! Convert an authored Triple Balance room position into the reference panner's room
//! for a particular loudspeaker installation. The unit cube and spherical speaker
//! tables have different anchors (the front room corners, for example, are at ±30°).
mod facets;
use super::{error, tb_layout};
use crate::routing::Error;
use mradm_dsp::geometry::{
    Vec3, add, cross, direction, dot, inverse_columns, scale, solid_angle, unit,
};
use mradm_dsp::triple_balance::{Layout, Position, panner};
use mradm_scene::layouts::{self, Geometry};

type Basis = [Vec3; 3];

struct Sector {
    room_inverse: Basis,
    actual_inverse: Basis,
    nominal: Basis,
    room: Basis,
    unchanged: bool,
}

#[derive(Default)]
pub(crate) struct RoomMap {
    sectors: Vec<Sector>,
    lower_layer: bool,
}

// TB Seven and Nine use the same room node positions as these 22.2 channels.
// The indices are internal render order, before container-specific reordering.
fn room_nodes(layout: Layout) -> impl Iterator<Item = (usize, Position)> {
    let slots: &[usize] = match layout {
        Layout::Seven => &[6, 7, 2, 3, 10, 11, 4, 5, 12, 13, 16, 17],
        Layout::Nine => &[6, 7, 2, 3, 10, 11, 4, 5, 0, 1, 12, 13, 18, 19, 16, 17],
        Layout::Room222 | Layout::Bed8144 => &[],
    };
    layout
        .layered_room()
        .map_or(panner::NODES.as_slice(), |room| room.nodes)
        .iter()
        .filter_map(move |n| {
            let slot = if layout.has_floor() {
                n.channel
            } else {
                slots.iter().position(|&c| c == n.channel)?
            };
            Some((slot, n.position))
        })
}

fn ray(azimuth: f32, elevation: f32) -> Vec3 {
    if elevation.abs() == 90. {
        return [0., 0., f64::from(elevation.signum())];
    }
    let [front, left, up] = direction(if azimuth == -180. { 180. } else { azimuth }, elevation);
    [-left, front, up]
}

fn combine(weights: Vec3, columns: &Basis) -> Vec3 {
    add(
        add(scale(columns[0], weights[0]), scale(columns[1], weights[1])),
        scale(columns[2], weights[2]),
    )
}

fn cube_radius(v: Vec3) -> f64 {
    v[0].abs().max(v[1].abs()).max(v[2].abs())
}

// The 7.1.4 and 9.1.6 height rings surround the nominal zenith. Mean value
// coordinates of their horizontal polygon centre give a virtual top that
// follows the installation, including when one measured speaker is overhead.
fn virtual_top(upper: &[(f32, usize)], nominal: &[Vec3], actual: &[Vec3]) -> Vec3 {
    if upper.iter().all(|&(_, i)| nominal[i] == actual[i]) {
        return [0., 0., 1.];
    }
    let horizontal = |i: usize| {
        let [x, y, _] = nominal[i];
        [x, y, 0.]
    };
    let tangent_half = |a, b| {
        let a = unit(horizontal(a));
        let b = unit(horizontal(b));
        cross(a, b)[2].abs() / (1. + dot(a, b))
    };
    let n = upper.len();
    let mut top = [0.; 3];
    for (k, &(_, i)) in upper.iter().enumerate() {
        let weight = (tangent_half(upper[(k + n - 1) % n].1, i)
            + tangent_half(i, upper[(k + 1) % n].1))
            / dot(horizontal(i), horizontal(i)).sqrt();
        top = add(top, scale(actual[i], weight));
    }
    unit(top)
}

impl RoomMap {
    pub(crate) fn new(id: &[u8], profile: &Geometry) -> Result<Self, Error> {
        if matches!(profile, Geometry::Standard) {
            return Ok(Self::default());
        }
        let layout =
            tb_layout(id).ok_or_else(|| error(2, "Unsupported Triple Balance layout", id))?;
        let key = match layout {
            Layout::Seven => "4+7+0",
            Layout::Nine => "9.1.6",
            Layout::Room222 => "9+10+3",
            Layout::Bed8144 => "8.1.4.4",
        };
        let reference =
            layouts::find(key, &Geometry::Standard).expect("registered Triple Balance layout");
        let selected = layouts::find(key, profile).ok_or_else(|| {
            error(
                1,
                "Speaker geometry does not match Triple Balance layout",
                id,
            )
        })?;
        if selected.speakers.len() != reference.speakers.len()
            || selected
                .speakers
                .iter()
                .zip(&reference.speakers)
                .any(|(a, b)| a.label != b.label || a.is_lfe != b.is_lfe)
        {
            return Err(error(
                1,
                "Triple Balance geometry must retain the layout's speaker slots",
                id,
            ));
        }
        let mut upper = Vec::new();
        let mut room = Vec::new();
        let mut nominal = Vec::new();
        let mut actual = Vec::new();
        let mut labels = Vec::new();
        for (channel, p) in room_nodes(layout) {
            let s = &reference.speakers[channel];
            let a = &selected.speakers[channel];
            if p.z > 0. {
                upper.push((s.azimuth, room.len()));
            }
            room.push(unit([p.x, p.y, p.z].map(f64::from)));
            nominal.push(ray(s.azimuth, s.elevation));
            actual.push(ray(a.azimuth, a.elevation));
            labels.push(s.label);
        }
        if nominal == actual {
            return Ok(Self::default());
        }
        // The cap vertices only close the directional map, never the audio outputs.
        let pole = [0., 0., 1.];
        let top = if let Some(i) = room.iter().position(|v| *v == pole) {
            actual[i]
        } else {
            upper.sort_by(|a, b| a.0.total_cmp(&b.0));
            let top = virtual_top(&upper, &nominal, &actual);
            room.push(pole);
            nominal.push(pole);
            actual.push(top);
            labels.push("zenith");
            top
        };
        room.push(scale(pole, -1.));
        nominal.push(scale(pole, -1.));
        actual.push(scale(top, -1.));
        labels.push("nadir");

        let mut sectors = Vec::new();
        let mut orientation = None;
        let mut area = 0.;
        for face in facets::faces(&mut nominal, &mut room, &mut actual, &mut labels)
            .map_err(|e| error(1, e.to_string(), id))?
        {
            let n = face.map(|i| nominal[i]);
            let r = face.map(|i| room[i]);
            let a = face.map(|i| actual[i]);
            // The fixed adjacency must form a closed, consistently oriented map.
            // A collapsed/inverted sector has no unambiguous inverse.
            let det = dot(a[0], cross(a[1], a[2]));
            let valid = det.abs() > 1e-9
                && *orientation.get_or_insert(det.is_sign_positive()) == det.is_sign_positive();
            let room_inverse = inverse_columns(r[0], r[1], r[2]).expect("reference room sector");
            let Some(actual_inverse) = inverse_columns(a[0], a[1], a[2]).filter(|_| valid) else {
                let [x, y, z] = face.map(|i| labels[i]);
                return Err(error(
                    1,
                    format!(
                        "Triple Balance speaker directions collapse or fold the sector {x}, {y}, {z}"
                    ),
                    id,
                ));
            };
            area += solid_angle(a[0], a[1], a[2]);
            sectors.push(Sector {
                room_inverse,
                actual_inverse,
                nominal: n,
                room: r,
                unchanged: n == a,
            });
        }
        if !area.is_finite() || (area - 4. * std::f64::consts::PI).abs() > 1e-6 {
            return Err(error(1, "Triple Balance speaker sectors overlap", id));
        }
        Ok(Self {
            sectors,
            lower_layer: layout.has_floor(),
        })
    }

    /// No heap allocation in Scene rendering. The nominal and installed meshes
    /// share edges and each transform is continuous across sector boundaries.
    fn locate(&self, direction: Vec3, inverse: impl Fn(&Sector) -> &Basis) -> (&Sector, Vec3) {
        let mut best = (&self.sectors[0], [0.; 3]);
        let mut largest = f64::NEG_INFINITY;
        for sector in &self.sectors {
            let w = inverse(sector).map(|row| dot(row, direction));
            let smallest = w[0].min(w[1]).min(w[2]);
            if smallest >= -1e-12 {
                return (sector, w);
            }
            if smallest > largest {
                largest = smallest;
                best = (sector, w);
            }
        }
        best // Roundoff at an edge of a nearly degenerate installation.
    }

    pub(crate) fn position(&self, p: Position) -> Position {
        if self.sectors.is_empty() {
            return p;
        }
        let xyz = [p.x, p.y, p.z].map(f64::from);
        let radius = cube_radius(xyz);
        // Leave invalid input to the existing renderer validation.
        if radius == 0.
            || radius > 1.
            || (!self.lower_layer && p.z < 0.)
            || !xyz.iter().all(|v| v.is_finite())
        {
            return p;
        }
        let (source, weights) = self.locate(scale(xyz, 1. / radius), |s| &s.room_inverse);
        if source.unchanged {
            return p;
        }
        let physical = combine(weights, &source.nominal);
        let (dest, weights) = self.locate(physical, |s| &s.actual_inverse);
        let mut mapped = combine(weights, &dest.room);
        if !self.lower_layer {
            mapped[2] = mapped[2].max(0.);
        }
        let extent = cube_radius(mapped);
        if extent == 0. {
            return Position::default();
        }
        let [x, y, z] = scale(mapped, radius / extent).map(|v| v as f32);
        Position { x, y, z }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_geometry_maps_measured_directions_to_room_nodes_for_every_layout() {
        for (layout, id) in [
            (Layout::Seven, "4+7+0"),
            (Layout::Nine, "9.1.6"),
            (Layout::Room222, "9+10+3"),
        ] {
            let map = RoomMap::new(id.as_bytes(), &Geometry::Apple).unwrap();
            let actual = layouts::find(id, &Geometry::Apple).unwrap();
            for (slot, anchor) in room_nodes(layout) {
                // Locate the measured ray on the nominal installation (independently of the
                // actual inverse used by the renderer) and send an object on the room boundary.
                let a = &actual.speakers[slot];
                let d = ray(a.azimuth, a.elevation);
                let xyz = map
                    .sectors
                    .iter()
                    .find_map(|s| {
                        let [a, b, c] = s.nominal;
                        let w = inverse_columns(a, b, c).unwrap().map(|r| dot(r, d));
                        w.iter().all(|v| *v >= -1e-10).then(|| combine(w, &s.room))
                    })
                    .unwrap();
                let [x, y, z] = scale(xyz, 1. / cube_radius(xyz)).map(|c| c as f32);
                let got = map.position(Position {
                    x,
                    y,
                    z: if layout.has_floor() { z } else { z.max(0.) },
                });
                assert!(
                    (got.x - anchor.x)
                        .abs()
                        .max((got.y - anchor.y).abs())
                        .max((got.z - anchor.z).abs())
                        < 1e-5,
                    "{id} {} {got:?} vs {anchor:?}",
                    a.label
                );
                assert!((panner::point(got, 1., layout).unwrap()[slot] - 1.).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn symmetric_installations_preserve_the_midline_and_mirror_off_axis_points() {
        for id in ["4+7+0", "9.1.6", "9+10+3", "8.1.4.4"] {
            for preset in Geometry::PRESET_NAMES {
                let geometry = Geometry::from_preset_name(preset.as_bytes()).unwrap();
                if layouts::find(id, &geometry).is_none() {
                    continue;
                }
                let map = RoomMap::new(id.as_bytes(), &geometry).unwrap();
                for x in [0., 0.18, 0.48, 1.] {
                    for y in [-1., -0.8, 0., 0.8, 1.] {
                        for z in [-1., 0., 0.4, 0.85, 1.] {
                            if z < 0. && !tb_layout(id.as_bytes()).unwrap().has_floor() {
                                continue;
                            }
                            let a = map.position(Position { x, y, z });
                            let b = map.position(Position { x: -x, y, z });
                            assert!(
                                (a.x + b.x)
                                    .abs()
                                    .max((a.y - b.y).abs())
                                    .max((a.z - b.z).abs())
                                    < 1e-6,
                                "{id} {preset} at ({x}, {y}, {z}): {a:?} {b:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn overhead_and_mirrored_installations_have_a_well_defined_map() {
        use std::sync::Arc;
        let nominal = layouts::find("4+7+0", &Geometry::Standard).unwrap();
        let mut overhead = nominal.clone();
        overhead.speakers[8].elevation = 90.;
        let map = RoomMap::new(b"7.1.4", &Geometry::Custom(Arc::new(overhead))).unwrap();
        let top = map.position(Position {
            x: 0.,
            y: 0.,
            z: 1.,
        });
        assert!(panner::point(top, 1., Layout::Seven).unwrap()[8] > 0.9999);
        let mut mirrored = nominal.clone();
        for s in &mut mirrored.speakers {
            if !s.is_lfe {
                s.azimuth = -s.azimuth;
            }
        }
        let map = RoomMap::new(b"7.1.4", &Geometry::Custom(Arc::new(mirrored))).unwrap();
        let p = map.position(Position {
            x: -0.6,
            y: 0.,
            z: 0.,
        });
        assert!((p.x - 0.6).abs() < 1e-6 && p.y.abs() < 1e-6 && p.z.abs() < 1e-6);
    }
}
