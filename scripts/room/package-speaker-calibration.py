#!/usr/bin/env python3
"""Bind measured offline speaker profiles to their original room for native playback."""
import argparse
import hashlib
import json
import math
from pathlib import Path
import shutil
import subprocess
import tempfile


def digest(data):
    return hashlib.sha256(data).hexdigest()


def component(directory, name, expected):
    if not name or Path(name).name != name or any(c in name for c in ("/", "\\", ":", "\0")):
        raise ValueError("Expected a flat component name")
    path = directory / name
    if path.is_symlink() or not path.is_file() or digest(path.read_bytes()) != expected:
        raise ValueError(f"Missing or mismatched component {name}")
    return path


def measured_fir(profiles, asset, name, rate):
    path = component(profiles, asset["file"], asset["sha256"])
    taps = asset["taps"]
    if (asset["dtype"] != "<f8" or type(taps) is not int or not 0 < taps <= 2 * rate
            or path.stat().st_size != taps * 8):
        raise ValueError("Invalid LFE FIR")
    return path, {"file": name, "bytes": taps * 8, "dtype": "<f8", "shape": [taps], "sha256": asset["sha256"]}


def package(room_file, profiles, target, cli):
    original = room_file.read_bytes()
    room = json.loads(original)
    rate = room["sample_rate"]
    if "speaker_calibration" in room:
        raise ValueError("The room already carries speaker calibration")
    catalog = json.loads(subprocess.check_output([cli, "input-layouts", "--format", "json"]))
    orders = {row["id"]: [c["speaker_label"] for c in row["channels"]] for row in catalog["layouts"]}
    layouts = {}
    impulse = None
    spatial = {}
    calibration_files = {}
    for layout in ("7.1.4", "9.1.6", "22.2"):
        p = json.loads((profiles / f"{layout}-{rate}.json").read_bytes())
        version = 2 if layout == "22.2" and "spatial_lfe" in p else 1
        if (p["schema"], p["version"], p["room_id"], p["room_manifest_sha256"], p["sample_rate"], p["layout"]) != (
            "mradm.offline-speaker-calibration", version, room["id"], digest(original), rate, layout
        ):
            raise ValueError(f"{layout} calibration belongs to a different room or rate")
        rows = p["channels"]
        if [r["label"] for r in rows] != orders[layout]:
            raise ValueError(f"{layout} speaker order mismatch")
        for index, row in enumerate(rows, 1):
            if (row["index"] != index or row["kind"] != ("LFE" if row["label"].startswith("LFE") else "fullrange")
                    or type(row["delay_frames"]) is not int or not 0 <= row["delay_frames"] <= rate
                    or not math.isfinite(row["gain_db"])):
                raise ValueError(f"Invalid {layout} trim at channel {index}")
        layouts[layout] = [{k: row[k] for k in ("delay_frames", "gain_db")} for row in rows]
        if "spatial_lfe" in p:
            if layout != "22.2" or set(p["spatial_lfe"]) != {"LFE1", "LFE2"}:
                raise ValueError("Expected LFE1 and LFE2 in a 22.2 spatial calibration")
            for label, sub in p["spatial_lfe"].items():
                coords = {k: sub[k] for k in ("azimuth", "elevation", "distance_metres")}
                az, el, radius = coords.values()
                if (not all(math.isfinite(v) for v in coords.values()) or not -180 <= az <= 180
                        or not -90 <= el <= 90 or radius < room["minimum_distance"]):
                    raise ValueError(f"Invalid measured position for {label}")
                az, el = math.radians(az), math.radians(el)
                direction = (math.cos(el) * math.cos(az), math.cos(el) * math.sin(az), math.sin(el))
                if any(not room["boundary_clearance"] <= l + radius * d <= size - room["boundary_clearance"]
                       for l, d, size in zip(room["listener"], direction, room["dimensions"])):
                    raise ValueError(f"{label} lies outside the usable room")
                path, entry = measured_fir(profiles, sub["fir"], f"speaker-{label.lower()}.f64", rate)
                spatial[label] = {**coords, "fir": entry}
                calibration_files[entry["file"]] = path
            continue
        path, entry = measured_fir(profiles, p["lfe_fir"], "speaker-lfe.f64", rate)
        if impulse is not None and entry != impulse[1]:
            raise ValueError("Layouts must share the measured LFE response")
        impulse = path, entry
    room["version"] = 2
    room["speaker_calibration"] = {"version": 2 if spatial else 1, "layouts": layouts, "lfe_fir": impulse[1],
                                   "measured_manifest_sha256": digest(original)}
    if spatial:
        room["speaker_calibration"]["spatial_lfe"] = spatial
    calibration_files[impulse[1]["file"]] = impulse[0]
    write_package(room_file, room, calibration_files, target)


def write_package(room_file, room, calibration_files, target):
    if target.exists():
        raise FileExistsError(target)
    target.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target.parent) as stage:
        out = Path(stage) / "package"
        out.mkdir()
        files = {a["file"]: component(room_file.parent, a["file"], a["sha256"]) for a in room["assets"].values()}
        default = room.get("default_hrir")
        if default and Path(default).name == default and (room_file.parent / default).is_file():
            header = room_file.parent / default
            data = json.loads(header.read_bytes())
            files[default] = header
            for a in data["assets"].values():
                files[a["file"]] = component(room_file.parent, a["file"], a["sha256"])
        definition = room_file.parent / "definition.json"
        if definition.is_file():
            files["definition.json"] = definition
        if files.keys() & calibration_files.keys():
            raise ValueError("Calibration FIR name conflicts with an acoustic asset")
        files.update(calibration_files)
        for name, path in files.items():
            shutil.copyfile(path, out / name)
        (out / "room.json").write_bytes((json.dumps(room, ensure_ascii=False, indent=2, allow_nan=False) + "\n").encode())
        checks = [f"{digest(path.read_bytes())}  {path.name}\n" for path in sorted(out.iterdir())]
        (out / "SHA256SUMS").write_bytes("".join(checks).encode())
        out.rename(target)


def spatial_package(room_file, probe, target, cli):
    from spatial_lfe import measure_pair
    if target.exists():
        raise FileExistsError(target)
    original = room_file.read_bytes()
    room = json.loads(original)
    cal = room.get("speaker_calibration", {})
    if cal.get("version") != 1 or len(cal.get("layouts", {}).get("22.2", [])) != 24:
        raise ValueError("Expected a calibrated room with a front-reference 22.2 profile")
    catalog = json.loads(subprocess.check_output([cli, "input-layouts", "--format", "json"]))
    rows = next(row["channels"] for row in catalog["layouts"] if row["id"] == "22.2")
    with tempfile.TemporaryDirectory() as tmp:
        spatial, report = measure_pair(room_file, room, rows, probe.resolve(), Path(tmp))
        mono = cal["lfe_fir"]
        files = {mono["file"]: component(room_file.parent, mono["file"], mono["sha256"])}
        for sub in spatial.values():
            asset = sub["fir"]
            if asset["file"] in files:
                raise ValueError("Conflicting spatial calibration asset names")
            files[asset["file"]] = component(Path(tmp), asset["file"], asset["sha256"])
        cal.update(version=2, spatial_lfe=spatial, spatial_lfe_measurement=report,
                   spatial_lfe_source_sha256=digest(original))
        room["id"] += "-spatial-lfe"
        room["name"] += " (22.2 spatial LFE)"
        write_package(room_file, room, files, target)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for opt in ("room", "output", "mradm"):
        parser.add_argument("--" + opt, type=Path, required=True)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--profiles", type=Path, help="measured profiles for an uncalibrated room")
    mode.add_argument("--spatial-lfe-probe", type=Path, help="Release room_omni to measure a calibrated 22.2 room")
    a = parser.parse_args()
    if a.profiles:
        package(a.room, a.profiles, a.output, a.mradm.resolve())
    else:
        spatial_package(a.room, a.spatial_lfe_probe, a.output, a.mradm.resolve())
