"""Measure the two physical 22.2 subwoofers at an ideal head-centre receiver."""
import hashlib
import json
import math
import subprocess

import numpy as np
from scipy.interpolate import PchipInterpolator
from scipy.optimize import least_squares


CENTRES = np.array([20, 25, 31.5, 40, 50, 63, 80, 100, 125])


def measure(probe, room_file, az, el, distance, work):
    out = work / "omni.f32"
    meta = json.loads(subprocess.check_output([probe, room_file, str(az), str(el), str(distance), out]))
    response = np.fromfile(out, dtype="<f4").reshape(meta["frames"], 3).sum(axis=1, dtype=np.float64)
    out.unlink()
    return response, meta["distance_m"]


def fit_subwoofer(rate, main, sub, geometric_delay, centre_delay):
    # Fit the measured pink-weighted power in overlapping LF analysis bands.
    # A smooth causal shelf returns to unity above the LFE range.
    n = 1 << (max(len(main), len(sub), rate * 4) - 1).bit_length()
    f = np.fft.rfftfreq(n, 1 / rate)
    use = (f >= 20) & (f <= 120)
    hz = f[use]
    c, s = (np.fft.rfft(h, n)[use] for h in (main, sub))
    edge = 2 ** (1 / 6)
    weights = np.array([((hz >= fc / edge) & (hz <= fc * edge)) / hz for fc in CENTRES] + [1 / hz])
    target = weights @ abs(c) ** 2
    if np.any(target <= 0) or np.any(weights @ abs(s) ** 2 <= 0):
        raise ValueError("Cannot calibrate a silent main speaker or subwoofer band")
    knots = np.log2([10, *CENTRES, 250, 500])

    def curve(levels, frequencies):
        spline = PchipInterpolator(knots, [levels[0], *levels, 0, 0])
        return spline(np.log2(np.clip(frequencies, 10, 500)))

    def relative(power):
        return 10 * np.log10((weights @ power) / target)

    def residual(levels):
        power = abs(s) ** 2 * 10 ** (curve(levels, hz) / 10)
        return np.r_[relative(power) - 10, 0.025 * np.diff(levels, n=2)]

    fit = least_squares(residual, np.full(len(CENTRES), 8.), bounds=(-18, 18))
    if not fit.success:
        raise ValueError("The spatial LFE fit did not converge")
    cep = np.fft.irfft(curve(fit.x, f) * (math.log(10) / 20), n)
    cep[1:n // 2] *= 2
    cep[n // 2 + 1:] = 0
    fir = np.fft.irfft(np.exp(np.fft.rfft(cep)), n)[:rate].copy()
    fade = rate // 100
    fir[-fade:] *= 0.5 + 0.5 * np.cos(np.linspace(0, np.pi, fade))
    transfer = s * np.fft.rfft(fir, n)[use]
    trim = 10 - relative(abs(transfer) ** 2)[-1]
    levels = relative(abs(transfer) ** 2) + trim
    phase = (hz >= 40) & (hz <= 100)
    h = hz[phase]
    cross = np.conj(c[phase]) * transfer[phase] / h
    norm = np.sqrt(np.sum(abs(c[phase]) ** 2 / h) * np.sum(abs(transfer[phase]) ** 2 / h))
    # Compensate propagation first, then find the most coherent causal delay
    # over the same +/-4 ms window as the front-reference calibration.
    middle = max(0, round(geometric_delay + centre_delay))
    window = round(0.004 * rate)
    delays = np.arange(max(0, middle - window), min(rate, middle + window) + 1)
    if len(delays) == 0:
        raise ValueError("Spatial LFE alignment exceeds the supported delay")
    scores = [np.real(np.sum(cross * np.exp(-2j * np.pi * h * (d - centre_delay) / rate))) / norm for d in delays]
    best = int(np.argmax(scores))
    return fir, dict(delay_frames=int(delays[best]), gain_db=float(trim)), {
        "relative_levels_db": levels.tolist(), "phase_agreement_40_100_hz": float(scores[best]),
        "geometric_delay_frames": middle, "shelf_control_db": fit.x.tolist()}


def measure_pair(room_file, room, channels, probe, work):
    rate = room["sample_rate"]
    trims = room["speaker_calibration"]["layouts"]["22.2"]
    centre = trims[next(i for i, c in enumerate(channels) if c["speaker_label"] == "M+000")]
    front = room["dimensions"][0] - room["listener"][0] - room["boundary_clearance"]
    main, front = measure(probe, room_file, 0, 0, front, work)
    main *= 10 ** (centre["gain_db"] / 20)
    report = {"receiver": "ideal omni at listener", "reference": "M+000", "target_db": 10,
              "centres_hz": CENTRES.tolist(), "aggregate_band_hz": [20, 120],
              "probe_sha256": hashlib.sha256(probe.read_bytes()).hexdigest()}
    spatial = {}
    for i, channel in enumerate(channels):
        if not channel["is_lfe"]:
            continue
        label = channel["speaker_label"]
        az, el = channel["azimuth"], channel["elevation"]
        # Leave one micrometre inside a constrained wall for Cartesian f32 conversion.
        _, radius = measure(probe, room_file, az, el, room["reference_distance"], work)
        radius = max(room["minimum_distance"], min(room["reference_distance"], radius) - 1e-6)
        sub, distance = measure(probe, room_file, az, el, radius, work)
        geometric = (front - distance) * rate / room["speed_of_sound"]
        fir, trims[i], report[label] = fit_subwoofer(rate, main, sub, geometric, centre["delay_frames"])
        name = f"speaker-{label.lower()}.f64"
        data = fir.astype("<f8").tobytes()
        (work / name).write_bytes(data)
        spatial[label] = {"azimuth": az, "elevation": el, "distance_metres": radius,
                          "fir": {"file": name, "dtype": "<f8", "shape": [len(fir)], "bytes": len(data),
                                  "sha256": hashlib.sha256(data).hexdigest()}}
    return spatial, report
