use mradm_dsp::room::{
    BLOCK,
    control::{RoomCommand, RoomDescription, State},
    prepared::PreparedRoom,
    quality::Quality,
    screen::{RoomScreenGeometry, RoomScreens},
    session::{Instance, PreparedSet, Session},
};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
#[path = "common/room_fixture.rs"]
mod common;

struct CheckedAllocator;
static CHECK: AtomicBool = AtomicBool::new(false);
static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);
// libtest reports long tests from its own coordinator while the DSP may be
// measuring. Count the submitting thread and every dedicated ROOM worker,
// including the mailbox driver, across the entire processing interval.
thread_local! { static AUDIO_THREAD: Cell<bool> = const { Cell::new(false) }; }
fn mark_audio_thread() {
    AUDIO_THREAD.set(true);
}
fn record_allocation() {
    if CHECK.load(Ordering::Relaxed) && AUDIO_THREAD.get() {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
    }
}

unsafe impl GlobalAlloc for CheckedAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record_allocation();
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        unsafe {
            System.dealloc(pointer, layout);
        }
    }
    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        record_allocation();
        unsafe { System.realloc(pointer, layout, size) }
    }
}
#[global_allocator]
static ALLOCATOR: CheckedAllocator = CheckedAllocator;

#[test]
fn regular_room_dsp_does_not_allocate_on_any_worker() {
    mark_audio_thread();
    mradm_dsp::room::set_worker_start_hook(mark_audio_thread);

    for quality in [Quality::Light, Quality::Realtime, Quality::Exact] {
        for automatic in [false, true] {
            verify_quality(quality, false, 48000, automatic, false);
            verify_quality(quality, true, 48000, automatic, false);
            verify_quality(quality, true, 96000, automatic, false);
            verify_quality(quality, true, 96000, automatic, true);
        }
    }

    // This check submits a mailbox job. Run it last so the first DSP block
    // exposes any allocation on the first non-noop dispatch.
    mradm_dsp::room::run_on_workers(|| {
        rayon::broadcast(|_| assert!(AUDIO_THREAD.get(), "unobserved ROOM worker"));
        Ok(())
    })
    .unwrap();
}
fn verify_quality(quality: Quality, collection: bool, rate: u32, automatic: bool, zoned: bool) {
    ALLOCATIONS.store(0, Ordering::SeqCst);
    let base = if rate == 96000 {
        common::fixture_at_rate(quality, rate)
    } else if collection {
        common::fixture_with_collection(quality)
    } else if quality == Quality::Exact {
        common::fixture()
    } else {
        common::fixture_with_quality(quality)
    };
    let mut profile = (*base.room.profile).clone();
    if collection {
        profile.listener[0] = 0.4;
        profile.minimum_distance = 0.2;
    }
    if zoned {
        let f: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/room/variant-manifests/zoned-room.json"
        ))
        .unwrap();
        profile.surfaces = Some(
            mradm_dsp::room::surfaces::SurfaceModel::parse(&f["surface_model"], profile.dimensions)
                .unwrap(),
        );
    }
    if zoned {
        profile.calibration = Some(common::spatial_calibration(rate));
    }
    profile.late_directions = (0..32)
        .map(|i| base.room.profile.late_directions[i % 6])
        .collect();
    profile.late = (0..32)
        .flat_map(|i| {
            base.room.profile.late[i % 6 * profile.late_taps..(i % 6 + 1) * profile.late_taps]
                .iter()
                .copied()
        })
        .collect();
    if zoned && automatic {
        profile
            .surfaces
            .as_mut()
            .unwrap()
            .prepare_footprints(profile.dimensions)
            .unwrap();
        profile.field_anchors = vec![[2., 3., 1.2], [4., 3., 1.2]];
        profile.late.extend_from_within(..);
        profile.early_scatter = vec![0.01; 2 * 32 * 5];
    }
    let prepared = Arc::new(
        PreparedSet::new(Arc::new(
            PreparedRoom::with_quality(Arc::new(profile.clone()), base.room.hrir.clone(), quality)
                .unwrap(),
        ))
        .unwrap(),
    );
    profile.identity.push_str("-changed");
    profile.surfaces = None;
    profile.calibration = None;
    profile.field_anchors.clear();
    profile.early_scatter.clear();
    profile.late.truncate(32 * profile.late_taps);
    profile.absorption = [[0.9; 8]; 6];
    let other = Arc::new(
        PreparedSet::new(Arc::new(
            PreparedRoom::with_quality(Arc::new(profile), base.room.hrir.clone(), quality).unwrap(),
        ))
        .unwrap(),
    );
    let mut candidate = Some(Box::new(Instance::new(other, 8).unwrap()));
    let mut session = Session::new(
        prepared,
        if automatic {
            0.
        } else if collection {
            0.4
        } else {
            1.5
        },
        true,
        false,
    )
    .unwrap();
    let descriptions: Vec<_> = (0..8)
        .map(|id| RoomDescription {
            id,
            role: if zoned && (id == 3 || id == 6) {
                2
            } else if zoned && id == 1 {
                1
            } else {
                0
            },
            speaker: (zoned && (id == 1 || id == 3 || id == 6)).then_some(
                mradm_dsp::room::calibration::Speaker {
                    feed: mradm_dsp::room::calibration::Feed {
                        layout: if id == 6 {
                            mradm_dsp::room::calibration::SpeakerLayout::TwentyTwoTwo
                        } else {
                            mradm_dsp::room::calibration::SpeakerLayout::SevenOneFour
                        },
                        channel: if id == 6 { 9 } else { id as u8 },
                    },
                    nominal: [-0.5, 0.8, 0.2],
                    source_nominal: None,
                },
            ),
            position: [0., 1., 0.],
            screens: RoomScreens {
                enabled: 1,
                reproduction: RoomScreenGeometry {
                    width: 90.,
                    ..RoomScreenGeometry::default()
                },
                ..RoomScreens::default()
            },
            ..RoomDescription::default()
        })
        .collect();
    session.configure(&descriptions).unwrap();
    let initial: Vec<_> = (0..8)
        .map(|element| RoomCommand {
            element,
            state: State {
                position: [-0.5, 0.8, 0.2],
                // The calibrated full-range speaker crosses its nominal position
                // on these ramps. Other sources still exercise screen mapping.
                screen_reference: u32::from(!(zoned && element == 1)),
                ..State::default()
            },
            ..RoomCommand::default()
        })
        .collect();
    // Every source ramps with its own event offset, so voices and head-locked
    // paths segment on per-source update points (ADR 0019).
    let events: Vec<Vec<RoomCommand>> = (0..512)
        .map(|block| {
            let mut commands: Vec<_> = (0..8u32)
                .map(|element| RoomCommand {
                    element,
                    offset: (element * 37 + 11) % BLOCK as u32,
                    duration: BLOCK as u32,
                    changed: 4,
                    state: State {
                        position: if (block + element as usize).is_multiple_of(2) {
                            [-0.5, 0.8, 0.2]
                        } else {
                            [0.4, 0.9, -0.1]
                        },
                        ..State::default()
                    },
                    ..RoomCommand::default()
                })
                .collect();
            commands.sort_by_key(|c| c.offset);
            commands
        })
        .collect();
    let input = [0.01; BLOCK];
    let mut output = [0.; BLOCK * 2];
    let mut counts = [0; 512];
    CHECK.store(true, Ordering::SeqCst);
    for (block, count) in counts.iter_mut().enumerate() {
        // Exercise idle/wake transitions as well as continuous queued work.
        if block.is_multiple_of(16) {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        if block == 64 {
            session.queue_room(candidate.take().unwrap(), 1).unwrap();
        }
        session.set_pose([block as f32 * 0.125, 0., 0.]).unwrap();
        session
            .process(
                BLOCK,
                (0..8).map(|_| Some(input.as_slice())),
                if block == 0 { &initial } else { &[] },
                &events[block],
                &mut output,
            )
            .unwrap();
        *count = ALLOCATIONS.load(Ordering::Relaxed);
    }
    CHECK.store(false, Ordering::SeqCst);
    for i in 0..512 {
        if counts[i] != if i == 0 { 0 } else { counts[i - 1] } {
            eprintln!("allocation count after block {i}: {}", counts[i]);
        }
    }
    assert_eq!(
        ALLOCATIONS.load(Ordering::SeqCst),
        0,
        "{quality:?}: processing, including first block, must use prepared workspaces"
    );
}
