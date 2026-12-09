//! The allocator instrumentation belongs to the test executable, not the safe DSP crate.
use mradm_dsp::meter::{Meter, MeterMode};
use mradm_dsp::{
    convolution::{LiveConvolver, OlaConvolver},
    diffuse::DiffuseDelay,
};
use mradm_dsp::{fft::RealFft, spreader::Spreader};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
};
thread_local! {static COUNT:Cell<Option<usize>>=const {Cell::new(None)};}
struct Counting;
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = COUNT.try_with(|count| {
            if let Some(n) = count.get() {
                count.set(Some(n + 1));
            }
        });
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        unsafe { System.dealloc(pointer, layout) }
    }
    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let _ = COUNT.try_with(|count| {
            if let Some(n) = count.get() {
                count.set(Some(n + 1));
            }
        });
        unsafe { System.realloc(pointer, layout, size) }
    }
}
#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[test]
fn live_binaural_first_preview_render_rejection_and_reset_do_not_allocate() {
    use mradm_dsp::{hrtf::Grid, hrtf_filters::Filters, live_binaural::*};
    use std::sync::Arc;
    let grid =
        Arc::new(Grid::new(&[0., 0., 90., 0., 180., 0., -90., 0., 0., 90., 0., -90.]).unwrap());
    let mut impulses = [0.; 192];
    for i in 0..12 {
        impulses[i * 16] = 1.;
    }
    let bank = Arc::new(Filters::new(grid, &impulses, 16, 64, true).unwrap());
    let mut t = Session::new(bank, &[Description::default()], 48000, 0, false).unwrap();
    let input = [0.125; 1025];
    let mut pcm = [0.; 2050];
    let initial = Command::default();
    let mut command = Command {
        duration: 513,
        changed: 4,
        ..Command::default()
    };
    command.state.position[0] = 1.;
    COUNT.with(|c| c.set(Some(0)));
    t.process(
        1025,
        [Some(&input[..])].into_iter(),
        &[initial],
        &[command],
        [30., 20., 10.],
        0,
        &mut pcm,
    )
    .unwrap();
    command.element = 1;
    assert!(
        t.process(
            1025,
            [Some(&input[..])].into_iter(),
            &[],
            &[command],
            [0.; 3],
            0,
            &mut pcm
        )
        .is_err()
    );
    for n in [0, 1, 31, 32, 33, 511, 512, 513, 1023, 1024] {
        t.process(n, [None].into_iter(), &[], &[], [0.; 3], 0, &mut pcm)
            .unwrap();
    }
    t.reset();
    t.process(1, std::iter::empty(), &[], &[], [0.; 3], 0, &mut pcm)
        .unwrap();
    assert_eq!(COUNT.with(|c| c.replace(None).unwrap()), 0);
}

#[test]
fn scene_transitions_first_process_reset_and_rejection_do_not_allocate() {
    use mradm_dsp::scene_transition::Transitions;
    let mut t = Transitions::new(65, 48000, 2048).unwrap();
    let mut pcm = [1.; 65 * 2049];
    let incoming = [0.5; 65 * 2049];
    COUNT.with(|c| c.set(Some(0)));
    t.begin_generation();
    t.mix(&mut pcm, &incoming, 2049).unwrap();
    t.process_output(&mut pcm, 2049, false).unwrap();
    t.reset_backend();
    t.begin_generation();
    t.process_output(&mut pcm, 1, true).unwrap();
    assert!(t.process_output(&mut pcm[..1], 1, false).is_err());
    t.reset();
    assert_eq!(COUNT.with(|c| c.replace(None).unwrap()), 0);
}

#[test]
fn scene_spatial_first_queries_and_rejections_do_not_allocate() {
    use mradm_dsp::scene_math::*;
    let rotation = Rotation::new([30., 20., 10.]).unwrap();
    let mut points = [CloudPoint::default(); 17];
    let speakers = [Speaker {
        azimuth: 30.,
        elevation: 0.,
        is_lfe: 0,
    }];
    COUNT.with(|c| c.set(Some(0)));
    for binaural in [false, true] {
        for contract in [false, true] {
            assert_eq!(
                cloud(
                    [1., 1., 1.],
                    true,
                    [0.25; 3],
                    1.,
                    binaural,
                    contract,
                    &mut points,
                    None
                ),
                16
            );
        }
    }
    assert_eq!(nearest([0., 0., 1.], false, &speakers).unwrap().0, 0);
    assert!(
        rotation
            .apply(30., 45., false)
            .iter()
            .all(|x| x.is_finite())
    );
    assert!(pose(&[f32::NAN; 3], false).is_err());
    assert!(pose(&[30., 90., 20.], false).is_ok());
    assert_eq!(COUNT.with(|c| c.replace(None).unwrap()), 0);
}

#[test]
fn scene_policy_vbap_sources_and_bed_routing_do_not_allocate() {
    use mradm_dsp::{
        semantic_policy::*,
        triple_balance::{Layout, bed},
        vbap::{Panner, PannerSource},
    };
    let panner = Panner::new(
        &[
            30., 0., -30., 0., 0., 0., 110., 0., -110., 0., 45., 45., -45., 45.,
        ],
        true,
    )
    .unwrap();
    let sources = [
        PannerSource {
            cartesian: 1,
            position: [0.2, 0.9, 0.3],
            gain: 0.5,
            width: 0.4,
            ..Default::default()
        },
        PannerSource {
            cartesian: 0,
            position: [-60., 10., 0.2],
            gain: 0.5,
            ..Default::default()
        },
    ];
    let mut scratch = [0f32; 7];
    let mut gains = [0f32; 7];
    let rule = PolicyObject {
        diffuse: SECTION_SCALED,
        extent: SECTION_SCALED,
        divergence: SECTION_SCALED,
        position: PolicyPosition {
            present: 1,
            has_offset: 1,
            offset_azimuth: PolicyValue::some(10.),
            ..Default::default()
        },
        interpolation_max_ms: 5,
        ..Default::default()
    };
    let direct = PolicyDirect {
        gain: PolicyGain {
            scale: PolicyValue::some(0.5),
            gain_db: PolicyValue::some(-4.6),
        },
        mute: 0,
        position: rule.position,
    };
    let mut block = PolicyBlock {
        cartesian: 1,
        position: [0.25, 0.75, 0.125],
        has_interpolation: 1,
        interpolation_samples: 4800,
        ..Default::default()
    };
    let mut ds = PolicyDirectBlock {
        gain: 1.,
        user_gain_multiplier: 1.,
        polar: [30., 0., 1.],
        ..Default::default()
    };
    let mut bed_gains = [0f32; 24];
    COUNT.with(|c| c.set(Some(0)));
    apply_object(&rule, 48_000, &mut block);
    apply_direct(&direct, &mut ds);
    assert!(apply_gain(&direct.gain, 0.8).is_finite());
    assert!(
        scene_cartesian(block.position)
            .iter()
            .all(|x| x.is_finite())
    );
    for (spread, sum) in [(true, true), (false, true)] {
        panner
            .source_gains(&sources, spread, sum, &mut scratch, &mut gains)
            .unwrap();
    }
    panner
        .source_gains(&sources[1..], false, false, &mut scratch, &mut gains)
        .unwrap();
    assert!(
        panner
            .source_gains(&sources, false, false, &mut scratch, &mut gains)
            .is_err()
    );
    bed::gains(Layout::Room222, 3, true, &mut bed_gains).unwrap();
    assert!(bed::gains(Layout::Seven, 3, false, &mut bed_gains).is_err());
    assert_eq!(COUNT.with(|c| c.replace(None).unwrap()), 0);
}

#[test]
fn prepared_ear_post_short_blocks_reset_and_rejections_do_not_allocate() {
    use mradm_dsp::ear_post::{DELAY, FilterBank, Processor, TAPS};
    use std::sync::Arc;
    let bank = Arc::new(FilterBank::new(2, &[0.01; TAPS * 2], DELAY).unwrap());
    let mut processor = Processor::new(bank, 1024).unwrap();
    let mut direct = [0.25; 2048];
    let diffuse = [0.125; 2048];
    COUNT.with(|c| c.set(Some(0)));
    for _ in 0..4 {
        for frames in [0, 1, 7, 255, 511, 512, 1024] {
            direct.fill(0.25);
            processor
                .process(&mut direct[..frames * 2], &diffuse[..frames * 2], frames)
                .unwrap();
            assert!(processor.process(&mut direct[..1], &diffuse, 1).is_err());
            assert!(processor.process(&mut direct, &diffuse, 1025).is_err());
        }
    }
    processor.reset();
    processor.process(&mut direct, &diffuse, 1024).unwrap();
    processor.reset();
    let count = COUNT.with(|c| c.replace(None).unwrap());
    assert_eq!(count, 0);
}

#[test]
fn prepared_pcm_tables_cursors_and_dynamic_updates_do_not_allocate() {
    use mradm_dsp::pcm_mix::{Block, Coefficients, Matrix, Mixer, Plan, Row};
    use std::sync::Arc;
    let blocks = vec![
        Block {
            start: 0,
            end: 8,
            interpolation: 0,
            flags: 3,
        },
        Block {
            start: 8,
            end: u64::MAX,
            interpolation: 5,
            flags: 6,
        },
    ];
    let rows = vec![Row {
        input_channel: 0,
        block_offset: 0,
        block_count: 2,
        output_gain: 1.,
    }];
    let common = Arc::new(
        Plan::new(
            1,
            2,
            rows.clone(),
            blocks.clone(),
            Coefficients::Speaker(vec![1., 0., 0., 1.]),
        )
        .unwrap(),
    );
    let ear = Arc::new(
        Plan::new(
            1,
            2,
            rows,
            blocks.clone(),
            Coefficients::Ear(vec![1., 0., 0., 1., 0., 1., 1., 0.]),
        )
        .unwrap(),
    );
    let mut a = Mixer::new(common, 32, 3, true).unwrap();
    let mut b = Mixer::new(ear, 32, 3, true).unwrap();
    let mut dynamic = Mixer::dynamic(1, 2, &[0], 3, 32, 3).unwrap();
    let matrix = Matrix::new(1, 2, &[0.5, 1.]).unwrap();
    let input = [0.5; 32];
    let mut direct = [0.; 64];
    let mut diffuse = [0.; 64];
    COUNT.with(|c| c.set(Some(0)));
    for _ in 0..20 {
        a.speaker(&input, &mut direct, &[], 0, 32, None, None)
            .unwrap();
        b.ear(&input, &mut direct, &mut diffuse, 0, 32).unwrap();
        dynamic
            .update(0, blocks.iter().copied(), &[1., 0., 0., 1.], 1.)
            .unwrap();
        dynamic
            .speaker(&input, &mut direct, &[], 0, 32, Some(0), None)
            .unwrap();
        matrix.process(&input, &mut diffuse, 32).unwrap();
        assert!(
            dynamic
                .update(0, blocks.iter().copied(), &[f32::NAN; 4], 1.)
                .is_err()
        );
        a.reset();
        b.reset();
        dynamic.reset();
    }
    let count = COUNT.with(|c| c.replace(None).unwrap());
    assert_eq!(count, 0);
}

#[test]
fn prepared_output_gains_and_peak_protection_do_not_allocate() {
    use mradm_dsp::{gain::GainBank, peak_guard::StereoPeakGuard};
    let mut gains = GainBank::new(2, 48000, 20).unwrap();
    let mut guard = StereoPeakGuard::new(48000).unwrap();
    let mut block = [0.25; 74];
    COUNT.with(|c| c.set(Some(0)));
    for index in 0..80 {
        gains.set_targets(&[index as f32 * 0.01, 0.5]).unwrap();
        gains.fill(&mut block).unwrap();
        gains.apply(&mut block).unwrap();
        guard.push(&block).unwrap();
        guard.pop(&mut block, 0.8, false).unwrap();
        assert!(gains.set_targets(&[f32::NAN]).is_err());
        assert!(guard.pop(&mut block, f32::NAN, true).is_err());
        if index % 13 == 0 {
            gains.reset();
            guard.reset();
        }
    }
    while guard.pop(&mut block, 0.8, true).unwrap() != 0 {}
    gains.reset();
    guard.reset();
    let count = COUNT.with(|c| c.replace(None).unwrap());
    assert_eq!(
        count, 0,
        "allocation in prepared live gains / peak protection"
    );
}

#[test]
fn prepared_hptf_updates_processing_and_seek_do_not_allocate() {
    use mradm_dsp::hptf::{Band, BandKind, Cascade, PreampMode, Processor, Snapshot, design};
    let coefficients = design(
        &[Band {
            kind: BandKind::Peaking,
            enabled: true,
            frequency: 46.3,
            gain_db: 6.0,
            q: 8.0,
        }],
        -2.,
        48000,
        PreampMode::AutoTrim,
    )
    .unwrap();
    let mut cascade = Cascade::new(2).unwrap();
    let mut processor = Processor::new(2, 48000).unwrap();
    let mut input = [0.01; 274];
    COUNT.with(|c| c.set(Some(0)));
    cascade.set_coefficients(coefficients).unwrap();
    for revision in 1..100 {
        cascade.process(&mut input).unwrap();
        let target = Snapshot {
            coefficients,
            revision,
        };
        // Most targets arrive during a fade and queue behind it.
        processor
            .process(&mut input, (revision % 3 != 0).then_some(target))
            .unwrap();
        if revision % 13 == 0 {
            processor
                .reset((revision % 2 == 0).then_some(target))
                .unwrap();
            cascade.reset();
        }
    }
    processor.reset(None).unwrap();
    let count = COUNT.with(|c| c.replace(None).unwrap());
    assert_eq!(count, 0, "allocation in prepared HpTF DSP");
}

#[test]
fn prepared_hrtf_queries_never_allocate_including_first_motion_and_errors() {
    use mradm_dsp::{
        hrtf::Grid,
        hrtf_filters::{Filters, Lookup},
    };
    use std::sync::Arc;
    let directions = [0., 0., 90., 0., 180., 0., -90., 0., 0., 90., 0., -90.];
    let grid = Arc::new(Grid::new(&directions).unwrap());
    for cache in [false, true] {
        let f = Filters::new(Arc::clone(&grid), &[0.25; 192], 16, 64, cache).unwrap();
        let mut out = vec![0.; f.output_len()];
        COUNT.with(|c| c.set(Some(0)));
        for n in 0..100 {
            for mode in [Lookup::Quantized, Lookup::Continuous] {
                f.query(
                    n as f32 * 7.31 - 180.,
                    n as f32 * 1.29 - 90.,
                    mode,
                    &mut out,
                    None,
                )
                .unwrap();
            }
        }
        assert!(
            f.query(f32::NAN, 0., Lookup::Continuous, &mut out, None)
                .is_err()
        );
        let count = COUNT.with(|c| c.replace(None).unwrap());
        assert_eq!(count, 0, "allocation in HRTF lookup");
    }
}

#[test]
fn prepared_resampler_and_finish_reset_do_not_allocate() {
    use mradm_dsp::resampler::Resampler;
    for (from, to) in [(48000, 44100), (8000, 192000), (192000, 8000)] {
        let mut r = Resampler::new(2, from, to).unwrap();
        let input = [0.01; 1024];
        let mut output = [0.0; 34];
        COUNT.with(|c| c.set(Some(0)));
        for _ in 0..2 {
            let mut offset = 0;
            while offset < input.len() {
                let p = r.process(&input[offset..], &mut output).unwrap();
                offset += p.input_frames * 2;
            }
            while r.finish(&mut output).unwrap() != 0 {}
            r.reset();
        }
        let count = COUNT.with(|c| c.replace(None).unwrap());
        assert_eq!(count, 0, "allocation in prepared resampling / EOS / reset");
    }
}

#[test]
fn prepared_binaural_motion_fades_diffuse_and_resets_do_not_allocate() {
    let mut live = LiveConvolver::new(64, 64, 48000).unwrap();
    let mut state = live.make_state();
    let mut second_state = live.make_state();
    let mut ola = OlaConvolver::new(64, 31, 32).unwrap();
    let mut diffuse = DiffuseDelay::default();
    let mut hrtf = [0.0; 132];
    let mut target = hrtf;
    for band in 0..33 {
        hrtf[band * 4] = 1.0;
        hrtf[band * 4 + 2] = 0.5;
        target[band * 4] = -0.4;
        target[band * 4 + 2] = 0.7;
    }
    let mut samples = [0.01; 32];
    let (mut left, mut right) = ([0.0; 32], [0.0; 32]);
    COUNT.with(|c| c.set(Some(0)));
    // Count from the first prepared call, including filter expansion and every
    // retarget. A warm-up must not hide lazy allocations.
    for i in 0..40 {
        let filter = if i % 2 == 0 { &hrtf } else { &target };
        live.process(
            &mut state,
            filter,
            &samples,
            &mut left,
            &mut right,
            i % 3 == 0,
        )
        .unwrap();
        live.process(
            &mut second_state,
            filter,
            &samples,
            &mut left,
            &mut right,
            false,
        )
        .unwrap();
        ola.process(
            &samples,
            &hrtf,
            0.8,
            Some((&target, 0.4)),
            &mut left,
            &mut right,
        )
        .unwrap();
        ola.advance_silence(&mut left, &mut right).unwrap();
        diffuse.process(&samples, &mut left).unwrap();
        diffuse.mix(&mut samples, [0.5, 0.9], [0.0, 1.0]).unwrap();
        if i % 5 == 0 {
            state.reset();
            ola.reset();
            diffuse.reset();
        }
    }
    let count = COUNT.with(|c| c.replace(None).unwrap());
    assert_eq!(count, 0, "allocation in prepared binaural DSP");
}

#[test]
fn prepared_meter_short_windows_and_seek_do_not_allocate() {
    // Full-history I can grow after ~500 s. This contract covers prepared short
    // windows and resets, not an unbounded no-allocation audio callback promise.
    let mut monitor = Meter::new(2, 48_000, MeterMode::Monitor, &[]).unwrap();
    let mut offline = Meter::new(12, 48_000, MeterMode::IntegratedTruePeak, &[]).unwrap();
    let stereo = [0.01; 1024];
    let surround = [0.01; 6144];
    COUNT.with(|c| c.set(Some(0)));
    for _ in 0..100 {
        monitor.add_frames(&stereo).unwrap();
        monitor.integrated().unwrap();
        monitor.momentary().unwrap();
        monitor.shortterm().unwrap();
        offline.add_frames(&surround).unwrap();
        offline.max_true_peak().unwrap();
    }
    monitor.reset();
    offline.reset();
    let count = COUNT.with(|c| c.replace(None).unwrap());
    assert_eq!(count, 0, "allocation in prepared meter processing or seek");
}

#[test]
fn prepared_fft_and_moving_spreader_do_not_allocate() {
    let dirs = [0., 0., 90., 0., 180., 0., -90., 0., 0., 90., 0., -90.];
    let mut ir = vec![0.; 6 * 2 * 16];
    for dir in 0..6 {
        ir[dir * 32 + 1] = 0.5;
        ir[dir * 32 + 16 + 3] = 0.7;
    }
    let mut spreader = Spreader::new(&ir, &dirs, 16, 48000, &[7, 9]).unwrap();
    let input = [0.01; 1024];
    let mut output = [0.; 1024];
    let mut fft = RealFft::new(512).unwrap();
    let mut spectrum = [0.; 514];
    let mut inverse = [0.; 512];
    COUNT.with(|c| c.set(Some(0)));
    for frame in 0..20 {
        spreader.set_source(0, frame as f32 * 3., 20., 90.).unwrap();
        spreader.process(&input, &mut output).unwrap();
        fft.forward_interleaved(&input[..512], &mut spectrum)
            .unwrap();
        fft.inverse_interleaved(&spectrum, &mut inverse).unwrap();
    }
    let count = COUNT.with(|c| c.replace(None).unwrap());
    assert_eq!(count, 0, "allocation in prepared DSP processing");
}

#[test]
fn triple_balance_first_process_controls_and_existing_snapshots_do_not_allocate() {
    use mradm_dsp::triple_balance::{
        Event, Layout, Position,
        processor::{Processor, Track},
        session::{Plan, Session, TbRowInput},
    };
    use std::sync::Arc;
    let events = [
        Event {
            start: 0,
            position: Position {
                x: 0.25,
                y: 0.4,
                z: 0.5,
            },
            size: 0.25,
        },
        Event {
            start: 600,
            position: Position {
                x: -0.4,
                y: 0.2,
                z: 0.3,
            },
            size: 0.,
        },
    ];
    let row = TbRowInput {
        input: 0,
        event_offset: 0,
        event_count: 2,
        bed_offset: 0,
        size_index: 0,
        kind: 2,
        gain: 0.75,
    };
    for layout in [
        Layout::Seven,
        Layout::Nine,
        Layout::Room222,
        Layout::Bed8144,
    ] {
        let plan = Arc::new(Plan::new(1, layout, 48000, 10000, &[row], &events, &[]).unwrap());
        let mut session = Session::new(plan, 1024, 960, true).unwrap();
        let mut snapshot = session.snapshot();
        let mut out = vec![0.125; 1024 * layout.channels()];
        let input = [0.25; 1024];
        let internal = events
            .iter()
            .map(|e| Event {
                position: e.position.internal(),
                ..*e
            })
            .collect();
        let mut object = Processor::new(Arc::new(Track::new(internal, layout, 48000).unwrap()));
        let mut object_snapshot = object.snapshot();
        COUNT.with(|c| c.set(Some(0)));
        session.prepare_points(0, 1024).unwrap();
        session
            .process(&input, &mut out, &[], 0, 1024, false)
            .unwrap();
        session.capture(&mut snapshot).unwrap();
        for scale in [0., 0.5, 4., 1.] {
            session.set_scales(&[scale], false).unwrap();
            session.set_matrix(&[1.]).unwrap();
            session.prepare_points(1024, 1024).unwrap();
            session
                .point(0, &input, &mut out, &[], 1024, 1024, true)
                .unwrap();
            session
                .process(&input, &mut out, &[], 1024, 1024, false)
                .unwrap();
            session.restore(&snapshot).unwrap();
        }
        assert!(
            session
                .process(&input, &mut out[..1], &[], 1024, 1024, false)
                .is_err()
        );
        assert!(session.set_scales(&[f32::INFINITY], false).is_err());
        session.reset();
        session.prepare_points(0, 31).unwrap();
        session
            .process(
                &input[..31],
                &mut out[..31 * layout.channels()],
                &[],
                0,
                31,
                true,
            )
            .unwrap();
        object.process(&input[..257], &mut [], false).unwrap();
        object.capture(&mut object_snapshot).unwrap();
        object.process(&input, &mut out, false).unwrap();
        object.restore(&object_snapshot).unwrap();
        object.reset();
        object
            .process(&input[..31], &mut out[..31 * layout.channels()], true)
            .unwrap();
        object.reset();
        let allocations = COUNT.with(|c| c.replace(None).unwrap());
        assert_eq!(allocations, 0);
    }
}

#[test]
fn prepared_hoa_encoder_meter_resets_and_rejections_do_not_allocate() {
    use mradm_dsp::hoa::{BlockInput, Encoder, MeterPreprocessor, Plan, RowInput, Source};
    use std::sync::Arc;
    let sources = [
        Source {
            position: [30., 15., 1.],
            cartesian: 0,
            width: 0.5,
            height: 0.25,
            depth: 0.1,
            gain: 0.5,
            diffuse: 0.8,
        },
        Source {
            gain: 0.75,
            ..Source::default()
        },
    ];
    let rows = [
        RowInput {
            input: 0,
            block_offset: 0,
            block_count: 1,
        },
        RowInput {
            input: 1,
            block_offset: 1,
            block_count: 1,
        },
    ];
    let blocks = [
        BlockInput {
            end: u64::MAX,
            source_count: 1,
            object_gain: 1.,
            ..BlockInput::default()
        },
        BlockInput {
            end: u64::MAX,
            source_offset: 1,
            source_count: 1,
            object_gain: 1.,
            kind: 2,
            flags: 1,
            ..BlockInput::default()
        },
    ];
    let plan = Arc::new(Plan::new(2, &rows, &blocks, &[0, 1], &sources).unwrap().0);
    for smoothing in [false, true] {
        let mut encoder = Encoder::new(Arc::clone(&plan), 2048, 240, smoothing).unwrap();
        let mut meter = MeterPreprocessor::new(Arc::clone(&plan), 2048, 240).unwrap();
        let input = [0.125; 4096];
        let mut encoded = [0.; 2048 * 16];
        let mut decoded = [0.; 2048 * 12];
        let mut lfe = [0.; 2048];
        COUNT.with(|c| c.set(Some(0)));
        for frames in [0, 1, 7, 37, 809, 1023, 1024, 1537, 2048] {
            encoder.process(&input, &mut encoded, 0, frames).unwrap();
            meter
                .process(&input, &encoded, &mut decoded, &mut lfe, 0, frames)
                .unwrap();
            assert!(encoder.process(&input, &mut encoded[..15], 0, 1).is_err());
            assert!(
                meter
                    .process(&input, &encoded, &mut decoded[..11], &mut lfe, 0, 1)
                    .is_err()
            );
            encoder.reset(1137);
            meter.reset(1137);
        }
        let allocations = COUNT.with(|c| c.replace(None).unwrap());
        assert_eq!(allocations, 0);
    }
}

#[test]
fn prepared_monitor_first_process_reset_and_rejection_do_not_allocate() {
    use mradm_dsp::monitor::{Callback, Crossfade, Output};
    let mut fade = Crossfade::new(2, 2048).unwrap();
    let mut output = Output::new(2, 48000, true).unwrap();
    let mut pcm = [0.25; 2048];
    let incoming = [0.75; 2048];
    let mut peaks = [0.0; 64];
    let mut rms = [0.0; 64];
    COUNT.with(|c| c.set(Some(0)));
    for frames in [1, 0, 37, 511, 1024] {
        fade.process(&mut pcm, &incoming, frames).unwrap();
        output
            .process(
                &mut pcm,
                Callback {
                    frames,
                    produced_frames: frames,
                    active: true,
                    generation: 1,
                },
                &mut peaks,
                &mut rms,
            )
            .unwrap();
        assert!(fade.process(&mut pcm[..1], &incoming, 1).is_err());
        assert!(
            output
                .process(
                    &mut pcm[..1],
                    Callback {
                        frames: 1,
                        produced_frames: 1,
                        active: false,
                        generation: 2
                    },
                    &mut peaks,
                    &mut rms
                )
                .is_err()
        );
        fade.reset();
        output.reset();
    }
    assert_eq!(COUNT.with(|c| c.replace(None).unwrap()), 0);
}

#[test]
fn prepared_live_vbap_events_first_call_reset_and_rejections_do_not_allocate() {
    use mradm_dsp::live_vbap::{Mixer, VbapCommand};
    let mut m = Mixer::new(2, 2).unwrap();
    let initial = [
        VbapCommand {
            element: 0,
            fields: 3,
            level: 1.,
            ..VbapCommand::default()
        },
        VbapCommand {
            element: 1,
            fields: 3,
            level: 0.5,
            ..VbapCommand::default()
        },
    ];
    let events = [VbapCommand {
        offset: 1,
        duration: 20,
        fields: 3,
        level: 0.25,
        ..VbapCommand::default()
    }];
    let input = [0.25; 32];
    let mut output = [0.; 64];
    let mut snapshot = [0.; 6];
    COUNT.with(|c| c.set(Some(0)));
    for _ in 0..4 {
        m.process(
            32,
            [Some(input.as_slice()), None].into_iter(),
            &initial,
            &events,
            &[1., 0.],
            &mut output,
        )
        .unwrap();
        m.snapshot(0, &mut snapshot).unwrap();
        assert!(
            m.process(
                1,
                [None, None].into_iter(),
                &initial,
                &events,
                &[1., 0.],
                &mut output
            )
            .is_err()
        );
        m.reset();
    }
    assert_eq!(COUNT.with(|c| c.replace(None).unwrap()), 0);
}

/// Moved from the retired `mradm_dsp_live_tb_*` boundary (PCM consistency 4.6 C).
#[test]
fn live_triple_balance_first_process_reset_and_rejection_do_not_allocate() {
    use mradm_dsp::triple_balance::live::{Mixer, TbLiveCommand, TbLiveElement};
    use mradm_dsp::triple_balance::{Layout, Position};
    let mut mixer = Mixer::new(Layout::Nine, 48000, &[TbLiveElement::default()]).unwrap();
    let samples = [0.1; 17];
    let initial = TbLiveCommand {
        fields: 7,
        position: Position {
            x: 0.3,
            y: 0.4,
            z: 0.5,
        },
        size: 0.3,
        level: 1.,
        ..Default::default()
    };
    let event = TbLiveCommand {
        offset: 3,
        duration: 7,
        fields: 2,
        size: 0.7,
        ..initial
    };
    let mut out = [19.; 17 * 16];
    COUNT.with(|c| c.set(Some(0)));
    let planes = || [Some(&samples[..])].into_iter();
    mixer
        .process(17, planes(), &[initial], &[event], &mut out)
        .unwrap();
    mixer.reset();
    let expected = out;
    out.fill(19.);
    let stray = TbLiveCommand {
        element: 10,
        ..event
    };
    assert!(
        mixer
            .process(17, planes(), &[initial], &[stray], &mut out)
            .is_err()
    );
    assert_eq!(out, [19.; 17 * 16], "a rejection leaves the output");
    mixer
        .process(17, planes(), &[initial], &[event], &mut out)
        .unwrap();
    assert_eq!(COUNT.with(|c| c.replace(None).unwrap()), 0);
    assert_eq!(out, expected, "a rejection leaves the state");
}

#[test]
fn stereo_hptf_preserved_ears_queued_pairs_and_resets_do_not_allocate() {
    use mradm_dsp::hptf::{Band, BandKind, PreampMode, Processor, StereoSnapshot, design_stereo};
    let bands = [Band {
        kind: BandKind::Peaking,
        enabled: true,
        frequency: 61.0,
        gain_db: 9.0,
        q: 7.0,
    }];
    let first = design_stereo([(&bands, -3.0), (&[], 0.0)], 48000, PreampMode::AutoTrim).unwrap();
    let second = design_stereo([(&[], -2.0), (&[], 0.0)], 48000, PreampMode::WarnOnly).unwrap();
    let mut p = Processor::new(2, 48000).unwrap();
    let mut audio = [0.02; 274];
    COUNT.with(|c| c.set(Some(0)));
    for revision in 1..100 {
        let target = StereoSnapshot {
            coefficients: if revision % 2 == 0 { first } else { second },
            revision,
            independent: true,
        };
        p.process_stereo(&mut audio, Some(target)).unwrap();
        if revision % 11 == 0 {
            p.reset_stereo(None).unwrap();
        }
    }
    let count = COUNT.with(|c| c.replace(None).unwrap());
    assert_eq!(count, 0);
}
