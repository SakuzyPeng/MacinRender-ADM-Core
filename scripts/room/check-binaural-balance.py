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


def midband_bias(measurements, mirrored_pose=None):
    def ild(feeds, name):
        return feeds[name][MID]["left_minus_right_db"]
    other = measurements if mirrored_pose is None else mirrored_pose
    errors = {}
    for source, label in [("M+000", "centre"), ("M+030/M-030", "in_phase_front_pair")]:
        errors[label] = (ild(measurements, source) + ild(other, source)) / 2
    for left, right in [("M+030", "M-030"), ("M+090", "M-090")]:
        errors[left + " vs " + right] = (ild(measurements, left) + ild(other, right)) / 2
        if mirrored_pose is not None:
            errors[right + " vs " + left] = (ild(measurements, right) + ild(other, left)) / 2
    return errors


def measure_pose(cli, manifest, hrir, labels, rate, work, yaw):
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
        result[name] = ear_levels(stereo, rate)
        fingerprints[name] = hashlib.sha256(stereo.astype("<f4", copy=False).tobytes()).hexdigest()
    return dict(yaw_degrees=yaw, feeds=result, impulse_response_sha256=fingerprints)


def receiver_report(cli, manifest, hrir, labels, rate, work, turn):
    info = json.loads(subprocess.check_output([cli, "room-check", manifest, "--hrir", hrir, "--quality", "exact"]))
    front = measure_pose(cli, manifest, hrir, labels, rate, work, 0)
    feeds = front["feeds"]
    front["midband_bias_db"] = midband_bias(feeds)
    errors = list(front["midband_bias_db"].values())
    correct_side = all(feeds[left][MID]["left_minus_right_db"] > 0 > feeds[right][MID]["left_minus_right_db"]
                       for left, right in [("M+030", "M-030"), ("M+090", "M-090")])
    report = dict(hrir_hash=info["hrir_hash"], facing_forward=front, lateral_sources_favour_the_nearer_ear=correct_side)
    if turn:
        left = measure_pose(cli, manifest, hrir, labels, rate, work, turn)
        right = measure_pose(cli, manifest, hrir, labels, rate, work, -turn)
        biases = midband_bias(left["feeds"], right["feeds"])
        report["turned"] = dict(left=left, right=right, midband_bias_db=biases)
        errors.extend(biases.values())
    report["max_abs_midband_bias_db"] = max(abs(x) for x in errors)
    return report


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
    room = manifest.read_bytes()
    rate = json.loads(room)["sample_rate"]
    catalog = json.loads(subprocess.check_output([cli, "input-layouts", "--format", "json"]))
    layout = next(l for l in catalog["layouts"] if l["id"] == "22.2")
    labels = [channel["speaker_label"] for channel in layout["channels"]]
    with tempfile.TemporaryDirectory(prefix="room-balance-") as tmp:
        work = Path(tmp)
        sym = receiver_report(cli, manifest, symmetric_receiver(work, rate), labels, rate, work, args.turn_degrees)
        report = dict(schema="mradm.room-binaural-balance", version=1, sample_rate=rate,
                      room_manifest_sha256=hashlib.sha256(room).hexdigest(),
                      cli_sha256=hashlib.sha256(cli.read_bytes()).hexdigest(), limit_db=args.limit_db,
                      symmetric_receiver=sym, passed=(sym["max_abs_midband_bias_db"] <= args.limit_db
                                                      and sym["lateral_sources_favour_the_nearer_ear"]))
        if args.hrir:
            report["listener_observation"] = receiver_report(cli, manifest, args.hrir.resolve(), labels,
                                                             rate, work, args.turn_degrees)
    args.output.write_text(json.dumps(report, indent=2, allow_nan=False) + "\n", encoding="utf-8")
    print(json.dumps({"passed": report["passed"], "max_abs_symmetric_midband_bias_db": sym["max_abs_midband_bias_db"]}))
    return 0 if report["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
