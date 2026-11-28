#!/usr/bin/env python3
"""Generate a finite hybrid-shoebox-v1 or zoned hybrid-shoebox-v2 package from a room definition.

The template package provides verified band synthesis, propagation kernels, EQ
and world directions. The new seeded octave-decay or ray-traced (ray-energy-v1,
ray_energy.py) late field is a new acoustic preset; it does not inherit the
reference room's validation claims.
"""
from __future__ import annotations

import argparse
from contextlib import contextmanager
import hashlib
import json
from pathlib import Path
import shutil
import sys
import tempfile
import time

import numpy as np
import scipy
from scipy.signal import fftconvolve


def read_asset(root, entry):
    name = entry["file"]
    if not name or name in (".", "..") or any(c in name for c in "/\\:\0"):
        raise ValueError("asset name must be a flat relative name")
    payload = (root / name).read_bytes()
    if len(payload) != entry["bytes"] or hashlib.sha256(payload).hexdigest() != entry["sha256"]:
        raise ValueError(f"asset integrity failure: {name}")
    array = np.frombuffer(payload, dtype=entry["dtype"]).reshape(entry["shape"])
    if array.dtype.kind == "f" and not np.isfinite(array).all():
        raise ValueError(f"nonfinite array: {name}")
    return array


def orthogonal_mix(field, weights, decay_rate=0., sample_rate=48000):
    """One common orthogonal transform of directional FIRs; never row-normalize.

    The Householder reflection maps the omni sum vector to the requested vector,
    preserving the sum of squared directional samples at every time instant.
    An optional common exponential tilt changes decay, equally in all directions.
    """
    field = np.asarray(field, dtype=np.float64)
    target = np.asarray(weights, dtype=np.float64)
    if (field.ndim != 2 or target.shape != (len(field),) or not np.isfinite(target).all()
            or not np.isfinite(field).all() or not np.isfinite(decay_rate) or abs(decay_rate) > 3):
        raise ValueError("invalid orthogonal late-field parameters")
    length = np.linalg.norm(target)
    if not np.isfinite(length) or length <= 1e-12:
        raise ValueError("late mix vector must have nonzero length")
    target = target * np.sqrt(len(target)) / length
    normal = np.ones(len(target)) - target
    norm2 = np.dot(normal, normal)
    mixed = field.copy() if norm2 < 1e-24 else field - (2 / norm2) * np.outer(normal, normal @ field)
    original_energy = np.sum(field * field, axis=0)
    error = float(np.max(np.abs(np.sum(mixed * mixed, axis=0) - original_energy))
                  / max(float(np.max(original_energy)), 1e-30))
    if error > 1e-12:
        raise ValueError("orthogonal late-field energy check failed")
    mixed *= np.exp(-decay_rate * np.arange(field.shape[1], dtype=np.float64) / sample_rate)
    return mixed, error


def noise_field(late, bands, directions, sample_rate=48000):
    rt = np.asarray(late["rt60_seconds"], dtype=np.float64)
    energy = np.asarray(late["band_energy"], dtype=np.float64)
    if rt.shape != (8,) or energy.shape != (8,) or not np.isfinite(rt).all() or not np.isfinite(energy).all():
        raise ValueError("late RT60 and energy require eight finite values")
    if np.any(rt < 0.05) or np.any(rt > 3) or np.any(energy < 0) or not energy.sum() > 0:
        raise ValueError("invalid late decay/energy")
    duration = float(late["duration_seconds"])
    if not np.isfinite(duration) or not 0.1 <= duration <= 10 or duration < rt.max():
        raise ValueError("finite tail duration must be 0.1..10 seconds and at least the longest RT60")
    frames = int(round(duration * sample_rate))
    rng = np.random.Generator(np.random.PCG64(int(late["seed"])))
    time = np.arange(frames, dtype=np.float64) / sample_rate
    field = np.zeros((len(directions), frames), dtype=np.float64)
    # No feedback network is exported: all state has explicit finite support.
    for channel in range(len(directions)):
        for band in range(8):
            noise = rng.standard_normal(frames + bands.shape[1] - 1)
            filtered = fftconvolve(noise, bands[band], mode="valid")
            field[channel] += filtered * np.exp(-np.log(1000.) * time / rt[band]) * np.sqrt(energy[band])
    fade = min(sample_rate // 200, frames)
    field[:, -fade:] *= np.linspace(1., 0., fade, dtype=np.float64)
    # One shared calibration of the late field, not per-direction/ear HRIR normalization.
    mean_energy = np.mean(np.sum(field * field, axis=1))
    if not np.isfinite(mean_energy) or mean_energy <= 0:
        raise ValueError("late field has no finite energy")
    field /= np.sqrt(mean_energy)
    return field


def ray_energy_module():
    # A plain import, so that --jobs workers (spawned on macOS) can resolve the pickled tasks.
    directory = str(Path(__file__).resolve().parent)
    if directory not in sys.path:
        sys.path.insert(0, directory)
    import ray_energy
    return ray_energy, hashlib.sha256(Path(ray_energy.__file__).read_bytes()).hexdigest()


def common_eq(points, rate):
    """Shared physical-frequency response in dB; export a causal minimum-phase FIR."""
    if not points:
        return np.ones(1, dtype="<f8")
    curve = np.asarray(points, dtype=np.float64)
    if (curve.ndim != 2 or curve.shape[1] != 2 or len(curve) < 2 or not np.isfinite(curve).all()
            or curve[0, 0] != 0 or np.any(np.diff(curve[:, 0]) <= 0) or np.any(np.abs(curve[:, 1]) > 18)):
        raise ValueError("common_eq requires ordered frequency/gain pairs starting at 0 Hz within +/-18 dB")
    length = 1 << (2 * rate - 1).bit_length()
    freqs = np.fft.rfftfreq(length, 1 / rate)
    log_mag = np.interp(freqs, curve[:, 0], curve[:, 1]) * (np.log(10.) / 20.)
    cepstrum = np.fft.irfft(log_mag)
    cepstrum[1:length // 2] *= 2
    cepstrum[length // 2 + 1:] = 0
    impulse = np.fft.irfft(np.exp(np.fft.rfft(cepstrum)))[:rate // 3 + 1].copy()
    fade = rate // 200
    impulse[-fade:] *= np.linspace(1., 0., fade)
    return impulse.astype("<f8")


@contextmanager
def package_directory(target):
    """Reserve a new directory and publish its manifest after all verified files are in place."""
    target.mkdir(parents=True, exist_ok=False)
    installed = []
    try:
        with tempfile.TemporaryDirectory(dir=target) as temp:
            stage = Path(temp)
            yield stage
            for path in sorted(stage.iterdir(), key=lambda p: p.name == "room.json"):
                destination = target / path.name
                path.rename(destination)
                installed.append(destination)
    except BaseException:
        for path in installed:
            path.unlink(missing_ok=True)
        target.rmdir()
        raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--template-package", type=Path, required=True, help="existing room.json")
    parser.add_argument("--definition", type=Path, required=True, help="copy/edit room-template.json")
    parser.add_argument("--output", type=Path, required=True, help="new directory")
    parser.add_argument("--include-hrir", action="store_true", help="copy the default HRIR binding into the new package")
    parser.add_argument("--spatial-field-version", type=int, choices=(1, 2), default=2,
                        help="spatial FIR authoring version (1 reproduces the published audition candidate)")
    parser.add_argument("--jobs", type=int, default=1,
                        help="ray-energy-v1 worker processes (1..256); the output does not depend on it")
    args = parser.parse_args()
    if not 1 <= args.jobs <= 256:
        raise ValueError("--jobs must be within 1..256")
    if args.output.exists():
        raise ValueError("output directory already exists")
    base = json.loads(args.template_package.read_text(encoding="utf-8"))
    definition_bytes = args.definition.read_bytes()
    definition = json.loads(definition_bytes)
    if ((base.get("schema"), base.get("version"), base.get("kind")) != (
            "mradm.room", 1, "hybrid-shoebox-v1") or base.get("sample_rate") not in (48000, 96000)):
        raise ValueError("unsupported template package")
    if definition.get("schema") != "mradm.room-definition" or definition.get("version") not in (1, 2):
        raise ValueError("unsupported room definition")
    fields = ("id", "name", "dimensions", "listener", "speed_of_sound", "reference_distance", "minimum_distance",
              "boundary_clearance", "reflection_order", "absorption", "early_fade_seconds", "late_predelay_seconds",
              "late_energy")
    zoned = definition["version"] == 2
    kind = definition.get("kind", "hybrid-shoebox-v2" if zoned else "hybrid-shoebox-v1")
    if kind not in (("hybrid-shoebox-v2", "hybrid-shoebox-spatial-v1") if zoned else ("hybrid-shoebox-v1",)):
        raise ValueError("unsupported acoustic kind for this room definition")
    spatial = kind == "hybrid-shoebox-spatial-v1"
    if zoned:
        if definition["late"]["generator"] != "ray-energy-v1" or "absorption" in definition:
            raise ValueError("v2 rooms use one surface_model and ray-energy-v1")
        base["kind"] = kind
        base["surface_model"] = definition["surface_model"]
        del base["absorption"]
    for key in fields:
        if key != "absorption" or not zoned:
            base[key] = definition[key]
    if zoned:
        base["id"] += "-" + str(base["sample_rate"])
    dimensions = np.asarray(base["dimensions"], dtype=np.float64)
    listener = np.asarray(base["listener"], dtype=np.float64)
    absorption = np.asarray(base.get("absorption", []), dtype=np.float64)
    if dimensions.shape != (3,) or listener.shape != (3,) or (not zoned and absorption.shape != (6, 8)):
        raise ValueError("geometry or six-wall/eight-band absorption shape")
    if (not np.isfinite(dimensions).all() or not np.isfinite(listener).all() or
            not np.isfinite(absorption).all() or np.any(dimensions < 1) or np.any(dimensions > 50) or
            np.any(absorption < 0) or np.any(absorption > 1)):
        raise ValueError("invalid geometry/material values")
    margin = float(base["minimum_distance"]) + float(base["boundary_clearance"])
    if np.any(listener < margin) or np.any(listener > dimensions - margin):
        raise ValueError("listener must have clearance for the minimum source radius")
    late = definition["late"]
    match_ray_level = base["late_energy"] == "ray-reference"
    if match_ray_level and late["generator"] != "ray-energy-v1":
        raise ValueError("late_energy=ray-reference requires ray-energy-v1")
    source = args.template_package.parent
    arrays = {name: read_asset(source, entry) for name, entry in base["assets"].items()}
    mix_error = None
    ray_summary = ray_report = ray_tool = None
    started = time.perf_counter()
    if late["generator"] == "octave-decay-noise-v1":
        field = noise_field(late, arrays["bands"], arrays["late_directions"], base["sample_rate"])
    elif late["generator"] == "template-orthogonal-mix-v1":
        if late.get("template_late_sha256") != base["assets"]["late"]["sha256"]:
            raise ValueError("orthogonal mix requires the exact declared template late field")
        field, mix_error = orthogonal_mix(arrays["late"], late["mix_vector"],
                                         float(late.get("decay_rate_per_second", 0.)), base["sample_rate"])
    elif late["generator"] == "ray-energy-v1":
        ray, ray_tool = ray_energy_module()
        if spatial:
            import spatial_ray_field
            field, scatter, anchors, ray_summary, points = spatial_ray_field.generate(
                base, late, arrays["bands"], arrays["late_directions"], Path(__file__).parent, args.jobs,
                args.spatial_field_version)
            base["field_anchors_metres"] = anchors
            ray_report = dict(positions=points)
        else:
            field, ray_summary, ray_report = ray.generate(late, base, arrays["bands"], arrays["late_directions"],
                                                         Path(__file__).parent, args.jobs)
    else:
        raise ValueError("unsupported offline late-field generator")
    encoded = np.asarray(field, dtype="<f4", order="C")
    if not np.isfinite(encoded).all():
        raise ValueError("late field is outside finite float32 range")
    payload = encoded.tobytes()
    eq = common_eq(definition.get("common_eq", []), base["sample_rate"]) if zoned else None
    if match_ray_level:
        calibration = ray.late_level_reference(ray_summary, base["reference_distance"], base["sample_rate"],
                                              encoded, arrays["eq"] if eq is None else eq, 1.)
        base["late_energy"] = calibration["matched_late_energy"]
        if base["late_energy"] is None or not 0 < base["late_energy"] <= 16:
            raise ValueError("Ray-matched late energy exceeds the native room range")
    with package_directory(args.output) as output:
        for name, entry in base["assets"].items():
            if name != "late" and (not zoned or name != "eq"):
                shutil.copyfile(source / entry["file"], output / entry["file"])
        if zoned:
            eq_bytes = eq.tobytes()
            (output / "eq.f64").write_bytes(eq_bytes)
            base["assets"]["eq"] = dict(file="eq.f64", dtype="<f8", shape=[len(eq)], bytes=len(eq_bytes),
                                        sha256=hashlib.sha256(eq_bytes).hexdigest())
        (output / "late.f32").write_bytes(payload)
        if spatial:
            if not np.isfinite(scatter).all():
                raise ValueError("Nonfinite spatial early scatter")
            early_data = scatter.tobytes(order="C")
            (output / "early-scatter.f32").write_bytes(early_data)
            base["assets"]["early_scatter"] = dict(file="early-scatter.f32", dtype="<f4", shape=list(scatter.shape),
                                                    bytes=len(early_data), sha256=hashlib.sha256(early_data).hexdigest())
        base["assets"]["late"] = dict(file="late.f32", dtype="<f4", shape=list(field.shape), bytes=len(payload),
                                        sha256=hashlib.sha256(payload).hexdigest())
        base["generator"] = "mradm-generate-room-v1"
        base["generation"] = dict(template_manifest_sha256=hashlib.sha256(args.template_package.read_bytes()).hexdigest(),
                                   tool_sha256=hashlib.sha256(Path(__file__).read_bytes()).hexdigest(), definition_sha256=hashlib.sha256(definition_bytes).hexdigest(),
                                   numpy=np.__version__, scipy=scipy.__version__, late=late,
                                   orthogonal_energy_relative_error_before_tilt=mix_error)
        if zoned:
            base["generation"]["surface_tool_sha256"] = hashlib.sha256(
                Path(__file__).with_name("room_surfaces.py").read_bytes()).hexdigest()
        if ray_summary is not None:
            base["generation"]["ray_energy_tool_sha256"] = ray_tool
            base["generation"]["spatial_ray_energy" if spatial else "ray_energy"] = ray_summary
            if spatial:
                base["generation"]["spatial_ray_tool_sha256"] = hashlib.sha256(
                    Path(__file__).with_name("spatial_ray_field.py").read_bytes()).hexdigest()
        base["validation_scope"] = "New preset. Resource integrity only; requires independent acoustic validation."
        if args.include_hrir:
            hrir_name = base["default_hrir"]
            if not hrir_name or hrir_name in (".", "..") or any(c in hrir_name for c in "/\\:\0"):
                raise ValueError("default HRIR manifest must be a flat relative name")
            hrir = json.loads((source / hrir_name).read_text(encoding="utf-8"))
            for entry in hrir["assets"].values():
                read_asset(source, entry)
                shutil.copyfile(source / entry["file"], output / entry["file"])
            shutil.copyfile(source / hrir_name, output / hrir_name)
        (output / "room.json").write_text(json.dumps(base, ensure_ascii=False, indent=2, allow_nan=False) + "\n", encoding="utf-8")
        (output / "definition.json").write_bytes(definition_bytes)
        if ray_report is not None:
            # Per-run facts stay out of room.json, whose bytes are the runtime room identity.
            ray_report.update(seconds=time.perf_counter() - started, numpy=np.__version__, scipy=scipy.__version__)
            (output / "generation-report.json").write_text(
                json.dumps(ray_report, ensure_ascii=False, indent=2, allow_nan=False) + "\n", encoding="utf-8")
        if zoned:
            files = sorted(p for p in output.iterdir() if p.name != "generation-report.json")
            checksums = "".join(f"{hashlib.sha256(p.read_bytes()).hexdigest()}  {p.name}\n" for p in files)
            (output / "SHA256SUMS").write_bytes(checksums.encode("utf-8"))
    print(json.dumps(dict(room=str(args.output / "room.json"), hrir_included=args.include_hrir,
                         bytes=sum(p.stat().st_size for p in args.output.iterdir()))))


if __name__ == "__main__":
    main()
