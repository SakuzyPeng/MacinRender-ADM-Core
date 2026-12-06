//! Independent source sends, including the early scattering stored in an anchored field.
use mradm_dsp::room::{
    control::{RoomCommand, RoomDescription},
    loading::{self, Package},
    quality::Quality,
    session::{PreparedSet, Session},
    source_levels::SourceLevels,
};
use std::sync::Arc;

fn room_package(spatial: bool, early: bool, late: bool) -> Arc<Package> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../tests/fixtures/room/synthetic/room.json"
    );
    let original = loading::load_package(path.as_bytes()).unwrap();
    let mut profile = (*original.profile).clone();
    profile.identity = format!("source-levels-{spatial}-{early}-{late}");
    if spatial {
        profile.field_anchors = vec![[2., 3., 1.], [4., 3., 1.]];
        profile.late.extend_from_within(..);
        let taps = 73;
        profile.early_scatter = vec![0.; 2 * profile.late_directions.len() * taps];
        for (i, ir) in profile.early_scatter.chunks_exact_mut(taps).enumerate() {
            ir[12 + i] = 0.25;
        }
    }
    if !early {
        profile.absorption = [[1.; 8]; 6];
        profile.early_scatter.fill(0.);
    }
    if !late {
        profile.late_energy = 0.;
    }
    Arc::new(Package::new(
        profile,
        original.root,
        original.manifest.to_vec(),
    ))
}

fn impulses(prepared: Arc<PreparedSet>, active: [bool; 2]) -> Vec<f32> {
    let mut session = Session::new(prepared, 1., true, false).unwrap();
    // Descending IDs: selectors identify sources, not their array index.
    session
        .configure(&[
            RoomDescription {
                id: 71,
                role: 1,
                position: [0.3, 0.7, 0.],
                ..Default::default()
            },
            RoomDescription {
                id: 3,
                role: 1,
                position: [-0.6, 0.25, 0.],
                ..Default::default()
            },
        ])
        .unwrap();
    let input = [1.0_f32; 1];
    let mut output = vec![0.; 2];
    session
        .process(
            1,
            active.map(|on| on.then_some(&input[..])).into_iter(),
            &[
                RoomCommand {
                    element: 0,
                    ..Default::default()
                },
                RoomCommand {
                    element: 1,
                    ..Default::default()
                },
            ],
            &[],
            &mut output,
        )
        .unwrap();
    session.end_input();
    let tail = session.info().tail_frames as usize;
    output.resize(2 * (1 + tail), 0.);
    session
        .process(tail, [None, None].into_iter(), &[], &[], &mut output[2..])
        .unwrap();
    output
}

#[test]
fn source_levels_isolate_direct_reflections_scatter_and_late_by_id() {
    for spatial in [false, true] {
        let base = room_package(spatial, true, true);
        let dry = room_package(spatial, false, false);
        let reflected = room_package(spatial, true, false);
        let reverb = room_package(spatial, false, true);
        for quality in [Quality::Exact, Quality::Realtime, Quality::Light] {
            let prepare = |p: &Package| loading::prepare(p, b"", b"", None, quality).unwrap();
            let normal = prepare(&base);
            let dry = impulses(prepare(&dry), [false, true]);
            let early = impulses(prepare(&reflected), [false, true]);
            let late = impulses(prepare(&reverb), [false, true]);
            let other = impulses(normal.clone(), [true, false]);
            for branch in [&early, &late] {
                assert!(
                    branch
                        .iter()
                        .zip(&dry)
                        .any(|(wet, d)| (wet - d).abs() > 1e-5)
                );
            }
            for (early_gain, late_gain) in [(0., 0.), (1., 0.), (0., 1.), (0.5, 1.5)] {
                let text = format!(
                    r#"[{{"id":3,"early_gain":{early_gain},"late_send_gain":{late_gain}}}]"#
                );
                let selected =
                    base.with_source_levels(SourceLevels::parse(text.as_bytes()).unwrap());
                let active = [true, true];
                let got = impulses(prepare(&selected), active);
                for (i, &v) in got.iter().enumerate() {
                    let at = |s: &[f32]| s.get(i).copied().unwrap_or(0.);
                    let direct = at(&dry);
                    let expect = at(&other)
                        + direct
                        + early_gain * (at(&early) - direct)
                        + late_gain * (at(&late) - direct);
                    assert!(
                        (v - expect).abs() < 2e-5,
                        "{quality:?} spatial={spatial} early={early_gain} late={late_gain} frame {}: {v} vs {expect}",
                        i / 2
                    );
                }
            }
        }
    }
}

#[test]
fn silent_source_controls_preserve_the_light_mix_and_its_tail_length() {
    let original = room_package(true, true, true);
    let mut profile = (*original.profile).clone();
    profile.identity = "light-source-isolation".into();
    for early in profile.early_scatter.as_chunks_mut::<73>().0 {
        early.fill(0.);
        early[20] = 1.;
    }
    for late in profile.late.chunks_exact_mut(profile.late_taps) {
        late.fill(0.);
        late[1000] = 0.25;
        late[2200] = 0.002;
    }
    let base = Arc::new(Package::new(
        profile,
        original.root.clone(),
        original.manifest.to_vec(),
    ));
    let adjusted =
        base.with_source_levels(SourceLevels::parse(br#"[{"id":3,"early_gain":0}]"#).unwrap());
    let prepare = |p: &Package| loading::prepare(p, b"", b"", None, Quality::Light).unwrap();
    let normal = prepare(&base);
    let split = prepare(&adjusted);
    assert_eq!(normal.room.late_taps, 1024);
    assert_eq!(split.room.late_taps, normal.room.late_taps);
    assert_eq!(split.preroll_frames(), normal.preroll_frames());
    assert_eq!(split.lfe.fingerprint(), normal.lfe.fingerprint());
    let reference = impulses(normal, [true, false]);
    let actual = impulses(split, [true, false]);
    assert_eq!(actual.len(), reference.len());
    for (i, (got, expected)) in actual.iter().zip(&reference).enumerate() {
        assert_eq!(got.to_bits(), expected.to_bits(), "sample {i}");
    }
}

#[test]
fn light_scatter_retains_cancelled_arrivals_beyond_the_calibrated_cut() {
    use mradm_dsp::room::partition::LongFilters;
    let original = room_package(true, true, true);
    let mut profile = (*original.profile).clone();
    profile.identity = "light-cancelled-scatter".into();
    let directions = profile.late_directions.len();
    profile.late_energy = directions as f64;
    let scatter_taps = 1001;
    profile.early_scatter = vec![0.; profile.field_inputs() * directions * scatter_taps];
    for early in profile.early_scatter.chunks_exact_mut(scatter_taps) {
        early[383] = 1.;
        early[384] = 4e-5;
        early[900] = 0.5;
        early[1000] = 0.0005;
    }
    for late in profile.late.chunks_exact_mut(profile.late_taps) {
        late.fill(0.);
        late[900] = -0.5;
    }
    let base = Arc::new(Package::new(
        profile,
        original.root.clone(),
        original.manifest.to_vec(),
    ));
    let adjusted =
        base.with_source_levels(SourceLevels::parse(br#"[{"id":3,"late_send_gain":0}]"#).unwrap());
    let set = loading::prepare(&adjusted, b"", b"", None, Quality::Light).unwrap();

    let mut expected = vec![0.; 512];
    expected[383] = 1.;
    let weight = 0.5 * (1. + libm::cos(std::f64::consts::PI / 128.));
    expected[384] = (f64::from(4e-5_f32) * weight) as f32;
    let filter = |ir: &[f32]| {
        LongFilters::with_policy(1, ir, Quality::Light.fft())
            .unwrap()
            .fingerprint()
    };
    assert_eq!(set.room.late[0].fingerprint(), filter(&expected));
    expected.resize(901, 0.);
    expected[900] = 0.5;
    assert_eq!(set.room.late[directions].fingerprint(), filter(&expected));
    assert_eq!(set.room.late_taps, expected.len());
}

#[test]
fn source_levels_validate_and_canonicalize_effective_settings() {
    for text in [
        r#"{}"#,
        r#"[{"id":1}]"#,
        r#"[{"early_gain":1}]"#,
        r#"[{"id":1,"early_gain":null}]"#,
        r#"[{"id":1,"late_send_gain":-0.1}]"#,
        r#"[{"id":1,"early_gain":2.01}]"#,
        r#"[{"id":1,"late_gain":1}]"#,
        r#"[{"id":1,"early_gain":1},{"id":1,"late_send_gain":0}]"#,
    ] {
        assert!(SourceLevels::parse(text.as_bytes()).is_err(), "{text}");
    }
    let base = room_package(false, true, true);
    let unity =
        base.with_source_levels(SourceLevels::parse(br#"[{"id":3,"early_gain":1}]"#).unwrap());
    assert!(Arc::ptr_eq(&base, &unity));
    let levels = SourceLevels::parse(br#"[{"id":18446744073709551615,"early_gain":0}]"#).unwrap();
    assert_eq!(levels.get(u64::MAX).late, 1.);
    assert_eq!(levels.get(u64::MAX).early, 0.);
}

#[test]
fn changing_only_a_source_send_transitions_the_same_room_package() {
    use mradm_dsp::room::session::Instance;
    let base = room_package(false, true, true);
    let selected =
        base.with_source_levels(SourceLevels::parse(br#"[{"id":3,"late_send_gain":0}]"#).unwrap());
    let prepare = |p: &Package| loading::prepare(p, b"", b"", None, Quality::Light).unwrap();
    let adjusted = prepare(&selected);
    assert!(Arc::ptr_eq(&adjusted, &prepare(&selected)));
    let mut session = Session::new(prepare(&base), 1., true, false).unwrap();
    let retired = session
        .queue_room(Box::new(Instance::new(adjusted, 0).unwrap()), 1)
        .unwrap();
    assert!(retired.iter().all(Option::is_none));
    assert_ne!(session.info().applied_request, 1);
}
