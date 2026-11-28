"""Rebuild a spatial late FIR with a sum- and energy-preserving direction matrix."""
import argparse
import hashlib
import json
import math
from pathlib import Path

import numpy as np


def checked_mix_input(field, settings, rate, direction_sha256):
    source = np.ascontiguousarray(field, dtype="<f4")
    if source.ndim != 3 or not np.isfinite(source).all():
        raise ValueError("Expected finite spatial late FIRs in source, direction, sample order")
    if settings["direction_sha256"] != direction_sha256:
        raise ValueError("The correction belongs to a different direction basis")
    if (list(source.shape) != settings["input_shape"][str(rate)]
            or hashlib.sha256(source).hexdigest() != settings["input_late_sha256"][str(rate)]):
        raise ValueError("The correction belongs to a different late FIR")
    return source


def mix_directions(field, settings, rate, direction_sha256):
    source = checked_mix_input(field, settings, rate, direction_sha256)
    matrix = np.asarray(settings["matrix"], dtype=np.float64)
    count = source.shape[1]
    if (matrix.shape != (count, count) or not np.isfinite(matrix).all()
            or not np.allclose(matrix.T @ matrix, np.eye(count), atol=1e-11, rtol=0)
            or not np.allclose(matrix.sum(axis=0), 1., atol=1e-11, rtol=0)):
        raise ValueError("The matrix must conserve both directional energy and omni pressure")
    out = np.empty_like(source)
    for anchor, raw in enumerate(source):
        samples = raw.astype(np.float64)
        for direction, weights in enumerate(matrix):
            # Fixed reduction order makes the float32 FIR reproducible across BLAS implementations.
            pressure = np.zeros(raw.shape[-1], np.float64)
            for wave, weight in zip(samples, weights):
                pressure += wave * weight
            out[anchor, direction] = pressure
    if not np.isfinite(out).all():
        raise ValueError("Nonfinite balanced FIR")
    return out


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", type=Path, required=True, help="previous late.f32")
    parser.add_argument("--directions", type=Path, required=True, help="previous late-directions.f64")
    parser.add_argument("--settings", type=Path, required=True, help="controls file containing direction_balance")
    parser.add_argument("--sample-rate", type=int, required=True, choices=(48000, 96000))
    parser.add_argument("--output", type=Path, required=True, help="new late.f32")
    args = parser.parse_args()
    settings = json.loads(args.settings.read_bytes())["direction_balance"]
    shape = settings["input_shape"][str(args.sample_rate)]
    payload = args.input.read_bytes()
    expected_bytes = math.prod(shape) * np.dtype("<f4").itemsize
    if len(payload) != expected_bytes:
        raise ValueError(f"Expected {expected_bytes} late FIR bytes, got {len(payload)}")
    source = np.frombuffer(payload, dtype="<f4").reshape(shape)
    basis_hash = hashlib.sha256(args.directions.read_bytes()).hexdigest()
    out = mix_directions(source, settings, args.sample_rate, basis_hash)
    with args.output.open("xb") as destination:
        out.tofile(destination)
    print(json.dumps({"sha256": hashlib.sha256(out).hexdigest(), "shape": list(out.shape)}))


if __name__ == "__main__":
    main()
