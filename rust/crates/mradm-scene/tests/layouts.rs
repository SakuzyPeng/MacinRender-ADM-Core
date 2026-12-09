use mradm_scene::layouts::{Geometry, layouts};
use std::fmt::Write;

fn range(out: &mut String, range: Option<[f32; 2]>) {
    match range {
        Some([min, max]) => write!(out, " {:08x}:{:08x}", min.to_bits(), max.to_bits()).unwrap(),
        None => out.push_str(" -"),
    }
}

/// The tables match, bit for bit, the C++ `render_layouts` tables they replaced. The fixture was
/// written by the C++ implementation before its deletion (PCM consistency 4.3).
#[test]
fn layouts_match_the_retired_cpp_tables() {
    let mut out = String::new();
    for (name, geometry) in [("standard", Geometry::Standard), ("apple", Geometry::Apple)] {
        for layout in layouts(&geometry).iter().filter(|l| l.id != "8.1.4.4") {
            writeln!(out, "{name} {} {}", layout.id, layout.display_name).unwrap();
            for s in &layout.speakers {
                write!(
                    out,
                    "  {} {:08x} {:08x} {}",
                    s.label,
                    s.azimuth.to_bits(),
                    s.elevation.to_bits(),
                    u8::from(s.is_lfe)
                )
                .unwrap();
                range(&mut out, s.azimuth_range);
                range(&mut out, s.elevation_range);
                out.push('\n');
            }
        }
    }
    assert_eq!(out, include_str!("layouts-v1.txt"));
}

#[test]
fn windows_roles_follow_the_output_layout_even_when_adm_labels_are_shared() {
    use mradm_scene::layouts::find;
    for (name, [front, side, back, top_front, top_back, el]) in [
        ("windows-spatial-off", [30., 100., 150., 30., 150., 60.]),
        ("windows-sonic", [30., 90., 135., 55.86, 124.14, 45.]),
        ("dolby-atmos-headphones", [26., 90., 142.5, 45., 135., 45.]),
        ("dts-headphone-x", [30., 90., 135., 45., 135., 45.]),
    ] {
        let preset = Geometry::from_preset_name(name.as_bytes()).unwrap();
        for (id, label, az, elevation) in [
            ("0+5+0", "M+110", back, 0.),
            ("2+5+0", "U-030", -top_front, el),
            ("4+5+0", "U-110", -top_back, el),
            ("wav71", "M+135", back, 0.),
            ("wav71", "M+090", side, 0.),
            ("4+5+4", "M+110", side, 0.),
            ("4+5+4", "U+070", top_front, el),
            ("9.1.6", "M-150", -back, 0.),
            ("9.1.6", "M+070", 70., 0.),
            ("9.1.6", "U-110", -110., 45.),
            ("9+10+3", "M+030", front, 0.),
            ("9+10+3", "B-045", -top_front, -el),
            ("9+10+3", "M+180", 180., 0.),
        ] {
            let s = find(id, &preset)
                .unwrap()
                .speakers
                .iter()
                .find(|s| s.label == label)
                .unwrap();
            assert_eq!(
                (s.azimuth, s.elevation),
                (az, elevation),
                "{name} {id} {label}"
            );
        }
    }
    assert_eq!(Geometry::from_preset_id(6), None);
    assert_eq!(Geometry::from_preset_name(b"dts-x-ultra"), None);
}
