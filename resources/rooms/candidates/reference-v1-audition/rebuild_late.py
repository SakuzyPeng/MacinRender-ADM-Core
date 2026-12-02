#!/usr/bin/env python3
"""Rebuild the balanced 30 ms / -9 dB v1 audition late FIR from an official v1 preset."""
import argparse
import hashlib
import json
import math
from pathlib import Path
import sys

import numpy as np

PACKAGE = Path(__file__).resolve().parent
TOOLS = PACKAGE.parents[3] / "scripts/room"
if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))
from direction_mix import mix_directions  # noqa: E402


def read_asset(root, entry):
    data = (root / entry["file"]).read_bytes()
    if len(data) != entry["bytes"] or hashlib.sha256(data).hexdigest() != entry["sha256"]:
        raise ValueError(f"Asset digest mismatch: {entry['file']}")
    return np.frombuffer(data, dtype=entry["dtype"]).reshape(entry["shape"])


def rebuild_from_template(template, settings):
    template_bytes = template.read_bytes()
    template_room = json.loads(template_bytes)
    rate = template_room["sample_rate"]
    if rate not in (48000, 96000):
        raise ValueError("Expected a 48 or 96 kHz v1 room template")
    published = json.loads((PACKAGE / str(rate) / "room.json").read_bytes())
    if hashlib.sha256(template_bytes).hexdigest() != published["generation"]["template_manifest_sha256"]:
        raise ValueError("Expected the pinned official v1 template for this audition package")
    raw = read_asset(template.parent, template_room["assets"]["late"])
    directions_sha = template_room["assets"]["late_directions"]["sha256"]
    read_asset(template.parent, template_room["assets"]["late_directions"])
    balanced = mix_directions(raw[None, :, :], settings["direction_balance"], rate, directions_sha)[0]
    energy = float(template_room["late_energy"]) * (10.0 ** (float(settings["late_gain_db"]) / 10.0))
    if (hashlib.sha256(balanced).hexdigest() != published["assets"]["late"]["sha256"]
            or not math.isclose(energy, published["late_energy"], rel_tol=1e-12)):
        raise ValueError("Rebuilt late FIR or late energy differs from the published audition package")
    return balanced, energy


def write_new_late(path, field):
    new_file = path.open("xb")
    try:
        with new_file as destination:
            field.tofile(destination)
    except BaseException:
        path.unlink(missing_ok=True)
        raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--template-package", type=Path, required=True, help="official v1 room.json in the repository")
    parser.add_argument("--settings", type=Path, default=PACKAGE / "controls.json")
    parser.add_argument("--output", type=Path, required=True, help="new late.f32")
    args = parser.parse_args()
    if args.output.exists():
        parser.error(f"Output already exists: {args.output}")
    settings = json.loads(args.settings.read_bytes())
    field, energy = rebuild_from_template(args.template_package, settings)
    write_new_late(args.output, field)
    print(json.dumps(dict(late_energy=energy, sha256=hashlib.sha256(field).hexdigest())))


if __name__ == "__main__":
    main()
