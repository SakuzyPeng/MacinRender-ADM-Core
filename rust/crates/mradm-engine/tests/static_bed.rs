//! Independent slot and PCM checks for the Windows 8.1.4.4 bed.
mod common;
use common::render::*;
use mradm_engine::request::Selection;
use mradm_scene::layouts::{self, Geometry};
use mradm_testkit::adm::{cartesian, cartesian_position, objects_block, x, y, z};

const ID: &str = "8.1.4.4";
// AudioObjectType bits 1 through 17, in order. Excludes Dynamic and stereo aliases.
const LABELS: [&str; 17] = [
    "M+030", "M-030", "M+000", "LFE1", "M+090", "M-090", "M+135", "M-135", "U+045", "U-045",
    "U+135", "U-135", "B+045", "B-045", "B+135", "B-135", "M+180",
];

#[test]
fn all_seventeen_speaker_feeds_survive_adm_wave_output_in_declared_order() {
    let dir = scratch("static-bed-channels");
    let nominal = layouts::find(ID, &Geometry::Standard).unwrap();
    assert_eq!(
        nominal.speakers.iter().map(|s| s.label).collect::<Vec<_>>(),
        LABELS
    );
    for (slot, (s, label)) in nominal.speakers.iter().zip(LABELS).enumerate() {
        let path = single_input(
            &dir,
            Single::speaker(label, Some((s.azimuth, s.elevation))),
            48000,
            1024,
        );
        for backend in [Selection::Ear, Selection::Saf] {
            let r = request(&path, &dir.file("out.wav"), backend, ID);
            let (_, audio) = render(r);
            let sums = audio.sums();
            assert_eq!(sums.len(), 17);
            assert!(
                sums[slot] > 1. && sums[slot] > 0.999 * sums.iter().sum::<f64>(),
                "{backend:?} {label} {sums:?}"
            );
        }
    }
}

#[test]
fn objects_can_reach_every_floor_corner_and_back_centre() {
    use mradm_dsp::triple_balance::{Layout, Position, d_mode, panner};
    let dir = scratch("static-bed-objects");
    let nominal = layouts::find(ID, &Geometry::Standard).unwrap();
    for (slot, speaker) in nominal
        .speakers
        .iter()
        .enumerate()
        .filter(|(_, s)| !s.is_lfe)
    {
        let tb = panner::BED_8144
            .nodes
            .iter()
            .find(|n| n.channel == slot)
            .unwrap()
            .position;
        for mode in [0, 1] {
            let gains = if mode == 0 {
                panner::point(tb, 1., Layout::Bed8144)
            } else {
                d_mode::gains_for_layout(tb, 0., Layout::Bed8144)
            }
            .unwrap();
            assert!(
                gains[slot] > 0.9999 && gains[3] == 0.,
                "mode {mode} slot {slot}: {gains:?}"
            );
        }
        if slot < 12 {
            continue;
        }
        for (backend, mode) in [
            (Selection::Ear, 0),
            (Selection::Saf, 0),
            (Selection::TripleBalance, 0),
            (Selection::TripleBalance, 1),
        ] {
            let block = if backend == Selection::TripleBalance {
                let Position {
                    x: px,
                    y: py,
                    z: pz,
                } = tb;
                objects_block([cartesian(true), cartesian_position([x(px), y(py), z(pz)])])
            } else {
                polar(speaker.azimuth, speaker.elevation, [])
            };
            let path = single_input(&dir, Single::objects(vec![block]), 48000, 4096);
            let mut r = request(&path, &dir.file("out.wav"), backend, ID);
            r.triple_balance_mode = mode;
            r.capture_semantic_report = backend == Selection::TripleBalance && mode == 0;
            let (run, audio) = render(r);
            if backend == Selection::TripleBalance && mode == 0 {
                let report =
                    mradm_json::parse(run.outcome.semantic_report.unwrap().as_bytes()).unwrap();
                let effective = report.as_object().unwrap()["renderer_effective"]
                    .as_object()
                    .unwrap();
                let object = effective["objects"].as_array().unwrap()[0]
                    .as_object()
                    .unwrap();
                let track = object["tracks"].as_array().unwrap()[0].as_object().unwrap();
                let event = track["events"].as_array().unwrap()[0].as_object().unwrap();
                for key in ["target_geometry_raw_gains", "target_mix_spread_gains"] {
                    assert_eq!(event[key].as_array().unwrap().len(), LABELS.len(), "{key}");
                }
            }
            let sums = audio.sums();
            assert!(
                sums[slot] > 1. && sums[slot] > 0.999 * sums.iter().sum::<f64>(),
                "{backend:?}/{mode} slot {slot}: {sums:?}"
            );
        }
    }
}

#[test]
fn file_streams_and_size_kernels_keep_the_full_static_bed() {
    use common::backend::TestHost;
    use mradm_dsp::triple_balance::{Layout, Position, d_mode, panner};
    use mradm_engine::stream::{Monitor, open_monitor};
    let dir = scratch("static-bed-stream");
    for backend in [Selection::Ear, Selection::Saf, Selection::TripleBalance] {
        let node = panner::BED_8144
            .nodes
            .iter()
            .find(|s| s.channel == 15)
            .unwrap()
            .position;
        let block = if backend == Selection::TripleBalance {
            objects_block([
                cartesian(true),
                cartesian_position([x(node.x), y(node.y), z(node.z)]),
            ])
        } else {
            polar(-135., -30., [])
        };
        let input = single_input(&dir, Single::objects(vec![block]), 48000, 4096);
        let scene =
            mradm_scene::import(input.to_str().unwrap().as_bytes(), Default::default()).unwrap();
        let r = request(&input, &dir.file("out.wav"), backend, ID);
        let Monitor::Stream { mut body, info, .. } =
            open_monitor(&r, false, Some(&scene), false, &TestHost)
                .result
                .unwrap()
        else {
            panic!()
        };
        assert_eq!(info.outputs, 17);
        let mut buf = vec![0.; 17 * 1024];
        assert_eq!(body.process(&mut buf, 1024).unwrap(), 1024);
        let last = &buf[buf.len() - 17..];
        assert!(
            last[15] > 0.1
                && last
                    .iter()
                    .enumerate()
                    .all(|(i, x)| i == 15 || x.abs() < 1e-5),
            "{backend:?}: {last:?}"
        );
    }
    for size in [0., 0.1, 0.5, 1.] {
        let p = Position {
            x: -0.42,
            y: -0.64,
            z: -0.8,
        };
        for g in [
            panner::BED_8144.gains(p, size).unwrap(),
            d_mode::gains_for_layout(p, size, Layout::Bed8144).unwrap(),
        ] {
            assert!((g.iter().map(|v| v * v).sum::<f32>() - 1.).abs() < 2e-5);
            assert!(g[3] == 0. && g[17..].iter().all(|v| *v == 0.) && g[14] > 0.);
        }
    }
}

#[test]
fn discovery_reports_only_supported_8144_delivery_paths() {
    use mradm_engine::{catalog::Platform, tables};
    use mradm_json::Value;
    let p = Platform::default();
    let matrix = mradm_json::parse(tables::support_matrix_json(&p).as_bytes()).unwrap();
    let rows = matrix.as_object().unwrap()["entries"].as_array().unwrap();
    for backend in ["ear", "saf", "triple-balance"] {
        let matches: Vec<_> = rows
            .iter()
            .filter_map(Value::as_object)
            .filter(|r| r["layout"].as_str() == Some(ID) && r["renderer"].as_str() == Some(backend))
            .collect();
        assert_eq!(matches.len(), 8);
        for r in matches {
            let target = r["target"].as_str().unwrap();
            assert_eq!(
                r["supported"].as_bool(),
                Some(matches!(target, "wav" | "caf" | "opus_mka")),
                "{backend} {target}"
            );
            assert_eq!(r["channels"].as_f64(), Some(17.));
        }
    }
    let input = mradm_scene::input::find_input_layout(ID).unwrap();
    assert_eq!(input.wave_channel_mask, 0);
    assert_eq!(
        input
            .channels
            .iter()
            .map(|c| c.speaker_label)
            .collect::<Vec<_>>(),
        LABELS
    );
}

#[test]
fn vbap_static_bed_poles_deliver_unit_power_to_the_physical_layer() {
    let dir = scratch("static-bed-poles");
    for (el, layer) in [(90., 8..12), (-90., 12..16), (80., 8..12), (-80., 12..16)] {
        let input = single_input(&dir, Single::objects(vec![polar(0., el, [])]), 48000, 4096);
        for name in ["standard", "windows-sonic", "windows-spatial-off"] {
            let mut r = request(&input, &dir.file("out.wav"), Selection::Saf, ID);
            r.geometry = Geometry::from_preset_name(name.as_bytes()).unwrap();
            let audio = render(r).1;
            let frame = audio.samples.last_chunk::<17>().unwrap();
            let power: f32 = frame[layer.clone()].iter().map(|x| x * x).sum();
            assert!((power - 0.25).abs() < 1e-5, "{el} {name}: {frame:?}");
        }
    }
}
