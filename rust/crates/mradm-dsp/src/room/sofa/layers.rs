//! Map SOFA measurement rows to the common, listener-relative direction grid.
use super::{DataObject, Error, Result, Vec3, attribute, invalid};
use crate::room::collection::MAX_LAYERS;
use std::collections::BTreeMap;

pub(super) struct Measurements {
    pub radius: f64,
    pub rows: Vec<usize>,
}

pub(super) struct Grid {
    pub layers: Vec<Measurements>,
    pub reference: usize,
    pub directions: Vec<Vec3>,
}

fn same_radius(measured: f64, nominal: f64) -> bool {
    (measured - nominal).abs() <= 1e-6 + 1e-5 * nominal
}

fn split(points: &[(f64, Vec3)]) -> Result<Vec<Measurements>> {
    let mut layers: Vec<Measurements> = Vec::new();
    for (row, &(radius, _)) in points.iter().enumerate() {
        if let Some(layer) = layers.iter_mut().find(|l| same_radius(radius, l.radius)) {
            layer.rows.push(row);
        } else {
            if layers.len() == MAX_LAYERS {
                return Err(Error::Unsupported("房间 SOFA 最多支持 64 个距离层"));
            }
            layers.push(Measurements {
                radius,
                rows: vec![row],
            });
        }
    }
    layers.sort_by(|a, b| a.radius.total_cmp(&b.radius));
    let count = layers.first().map_or(0, |l| l.rows.len());
    if count < 4 || layers.iter().any(|l| l.rows.len() != count) {
        return Err(invalid("SOFA 各距离层必须覆盖相同的完整方向网格"));
    }
    Ok(layers)
}

fn reference_layer(layers: &[Measurements], requested: Option<&str>) -> Result<usize> {
    let explicit = requested.is_some();
    let radius = requested
        .unwrap_or("1.5")
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|r| r.is_finite() && *r > 0.)
        .ok_or(invalid("SOFA 参考半径无效"))?;
    let mut matches = layers
        .iter()
        .enumerate()
        .filter(|(_, l)| same_radius(l.radius, radius));
    match (matches.next(), matches.next()) {
        (Some((index, _)), None) => Ok(index),
        (None, None) if !explicit => Ok(layers.len() - 1),
        _ => Err(invalid("SOFA 参考半径必须唯一匹配一个距离层")),
    }
}

// The source order may be direction-major, radius-major, or arbitrary.
// Resolve a bijection to the reference grid, including float32 coordinate noise.
fn align(layers: &mut [Measurements], directions: &[Vec3], points: &[(f64, Vec3)]) -> Result<()> {
    const EPS: f64 = 1e-6;
    let key = |v: Vec3| v.map(|x| libm::floor(x / EPS) as i32);
    let mismatch = invalid("SOFA 距离层方向重复或与参考网格不一致");
    let mut grid = BTreeMap::new();
    for (i, &direction) in directions.iter().enumerate() {
        if grid.insert(key(direction), i).is_some() {
            return Err(mismatch);
        }
    }
    for layer in layers {
        let mut rows = vec![usize::MAX; directions.len()];
        for &row in &layer.rows {
            let direction = points[row].1;
            let [x, y, z] = key(direction);
            let mut matched = None;
            for dx in -1..=1 {
                for dy in -1..=1 {
                    for dz in -1..=1 {
                        if let Some(&i) = grid.get(&[x + dx, y + dy, z + dz])
                            && (0..3).all(|a| (directions[i][a] - direction[a]).abs() <= EPS)
                        {
                            if matched.is_some() {
                                return Err(mismatch);
                            }
                            matched = Some(i);
                        }
                    }
                }
            }
            let Some(i) = matched else {
                return Err(mismatch);
            };
            if rows[i] != usize::MAX {
                return Err(mismatch);
            }
            rows[i] = row;
        }
        layer.rows = rows;
    }
    Ok(())
}

pub(super) fn grid(root: &DataObject, points: &[(f64, Vec3)]) -> Result<Grid> {
    let mut layers = split(points)?;
    let reference = if layers.len() == 1 {
        0
    } else {
        if let Some(value) = attribute(root, "MRADMMeasurementsPerDistance")
            && value.trim().parse::<usize>().ok() != Some(layers[0].rows.len())
        {
            return Err(invalid("SOFA 声明的每层测量数与位置不一致"));
        }
        if let Some(value) = attribute(root, "MRADMDistanceRadiiMetres") {
            let radii = serde_json::from_str::<Vec<f64>>(value)
                .ok()
                .filter(|v| v.len() == layers.len() && v.windows(2).all(|p| p[0] < p[1]))
                .ok_or(invalid("SOFA 距离层声明无效"))?;
            for (layer, radius) in layers.iter_mut().zip(radii) {
                if radius <= 1e-6
                    || layer
                        .rows
                        .iter()
                        .any(|&row| !same_radius(points[row].0, radius))
                {
                    return Err(invalid("SOFA 声明的距离层与位置不一致"));
                }
                layer.radius = radius;
            }
        }
        reference_layer(&layers, attribute(root, "MRADMReferenceRadiusMetres"))?
    };
    let directions: Vec<_> = layers[reference]
        .rows
        .iter()
        .map(|&i| points[i].1)
        .collect();
    if layers.len() > 1 {
        align(&mut layers, &directions, points)?;
    } else {
        let mut unique = std::collections::BTreeSet::new();
        if directions
            .iter()
            .any(|p| !unique.insert(p.map(|v| libm::round(v * 1e11) as i64)))
        {
            return Err(invalid("SOFA 存在重复方向"));
        }
    }
    Ok(Grid {
        layers,
        reference,
        directions,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn points(radii: &[f64]) -> Vec<(f64, Vec3)> {
        let axes = [
            [1., 0., 0.],
            [-1., 0., 0.],
            [0., 1., 0.],
            [0., -1., 0.],
            [0., 0., 1.],
            [0., 0., -1.],
        ];
        radii.iter().flat_map(|&r| axes.map(|p| (r, p))).collect()
    }

    #[test]
    fn ordinary_sofa_uses_the_bank_reference_or_farthest_and_checks_declarations() {
        let file = sofar::hdf::parse_with_children(include_bytes!(
            "../../../../../../tests/fixtures/sofa/simple.sofa"
        ))
        .unwrap();
        let mut root = file.root;
        let input = points(&[1.6, 0.2, 1.5]);
        let g = grid(&root, &input).unwrap();
        assert_eq!(g.reference, 1);
        assert_eq!(g.layers[1].radius, 1.5);
        assert_eq!(grid(&root, &points(&[0.5, 0.3])).unwrap().reference, 1);
        root.parsed_attributes.push(sofar::hdf::Attribute {
            name: "MRADMReferenceRadiusMetres".into(),
            value: Some("0.2".into()),
        });
        assert_eq!(grid(&root, &input).unwrap().reference, 0);
        for (name, value) in [
            ("MRADMReferenceRadiusMetres", "0.4"),
            ("MRADMReferenceRadiusMetres", "NaN"),
            ("MRADMDistanceRadiiMetres", "[0.2, 1.5, 1.7]"),
            ("MRADMMeasurementsPerDistance", "5"),
        ] {
            let attr = root.parsed_attributes.last_mut().unwrap();
            attr.name = name.into();
            attr.value = Some(value.into());
            assert!(grid(&root, &input).is_err(), "{name}={value}");
        }
    }

    #[test]
    fn layers_must_be_complete_and_unambiguous() {
        let root = sofar::hdf::parse_with_children(include_bytes!(
            "../../../../../../tests/fixtures/sofa/simple.sofa"
        ))
        .unwrap()
        .root;
        let mut input = points(&[0.2, 1.5]);
        input[0].0 += 1e-8;
        input[0].1[1] -= 1e-8;
        assert!(grid(&root, &input).is_ok());
        input[0].1 = [0.8, 0.6, 0.];
        assert!(grid(&root, &input).is_err());
        input[0] = input[1];
        assert!(grid(&root, &input).is_err());
        assert!(grid(&root, &input[1..]).is_err());
        let radii: Vec<_> = (1..=65).map(f64::from).collect();
        assert!(grid(&root, &points(&radii)).is_err());
    }
}
