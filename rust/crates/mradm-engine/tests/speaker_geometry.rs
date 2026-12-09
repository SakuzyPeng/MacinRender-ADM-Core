//! User-supplied physical directions keep the nominal layout and the output slots.
mod common;
use common::backend::TestHost;
use common::render::*;
use mradm_engine::request::{Selection, code};
use mradm_engine::speaker_geometry::{parse, template};
use mradm_engine::stream::{Monitor, open_monitor};
use mradm_scene::layouts::{self, Geometry};

const PROFILE: &[u8] = br#"{"schema":"mradm.speaker-geometry.v1","output_layout":"7.1",
    "speakers":[{"label":"M+090","azimuth":110,"elevation":0}]}"#;

#[test]
fn geometry_templates_round_trip_every_public_speaker_layout() {
    for nominal in layouts::layouts(&Geometry::Standard)
        .iter()
        .filter(|l| l.id != "0+2+0")
    {
        let json = template(nominal.id).unwrap();
        let Geometry::Custom(layout) = parse(json.as_bytes()).unwrap() else {
            panic!()
        };
        assert_eq!(layout.id, nominal.id);
        assert_eq!(layout.speakers.len(), nominal.speakers.len());
        for (a, b) in layout.speakers.iter().zip(&nominal.speakers) {
            assert_eq!(
                (a.label, a.azimuth, a.elevation, a.is_lfe),
                (b.label, b.azimuth, b.elevation, b.is_lfe)
            );
            if a.is_lfe {
                assert_eq!(a, b);
            }
        }
    }
    assert!(template("binaural").is_err());
    let Geometry::Custom(layout) = parse(PROFILE).unwrap() else {
        panic!()
    };
    let nominal = layouts::find("wav71", &Geometry::Standard).unwrap();
    for (i, (a, b)) in layout.speakers.iter().zip(&nominal.speakers).enumerate() {
        if i == 6 {
            assert_eq!((a.label, a.azimuth, b.azimuth), ("M+090", 110., 90.));
        } else {
            assert_eq!(a, b);
        }
    }
}

#[test]
fn invalid_geometry_is_rejected_before_it_reaches_a_renderer() {
    let json = std::str::from_utf8(PROFILE).unwrap();
    let row = r#"{"label":"M+090","azimuth":110,"elevation":0}"#;
    for bad in [
        json.replace("v1", "v2"),
        json.replace("7.1", "unknown"),
        json.replace("M+090", "LFE1"),
        json.replace("M+090", "no such speaker"),
        json.replace(row, ""),
        json.replace(row, &format!("{row},{row}")),
        json.replace("110", "30"), // would coincide with the unmodified M+030
        json.replace("110", "180.001"),
        json.replace("110", "null"),
        json.replace("110", "1e400"),
        json.replace("elevation\":0", "elevation\":-91"),
        json.replace("azimuth", "distance"),
        json.replace(row, "{}"),
        json.replace("speakers", "speaker"),
        format!("{json}\0junk"),
    ] {
        assert_eq!(
            parse(bad.as_bytes()).unwrap_err().code,
            code::INVALID_ARGUMENT,
            "{bad}"
        );
    }
    assert!(parse(&vec![b' '; 1024 * 1024 + 1]).is_err());
}

#[test]
fn measured_direction_drives_ear_and_saf_in_file_and_offline_rendering() {
    // wav71 writes its side-left channel at index 6 and rear-left at 4 (EAR internally uses the opposite order).
    let dir = scratch("measured-wav71");
    let input = single_input(
        &dir,
        Single::objects(vec![polar(110., 0., [])]),
        48000,
        2048,
    );
    let scene =
        mradm_scene::import(input.to_str().unwrap().as_bytes(), Default::default()).unwrap();
    for selection in [Selection::Ear, Selection::Saf] {
        let mut r = request(&input, &dir.file("out.wav"), selection, "7.1");
        r.peak_limit = false;
        let nominal = render(r.clone()).1.sums();
        assert!(
            nominal[4] > 1. && nominal[6] > 1.,
            "{selection:?}: {nominal:?}"
        );
        r.geometry = parse(PROFILE).unwrap();
        let measured = render(r.clone()).1.sums();
        let at_side = |sums: &[f64]| {
            assert!(
                sums.len() == 8 && sums[6] > 1. && sums[6] > 0.999 * sums.iter().sum::<f64>(),
                "{selection:?}: {sums:?}"
            )
        };
        at_side(&measured);
        let opened = open_monitor(&r, false, Some(&scene), false, &TestHost);
        let Monitor::Stream { mut body, .. } = opened.result.unwrap() else {
            panic!()
        };
        let mut block = vec![0.; 8 * 1024];
        assert_eq!(body.process(&mut block, 1024).unwrap(), 1024);
        let mut sums = [0.; 8];
        for frame in block.as_chunks::<8>().0 {
            for (sum, x) in sums.iter_mut().zip(frame) {
                *sum += f64::from(x.abs());
            }
        }
        at_side(&sums);
        assert_eq!(
            open_monitor(&r, true, Some(&scene), false, &TestHost)
                .result
                .err()
                .unwrap()
                .code,
            code::UNSUPPORTED
        );
        r.output_layout = "5.1".into();
        assert_eq!(
            run(r.clone()).outcome.error.unwrap().code,
            code::INVALID_ARGUMENT
        );
        assert_eq!(
            open_monitor(&r, false, Some(&scene), false, &TestHost)
                .result
                .err()
                .unwrap()
                .code,
            code::INVALID_ARGUMENT
        );
        r.renderer = Selection::SafBinaural as u32;
        r.output_layout = "binaural".into();
        assert_eq!(run(r).outcome.error.unwrap().code, code::UNSUPPORTED);
    }
}

#[test]
fn height_overrides_preserve_nominal_labels_and_lfe() {
    let geometry = parse(include_bytes!(
        "../../../../examples/speaker-geometry-7.1.4.json"
    ))
    .unwrap();
    let dir = scratch("measured-height");
    let height = single_input(
        &dir,
        Single::objects(vec![polar(48., 42., [])]),
        48000,
        2048,
    );
    let labelled = single_input(
        &dir,
        Single::speaker("U+045", Some((45., 30.))),
        48000,
        2048,
    );
    let lfe = single_input(&dir, Single::speaker("LFE1", None), 48000, 2048);
    for selection in [Selection::Ear, Selection::Saf] {
        for (input, target) in [(&height, 8), (&labelled, 8), (&lfe, 3)] {
            let mut r = request(input, &dir.file("out.wav"), selection, "7.1.4");
            r.peak_limit = false;
            let nominal = render(r.clone()).1.samples;
            r.geometry = geometry.clone();
            let measured = render(r).1;
            let sums = measured.sums();
            assert!(
                sums[target] > 1. && sums[target] > 0.999 * sums.iter().sum::<f64>(),
                "{selection:?}: {sums:?}"
            );
            if input == &height {
                assert_ne!(nominal, measured.samples);
            } else {
                assert_eq!(nominal, measured.samples);
            }
        }
    }
}
