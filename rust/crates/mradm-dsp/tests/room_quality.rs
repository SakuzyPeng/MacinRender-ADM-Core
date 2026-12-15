use mradm_dsp::{
    geometry,
    room::{
        BLOCK,
        control::{RoomCommand, RoomDescription, State},
        prepared::PreparedRoom,
        quality::Quality,
        screen::{RoomScreenGeometry, RoomScreens},
        session::{Instance, PreparedSet, Session},
    },
};
use std::sync::Arc;
#[path = "common/room_fixture.rs"]
mod common;

fn other(base: &Arc<PreparedSet>) -> Arc<PreparedSet> {
    let mut profile = (*base.room.profile).clone();
    profile.identity.push_str("-quality-switch");
    profile.absorption = [[0.9; 8]; 6];
    Arc::new(
        PreparedSet::new(Arc::new(
            PreparedRoom::with_quality(
                Arc::new(profile),
                base.room.hrir.clone(),
                base.room.quality,
            )
            .unwrap(),
        ))
        .unwrap(),
    )
}
fn around(angle: f32) -> [f32; 3] {
    let v = geometry::portable_direction(angle, 9.);
    [
        (-v[1] * 1.4) as f32,
        (v[0] * 1.4) as f32,
        (v[2] * 1.4) as f32,
    ]
}
fn bits(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.to_bits() == b.to_bits())
}

#[test]
fn reflection_pose_budget_preserves_direct_sound_and_bypasses_on_jumps_and_deadlines() {
    use mradm_dsp::room::{geometry as room_geometry, prepared::ResponseWork, signal::Emitter};
    let prepared = common::fixture_with_quality(Quality::Realtime);
    let room = &prepared.room;
    let position =
        room_geometry::position(&room.profile, [0., 1.4, 0.], 1.5, [1., 0., 0.]).unwrap();
    let sources = [room_geometry::WeightedPosition {
        position,
        weight: 1.,
    }];
    let mut candidate = Emitter::new(room.clone(), position).unwrap();
    let mut direct_reference = Emitter::new(room.clone(), position).unwrap();
    let mut early_reference = Emitter::new(room.clone(), position).unwrap();
    let mut work = ResponseWork::new(room).unwrap();
    let mut direct_work = ResponseWork::new(room).unwrap();
    let mut early_work = ResponseWork::new(room).unwrap();
    let limit = room.quality.reflection_pose_degrees() as f32;
    assert!(limit > 0.);
    let poses = [
        0.,
        0.4 * limit,
        0.8 * limit,
        1.4 * limit,
        1.6 * limit,
        1.8 * limit,
        -40.,
        -40. + 0.4 * limit,
        -40. + 0.8 * limit,
    ];
    let held = [
        0.,
        0.,
        0.,
        1.4 * limit,
        1.4 * limit,
        1.8 * limit,
        -40.,
        -40.,
        -40.,
    ];
    for (step, (&pose, &held)) in poses.iter().zip(&held).enumerate() {
        candidate
            .update_sources_with_pose_budget(
                position,
                &sources,
                [pose, 7., -3.],
                false,
                true,
                false,
                step != 5,
                &mut work,
            )
            .unwrap();
        direct_reference
            .update(position, [pose, 7., -3.], &mut direct_work)
            .unwrap();
        early_reference
            .update(position, [held, 7., -3.], &mut early_work)
            .unwrap();
        let input: Vec<_> = (0..BLOCK)
            .map(|i| ((i * 31 + step * 17) % 127) as f32 / 4096.)
            .collect();
        let render = |emitter: &mut Emitter| {
            let mut direct = [0.; 2 * BLOCK];
            let mut early = [0.; 2 * BLOCK];
            let mut send = [0.; BLOCK];
            emitter
                .process(&input, &[1.; BLOCK], &mut direct, &mut early, &mut send)
                .unwrap();
            (direct, early, send)
        };
        let actual = render(&mut candidate);
        let precise = render(&mut direct_reference);
        let expected_early = render(&mut early_reference);
        assert!(bits(&actual.0, &precise.0), "direct changed at {step}");
        assert!(
            bits(&actual.1, &expected_early.1),
            "reflection target differs at {step}"
        );
        assert!(
            bits(&actual.2, &precise.2),
            "head pose changed the late send at {step}"
        );
    }
}

#[test]
fn small_head_motion_is_independent_of_packetization_and_finite_preroll() {
    let prepared = common::fixture_with_quality(Quality::Realtime);
    let descriptions: Vec<_> = (1..=8)
        .map(|id| RoomDescription {
            id,
            position: around(id as f32 * 40.),
            ..Default::default()
        })
        .collect();
    let goal = (prepared.preroll_frames().div_ceil(2048) + 2) * 2048;
    let end = goal + 4096;
    let pcm: Vec<_> = (0..end)
        .map(|i| ((i * 31 % 127) as f32 - 63.) / 512.)
        .collect();
    let pose_at = |sample: usize| {
        let step = if sample < 17 {
            0
        } else {
            1 + (sample - 17) / 173
        } as f32;
        [
            ((179.85 + step * 0.08 + 180.) % 360.) - 180.,
            20. + step * 0.02,
            -9. + step * 0.03,
        ]
    };
    let render = |begin: usize, chunks: &[usize]| {
        let mut session = Session::new(prepared.clone(), 1.5, true, true).unwrap();
        session.configure(&descriptions).unwrap();
        session.reset(begin as u64).unwrap();
        let mut at = begin;
        let mut sequence = 0;
        let mut result = Vec::new();
        let mut output = vec![0.; 8192];
        while at < end {
            if at == begin || (at >= 17 && (at - 17).is_multiple_of(173)) {
                session.set_pose(pose_at(at)).unwrap();
            }
            let next_pose = if at < 17 {
                17
            } else {
                17 + ((at - 17) / 173 + 1) * 173
            };
            let count = chunks[sequence % chunks.len()]
                .min(next_pose - at)
                .min(end - at);
            session
                .process(
                    count,
                    (0..descriptions.len()).map(|_| Some(&pcm[at..at + count])),
                    &[],
                    &[],
                    &mut output[..2 * count],
                )
                .unwrap();
            result.extend_from_slice(&output[..2 * count]);
            at += count;
            sequence += 1;
        }
        result
    };
    let full = render(0, &[4096]);
    assert!(bits(&full, &render(0, &[1, 71, 243, 19, 1024])));
    let begin = (goal - prepared.preroll_frames()) / 2048 * 2048;
    assert!(begin > 0);
    assert!(bits(
        &full[2 * goal..],
        &render(begin, &[71, 256, 1024])[2 * (goal - begin)..]
    ));
}

#[test]
fn small_pose_steps_keep_the_reference_geometry_catch_up() {
    use mradm_dsp::room::{geometry as room_geometry, prepared::ResponseWork, signal::Emitter};
    let prepared = common::fixture_with_quality(Quality::Realtime);
    let room = &prepared.room;
    let position = |step: usize| {
        room_geometry::position(
            &room.profile,
            [step as f32 * 0.015, 1.4, 0.],
            1.5,
            [1., 0., 0.],
        )
        .unwrap()
    };
    let mut reference = Emitter::new(room.clone(), position(0)).unwrap();
    let mut candidate = Emitter::new(room.clone(), position(0)).unwrap();
    let mut old_work = ResponseWork::new(room).unwrap();
    let mut work = ResponseWork::new(room).unwrap();
    for step in 0..24 {
        let p = position(step);
        let sources = [room_geometry::WeightedPosition {
            position: p,
            weight: 1.,
        }];
        let pose = [
            (step / 2) as f32 * room.quality.reflection_pose_degrees() as f32 * 0.2,
            7.,
            -3.,
        ];
        reference
            .update_sources(p, &sources, pose, false, true, true, &mut old_work)
            .unwrap();
        candidate
            .update_sources_with_pose_budget(p, &sources, pose, false, true, true, true, &mut work)
            .unwrap();
        let input: Vec<_> = (0..BLOCK)
            .map(|i| ((i + step * BLOCK) % 179) as f32 / 4096.)
            .collect();
        let render = |emitter: &mut Emitter| {
            let mut direct = [0.; 2 * BLOCK];
            let mut early = [0.; 2 * BLOCK];
            let mut send = [0.; BLOCK];
            emitter
                .process(&input, &[1.; BLOCK], &mut direct, &mut early, &mut send)
                .unwrap();
            (direct, early, send)
        };
        let a = render(&mut reference);
        let b = render(&mut candidate);
        assert!(
            bits(&a.0, &b.0) && bits(&a.1, &b.1) && bits(&a.2, &b.2),
            "step {step}"
        );
    }
}

#[test]
fn branch_updates_clear_previous_buckets_and_match_full_responses() {
    use mradm_dsp::room::{geometry as room_geometry, prepared::ResponseWork};
    for quality in [Quality::Exact, Quality::Realtime] {
        let prepared = common::fixture_with_quality(quality);
        let room = &prepared.room;
        let mut selected = ResponseWork::new(room).unwrap();
        let mut full = ResponseWork::new(room).unwrap();
        for step in 0..48 {
            let rotation = room_geometry::Rotation::new([step as f32 * 7., -13., 2.]).unwrap();
            let position = |radius: f32, angle: f32| {
                let d = geometry::portable_direction(angle, 9.);
                room_geometry::position(
                    &room.profile,
                    [
                        (-d[1] as f32) * radius,
                        (d[0] as f32) * radius,
                        (d[2] as f32) * radius,
                    ],
                    1.5,
                    [1., 0., 0.],
                )
                .unwrap()
            };
            // Alternate sparse delay buckets, full silence, and multi-point
            // extent-like inputs, then revisit both branch caches independently.
            let sources = [
                room_geometry::WeightedPosition {
                    position: position([0.25, 3.0, 0.8, 1.9][step % 4], step as f32 * 31.),
                    weight: if step % 7 == 0 { 0. } else { 0.7 },
                },
                room_geometry::WeightedPosition {
                    position: position(1.2, step as f32 * 31. + 20.),
                    weight: 0.3,
                },
            ];
            let sources = &sources[..if step % 3 == 0 { 2 } else { 1 }];
            full.build_many(room, sources, &rotation).unwrap();
            let (direct, early) =
                [(true, true), (true, false), (false, true), (false, false)][step % 4];
            selected
                .build_branches(room, sources, &rotation, direct, early)
                .unwrap();
            for (branch, enabled) in [direct, early].into_iter().enumerate() {
                let range = branch * 2 * room.short_taps..(branch + 1) * 2 * room.short_taps;
                if enabled {
                    assert!(
                        bits(&selected.impulse[range.clone()], &full.impulse[range]),
                        "{quality:?}: branch {branch}, step {step}"
                    );
                } else {
                    assert!(selected.impulse[range].iter().all(|v| v.to_bits() == 0));
                }
            }
            assert_eq!(
                selected.direct_support,
                if direct { full.direct_support } else { 1 }
            );
            assert_eq!(
                selected.early_support,
                if early { full.early_support } else { 1 }
            );
        }
    }
}

#[test]
fn quality_is_fixed_and_incompatible_prepared_banks_are_rejected() {
    let exact = common::fixture();
    let fast = common::fixture_with_quality(Quality::Realtime);
    let light = common::fixture_with_quality(Quality::Light);
    assert_eq!(Quality::try_from(2).unwrap(), Quality::Light);
    assert_eq!("light".parse::<Quality>().unwrap(), Quality::Light);
    assert!(Quality::try_from(3).is_err());
    assert!("unknown".parse::<Quality>().is_err());
    assert!(
        PreparedRoom::with_quality(
            exact.room.profile.clone(),
            exact.room.hrir.clone(),
            Quality::Realtime
        )
        .is_err()
    );
    assert!(
        PreparedRoom::with_quality(
            exact.room.profile.clone(),
            exact.room.hrir.clone(),
            Quality::Light
        )
        .is_err()
    );
    assert!(PreparedRoom::new(fast.room.profile.clone(), fast.room.hrir.clone()).is_err());
    // Both use native FFTs, and the short fixture even has the same FFT size.
    for (target, bank) in [
        (&light.room, &fast.room.hrir),
        (&fast.room, &light.room.hrir),
    ] {
        assert!(
            PreparedRoom::with_quality(target.profile.clone(), bank.clone(), target.quality)
                .is_err()
        );
    }
    let mut session = Session::new(exact, 1.5, true, false).unwrap();
    assert!(
        session
            .queue_room(Box::new(Instance::new(fast.clone(), 0).unwrap()), 1)
            .is_err()
    );
    assert!(
        session
            .queue_room(Box::new(Instance::new(light.clone(), 0).unwrap()), 2)
            .is_err()
    );
    let mut fast_session = Session::new(fast, 1.5, true, false).unwrap();
    assert!(
        fast_session
            .queue_room(Box::new(Instance::new(light, 0).unwrap()), 1)
            .is_err()
    );
}

#[test]
fn realtime_ramps_switches_and_tail_are_independent_of_packetization() {
    let prepared = common::fixture_with_quality(Quality::Realtime);
    let next = other(&prepared);
    let descriptions: Vec<_> = (0..8)
        .map(|i| RoomDescription {
            id: i + 1,
            position: around(i as f32 * 45.),
            ..Default::default()
        })
        .collect();
    let initial: Vec<_> = descriptions
        .iter()
        .enumerate()
        .map(|(i, d)| RoomCommand {
            element: i as u32,
            state: State {
                position: d.position,
                head_locked: u32::from(i == 1),
                ..Default::default()
            },
            ..Default::default()
        })
        .collect();
    let total = 18_517;
    let mut events = Vec::new();
    for block in 0..(total / 512) {
        for (source, command) in initial.iter().enumerate().take(8) {
            events.push((
                block * 512 + (source * 131 + 17) % 512,
                RoomCommand {
                    element: source as u32,
                    changed: 4,
                    duration: 512,
                    state: State {
                        position: around(source as f32 * 45. + block as f32 * 3.),
                        ..command.state
                    },
                    ..Default::default()
                },
            ));
        }
    }
    events.sort_by_key(|v| v.0);
    let render = |chunks: &[usize]| {
        let mut session = Session::new(prepared.clone(), 1.5, true, true).unwrap();
        session.configure(&descriptions).unwrap();
        let mut candidate = Some(Box::new(Instance::new(next.clone(), 8).unwrap()));
        let mut output = Vec::new();
        let mut at = 0;
        let mut sequence = 0;
        while at < total {
            if at == 2049 {
                session.queue_room(candidate.take().unwrap(), 1).unwrap();
            }
            if at % 512 == 0 {
                // Small head steps exercise the reflection budget through the off-block switch and EOS.
                session.set_pose([at as f32 * 0.0002, 7., -3.]).unwrap();
            }
            let boundary = [2049, total, (at / 512 + 1) * 512]
                .into_iter()
                .filter(|v| *v > at)
                .min()
                .unwrap();
            let count = chunks[sequence % chunks.len()].min(boundary - at);
            sequence += 1;
            let input: Vec<_> = (at..at + count)
                .map(|i| ((i * 37 % 193) as f32 - 96.) / 384.)
                .collect();
            let commands: Vec<_> = events
                .iter()
                .filter(|(n, _)| (at..at + count).contains(n))
                .map(|(n, c)| RoomCommand {
                    offset: (n - at) as u32,
                    ..*c
                })
                .collect();
            let mut block = vec![0.; count * 2];
            session
                .process(
                    count,
                    (0..8).map(|_| Some(input.as_slice())),
                    if at == 0 { &initial } else { &[] },
                    &commands,
                    &mut block,
                )
                .unwrap();
            output.extend(block);
            at += count;
            drop(session.take_retired());
        }
        session.end_input();
        let mut tail = session.info().tail_frames as usize;
        while tail != 0 {
            let count = tail.min(chunks[sequence % chunks.len()]);
            sequence += 1;
            let mut block = vec![0.; count * 2];
            session
                .process(count, [None; 8].into_iter(), &[], &[], &mut block)
                .unwrap();
            output.extend(block);
            tail -= count;
            drop(session.take_retired());
        }
        assert_eq!(session.info().applied_request, 1);
        output
    };
    let a = render(&[512]);
    let b = render(&[1, 173, 733, 4096, 19, 257]);
    assert!(bits(&a, &b));
    assert!(a.iter().any(|v| v.abs() > 1e-5));
}

#[test]
fn hard_geometry_events_bypass_the_grid_while_another_field_is_ramping() {
    let prepared = common::fixture_with_quality(Quality::Realtime);
    let description = RoomDescription {
        id: 7,
        position: [0., 1., 0.],
        screens: RoomScreens {
            enabled: 1,
            reproduction: RoomScreenGeometry {
                width: 90.,
                ..Default::default()
            },
            ..Default::default()
        },
        ..Default::default()
    };
    let render = |dummy_ramp: bool| {
        let mut session = Session::new(prepared.clone(), 1.5, true, true).unwrap();
        session.configure(&[description]).unwrap();
        let initial = State {
            position: [-0.5, 0.9, 0.1],
            ..Default::default()
        };
        let mut events = vec![
            RoomCommand {
                offset: 173,
                changed: 4,
                state: State {
                    position: [0.7, 0.9, 0.1],
                    ..initial
                },
                ..Default::default()
            },
            RoomCommand {
                offset: 701,
                changed: 128,
                state: State {
                    position: [0.7, 0.9, 0.1],
                    screen_reference: 1,
                    ..initial
                },
                ..Default::default()
            },
            RoomCommand {
                offset: 1091,
                cleared: 4,
                duration: 397,
                state: initial,
                ..Default::default()
            },
            RoomCommand {
                offset: 2113,
                changed: 256,
                state: State {
                    head_locked: 1,
                    ..initial
                },
                ..Default::default()
            },
        ];
        if dummy_ramp {
            events.push(RoomCommand {
                changed: 8,
                duration: 5000,
                state: initial,
                ..Default::default()
            });
        }
        events.sort_by_key(|c| c.offset);
        let input: Vec<_> = (0..8192)
            .map(|i| ((i * 53 % 211) as f32 - 105.) / 512.)
            .collect();
        let mut output = vec![0.; input.len() * 2];
        session
            .process(
                input.len(),
                [Some(input.as_slice())].into_iter(),
                &[RoomCommand {
                    state: initial,
                    ..Default::default()
                }],
                &events,
                &mut output,
            )
            .unwrap();
        output
    };
    assert!(bits(&render(false), &render(true)));
}

#[test]
fn realtime_preroll_reproduces_continuous_ramps_on_each_source_phase() {
    let prepared = common::fixture_with_quality(Quality::Realtime);
    for id in 1..=8 {
        let mut full = Session::new(prepared.clone(), 1.5, true, true).unwrap();
        let mut seek = Session::new(prepared.clone(), 1.5, true, true).unwrap();
        let d = RoomDescription {
            id,
            position: [0., 1., 0.],
            ..Default::default()
        };
        full.configure(&[d]).unwrap();
        seek.configure(&[d]).unwrap();
        let command = RoomCommand {
            changed: 4,
            duration: 16000,
            state: State {
                position: [-0.7, 0.8, 0.2],
                ..Default::default()
            },
            ..Default::default()
        };
        let goal = 12000usize;
        let begin = (goal - prepared.preroll_frames()) / 2048 * 2048;
        assert!(begin > 0);
        seek.reset(begin as u64).unwrap();
        seek.prime(&command, 0).unwrap();
        let input: Vec<_> = (0..15000)
            .map(|i| ((i * 31 % 127) as f32 - 63.) / 256.)
            .collect();
        let mut a = vec![0.; input.len() * 2];
        let mut b = vec![0.; (input.len() - begin) * 2];
        full.process(
            input.len(),
            [Some(input.as_slice())].into_iter(),
            &[],
            &[command],
            &mut a,
        )
        .unwrap();
        seek.process(
            input.len() - begin,
            [Some(&input[begin..])].into_iter(),
            &[],
            &[],
            &mut b,
        )
        .unwrap();
        assert!(
            bits(&a[goal * 2..], &b[(goal - begin) * 2..]),
            "source {id} preroll differs"
        );
    }
}

#[test]
fn short_room_switch_preserves_ramps_on_each_reflection_phase() {
    let input: Vec<_> = (0..70 * BLOCK)
        .map(|i| ((i * 37 % 193) as f32 - 96.) / 384.)
        .collect();
    for quality in [Quality::Exact, Quality::Realtime] {
        let base = common::fixture_with_quality(quality);
        let mut profile = (*base.room.profile).clone();
        profile.identity.push_str("-short");
        profile.dimensions = [1.; 3];
        profile.listener = [0.5; 3];
        profile.minimum_distance = 0.05;
        profile.clearance = 0.025;
        profile.early_fade = [0.001, 0.004];
        profile.absorption = [[0.5; 8]; 6];
        profile.eq = vec![1.];
        profile.late_energy = 0.; // Isolate the direct and early-reflection transition.
        let prepare = |profile| {
            Arc::new(
                PreparedSet::new(Arc::new(
                    PreparedRoom::with_quality(profile, base.room.hrir.clone(), quality).unwrap(),
                ))
                .unwrap(),
            )
        };
        let prepared = prepare(Arc::new(profile.clone()));
        assert!(prepared.room.short_taps < Quality::Realtime.reflection_frames());
        // A distinct identity exercises the complete switch with identical acoustics.
        profile.identity.push_str("-same-acoustics");
        let next = prepare(Arc::new(profile));
        // These source identities cover the four staggered reflection phases.
        for id in [6, 1, 2, 7] {
            let render = |switch: Option<usize>, chunks: &[usize]| {
                let mut session = Session::new(prepared.clone(), 1., true, true).unwrap();
                session
                    .configure(&[RoomDescription {
                        id,
                        position: [0., 0.3, 0.],
                        ..Default::default()
                    }])
                    .unwrap();
                let mut candidate =
                    switch.map(|_| Box::new(Instance::new(next.clone(), 1).unwrap()));
                let command = RoomCommand {
                    changed: 4,
                    duration: 9000,
                    state: State {
                        position: [-0.3, 0.2, 0.1],
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let mut output = vec![0.; input.len() * 2];
                let mut phases = [false; 4];
                let mut at = 0;
                let mut packet = 0;
                while at < input.len() {
                    if switch == Some(at) {
                        session.queue_room(candidate.take().unwrap(), 1).unwrap();
                    }
                    let boundary = switch.filter(|sample| *sample > at).unwrap_or(input.len());
                    let count = chunks[packet % chunks.len()].min(boundary - at);
                    let commands = [command];
                    let info = session
                        .process(
                            count,
                            [Some(&input[at..at + count])].into_iter(),
                            &[],
                            if at == 0 { &commands } else { &[] },
                            &mut output[at * 2..(at + count) * 2],
                        )
                        .unwrap();
                    phases[info.phase as usize] = true;
                    drop(session.take_retired());
                    at += count;
                    packet += 1;
                }
                if switch.is_some() {
                    assert!(phases.into_iter().all(|phase| phase));
                    assert_eq!(session.info().applied_request, 1);
                    assert_eq!(session.info().phase, 0);
                }
                output
            };
            let reference = render(None, &[BLOCK]);
            assert!(reference.iter().any(|sample| sample.abs() > 1e-5));
            for (switch, chunks) in [
                (5 * BLOCK, &[BLOCK][..]),
                (5 * BLOCK + 173, &[1, 173, 733, 19, 257][..]),
            ] {
                let actual = render(Some(switch), chunks);
                let maximum = reference
                    .iter()
                    .zip(actual)
                    .map(|(a, b)| (*a - b).abs())
                    .fold(0., f32::max);
                assert!(
                    maximum < 2e-6,
                    "{quality:?} source {id}, switch at {switch}: PCM changed by {maximum}"
                );
            }
        }
    }
}

#[test]
fn light_decouples_pose_budget_from_staggered_ramps_and_reproduces_preroll() {
    use mradm_dsp::room::hrir::HrirBank;
    let base = common::fixture_with_quality(Quality::Light);
    let mut profile = (*base.room.profile).clone();
    profile.identity.push_str("-light-long-eq");
    profile.eq = vec![0.; 5000];
    profile.eq[0] = 1.;
    profile.eq[2500] = 0.05;
    let (length, _, _) =
        PreparedRoom::required_fft_for_quality(&profile, &base.room.hrir.data, Quality::Light)
            .unwrap();
    let bank = Arc::new(
        HrirBank::with_quality(base.room.hrir.data.clone(), length, Quality::Light).unwrap(),
    );
    let prepared = Arc::new(
        PreparedSet::new(Arc::new(
            PreparedRoom::with_quality(Arc::new(profile), bank, Quality::Light).unwrap(),
        ))
        .unwrap(),
    );
    assert_eq!(prepared.room.quality.policy(), "room-light-v1");
    assert_eq!(prepared.room.images.len(), 25);
    assert_eq!(prepared.room.eq.taps, 4096);

    let descriptions: Vec<_> = (1..=8)
        .map(|id| RoomDescription {
            id,
            position: around(id as f32 * 45.),
            ..Default::default()
        })
        .collect();
    let goal = (prepared.preroll_frames().div_ceil(2048) + 2) * 2048;
    let end = goal + 4096;
    let pcm: Vec<_> = (0..end)
        .map(|i| ((i * 29 % 131) as f32 - 65.) / 512.)
        .collect();
    let mut events = Vec::new();
    for block in 0..(end / 512) {
        for source in 0..descriptions.len() {
            let sample = block * 512 + (source * 97 + 13) % 512;
            if sample < end {
                events.push((
                    sample,
                    RoomCommand {
                        element: source as u32,
                        changed: 4,
                        duration: 512,
                        state: State {
                            position: around(source as f32 * 45. + block as f32 * 2.5),
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                ));
            }
        }
    }
    events.sort_by_key(|v| v.0);
    let pose_at = |sample: usize| {
        let step = (sample / 197) as f32;
        [
            ((179.4 + step * 0.22 + 180.) % 360.) - 180.,
            12. + step * 0.05,
            -4. + step * 0.03,
        ]
    };
    let render = |begin: usize, chunks: &[usize]| {
        let mut session = Session::new(prepared.clone(), 1.5, true, true).unwrap();
        session.configure(&descriptions).unwrap();
        session.reset(begin as u64).unwrap();
        for (_, command) in events.iter().filter(|(s, _)| *s < begin) {
            session.prime(command, begin as u64).unwrap();
        }
        let mut at = begin;
        let mut sequence = 0;
        let mut result = Vec::new();
        let mut out = vec![0.; 8192];
        while at < end {
            if at == begin || at.is_multiple_of(197) {
                session.set_pose(pose_at(at)).unwrap();
            }
            let next_pose = (at / 197 + 1) * 197;
            let next_event = events
                .iter()
                .map(|(s, _)| *s)
                .find(|&s| s > at)
                .unwrap_or(end);
            let count = chunks[sequence % chunks.len()]
                .min(next_pose - at)
                .min(next_event - at)
                .min(end - at);
            let cmds: Vec<_> = events
                .iter()
                .filter(|(s, _)| *s == at)
                .map(|(_, c)| RoomCommand { offset: 0, ..*c })
                .collect();
            session
                .process(
                    count,
                    (0..descriptions.len()).map(|_| Some(&pcm[at..at + count])),
                    &[],
                    &cmds,
                    &mut out[..2 * count],
                )
                .unwrap();
            result.extend_from_slice(&out[..2 * count]);
            at += count;
            sequence += 1;
        }
        result
    };
    let full = render(0, &[4096]);
    assert!(bits(&full, &render(0, &[1, 71, 243, 19, 1024])));
    let begin = (goal - prepared.preroll_frames()) / 2048 * 2048;
    assert!(begin > 0);
    assert!(bits(
        &full[2 * goal..],
        &render(begin, &[73, 256, 1024])[2 * (goal - begin)..]
    ));
}

#[test]
fn light_preserves_direct_distance_arrival_alignment_and_collapses_spatial_late() {
    use mradm_dsp::room::{geometry as room_geometry, hrir::HrirBank, prepared::ResponseWork};
    let exact_col = common::fixture_with_collection(Quality::Exact);
    let mut profile = (*exact_col.room.profile).clone();
    profile.identity.push_str("-light-spatial-band");
    profile.band_taps = 512;
    profile.band_offset = 256;
    profile.bands = vec![0.; 8 * 512];
    for b in 0..8 {
        profile.bands[b * 512 + 256] = 1.;
    }
    profile.field_anchors = vec![[2., 3., 1.2], [4., 3., 1.2], [3.4, 2., 1.2]];
    let single_late = profile.late.clone();
    profile.late = (0..3).flat_map(|_| single_late.iter().copied()).collect();
    profile.early_scatter = vec![0.02; 3 * profile.late_directions.len() * 16];
    profile.eq = vec![1.];
    let profile = Arc::new(profile);

    let base_hrir = &exact_col.room.hrir.data;
    let pad_rows = |impulses: &[f32], old_taps: usize| -> Vec<f32> {
        impulses
            .chunks_exact(old_taps)
            .flat_map(|row| {
                let mut padded = vec![0.; 480];
                padded[..old_taps].copy_from_slice(row);
                padded
            })
            .collect()
    };
    let near_src = base_hrir.collection.as_ref().unwrap().layers[0]
        .data
        .as_ref()
        .unwrap();
    let near_data = mradm_dsp::room::resources::HrirData {
        sample_rate: near_src.sample_rate,
        source_sample_rate: None,
        identity: "synthetic-near-480".into(),
        source_sofa_sha256: None,
        source_geometry: None,
        collection: None,
        impulses: pad_rows(&near_src.impulses, near_src.taps),
        taps: 480,
        directions: near_src.directions.clone(),
        faces: near_src.faces.clone(),
        delays: near_src.delays.clone(),
        guard: near_src.guard,
        preprocessing_guard: 0,
        output_taps: 768,
    };
    let long_hrir = Arc::new(mradm_dsp::room::resources::HrirData {
        sample_rate: base_hrir.sample_rate,
        source_sample_rate: None,
        identity: "synthetic-collection-480".into(),
        source_sofa_sha256: None,
        source_geometry: None,
        collection: Some(mradm_dsp::room::collection::Collection {
            name: "Synthetic 480".into(),
            variant: "HRIR_DFEQ100",
            reference: 1,
            reviews: serde_json::Value::Null,
            layers: vec![
                mradm_dsp::room::collection::Layer {
                    radius: 0.3,
                    quality: serde_json::Value::Null,
                    data: Some(near_data),
                },
                mradm_dsp::room::collection::Layer {
                    radius: 1.5,
                    quality: serde_json::Value::Null,
                    data: None,
                },
            ],
        }),
        impulses: pad_rows(&base_hrir.impulses, base_hrir.taps),
        taps: 480,
        directions: base_hrir.directions.clone(),
        faces: base_hrir.faces.clone(),
        delays: base_hrir.delays.clone(),
        guard: base_hrir.guard,
        preprocessing_guard: 0,
        output_taps: 768,
    });

    let (exact_fft, _, _) =
        PreparedRoom::required_fft_for_quality(&profile, &long_hrir, Quality::Exact).unwrap();
    let (light_fft, _, _) =
        PreparedRoom::required_fft_for_quality(&profile, &long_hrir, Quality::Light).unwrap();
    assert_eq!(exact_fft, 2048);
    assert_eq!(light_fft, 1024);

    let exact_room = PreparedRoom::with_quality(
        profile.clone(),
        Arc::new(HrirBank::with_quality(long_hrir.clone(), exact_fft, Quality::Exact).unwrap()),
        Quality::Exact,
    )
    .unwrap();
    let light_room = PreparedRoom::with_quality(
        profile.clone(),
        Arc::new(HrirBank::with_quality(long_hrir, light_fft, Quality::Light).unwrap()),
        Quality::Light,
    )
    .unwrap();
    assert_eq!(exact_room.field_inputs, 3);
    assert_eq!(light_room.field_inputs, 1);
    assert_eq!(light_room.band_taps, 97);
    assert_eq!(light_room.band_shift, 256 - 48);
    assert_eq!(light_room.eq_scalar, Some(1.));
    assert!(light_room.decoder_hrir.fft_length < light_room.fft_length);

    let rot = room_geometry::Rotation::new([0.; 3]).unwrap();
    let near = room_geometry::position(&profile, [0., 0.3, 0.], 1., [1., 0., 0.]).unwrap();
    let far = room_geometry::position(&profile, [0., 1.5, 0.], 1., [1., 0., 0.]).unwrap();
    let mut ew = ResponseWork::new(&exact_room).unwrap();
    let mut lw = ResponseWork::new(&light_room).unwrap();
    ew.build_branches(
        &exact_room,
        &[room_geometry::WeightedPosition {
            position: near,
            weight: 1.,
        }],
        &rot,
        true,
        false,
    )
    .unwrap();
    lw.build_branches(
        &light_room,
        &[room_geometry::WeightedPosition {
            position: near,
            weight: 1.,
        }],
        &rot,
        true,
        false,
    )
    .unwrap();
    let peak_index = |s: &[f32]| {
        s.iter()
            .enumerate()
            .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
            .unwrap()
            .0
    };
    assert_eq!(
        peak_index(&ew.impulse[..exact_room.short_taps]),
        peak_index(&lw.impulse[..light_room.short_taps]),
        "windowed band/HRIR shift must keep exact direct arrival sample"
    );
    let mut lw_far = ResponseWork::new(&light_room).unwrap();
    lw_far
        .build_branches(
            &light_room,
            &[room_geometry::WeightedPosition {
                position: far,
                weight: 1.,
            }],
            &rot,
            true,
            false,
        )
        .unwrap();
    let near_e: f64 = lw.impulse[..light_room.short_taps]
        .iter()
        .map(|v| f64::from(*v).powi(2))
        .sum();
    let far_e: f64 = lw_far.impulse[..light_room.short_taps]
        .iter()
        .map(|v| f64::from(*v).powi(2))
        .sum();
    assert!(
        near_e > far_e * 4.,
        "direct sound keeps distance gain/layer"
    );
}

fn first_late_impulse(room: &PreparedRoom) -> Vec<f32> {
    let mut filter = mradm_dsp::room::partition::Long::new(room.late[0].clone()).unwrap();
    let mut output = vec![0.; room.late_taps.next_multiple_of(BLOCK)];
    let mut input = [0.; BLOCK];
    input[0] = 1.;
    for block in output.as_chunks_mut::<BLOCK>().0 {
        filter.process(&input, block).unwrap();
        input[0] = 0.;
    }
    output
}

#[test]
fn light_tail_trim_keeps_energy_at_a_partition_boundary() {
    let base = common::fixture_with_quality(Quality::Light);
    for last in [2046, 2047, 2048] {
        let mut profile = (*base.room.profile).clone();
        profile.late_taps = 4096;
        profile.late = vec![0.; profile.late_taps * profile.late_directions.len()];
        for row in profile.late.chunks_exact_mut(profile.late_taps) {
            row[last] = 1.;
            row[last + 32] = 0.0005;
        }
        let room =
            PreparedRoom::with_quality(Arc::new(profile), base.room.hrir.clone(), Quality::Light)
                .unwrap();
        assert_eq!(room.late_taps, (last + 1).next_multiple_of(BLOCK));
        assert!((first_late_impulse(&room)[last] - 1.).abs() < 1e-6);
    }
}

#[test]
fn light_tail_fade_rounds_after_the_f64_multiply() {
    use mradm_dsp::room::partition::LongFilters;
    let base = common::fixture_with_quality(Quality::Light);
    let mut profile = (*base.room.profile).clone();
    let taps = 4096;
    profile.late_taps = taps;
    profile.late = vec![0.; taps * profile.late_directions.len()];
    profile.late[taps + 383] = 1.;
    profile.late[384] = 4e-5;
    let room =
        PreparedRoom::with_quality(Arc::new(profile), base.room.hrir.clone(), Quality::Light)
            .unwrap();
    assert_eq!(room.late_taps, 512);
    let mut expected = [0.; 512];
    let weight = 0.5 * (1. + libm::cos(std::f64::consts::PI / 128.));
    expected[384] = (f64::from(4e-5_f32) * weight) as f32;
    let reference = LongFilters::with_policy(1, &expected, Quality::Light.fft()).unwrap();
    assert_eq!(room.late[0].fingerprint(), reference.fingerprint());
}

#[test]
fn light_preserves_mean_anchor_energy_when_late_and_scatter_cancel() {
    let base = common::fixture_with_quality(Quality::Light);
    let mut profile = (*base.room.profile).clone();
    profile.field_anchors = vec![[2., 3., 1.2], [4., 3., 1.2], [3., 2., 1.2]];
    profile.late_taps = 2048;
    let directions = profile.late_directions.len();
    let rows = 3 * directions;
    profile.late = vec![0.; rows * profile.late_taps];
    profile.early_scatter = vec![0.; rows * 16];
    for i in 0..rows {
        let anchor = i / directions;
        profile.late[i * profile.late_taps + 1200] = [0., 1., -1.][anchor];
        profile.early_scatter[i * 16 + 8] = [0.5, -0.5, 0.][anchor];
    }
    let mean_late_energy = 2. / 3. * profile.late_energy / directions as f64;
    let room =
        PreparedRoom::with_quality(Arc::new(profile), base.room.hrir.clone(), Quality::Light)
            .unwrap();
    let out = first_late_impulse(&room);
    assert!((f64::from(out[1200]).powi(2) - mean_late_energy).abs() < 1e-7);
    assert!((f64::from(out[8]).powi(2) - 0.5 / 3.).abs() < 1e-7);
}

#[test]
fn spatial_late_trim_preserves_early_scatter_at_each_quality() {
    use mradm_dsp::room::loading::{self, Package};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/fixtures/room/synthetic");
    let mut profile = (*common::fixture().room.profile).clone();
    profile.identity = "synthetic-spatial-late-trim".into();
    profile.default_hrir = "hrir.json".into();
    profile.field_anchors = vec![[2., 3., 1.2], [4., 3., 1.2]];
    let rows = profile.field_inputs() * profile.late_directions.len();
    profile.late_taps = 2048;
    profile.late = vec![0.; rows * profile.late_taps];
    profile.early_scatter = vec![0.; rows * 16];
    for row in profile.late.chunks_exact_mut(profile.late_taps) {
        row[1200] = 1.;
    }
    for row in profile.early_scatter.as_chunks_mut::<16>().0 {
        row[8] = 0.5;
    }
    let package = Arc::new(Package::new(profile, root, Vec::new()));
    for quality in [Quality::Exact, Quality::Realtime, Quality::Light] {
        let impulse = |db| {
            let selected = package.with_late_level(db).unwrap();
            let set = loading::prepare(&selected, b"", b"", None, quality).unwrap();
            first_late_impulse(&set.room)
        };
        let reference = impulse(0.);
        assert!((reference[8] - 0.5).abs() < 1e-6 && reference[1200] > 0.01);
        for db in [-30., -6., 6.] {
            let actual = impulse(db);
            assert!((actual[8] - reference[8]).abs() < 1e-6);
            assert!((actual[1200] - reference[1200] * 10f32.powf(db as f32 / 20.)).abs() < 1e-6);
        }
    }
}

fn synthetic_hrir(
    taps: usize,
    guard: usize,
    output_taps: usize,
) -> mradm_dsp::room::resources::HrirData {
    use mradm_dsp::room::resources::HrirData;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/fixtures/room/synthetic");
    let mut data = HrirData::parse(
        &std::fs::read(root.join("hrir.json")).unwrap(),
        |name, _| Ok(std::fs::read(root.join(name)).unwrap()),
    )
    .unwrap();
    data.taps = taps;
    data.guard = guard;
    data.output_taps = output_taps;
    data.impulses = vec![0.; data.directions.len() * 2 * taps];
    data.delays.fill([0.; 2]);
    data
}

#[test]
fn light_hrir_window_is_independent_of_output_padding() {
    use mradm_dsp::room::hrir::{HrirBank, TimeQuery};
    for padding in [384, 448] {
        let mut data = synthetic_hrir(240, 96, padding);
        for row in data.impulses.as_chunks_mut::<240>().0 {
            row[0] = 1.;
            row[200] = 1.;
            row[239] = 0.5;
        }
        let direction = data.directions[0];
        let bank = Arc::new(HrirBank::with_quality(Arc::new(data), 1024, Quality::Light).unwrap());
        let mut out = vec![0.; bank.output_taps * 2];
        TimeQuery::new(bank)
            .unwrap()
            .query(direction, &mut { usize::MAX }, &mut out)
            .unwrap();
        assert!((out[96] - 1.).abs() < 1e-6);
        assert!((out[296] - 0.5).abs() < 1e-6);
        assert!(out[335].abs() < 1e-6);
    }
}

#[test]
fn native_query_cache_separates_windowed_and_full_hrirs_at_the_same_fft_size() {
    use mradm_dsp::room::hrir::{HrirBank, QueryCache};
    let mut data = synthetic_hrir(240, 96, 384);
    data.impulses[239] = 1.;
    let direction = data.directions[0];
    let data = Arc::new(data);
    let full = HrirBank::with_quality(data.clone(), 1024, Quality::Realtime).unwrap();
    let light = HrirBank::with_quality(data, 1024, Quality::Light).unwrap();
    let mut cache = QueryCache::new(&full, 1);
    let mut face = usize::MAX;
    let mut out = vec![0.; full.stride() * 4];
    cache
        .query(&full, 0, direction, None, &mut face, &mut out)
        .unwrap();
    assert!(out.iter().any(|v| v.abs() > 0.5));
    cache
        .query(&light, 0, direction, None, &mut face, &mut out)
        .unwrap();
    assert!(out.iter().all(|v| *v == 0.));
}

#[test]
fn negative_hrir_delays_keep_the_aligned_window_causal_in_both_ffts() {
    use mradm_dsp::room::hrir::{HrirBank, TimeQuery};
    let mut data = synthetic_hrir(512, 240, 1024);
    let a = data.directions[0];
    let b = data
        .directions
        .iter()
        .find(|&&b| geometry::dot(a, b).abs() < 1e-8)
        .unwrap();
    let direction = std::array::from_fn(|i| 0.25 * a[i] + 0.75 * b[i]);
    data.delays[0] = [-200.; 2];
    data.impulses[200] = 1.;
    let main = Arc::new(HrirBank::with_quality(Arc::new(data), 2048, Quality::Light).unwrap());
    let decoder = main.short.clone().unwrap();
    for bank in [main, decoder] {
        let mut out = vec![0.; bank.output_taps * 2];
        TimeQuery::new(bank)
            .unwrap()
            .query(direction, &mut { usize::MAX }, &mut out)
            .unwrap();
        // 200 + 240 guard + 150 alignment. A 512-point transform aliases it to 78.
        assert!(out[..590].iter().all(|v| v.abs() < 1e-6));
        assert!((out[590] - 0.125).abs() < 1e-6);
    }
}

#[test]
fn short_collection_decoder_reports_unsupported_distance_queries() {
    use mradm_dsp::room::hrir::TimeQuery;
    let base = common::fixture_with_collection(Quality::Light);
    let decoder = base.room.decoder_hrir.clone();
    assert!(decoder.is_reference_only());
    let mut out = vec![0.; decoder.output_taps * 2];
    let mut query = TimeQuery::new(decoder).unwrap();
    query
        .query([1., 0., 0.], &mut { usize::MAX }, &mut out)
        .unwrap();
    assert!(out.iter().any(|v| v.abs() > 0.5));
    assert!(matches!(
        query.query_distance([1., 0., 0.], Some(0.2), &mut { usize::MAX }, &mut out),
        Err(mradm_dsp::Error::Unsupported(_))
    ));
    TimeQuery::new(base.room.hrir.clone())
        .unwrap()
        .query_distance([1., 0., 0.], Some(0.2), &mut { usize::MAX }, &mut out)
        .unwrap();
    assert!((out[base.room.hrir.data.guard + 6] - 2.).abs() < 1e-6);
}
