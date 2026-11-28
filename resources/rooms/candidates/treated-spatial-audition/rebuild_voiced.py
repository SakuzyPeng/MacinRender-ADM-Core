"""Rebuild the audition late FIR from a public template or two prepared reference fields."""
import argparse
import hashlib
import json
import math
from pathlib import Path
import subprocess
import sys
import tempfile

import numpy as np
import torch
from direction_mix import checked_mix_input, mix_directions

PACKAGE = Path(__file__).resolve().parent


def read_late(path):
    room = json.loads(path.read_bytes())
    asset = room["assets"]["late"]
    data = (path.parent / asset["file"]).read_bytes()
    if hashlib.sha256(data).hexdigest() != asset["sha256"]:
        raise ValueError("Late FIR digest mismatch")
    return room, np.frombuffer(data, asset["dtype"]).reshape(asset["shape"])


def calibrated_neutral(room, field, recipe, measured_energy=None):
    rate = str(room["sample_rate"])
    if hashlib.sha256(field).hexdigest() != recipe["late_sha256"][rate]:
        raise ValueError("Neutral late FIR digest mismatch")
    energy = recipe["late_energy"][rate] if "late_energy" in recipe else measured_energy
    if measured_energy is not None and not math.isclose(measured_energy, energy, rel_tol=1e-12):
        raise ValueError("Rebuilt neutral late energy differs from the audition calibration")
    return {**room, "late_energy": energy}, field


def basis(points, knots):
    index = np.clip(np.searchsorted(knots, points, side="right") - 1, 0, len(knots) - 2)
    weight = np.clip((points - knots[index]) / (knots[index + 1] - knots[index]), 0, 1)
    rows = np.arange(len(points))
    weights = np.zeros((len(points), len(knots)), dtype=np.float32)
    weights[rows, index] = 1 - weight
    weights[rows, index + 1] = weight
    return torch.from_numpy(weights).double()


class LateSpectrum:
    """Reuse the reference STFT and interpolation weights for every source anchor."""

    def __init__(self, field, rate, settings):
        size = 4096 * rate // 48000
        self.hop = 512 * rate // 48000
        self.window = torch.hann_window(size, dtype=torch.float64)
        self.frames = field.shape[-1]
        self.spectrum = torch.stft(torch.from_numpy(field), size, hop_length=self.hop, window=self.window,
                                   return_complex=True, pad_mode="constant")
        hz = np.fft.rfftfreq(size, 1 / rate)
        self.frequency = basis(np.log2(np.maximum(hz, 20)), np.log2(np.maximum(settings["frequency_hz"], 20)))
        self.time = basis(np.arange(self.spectrum.shape[-1]) * self.hop / rate, np.array(settings["time_s"])).T
        phase = np.zeros_like(hz)
        phase[1:-1] = np.exp(-0.5 * (np.log2(hz[1:-1] / 50) / 0.5) ** 2)
        self.phase_shape = torch.from_numpy(phase)

    def apply(self, control_db, phase_degrees):
        gain = (self.frequency @ torch.as_tensor(control_db, dtype=torch.float64) @ self.time) * (math.log(10) / 20)
        phase = (math.pi / 180 * phase_degrees) * self.phase_shape
        return torch.istft(self.spectrum * (gain + 1j * phase[:, None]).exp(), len(self.window),
                           hop_length=self.hop, window=self.window, length=self.frames).numpy()


def voiced_field(ray, neutral, settings, *, before_direction_mix=False):
    room, raw = ray
    reference_room, reference = neutral
    rate = room["sample_rate"]
    origin = round(reference_room["late_predelay_seconds"] * rate)
    if (rate != reference_room["sample_rate"] or raw.ndim != 3 or reference.ndim != 2
            or raw.shape[1] != reference.shape[0] or origin < 0 or origin + reference.shape[1] > raw.shape[2]):
        raise ValueError("Incompatible room rate or late FIR shape")
    directions = room["assets"]["late_directions"]["sha256"]
    if directions != reference_room["assets"]["late_directions"]["sha256"]:
        raise ValueError("Direction basis differs")

    source = raw.astype(np.float64) * np.sqrt(room["late_energy"] / raw.shape[1])
    reference = reference.astype(np.float64) * np.sqrt(reference_room["late_energy"] / reference.shape[0])
    result = source - source.mean(axis=0, keepdims=True)
    spectrum = LateSpectrum(reference, rate, settings)
    common = np.array(settings["control_db"])
    for i, anchor in enumerate(result):
        controls = common + np.array(settings["anchor_db"][i])[:, None]
        phase = settings["low_carrier_phase_deg"] + settings["anchor_phase"][i]
        anchor[:, origin:origin + spectrum.frames] += spectrum.apply(controls, phase)
    energy = float(np.mean(np.sum(result * result, axis=(1, 2))))
    unbalanced = (result / np.sqrt(energy / raw.shape[1])).astype("<f4")
    balance = settings["direction_balance"]
    if before_direction_mix:
        return checked_mix_input(unbalanced, balance, rate, directions), energy
    return mix_directions(unbalanced, balance, rate, directions), energy


def build(ray_room, neutral_room, settings, *, before_direction_mix=False):
    torch.set_num_threads(2)
    neutral = read_late(neutral_room)
    recipe = settings.get("neutral_reference", {})
    if "late_energy" in recipe:
        neutral = calibrated_neutral(*neutral, recipe)
    return voiced_field(read_late(ray_room), neutral, settings, before_direction_mix=before_direction_mix)


def rebuild_from_template(template, settings, work, jobs, *, before_direction_mix=False):
    template_data = template.read_bytes()
    rate = json.loads(template_data)["sample_rate"]
    if rate not in (48000, 96000):
        raise ValueError("Expected a 48 or 96 kHz room template")
    published = json.loads((PACKAGE / str(rate) / "room.json").read_bytes())
    if hashlib.sha256(template_data).hexdigest() != published["generation"]["template_manifest_sha256"]:
        raise ValueError("Expected the original template for this audition package")
    generator = PACKAGE.parents[3] / "scripts/room/generate-room.py"

    def generate(definition, destination, *options):
        subprocess.run([sys.executable, "-B", generator, "--template-package", template, "--definition", definition,
                        "--jobs", str(jobs), "--output", destination, *options], check=True, stdout=sys.stderr)
        return read_late(destination / "room.json")

    spatial_definition = PACKAGE / str(rate) / "definition.json"
    recipe = settings["neutral_reference"]
    definition = json.loads(spatial_definition.read_bytes())
    definition.update(id="treated-spatial-audition-neutral", name="Neutral late reference",
                      kind="hybrid-shoebox-v2", late_energy="ray-reference")
    definition["late"].update(rays=recipe["rays"], histogram_seconds=recipe["histogram_seconds"])
    del definition["late"]["source_positions"]  # Shared field over the generator's reference positions.
    neutral_definition = work / "neutral-definition.json"
    neutral_definition.write_text(json.dumps(definition, indent=2) + "\n", encoding="utf-8")
    reference_room, raw = generate(neutral_definition, work / "neutral")
    torch.set_num_threads(2)
    reference = LateSpectrum(raw.astype(np.float64), rate, settings).apply(recipe["control_db"],
                                                                          recipe["low_carrier_phase_deg"])
    fade = rate // 200
    reference[:, -fade:] *= np.linspace(1, 0, fade)
    energy = float(np.mean(np.sum(reference ** 2, axis=1)))
    reference = (reference / np.sqrt(energy)).astype("<f4")
    measured_energy = reference_room["late_energy"] * (recipe["ray_late_energy_scale"] * energy)
    neutral = calibrated_neutral(reference_room, reference, recipe, measured_energy)

    ray = generate(spatial_definition, work / "spatial", "--spatial-field-version", "1")
    field, energy = voiced_field(ray, neutral, settings, before_direction_mix=before_direction_mix)
    expected = (published["generation"]["late_direction_balance"]["input_late_sha256"] if before_direction_mix
                else published["assets"]["late"]["sha256"])
    if (hashlib.sha256(field).hexdigest() != expected
            or not math.isclose(energy, published["late_energy"], rel_tol=1e-12)):
        raise ValueError("Rebuilt late FIR or late energy differs from the audition package")
    return field, energy


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sources = parser.add_mutually_exclusive_group(required=True)
    sources.add_argument("--template-package", type=Path, help="original room.json in the repository")
    sources.add_argument("--ray-room", type=Path, help="previously generated spatial ray room.json")
    parser.add_argument("--neutral-room", type=Path, help="calibrated neutral room.json for --ray-room")
    parser.add_argument("--settings", type=Path, default=PACKAGE / "controls-final.json")
    parser.add_argument("--jobs", type=int, default=1, help="worker count for ray generation")
    parser.add_argument("--before-direction-mix", action="store_true", help="write the verified input to direction_mix.py")
    parser.add_argument("--output", type=Path, required=True, help="new late.f32")
    args = parser.parse_args()
    if bool(args.ray_room) != bool(args.neutral_room):
        parser.error("--ray-room and --neutral-room must be supplied together")
    if args.output.exists():
        parser.error(f"Output already exists: {args.output}")
    settings = json.loads(args.settings.read_bytes())
    if args.template_package:
        with tempfile.TemporaryDirectory(prefix="room-authoring-", dir=args.output.parent) as tmp:
            field, energy = rebuild_from_template(args.template_package, settings, Path(tmp), args.jobs,
                                                  before_direction_mix=args.before_direction_mix)
    else:
        field, energy = build(args.ray_room, args.neutral_room, settings, before_direction_mix=args.before_direction_mix)
    with args.output.open("xb") as destination:
        field.tofile(destination)
    print(json.dumps(dict(late_energy=energy, sha256=hashlib.sha256(field).hexdigest())))


if __name__ == "__main__":
    main()
