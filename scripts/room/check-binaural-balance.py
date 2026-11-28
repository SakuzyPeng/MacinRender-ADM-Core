#!/usr/bin/env python3
"""Measure the binaural balance of a mirror-symmetric ROOM candidate with the Release CLI."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
import wave
import warnings

import numpy as np
from scipy.io import wavfile


FEEDS = [("M+000",), ("M+030",), ("M-030",), ("M+090",), ("M-090",), ("M+030", "M-030")]
BANDS = {"20_120_hz": (20, 120), "500_2000_hz": (500, 2000), "20_20000_hz": (20, 20000)}
MID = "500_2000_hz"


def symmetric_receiver(folder, rate):
    """Six mirror-paired directions, equal on-axis ears and a lateral gain gradient."""
    directions = np.array([[1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0], [0, 0, 1], [0, 0, -1]], dtype="<f8")
    side = 0.25 * directions[:, 1]
    assets = {
        "directions": directions,
        "impulses": np.stack([0.75 + side, 0.75 - side], axis=1).astype("<f4")[:, :, None],
        "delays": np.zeros((6, 2), dtype="<f8"),
        "faces": np.array([[0, 2, 4], [2, 1, 4], [1, 3, 4], [3, 0, 4],
                           [2, 0, 5], [1, 2, 5], [3, 1, 5], [0, 3, 5]], dtype="<u4"),
    }
    header = dict(schema="mradm.hrir", kind="delay-aligned-v1", version=1, sample_rate=rate,
                  guard_samples=40, preprocessing_guard_samples=0, output_taps=81, fractional_taps=81, assets={})
    for key, array in assets.items():
        name = key + ".bin"
        data = array.tobytes()
        (folder / name).write_bytes(data)
        header["assets"][key] = dict(file=name, bytes=len(data), dtype=array.dtype.str, shape=list(array.shape),
                                     sha256=hashlib.sha256(data).hexdigest())
    path = folder / "hrir.json"
    path.write_text(json.dumps(header), encoding="utf-8")
    return path


def ear_levels(stereo, rate):
    """Pink-weighted band powers, integrated over each ear's complete impulse response."""
    if stereo.ndim != 2 or stereo.shape[1] != 2 or not len(stereo) or not np.isfinite(stereo).all():
        raise ValueError("Expected a finite stereo impulse response")
    length = 1 << (max(len(stereo), rate) - 1).bit_length()
    freq = np.fft.rfftfreq(length, 1 / rate)
    power = abs(np.fft.rfft(stereo.astype(np.float64), length, axis=0)) ** 2
    bands = {}
    for name, (lo, hi) in BANDS.items():
        bins = (freq >= lo) & (freq <= hi)
        mean = np.average(power[bins], weights=1 / freq[bins], axis=0)
        if np.any(mean <= 0):
            raise ValueError("Silent ear in a measured band")
        levels = 10 * np.log10(mean)
        bands[name] = dict(left_db=float(levels[0]), right_db=float(levels[1]),
                           left_minus_right_db=float(levels[0] - levels[1]))
    return bands


def midband_comparison(measurements, mirrored_pose=None):
    other = measurements if mirrored_pose is None else mirrored_pose
    pairs = [("centre", "M+000", "M+000"), ("in_phase_front_pair", "M+030/M-030", "M+030/M-030")]
    for left, right in [("M+030", "M-030"), ("M+090", "M-090")]:
        pairs.append((left + " vs " + right, left, right))
        if mirrored_pose is not None:
            pairs.append((right + " vs " + left, right, left))
    biases, ear_differences = {}, {}
    for label, source, mirror in pairs:
        a, b = measurements[source][MID], other[mirror][MID]
        biases[label] = (a["left_minus_right_db"] + b["left_minus_right_db"]) / 2
        ear_differences[label] = dict(left_vs_right=a["left_db"] - b["right_db"],
                                      right_vs_left=a["right_db"] - b["left_db"])
    return dict(midband_bias_db=biases, mirror_ear_differences_db=ear_differences)


def expected_tail_frames(prepared_tail, calibration, layouts):
    """room-check includes the longest electrical tail across all calibrated layouts."""
    if calibration is None:
        return prepared_tail
    electrical = {}
    for layout, trims in calibration["layouts"].items():
        channels = layouts[layout]
        if len(trims) != len(channels):
            raise ValueError(f"Unexpected calibration channel count for {layout}")
        taps = {channel["speaker_label"]: calibration["lfe_fir"]["shape"][0]
                for channel in channels if channel["is_lfe"]}
        if layout == "22.2":
            taps.update({label: sub["fir"]["shape"][0] for label, sub in calibration.get("spatial_lfe", {}).items()})
        electrical[layout] = max(
            trim["delay_frames"] + taps.get(channel["speaker_label"], 1) - 1
            for channel, trim in zip(channels, trims))
    return prepared_tail - max(electrical.values()) + electrical.get("22.2", 0)


def yaw_response_correct(forward, left, right, turn):
    def ild(feeds, channel):
        return feeds[channel][MID]["left_minus_right_db"]
    # Near a half-turn the centre approaches the median plane again. The side
    # speakers then give the stronger lateral cue, including at exactly 180°.
    if turn <= 135:
        return ild(left, "M+000") < ild(forward, "M+000") < ild(right, "M+000")
    return all(ild(pose, "M+090") < 0 < ild(pose, "M-090") for pose in (left, right))


def measure_pose(cli, manifest, hrir, labels, rate, work, yaw, tail_frames):
    result = {}
    fingerprints = {}
    for feed in FEEDS:
        samples = np.zeros((rate // 20, len(labels)), dtype="<i2")
        samples[rate // 100, [labels.index(label) for label in feed]] = 4096
        source, output = work / "input.wav", work / "output.wav"
        with wave.open(str(source), "wb") as w:
            w.setparams((len(labels), 2, rate, len(samples), "NONE", "not compressed"))
            w.writeframes(samples.tobytes())
        command = [cli, "render", "-i", source, "-o", output, "--input-layout", "22.2",
                   "--renderer", "room-binaural", "--room", manifest, "--room-hrir", hrir,
                   "--room-quality", "exact", "--listener-yaw", str(yaw), "--no-peak-limit", "--output-bit-depth", "f32"]
        proc = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        if proc.returncode:
            raise ValueError(proc.stdout.decode("utf-8", errors="replace"))
        with warnings.catch_warnings():
            warnings.filterwarnings("ignore", message=r"Chunk \(non-data\) not understood, skipping it\.",
                                    category=wavfile.WavFileWarning)
            actual_rate, stereo = wavfile.read(output)
        output.unlink()
        if actual_rate != rate or stereo.dtype != np.float32:
            raise ValueError("Unexpected native output rate or sample format")
        name = "/".join(feed)
        expected = len(samples) + tail_frames
        if len(stereo) != expected:
            raise ValueError(f"{name} at yaw {yaw}: expected {expected} frames including the {tail_frames}-frame "
                             f"tail, got {len(stereo)}")
        result[name] = ear_levels(stereo, rate)
        fingerprints[name] = hashlib.sha256(stereo.astype("<f4", copy=False).tobytes()).hexdigest()
    return dict(yaw_degrees=yaw, feeds=result, impulse_response_sha256=fingerprints)


def receiver_report(cli, manifest, hrir, room, layouts, work, turn):
    info = json.loads(subprocess.check_output([cli, "room-check", manifest, "--hrir", hrir, "--quality", "exact"]))
    tail = expected_tail_frames(info["tail_frames"], room.get("speaker_calibration"), layouts)
    labels = [channel["speaker_label"] for channel in layouts["22.2"]]

    def measure(yaw):
        return measure_pose(cli, manifest, hrir, labels, room["sample_rate"], work, yaw, tail)

    front = measure(0)
    feeds = front["feeds"]
    front.update(midband_comparison(feeds))
    comparisons = [front]
    correct_side = all(feeds[left][MID]["left_minus_right_db"] > 0 > feeds[right][MID]["left_minus_right_db"]
                       for left, right in [("M+030", "M-030"), ("M+090", "M-090")])
    report = dict(hrir_hash=info["hrir_hash"], tail_frames=tail, facing_forward=front,
                  lateral_sources_favour_the_nearer_ear=correct_side)
    if turn:
        left, right = measure(turn), measure(-turn)
        turned = midband_comparison(left["feeds"], right["feeds"])
        turned.update(left=left, right=right, yaw_response_correct=yaw_response_correct(
            feeds, left["feeds"], right["feeds"], turn))
        report["turned"] = turned
        comparisons.append(turned)
    report["max_abs_midband_bias_db"] = max(abs(v) for c in comparisons for v in c["midband_bias_db"].values())
    report["max_abs_mirror_ear_difference_db"] = max(abs(v) for c in comparisons
                                                     for ears in c["mirror_ear_differences_db"].values()
                                                     for v in ears.values())
    return report


def balance_passed(receiver, limit_db):
    return (receiver["max_abs_midband_bias_db"] <= limit_db
            and receiver["max_abs_mirror_ear_difference_db"] <= limit_db
            and receiver["lateral_sources_favour_the_nearer_ear"]
            and ("turned" not in receiver or receiver["turned"]["yaw_response_correct"]))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mradm", type=Path, required=True, help="Release mradm executable")
    parser.add_argument("--room", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--limit-db", type=float, default=0.1, help="500–2000 Hz tolerance for the symmetric receiver")
    parser.add_argument("--turn-degrees", type=float, default=30, help="also test opposing yaw angles (0 for forward only)")
    parser.add_argument("--hrir", type=Path, help="also report levels for this listener")
    args = parser.parse_args()
    if not np.isfinite(args.limit_db) or args.limit_db < 0:
        parser.error("--limit-db must be finite and nonnegative")
    if not 0 <= args.turn_degrees <= 180:
        parser.error("--turn-degrees must be between 0 and 180")
    cli, manifest = args.mradm.resolve(), args.room.resolve()
    room_bytes = manifest.read_bytes()
    room = json.loads(room_bytes)
    rate = room["sample_rate"]
    catalog = json.loads(subprocess.check_output([cli, "input-layouts", "--format", "json"]))
    layouts = {layout["id"]: layout["channels"] for layout in catalog["layouts"]}
    with tempfile.TemporaryDirectory(prefix="room-balance-") as tmp:
        work = Path(tmp)
        sym = receiver_report(cli, manifest, symmetric_receiver(work, rate), room, layouts, work, args.turn_degrees)
        report = dict(schema="mradm.room-binaural-balance", version=1, sample_rate=rate,
                      room_manifest_sha256=hashlib.sha256(room_bytes).hexdigest(),
                      cli_sha256=hashlib.sha256(cli.read_bytes()).hexdigest(), limit_db=args.limit_db,
                      symmetric_receiver=sym, passed=balance_passed(sym, args.limit_db))
        if args.hrir:
            report["listener_observation"] = receiver_report(cli, manifest, args.hrir.resolve(), room,
                                                             layouts, work, args.turn_degrees)
    args.output.write_text(json.dumps(report, indent=2, allow_nan=False) + "\n", encoding="utf-8")
    print(json.dumps({"passed": report["passed"], "max_abs_symmetric_midband_bias_db": sym["max_abs_midband_bias_db"],
                      "max_abs_mirror_ear_difference_db": sym["max_abs_mirror_ear_difference_db"]}))
    return 0 if report["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
