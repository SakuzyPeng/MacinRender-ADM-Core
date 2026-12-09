//! Triangulate a polygonal hull face around the same barycentre in all three meshes.
//! An arbitrary diagonal of a coplanar quad can bias even a perfectly symmetric installation.
use mradm_dsp::geometry::{Vec3, add, cross, dot, hull, sub, unit};
use std::collections::BTreeMap;

pub(super) fn faces(
    nominal: &mut Vec<Vec3>,
    room: &mut Vec<Vec3>,
    actual: &mut Vec<Vec3>,
    labels: &mut Vec<&'static str>,
) -> mradm_dsp::Result<Vec<[usize; 3]>> {
    // Recover the polygon faces from the hull's outward triangles using the original
    // unit directions, before the hull routine's deterministic tie-breaking perturbation.
    let mut polygons = BTreeMap::<Vec<usize>, Vec<[usize; 3]>>::new();
    for tri in hull(nominal)? {
        let [a, b, c] = tri.map(|i| nominal[i]);
        let normal = unit(cross(sub(b, a), sub(c, a)));
        let ids = nominal
            .iter()
            .enumerate()
            .filter(|(_, p)| dot(normal, sub(**p, a)).abs() < 1e-8)
            .map(|(i, _)| i)
            .collect();
        polygons.entry(ids).or_default().push(tri);
    }
    let mut result = Vec::new();
    for (ids, triangles) in polygons {
        if triangles.len() == 1 {
            result.extend(triangles);
            continue;
        }
        let centre = nominal.len();
        for mesh in [&mut *nominal, &mut *room, &mut *actual] {
            mesh.push(unit(ids.iter().fold([0.; 3], |sum, &i| add(sum, mesh[i]))));
        }
        labels.push("facet centre");
        // Internal diagonals occur twice, in opposite directions.
        let mut edges = std::collections::BTreeSet::new();
        for [a, b, c] in triangles {
            for (i, j) in [(a, b), (b, c), (c, a)] {
                if !edges.remove(&(j, i)) {
                    edges.insert((i, j));
                }
            }
        }
        result.extend(edges.into_iter().map(|(i, j)| [i, j, centre]));
    }
    Ok(result)
}
