//! Triple Balance preparation goldens (PCM consistency 4.6). `triple-balance-v1/expected.jsonl`
//! was produced once by the C++ `triple_balance_renderer` / `semantics` / `bed` this module
//! replaced (main `bdc0a30`), through `mradm render --renderer triple-balance
//! --write-semantic-report -v`, for every case of `cases.jsonl`: each scene of `scenes/` under
//! the three layouts, both modes, both spread modes, both 22.2 LFE routings and six policies,
//! plus options the backend rejects. A record keeps the exit code, the error line, the backend's
//! preparation log lines and the FNV-1a 64 of its canonical `renderer_effective` report
//! (`samples.jsonl` keeps a few complete reports); the CLI-only rejections have none.
mod common;

use common::{ObjectSpec, TrackSpec, direct_block, input, render_offline};
use mradm_adm::records::Gain;
use mradm_json::Value;
use mradm_render::offline::{Kernel, Window};
use mradm_render::routing::Level;
use mradm_render::triple_balance::{self, Mode, Request, Routing, Spread};
use mradm_scene::policy::UserLevel;
use mradm_scene::{ImportOptions, RenderScene, import, policy};
use mradm_wav::{Chna, ChnaEntry, Format, SampleFormat, Writer, WriterOptions};
use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/triple-balance-v1")
}

fn lines(name: &str) -> Vec<Value> {
    std::fs::read_to_string(dir().join(name))
        .unwrap()
        .lines()
        .map(|l| mradm_json::parse(l.as_bytes()).unwrap())
        .collect()
}

fn get<'a>(v: &'a Value, key: &str) -> &'a Value {
    &v.as_object().unwrap()[key]
}

fn fixed<const N: usize>(text: &str) -> [u8; N] {
    let mut out = [b' '; N];
    let n = text.len().min(N);
    out[..n].copy_from_slice(&text.as_bytes()[..n]);
    out
}

/// The scene as the collector's silent PCM24 file: BW64 with its AXML and CHNA, or a plain WAVE.
fn scene_wav(name: &str, out: &Path) -> PathBuf {
    let meta =
        mradm_json::parse(&std::fs::read(dir().join(format!("scenes/{name}.json"))).unwrap())
            .unwrap();
    let number = |key| get(&meta, key).as_f64().unwrap();
    let channels = number("channels") as u16;
    let frames = number("frames") as usize;
    let plain = meta.as_object().unwrap().contains_key("plain");
    let options = if plain {
        WriterOptions::default()
    } else {
        let entries = get(&meta, "chna")
            .as_array()
            .unwrap()
            .iter()
            .map(|e| {
                let e = e.as_array().unwrap();
                ChnaEntry {
                    track_index: e[0].as_f64().unwrap() as u16,
                    uid: fixed::<12>(e[1].as_str().unwrap()),
                    track_format: fixed::<14>(e[2].as_str().unwrap()),
                    pack_format: fixed::<11>(e[3].as_str().unwrap()),
                    pad: 0,
                }
            })
            .collect::<Vec<_>>();
        WriterOptions {
            container: None,
            axml: Some(std::fs::read(dir().join(format!("scenes/{name}.xml"))).unwrap()),
            chna: Some(Chna {
                tracks: channels,
                entries,
            }),
        }
    };
    let path = out.join(format!("{name}.wav"));
    let format = Format {
        channels,
        sample_rate: number("sample_rate") as u32,
        sample_format: SampleFormat::Pcm24,
        channel_mask: None,
    };
    let mut writer = Writer::new(File::create(&path).unwrap(), format, options).unwrap();
    writer
        .write_frames(&vec![0.0; usize::from(channels) * frames])
        .unwrap();
    writer.finish().unwrap();
    path
}

/// Objects with keys in byte order, strings as hex UTF-8, integers in decimal, floats as their
/// f64 bit pattern.
fn canon(v: &Value, out: &mut String) {
    let hex = |s: &str| s.bytes().map(|b| format!("{b:02x}")).collect::<String>();
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Unsigned(n) => out.push_str(&n.to_string()),
        Value::Integer(n) => out.push_str(&n.to_string()),
        Value::Float(f) => out.push_str(&format!("f{:016x}", f.to_bits())),
        Value::String(s) => out.push_str(&format!("s{}", hex(s))),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                canon(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            for (i, (k, item)) in map.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&format!("s{}:", hex(k)));
                canon(item, out);
            }
            out.push('}');
        }
    }
}

fn fingerprint(v: &Value) -> String {
    let mut text = String::new();
    canon(v, &mut text);
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for b in text.bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// The CLI options of a case as the backend sees them (layouts in their internal ids).
struct Options {
    layout: String,
    mode: Mode,
    spread: Spread,
    split_power: bool,
    geometry: mradm_scene::layouts::Geometry,
    smoothing_frames: u32,
    routing: Routing,
    input_layout: Option<String>,
    input_channels: Vec<String>,
}

fn options(args: &[Value]) -> Options {
    let mut o = Options {
        layout: String::new(),
        mode: Mode::Standard,
        spread: Spread::Automatic,
        split_power: false,
        geometry: Default::default(),
        smoothing_frames: 0,
        routing: Routing::Automatic,
        input_layout: None,
        input_channels: Vec::new(),
    };
    let args: Vec<&str> = args.iter().map(|a| a.as_str().unwrap()).collect();
    for pair in args.chunks(2) {
        let v = pair[1];
        match pair[0] {
            "--output-layout" => {
                o.layout = match v {
                    "7.1.4" => "4+7+0",
                    "22.2" => "9+10+3",
                    "5.1" => "0+5+0",
                    other => other,
                }
                .to_owned();
            }
            "--triple-balance-mode" => o.mode = if v == "d" { Mode::D } else { Mode::Standard },
            "--speaker-spread-mode" => {
                o.spread = match v {
                    "none" => Spread::None,
                    "mdap" => Spread::Mdap,
                    _ => Spread::Automatic,
                }
            }
            "--lfe-routing" => o.split_power = v == "split-power",
            "--speaker-geometry" => {
                o.geometry = if v == "standard" {
                    Default::default()
                } else {
                    mradm_scene::layouts::Geometry::Apple
                }
            }
            "--object-smoothing-frames" => o.smoothing_frames = v.parse().unwrap(),
            "--direct-speakers-routing" => {
                o.routing = match v {
                    "label" => Routing::Label,
                    "position" => Routing::Position,
                    "matrix" => Routing::Matrix,
                    _ => Routing::Automatic,
                }
            }
            "--input-layout" => o.input_layout = Some(v.to_owned()),
            "--input-channels" => o.input_channels = v.split(',').map(str::to_owned).collect(),
            other => panic!("unexpected option {other}"),
        }
    }
    o
}

fn level(l: Level) -> &'static str {
    match l {
        Level::Info => "info",
        Level::Warning => "warning",
    }
}

/// The frozen C++ bdc0a30 oracle predates native levels. Check the new level decisions before
/// projecting just those fields back to that oracle; all spatial/timing/rejection fields stay exact.
// The old diagnostic also listed fixed geometry, which is now selectable.
fn legacy_diagnostic(message: &str) -> &str {
    match message {
        "room bed requires verified labels and a supported Triple Balance output layout" => {
            "room bed requires verified labels and 7.1.4/9.1.6/22.2 output"
        }
        "Triple Balance D mode requires 48 kHz and 9.1.6, 8.1.4.4 or 22.2 output" => {
            "Triple Balance D mode requires 48 kHz and 9.1.6 or 22.2 output"
        }
        "room renderer supports 7.1.4/9.1.6/8.1.4.4 and experimental 22.2" => {
            "room renderer supports 7.1.4/9.1.6 and experimental 22.2"
        }
        "triple-balance requires ADM input, no MDAP/extra smoothing or HOA" => {
            "triple-balance requires ADM input, fixed room geometry, no MDAP/extra smoothing or HOA"
        }
        message => message,
    }
}

fn legacy_level_report(mut report: Value) -> Value {
    let user_level = |row: &mradm_json::Map| {
        if row["user_mute"].as_bool() == Some(true) {
            0.
        } else {
            row["user_gain_multiplier"].as_f64().unwrap() as f32
        }
    };
    let Value::Object(doc) = &mut report else {
        panic!("report object")
    };
    for (entry, field) in [("error", "message"), ("rejection", "reason")] {
        if let Some(Value::Object(e)) = doc.get_mut(entry)
            && let Some(message) = e.get(field).and_then(Value::as_str)
        {
            e.insert(field.into(), legacy_diagnostic(message).into());
        }
    }
    for kind in ["objects", "beds"] {
        let Some(Value::Array(objects)) = doc.get_mut(kind) else {
            continue;
        };
        for object in objects {
            let Value::Object(row) = object else {
                panic!("object report")
            };
            let gain = get(&row["native_gain"], "source").as_f64().unwrap() as f32;
            let mute = row["user_mute"]
                .as_bool()
                .unwrap_or(get(&row["native_mute"], "source").as_bool().unwrap());
            let multiplier = row["user_gain_multiplier"].as_f64().unwrap() as f32;
            assert_eq!(
                row["output_gain"].as_f64(),
                Some(f64::from(if mute { 0. } else { gain * multiplier }))
            );
            for (key, neutral) in [
                ("native_gain", Value::from(1i32)),
                ("native_mute", Value::from(false)),
            ] {
                let Value::Object(decision) = row.get_mut(key).unwrap() else {
                    panic!("decision")
                };
                assert_eq!(decision["action"].as_str(), Some("used"));
                decision.insert("action".into(), "ignored".into());
                decision.insert("renderer".into(), neutral);
            }
            let level = user_level(row);
            row.insert("output_gain".into(), level.into());
            let Value::Array(tracks) = row.get_mut("tracks").unwrap() else {
                panic!("tracks")
            };
            for track in tracks {
                let Value::Object(track) = track else {
                    panic!("track report")
                };
                if kind == "beds" {
                    track.insert("output_gain".into(), (level * user_level(track)).into());
                }
                let Value::Array(events) = track.get_mut("events").unwrap() else {
                    panic!("events")
                };
                for event in events {
                    let Value::Object(event) = event else {
                        panic!("event report")
                    };
                    let Value::Object(gain) = event.get_mut("gain").unwrap() else {
                        panic!("gain")
                    };
                    assert_eq!(gain["action"].as_str(), Some("used"));
                    assert_eq!(gain["source"], gain["renderer"]);
                    gain.insert("action".into(), "ignored".into());
                    gain.insert("renderer".into(), 1i32.into());
                    for key in [
                        "gain_event_sample",
                        "gain_jump",
                        "gain_interpolation_frames",
                    ] {
                        event.remove(key);
                    }
                    if kind == "beds" {
                        event.insert(
                            "time".into(),
                            "ignored; fixed route active throughout file".into(),
                        );
                    }
                }
            }
        }
    }
    report
}

#[test]
fn preparation_reproduces_the_cpp_goldens() {
    let temp = std::env::temp_dir().join(format!("mradm-render-tb-{}", std::process::id()));
    std::fs::create_dir_all(&temp).unwrap();
    let cases = lines("cases.jsonl");
    let expected = lines("expected.jsonl");
    let samples: HashMap<u64, Value> = lines("samples.jsonl")
        .into_iter()
        .map(|s| {
            (
                get(&s, "case").as_f64().unwrap() as u64,
                get(&s, "renderer_effective").clone(),
            )
        })
        .collect();
    let mut wavs: HashMap<String, PathBuf> = HashMap::new();
    let (mut checked, mut prepared) = (0, 0);
    for (index, (case, want)) in cases.iter().zip(&expected).enumerate() {
        let Some(effective) = get(want, "renderer_effective").as_str() else {
            continue;
        };
        let name = get(case, "scene").as_str().unwrap();
        let path = wavs
            .entry(name.to_owned())
            .or_insert_with(|| scene_wav(name, &temp))
            .clone();
        let o = options(get(case, "args").as_array().unwrap());
        let mut scene: RenderScene = import(
            path.to_str().unwrap().as_bytes(),
            ImportOptions {
                input_layout: o.input_layout.as_deref(),
                input_channel_labels: &o.input_channels,
            },
        )
        .unwrap();
        if let Some(text) = case.as_object().unwrap().get("policy") {
            scene.apply_policy(policy::parse(text.as_str().unwrap().as_bytes()).unwrap());
        }
        let request = Request {
            scene: &scene,
            layout_id: o.layout.as_bytes(),
            mode: o.mode,
            spread: o.spread,
            split_power: o.split_power,
            geometry: o.geometry,
            smoothing_frames: o.smoothing_frames,
            routing: o.routing,
            has_matrix: false,
            input_path: path.to_str().unwrap().as_bytes(),
        };
        let mut logs = Vec::new();
        let outcome = triple_balance::prepare(&request, &mut |l, text| {
            logs.push(Value::Array(vec![
                level(l).into(),
                String::from_utf8(text).unwrap().into(),
            ]))
        });
        if matches!(request.geometry, mradm_scene::layouts::Geometry::Apple) {
            // The three frozen Apple-profile rejections predate installed speaker geometry.
            assert_eq!(get(want, "exit").as_f64(), Some(1.));
            assert!(outcome.result.is_ok(), "case {index}: {}", outcome.report);
            let report = mradm_json::parse(outcome.report.as_bytes()).unwrap();
            assert_eq!(get(&report, "speaker_geometry").as_str(), Some("apple"));
            checked += 1;
            prepared += 1;
            continue;
        }
        let report = legacy_level_report(mradm_json::parse(outcome.report.as_bytes()).unwrap());
        if let Some(sample) = samples.get(&(index as u64)) {
            assert_eq!(
                mradm_json::dump(&report, Some(1)),
                mradm_json::dump(sample, Some(1)),
                "case {index} report"
            );
        }
        assert_eq!(fingerprint(&report), effective, "case {index} report");
        assert_eq!(&Value::Array(logs), get(want, "logs"), "case {index} logs");
        match &outcome.result {
            Ok(_) => {
                prepared += 1;
                assert_eq!(
                    get(want, "exit").as_f64(),
                    Some(0.),
                    "case {index} prepared"
                );
            }
            Err(e) => assert_eq!(
                get(want, "error").as_str().map(str::as_bytes),
                Some(legacy_diagnostic(std::str::from_utf8(&e.message).unwrap()).as_bytes()),
                "case {index} error"
            ),
        }
        checked += 1;
    }
    std::fs::remove_dir_all(&temp).unwrap();
    assert_eq!((checked, prepared), (1294, 473));
}

fn request<'a>(scene: &'a RenderScene, layout: &'a str) -> Request<'a> {
    Request {
        scene,
        layout_id: layout.as_bytes(),
        mode: Mode::Standard,
        spread: Spread::Automatic,
        split_power: false,
        geometry: Default::default(),
        smoothing_frames: 0,
        routing: Routing::Automatic,
        has_matrix: false,
        input_path: b"input.wav",
    }
}

fn fixture(path: &str) -> Value {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/fixtures");
    mradm_json::parse(&std::fs::read(root.join(path)).unwrap()).unwrap()
}

fn zero_gain() -> Gain {
    Gain {
        present: 1,
        ..Gain::default()
    }
}

/// The captured bed: native gain 0, muted, starting at 1 s, each channel in two timed blocks of
/// gain 0 (moved from the C++ `triple_balance_bed_test`).
fn captured_bed(labels: &[&'static str]) -> RenderScene {
    let tracks = labels
        .iter()
        .map(|&label| {
            let mut direct = Vec::new();
            for (start, rtime) in [(96000u64, 48000u64), (144000, 96000)] {
                let mut b = direct_block(start, start + 48000);
                b.gain = 0.;
                b.source.gain = zero_gain();
                b.source.rtime_present = 1;
                b.source.rtime_samples = rtime;
                b.source.duration_present = 1;
                b.source.duration_samples = 48000;
                direct.push((vec![label], b));
            }
            TrackSpec {
                blocks: Vec::new(),
                direct,
            }
        })
        .collect();
    let mut scene = common::scene(
        vec![ObjectSpec {
            id: "bed",
            gain: 0.,
            end: 96000,
            tracks,
        }],
        240000,
    );
    scene.info.channels = labels.len() as u16;
    let object = &mut scene.snapshot.objects[0];
    object.source_gain = zero_gain();
    object.mute = 1;
    object.start = 48000;
    scene
}

const RC: [&str; 10] = [
    "RC_L", "RC_R", "RC_C", "RC_LFE", "RC_Lss", "RC_Rss", "RC_Lrs", "RC_Rrs", "RC_Lts", "RC_Rts",
];

fn report(r: &Request) -> (bool, Value) {
    let outcome = triple_balance::prepare(r, &mut |_, _| {});
    (
        outcome.result.is_ok(),
        mradm_json::parse(outcome.report.as_bytes()).unwrap(),
    )
}

fn at<'a>(v: &'a Value, path: &[&str]) -> &'a Value {
    path.iter().fold(v, |v, key| match key.parse::<usize>() {
        Ok(i) => &v.as_array().unwrap()[i],
        Err(_) => get(v, key),
    })
}

#[test]
fn the_bed_routes_as_the_captured_native_renderer() {
    let reference = fixture("room_compat_bed.json");
    let scene = captured_bed(&RC);
    for layout in ["4+7+0", "9.1.6"] {
        let (ok, doc) = report(&request(&scene, layout));
        assert!(ok, "captured bed source fields prepare successfully");
        let key = if layout == "4+7+0" { "7.1.4" } else { layout };
        for (i, _) in RC.iter().enumerate() {
            let gains = at(
                &doc,
                &[
                    "beds",
                    "0",
                    "tracks",
                    &i.to_string(),
                    "gains_internal_layout_order",
                ],
            );
            let want = at(&reference, &["layouts", key, &i.to_string()]);
            let as_f32 = |v: &Value| -> Vec<f32> {
                v.as_array()
                    .unwrap()
                    .iter()
                    .map(|g| g.as_f64().unwrap() as f32)
                    .collect()
            };
            assert_eq!(
                as_f32(gains),
                as_f32(want),
                "bed route matches the captured OAR gains"
            );
        }
        assert_eq!(
            at(
                &doc,
                &[
                    "beds",
                    "0",
                    "tracks",
                    "0",
                    "events",
                    "0",
                    "source_rtime_sample"
                ]
            )
            .as_f64(),
            Some(48000.),
            "the report keeps the authored relative time"
        );
    }
    // User unmute does not override the authored zero gain.
    let mut scene = captured_bed(&RC);
    let half = UserLevel {
        gain_multiplier: 0.5,
        mute: Some(false),
    };
    scene.overlay.objects[0].user = half;
    let lts = scene.snapshot.tracks[8].ds_blocks;
    for state in &mut scene.overlay.direct_blocks[lts.offset..lts.offset + lts.len] {
        state.user = half;
    }
    let (ok, doc) = report(&request(&scene, "9.1.6"));
    assert!(ok);
    assert_eq!(
        at(&doc, &["beds", "0", "tracks", "8", "output_gain"]).as_f64(),
        Some(0.)
    );
    let rejected = |r: &Request| {
        let outcome = triple_balance::prepare(r, &mut |_, _| {});
        let doc = mradm_json::parse(outcome.report.as_bytes()).unwrap();
        outcome.result.is_err_and(|e| e.code == 2)
            && get(&doc, "status").as_str() == Some("unsupported")
    };
    let incomplete = captured_bed(&RC[..9]);
    assert!(rejected(&request(&incomplete, "9.1.6")), "incomplete bed");
    let mut labels = RC;
    labels[0] = "RC_R";
    let reordered = captured_bed(&labels);
    assert!(rejected(&request(&reordered, "9.1.6")), "label/PCM reorder");
    let mut labels = RC;
    labels[3] = "rc_lfe";
    let lowercase = captured_bed(&labels);
    assert!(
        rejected(&request(&lowercase, "9.1.6")),
        "labels match exactly"
    );
    let scene = captured_bed(&RC);
    let mut position = request(&scene, "9.1.6");
    position.routing = Routing::Position;
    assert!(rejected(&position), "geometry-based routing");
    let mut rate = captured_bed(&RC);
    rate.info.sample_rate = 44100;
    assert!(rejected(&request(&rate, "9.1.6")), "bed sample rate");
    let mut aimed = captured_bed(&RC);
    aimed.overlay.direct_blocks[0].position_override = true;
    assert!(rejected(&request(&aimed, "9.1.6")), "explicit user re-aim");
}

/// A point object starting at 1000 samples with native gain 0, mute and a short duration (moved
/// from the C++ `triple_balance_semantics_test`).
fn native_object(rtimes: &[(u64, [f32; 3])], frames: u64) -> RenderScene {
    let blocks = rtimes
        .iter()
        .map(|&(rtime, [x, y, z])| {
            let mut b = common::object_block(rtime + 1000, rtime + 2000, 0.);
            b.position.cartesian = 1;
            (b.position.x, b.position.y, b.position.z) = (x, y, z);
            b.gain = 0.25;
            b.source.gain = Gain {
                present: 1,
                decibels: 0,
                value: 0.25,
                linear: 0.25,
            };
            b.source.rtime_present = 1;
            b.source.rtime_samples = rtime;
            b.source.duration_present = 1;
            b.source.duration_samples = 1000;
            b
        })
        .collect();
    let mut scene = common::scene(
        common::single(
            "AO_1001",
            0.,
            TrackSpec {
                blocks,
                direct: Vec::new(),
            },
        ),
        frames,
    );
    let object = &mut scene.snapshot.objects[0];
    object.end = 4000;
    object.source_gain = zero_gain();
    object.mute = 1;
    object.start = 1000;
    scene
}

#[test]
fn point_motion_keeps_the_reference_state_below_a_quantization_boundary() {
    let reference = fixture("room_compat_semantics/point-motion-half-code.json");
    let rtime = get(&reference, "rtime_target").as_f64().unwrap() as u64;
    let frames = 145_000u64;
    let mut scene = native_object(
        &[(0, [0.23, 0.51, 0.37]), (rtime, [-0.2, 0.8, 0.5])],
        frames,
    );
    // Keep the captured spatial oracle at unity; native levels have separate PCM regressions.
    scene.snapshot.objects[0].source_gain = Gain {
        present: 1,
        value: 1.,
        linear: 1.,
        decibels: 0,
    };
    scene.snapshot.objects[0].mute = 0;
    for b in &mut scene.snapshot.object_blocks {
        b.gain = 1.;
    }
    let prepared = triple_balance::prepare(&request(&scene, "9.1.6"), &mut |_, _| {})
        .result
        .unwrap();
    let amplitude = 0.0625f32;
    let source = input(&vec![amplitude; frames as usize]);
    let pcm = render_offline(
        Kernel::TripleBalance(prepared.plan),
        &source,
        16,
        frames,
        0,
        Some(Window {
            start: 120_000,
            count: 24_000,
        }),
    )
    .unwrap();
    assert_eq!(pcm.len(), 24_000 * 16);
    let gains = get(&reference, "signed_gains").as_array().unwrap();
    for (channel, want) in gains.iter().enumerate() {
        let error = (pcm[channel] / amplitude - want.as_f64().unwrap() as f32).abs();
        assert!(error < 2e-4, "channel {channel}: {error}");
    }
}

/// A 0.25-size Cartesian object over two events of a mono sine (moved from the C++
/// `vbap_smoke_test` size checks).
fn sized_object(frames: u64) -> RenderScene {
    let blocks = [(0u64, [0f32, 1., 0.]), (4096, [0.5, 0.5, 0.25])]
        .iter()
        .map(|&(start, [x, y, z])| {
            let mut b = common::object_block(start, u64::MAX, 0.);
            b.position.cartesian = 1;
            (b.position.x, b.position.y, b.position.z) = (x, y, z);
            (b.width, b.height, b.depth) = (0.25, 0.25, 0.25);
            b.source.rtime_present = 1;
            b.source.rtime_samples = start;
            b
        })
        .collect();
    common::scene(
        common::single(
            "AO_1001",
            1.,
            TrackSpec {
                blocks,
                direct: Vec::new(),
            },
        ),
        frames,
    )
}

#[test]
fn size_windows_native_fields_and_user_levels() {
    let frames = 10_037u64;
    let source = input(&common::sine(frames as usize, 0.5));
    for (layout, outputs) in [("4+7+0", 12usize), ("9.1.6", 16)] {
        let render = |scene: &RenderScene, window: Option<Window>| {
            let prepared = triple_balance::prepare(&request(scene, layout), &mut |_, _| {})
                .result
                .unwrap();
            render_offline(
                Kernel::TripleBalance(prepared.plan),
                &source,
                outputs,
                frames,
                0,
                window,
            )
            .unwrap()
        };
        let scene = sized_object(frames);
        let whole = render(&scene, None);
        assert_eq!(
            whole.len(),
            frames as usize * outputs,
            "the EOF partial block"
        );
        assert!(whole.iter().any(|&v| v != 0.));
        let crop = render(
            &scene,
            Some(Window {
                start: 4097,
                count: 4321,
            }),
        );
        assert_eq!(
            crop,
            whole[4097 * outputs..(4097 + 4321) * outputs],
            "a stateful crop equals the full render's slice after warm-up"
        );
        // One prepared plan, two drivers: each starts a fresh size state.
        let prepared = triple_balance::prepare(&request(&scene, layout), &mut |_, _| {})
            .result
            .unwrap();
        for _ in 0..2 {
            let again = render_offline(
                Kernel::TripleBalance(Arc::clone(&prepared.plan)),
                &source,
                outputs,
                frames,
                0,
                None,
            )
            .unwrap();
            assert_eq!(again, whole, "reused prepared metadata");
        }
        // Native zero gain and mute silence the complete dry/size output.
        let mut native = sized_object(frames);
        let s = &mut native.snapshot;
        s.objects[0].source_gain = zero_gain();
        s.objects[0].mute = 1;
        s.objects[0].end = 2000;
        s.objects[0].start = 1000;
        for b in &mut s.object_blocks {
            b.start += 1000;
            b.end = 1500;
        }
        assert!(
            render(&native, None).iter().all(|&v| v == 0.),
            "native silence"
        );
        let mut half = sized_object(frames);
        half.overlay.objects[0].user.gain_multiplier = 0.5;
        let scaled: Vec<f32> = whole.iter().map(|v| v * 0.5).collect();
        assert_eq!(
            render(&half, None),
            scaled,
            "user volume scales dry and size output once"
        );
        let mut muted = sized_object(frames);
        muted.overlay.objects[0].user.mute = Some(true);
        assert!(
            render(&muted, None).iter().all(|&v| v == 0.),
            "user mute includes the filter tail"
        );
        let fails = |scene: &RenderScene, edit: &dyn Fn(&mut Request)| {
            let mut r = request(scene, layout);
            edit(&mut r);
            triple_balance::prepare(&r, &mut |_, _| {}).result.is_err()
        };
        let mut rate = sized_object(frames);
        rate.info.sample_rate = 44100;
        assert!(fails(&rate, &|_| {}), "unverified size sample rate");
        let mut axes = sized_object(frames);
        for b in &mut axes.snapshot.object_blocks {
            b.height = 0.5;
        }
        assert!(fails(&axes, &|_| {}), "independent axis extent");
        assert!(
            !fails(&axes, &|r| r.spread = Spread::None),
            "spread=none preserves the point fallback"
        );
        assert!(
            fails(&scene, &|r| r.spread = Spread::Mdap),
            "room size and MDAP are exclusive"
        );
    }
}

fn set_native_gain(scene: &mut RenderScene, gain: f32) {
    let object = &mut scene.snapshot.objects[0];
    object.gain = gain;
    object.source_gain = Gain {
        present: 1,
        decibels: 0,
        value: f64::from(gain),
        linear: gain,
    };
}

const LEVEL_MODES: [(Mode, &str, usize); 5] = [
    (Mode::Standard, "4+7+0", 12),
    (Mode::Standard, "9.1.6", 16),
    (Mode::Standard, "9+10+3", 24),
    (Mode::D, "9.1.6", 16),
    (Mode::D, "9+10+3", 24),
];

#[test]
fn bed_native_object_and_channel_levels_apply_after_fixed_routes() {
    let frames = 8197;
    let samples: Vec<f32> = (0..frames as usize * 10)
        .map(|i| if i % 10 == 8 { 0.125 } else { 0. })
        .collect();
    let source = common::input_channels(&samples, 10);
    for (mode, layout, outputs) in LEVEL_MODES {
        let tracks = RC
            .iter()
            .map(|&label| TrackSpec {
                blocks: Vec::new(),
                direct: [0, 1113, 2301, 4097]
                    .iter()
                    .map(|&at| {
                        let mut b = direct_block(at, u64::MAX);
                        b.source.rtime_samples = at;
                        (vec![label], b)
                    })
                    .collect(),
            })
            .collect();
        let mut scene = common::scene_channels(
            vec![ObjectSpec {
                id: "bed",
                gain: 1.,
                end: u64::MAX,
                tracks,
            }],
            frames,
            10,
        );
        let render = |scene: &RenderScene| {
            let mut r = request(scene, layout);
            r.mode = mode;
            let p = triple_balance::prepare(&r, &mut |_, _| {}).result.unwrap();
            render_offline(
                Kernel::TripleBalance(p.plan),
                &source,
                outputs,
                frames,
                0,
                None,
            )
            .unwrap()
        };
        let unity = render(&scene);
        assert!(unity.iter().any(|&v| v != 0.));
        set_native_gain(&mut scene, 0.5);
        scene.overlay.objects[0].user.gain_multiplier = 0.5;
        let span = scene.snapshot.tracks[8].ds_blocks;
        for (index, gain) in (span.offset..span.offset + span.len).zip([1., 0.25, 0., 1.]) {
            let b = &mut scene.snapshot.direct_blocks[index];
            b.gain = gain;
            b.source.gain = Gain {
                present: 1,
                decibels: 0,
                value: f64::from(gain),
                linear: gain,
            };
            scene.overlay.direct_blocks[index].user.gain_multiplier = 0.5;
        }
        let actual = render(&scene);
        for (i, (a, b)) in actual.iter().zip(&unity).enumerate() {
            let f = i / outputs;
            let level = match f {
                0..1113 => 0.125,
                1113..2301 => 0.03125,
                2301..4097 => 0.,
                _ => 0.125,
            };
            assert!(
                (*a - *b * level).abs() < 1e-7,
                "bed frame={f} {mode:?} {layout}"
            );
        }
    }
}

#[test]
fn native_object_block_and_user_gains_apply_once_in_both_modes() {
    let frames = 10_037;
    let source = input(&common::sine(frames as usize, 0.5));
    for (mode, layout, outputs) in LEVEL_MODES {
        for size in [0., 0.25] {
            let render = |scene: &RenderScene| {
                let mut r = request(scene, layout);
                r.mode = mode;
                let prepared = triple_balance::prepare(&r, &mut |_, _| {}).result.unwrap();
                render_offline(
                    Kernel::TripleBalance(prepared.plan),
                    &source,
                    outputs,
                    frames,
                    0,
                    None,
                )
                .unwrap()
            };
            let mut scene = sized_object(frames);
            for b in &mut scene.snapshot.object_blocks {
                (b.width, b.height, b.depth) = (size, size, size);
            }
            let unity = render(&scene);
            assert!(unity.iter().any(|&v| v != 0.));
            set_native_gain(&mut scene, 0.5);
            for b in &mut scene.snapshot.object_blocks {
                b.gain = 0.25;
            }
            // Exercise policy bookkeeping too: record.gain already includes the user multiplier.
            scene.apply_policy(
                policy::parse(
                    br#"{"schema":"mradm.semantic-policy.v1","global":{"gain":{"scale":0.5}}}"#,
                )
                .unwrap(),
            );
            let scaled = render(&scene);
            assert!(
                scaled.iter().zip(&unity).all(|(a, b)| *a == *b * 0.0625),
                "{mode:?} {layout} size={size}"
            );
            scene.snapshot.objects[0].mute = 1;
            assert!(
                render(&scene).iter().all(|&v| v == 0.),
                "authored mute includes size output"
            );
            scene.overlay.objects[0].user.mute = Some(false);
            assert!(
                render(&scene).iter().zip(&scaled).all(|(a, b)| a == b),
                "explicit user unmute"
            );
            scene.overlay.objects[0].user.mute = Some(true);
            assert!(render(&scene).iter().all(|&v| v == 0.), "user mute");
        }
    }
}

#[test]
fn native_block_gain_timing_interpolation_and_windows_preserve_filter_history() {
    let frames = 10_037;
    let source = input(&common::sine(frames as usize, 0.5));
    for (mode, layout, outputs) in LEVEL_MODES {
        for size in [0., 0.25] {
            let mut scene = sized_object(frames);
            let mut block = scene.snapshot.object_blocks[0];
            (block.width, block.height, block.depth) = (size, size, size);
            let timeline = [
                (0, 1.),
                (2301, 0.25),
                (2301, 0.5),
                (2503, 0.),
                (4097, 1.),
                (6001, 0.5),
            ];
            scene.snapshot.object_blocks = timeline
                .iter()
                .map(|&(at, gain)| {
                    let mut b = block;
                    b.start = at;
                    b.source.rtime_samples = at;
                    b.gain = gain;
                    b.jump = u32::from(at != 4097 && at != 6001);
                    b.interpolation_present = u32::from(at == 4097);
                    b.interpolation = 257;
                    b
                })
                .collect();
            scene.snapshot.tracks[0].blocks.len = timeline.len();
            let render = |scene: &RenderScene, window| {
                let mut r = request(scene, layout);
                r.mode = mode;
                let p = triple_balance::prepare(&r, &mut |_, _| {}).result.unwrap();
                render_offline(
                    Kernel::TripleBalance(p.plan),
                    &source,
                    outputs,
                    frames,
                    0,
                    window,
                )
                .unwrap()
            };
            let actual = render(&scene, None);
            let crop = render(
                &scene,
                Some(Window {
                    start: 4001,
                    count: 5000,
                }),
            );
            assert!(
                crop.iter()
                    .zip(&actual[4001 * outputs..9001 * outputs])
                    .all(|(a, b)| a == b),
                "window {mode:?} {layout}"
            );
            for b in &mut scene.snapshot.object_blocks {
                b.gain = 1.;
            }
            let unity = render(&scene, None);
            for (f, (a, b)) in actual
                .chunks_exact(outputs)
                .zip(unity.chunks_exact(outputs))
                .enumerate()
            {
                let level = match f {
                    0..2301 => 1.,
                    2301..2503 => 0.5,
                    2503..4097 => 0.,
                    4097..4354 => ((f - 4097) as f64 / 257.) as f32,
                    4354..6001 => 1.,
                    6001..6241 => (1. - (f - 6001) as f64 / 240. * 0.5) as f32,
                    _ => 0.5,
                };
                assert!(
                    a.iter().zip(b).all(|(a, b)| (*a - *b * level).abs() < 2e-7),
                    "frame {f} {mode:?} {layout} size={size}"
                );
            }
            assert!(
                actual[4354 * outputs..6001 * outputs]
                    .iter()
                    .any(|&v| v != 0.),
                "gain recovery retains filter history"
            );
        }
    }
}

#[test]
fn a_late_first_event_snaps_to_zero_below_one_control_block_else_follows_a_default() {
    let frames = 48_000u64;
    let source = input(&common::sine(frames as usize, 0.5));
    let render = |rtime: u64| {
        let mut b = common::object_block(rtime, u64::MAX, 0.);
        b.position.cartesian = 1;
        (b.position.x, b.position.y, b.position.z) = (0.5, 0.5, 0.25);
        b.source.rtime_present = 1;
        b.source.rtime_samples = rtime;
        let scene = common::scene(
            common::single(
                "AO_1001",
                1.,
                TrackSpec {
                    blocks: vec![b],
                    direct: Vec::new(),
                },
            ),
            frames,
        );
        let prepared = triple_balance::prepare(&request(&scene, "9.1.6"), &mut |_, _| {})
            .result
            .unwrap();
        render_offline(
            Kernel::TripleBalance(prepared.plan),
            &source,
            16,
            frames,
            0,
            None,
        )
        .unwrap()
    };
    let at_zero = render(0);
    for rtime in [31, 511] {
        assert_eq!(render(rtime), at_zero, "rtime {rtime} starts the timeline");
    }
    for rtime in [512, 513] {
        let late = render(rtime);
        assert_ne!(
            late[..512 * 16],
            at_zero[..512 * 16],
            "rtime {rtime} follows the default first"
        );
    }
}

#[test]
fn installed_geometry_preserves_complete_bed_and_split_lfe_pcm() {
    use mradm_scene::layouts::Geometry;
    let frames = 4096;
    let tracks = RC
        .iter()
        .map(|&label| TrackSpec {
            blocks: vec![],
            direct: vec![(vec![label], direct_block(0, u64::MAX))],
        })
        .collect();
    let scene = common::scene_channels(
        vec![ObjectSpec {
            id: "bed",
            gain: 1.,
            end: u64::MAX,
            tracks,
        }],
        frames,
        10,
    );
    let input = common::input_channels(
        &(0..frames as usize * 10)
            .map(|i| 0.01 * ((i % 10 + 1) as f32))
            .collect::<Vec<_>>(),
        10,
    );
    for (mode, layout, outputs) in LEVEL_MODES {
        let pcm = |geometry| {
            let mut r = request(&scene, layout);
            r.mode = mode;
            r.split_power = layout == "9+10+3";
            r.geometry = geometry;
            let plan = triple_balance::prepare(&r, &mut |_, _| {})
                .result
                .unwrap()
                .plan;
            render_offline(
                Kernel::TripleBalance(plan),
                &input,
                outputs,
                frames,
                0,
                None,
            )
            .unwrap()
        };
        let expected = pcm(Geometry::Standard);
        assert!(expected[expected.len() - outputs + 3] > 0.);
        if outputs == 24 {
            assert_eq!(
                expected[expected.len() - 24 + 3],
                expected[expected.len() - 24 + 9]
            );
        }
        assert!(expected == pcm(Geometry::Apple));
    }
}
