"""Independent invariants for room preparation and acoustic measurement tools."""
from contextlib import contextmanager
import hashlib
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch
import numpy as np

ROOT = Path(__file__).resolve().parents[2]
V1_AUDITION = ROOT / "resources/rooms/candidates/reference-v1-audition"
V1_TEMPLATES = {
    "48000": ROOT / "resources/rooms/reference-7x6x3.2-corrected-v1/room.json",
    "96000": ROOT / "resources/rooms/reference-7x6x3.2-fullband-96k-v1/room.json",
}


def module(name, file, directory=ROOT / 'scripts/room'):
    spec = importlib.util.spec_from_file_location(name, directory / file)
    result = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(result)
    return result


generate = module('room_generator', 'generate-room.py')
acoustics = module('room_acoustics', 'check-acoustics.py')
binaural_balance = module('binaural_balance', 'check-binaural-balance.py')
direction_mix = module('direction_mix', 'direction_mix.py')
fullband = module('room_fullband', 'generate-96k.py')
v1_rebuild = module('v1_rebuild', 'rebuild_late.py', V1_AUDITION)


def materialized_room_asset(folder, entry):
    path = folder / entry["file"]
    size = path.stat().st_size
    if size != entry["bytes"]:
        pointer = [b"version https://git-lfs.github.com/spec/v1", f"oid sha256:{entry['sha256']}".encode(),
                   f"size {entry['bytes']}".encode()]
        if size < 1024 and path.read_bytes().splitlines() == pointer:
            raise unittest.SkipTest(f"Git LFS room asset not materialized: {path}")
        raise AssertionError(f"{path}: expected {entry['bytes']} bytes, got {size}")
    return path


def read_audition_late(folder, entry):
    path = materialized_room_asset(folder, entry)
    return np.fromfile(path, dtype=entry["dtype"]).reshape(entry["shape"])


class AcousticTools(unittest.TestCase):
    def test_spatial_report_matches_each_native_point_to_its_interpolated_late_fir(self):
        rate, onset = 48000, 816
        noise = np.random.default_rng(17).normal(size=8192)
        t = np.arange(len(noise)) / rate
        banks = np.zeros((2, 2, onset + len(t)), dtype='<f4')
        banks[0, :, onset:] = noise * np.exp(-t / .018)
        banks[1, 0, onset:] = -np.roll(noise, 2) * np.exp(-t / .009)
        phase = np.linspace(0, 1, 1025, dtype='<f4')
        phases = np.zeros((1025, 81), dtype='<f4')
        phases[:, 40], phases[:, 41] = 1 - phase, phase
        eq = np.array([.75, .25])
        assets = dict(late=banks, eq=eq, propagation_phases=phases, bands=np.arange(1, 9)[:, None] / 8)
        room = dict(kind='hybrid-shoebox-spatial-v1', dimensions=[7, 6, 3.2], sample_rate=rate,
                    speed_of_sound=344., late_predelay_seconds=.017, late_energy=.5, band_filter_offset=0,
                    alignment_guard_samples=40, field_anchors_metres=[[1., 0., 0.], [3., 0., 0.]])
        cases = [(1., [1., 0.]), (2.5, [.1, .9])]
        points = [dict(label=str(i), azimuth=i, elevation=0, distance=1, source_gain=1.) for i in range(2)]

        def probe(cmd, **kwargs):
            x, (a, b) = cases[int(cmd[2])]
            # Independent native fixture: two directions, sqrt(0.5 / 2) send, quarter-sample propagation.
            pressure = .5 * (a * (banks[0, 0] + banks[0, 1]) + b * banks[1, 0])
            late = np.convolve(np.convolve(pressure, eq), [.75, .25])
            start = 200 + 40 + 40 + 40
            pcm = np.zeros((start + len(late), 3), '<f4')
            pcm[start, 0], pcm[start:, 2] = 1., late
            pcm.tofile(cmd[-1])
            return json.dumps(dict(position=[x, 0., 0.], distance_m=200.25 / rate * 344,
                                   receiver_guard_frames=40, propagation_guard_frames=40, early_reflections=[],
                                   direct_analysis=dict(band_gains=[1] * 8, fraction=.25, gain=1.)))

        with tempfile.TemporaryDirectory() as tmp:
            room_path, positions, output = [Path(tmp) / f for f in ('room.json', 'points.json', 'report.json')]
            room_path.write_text(json.dumps(room))
            positions.write_text(json.dumps(dict(schema='mradm.room-measurements', version=1, positions=points,
                                                 level_calibration='unit direct')))
            argv = ['check-acoustics', '--probe', __file__, '--room', str(room_path),
                    '--positions', str(positions), '--output', str(output)]
            with patch.object(sys, 'argv', argv), patch.object(acoustics.subprocess, 'check_output', probe), \
                    patch.object(acoustics, 'asset', side_effect=lambda room, root, name: assets[name]):
                try:
                    acoustics.main()
                except SystemExit as exc:
                    self.assertEqual(exc.code, 1)  # The synthetic RIR need not meet the listening-room targets.
            report = json.loads(output.read_bytes())
        comparisons = report['late_comparison']
        self.assertEqual(comparisons['native_vs_authored_level_db']['valid_pairs'], 16)
        self.assertLess(comparisons['native_vs_authored_level_db']['max_abs_db'], 1e-4)
        self.assertLess(comparisons['native_vs_authored']['t20']['max_seconds'], 1e-5)
        self.assertEqual(comparisons['native_vs_authored']['t20']['valid_pairs'], 16)
        for row, (_, weights) in zip(report['positions'], cases):
            np.testing.assert_allclose(row['field_anchor_weights'], weights)
            self.assertEqual(len(row['authored_late_octaves']), 8)
            self.assertEqual(len(row['late_octaves']), 8)

    def test_spatial_direction_correction_preserves_pressure_and_energy_at_each_anchor_and_sample(self):
        raw = np.random.default_rng(17).normal(size=(2, 3, 901)).astype("<f4")
        raw[:, :, :60] = 0
        normal = np.array([1., -2., 1.]) / np.sqrt(6.)
        q = np.eye(3) - 2 * np.outer(normal, normal)
        settings = dict(matrix=q.tolist(), direction_sha256="directions", input_shape={"48000": list(raw.shape)},
                        input_late_sha256={"48000": hashlib.sha256(raw).hexdigest()})
        result = direction_mix.mix_directions(raw, settings, 48000, "directions")
        np.testing.assert_array_max_ulp(result, (q @ raw.astype(float)).astype("<f4"), maxulp=1)
        np.testing.assert_array_equal(result, direction_mix.mix_directions(raw, settings, 48000, "directions"))
        np.testing.assert_array_equal(result[:, :, :60], 0)
        self.assertFalse(np.array_equal(result, raw))
        np.testing.assert_allclose(result.sum(axis=1, dtype=float), raw.sum(axis=1, dtype=float), atol=3e-7)
        np.testing.assert_allclose((result.astype(float)**2).sum(axis=1), (raw.astype(float)**2).sum(axis=1), rtol=2e-7)
        for invalid in [np.diag([-1., 1., 1.]), np.full((3, 3), 1/3)]:
            with self.assertRaisesRegex(ValueError, "conserve"):
                direction_mix.mix_directions(raw, dict(settings, matrix=invalid), 48000, "directions")
        with self.assertRaisesRegex(ValueError, "direction basis"):
            direction_mix.mix_directions(raw, settings, 48000, "reordered")
        with self.assertRaisesRegex(ValueError, "different late FIR"):
            direction_mix.mix_directions(raw[::-1], settings, 48000, "directions")

    def test_binaural_balance_detects_common_ear_bias_across_mirrored_poses(self):
        def result(stereo, left_gain):
            impulse = np.zeros((256, 2))
            impulse[11] = [stereo[0] * left_gain, stereo[1]]
            return binaural_balance.ear_levels(impulse, 48000)
        def measure(left_gain):
            feeds = {}
            for labels in binaural_balance.FEEDS:
                key = "/".join(labels)
                ears = (1., 1.)
                if len(labels) == 1 and key != "M+000":
                    ears = (1., .5) if "+" in key else (.5, 1.)
                feeds[key] = result(ears, left_gain)
            return feeds
        matched = binaural_balance.midband_comparison(measure(1.))["midband_bias_db"]
        np.testing.assert_allclose(list(matched.values()), 0., atol=1e-10)
        biased = binaural_balance.midband_comparison(measure(10 ** (.22 / 20)))["midband_bias_db"]
        np.testing.assert_allclose(list(biased.values()), .22, atol=1e-10)
        turned = binaural_balance.midband_comparison(measure(2.), measure(.5))["midband_bias_db"]
        np.testing.assert_allclose(list(turned.values()), 0., atol=1e-10)

    def test_direction_cli_checks_every_input_byte(self):
        raw = np.arange(4, dtype="<f4").tobytes()
        basis = np.array([[1., 0., 0.]], dtype="<f8").tobytes()
        settings = dict(matrix=[[1.]], direction_sha256=hashlib.sha256(basis).hexdigest(),
                        input_late_sha256={"48000": hashlib.sha256(raw).hexdigest()}, input_shape={"48000": [1, 1, 4]})
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            source, directions, controls, out = [folder / name for name in ("late.f32", "dirs.f64", "controls", "out")]
            directions.write_bytes(basis)
            controls.write_text(json.dumps({"direction_balance": settings}), encoding="utf-8")
            argv = ["direction_mix", "--input", str(source), "--directions", str(directions), "--settings",
                    str(controls), "--sample-rate", "48000", "--output", str(out)]
            with patch.object(sys, "argv", argv):
                for extra in (1, 2, 3):
                    source.write_bytes(raw + bytes(extra))
                    with self.assertRaisesRegex(ValueError, "16 late FIR bytes"):
                        direction_mix.main()
                    self.assertFalse(out.exists())
                source.write_bytes(raw)
                direction_mix.main()
            self.assertEqual(out.read_bytes(), raw)

    def test_audition_manifests_pin_the_distributed_authoring_tools(self):
        package = ROOT / "resources/rooms/candidates/treated-spatial-audition"
        mix = (package / "direction_mix.py").read_bytes()
        self.assertEqual(mix, (ROOT / "scripts/room/direction_mix.py").read_bytes())
        controls = json.loads((package / "controls-final.json").read_bytes())["direction_balance"]
        for rate in ("48000", "96000"):
            room = json.loads((package / rate / "room.json").read_bytes())
            provenance = room["generation"]
            for key, name in [("settings", "controls-final.json"), ("tool", "rebuild_voiced.py")]:
                digest = hashlib.sha256((package / name).read_bytes()).hexdigest()
                self.assertEqual(provenance["late_postprocess"][key], digest)
            balance = provenance["late_direction_balance"]
            self.assertEqual(balance["tool_sha256"], hashlib.sha256(mix).hexdigest())
            self.assertEqual(balance["input_late_sha256"], controls["input_late_sha256"][rate])
            if rate == "96000":
                source = (package / rate / balance["source_manifest"]).read_bytes()
                self.assertEqual(hashlib.sha256(source).hexdigest(), balance["source_manifest_sha256"])
                manifest = json.loads(source)
                self.assertEqual(manifest["sample_rate"], room["sample_rate"])
                self.assertEqual(manifest["late_energy"], room["late_energy"])
                self.assertEqual(manifest["assets"]["late"]["sha256"], balance["input_late_sha256"])
                self.assertEqual(manifest["assets"]["late"]["shape"], controls["input_shape"][rate])
                self.assertEqual(manifest["assets"]["late_directions"], room["assets"]["late_directions"])
                self.assertEqual(manifest["generation"]["late_postprocess"], balance["unbalanced_postprocess"])

    def test_prepared_neutral_uses_the_published_level_only_for_the_matching_fir(self):
        package = ROOT / "resources/rooms/candidates/treated-spatial-audition"
        spec = importlib.util.spec_from_file_location("rebuild_voiced", package / "rebuild_voiced.py")
        rebuild = importlib.util.module_from_spec(spec)
        # Isolate the input calibration from the PyTorch STFT.
        with patch.dict(sys.modules, {"torch": Mock(), "direction_mix": direction_mix}):
            spec.loader.exec_module(rebuild)
        field = np.array([[1., -1.]], dtype="<f4")
        room = dict(sample_rate=96000, late_energy=.8)
        recipe = dict(late_sha256={"96000": hashlib.sha256(field).hexdigest()}, late_energy={"96000": .675})
        settings = dict(neutral_reference=recipe)
        with patch.object(rebuild, "read_late", return_value=(room, field)), patch.object(rebuild, "voiced_field") as mix:
            rebuild.build("ray", "neutral", settings)
            prepared, coefficients = mix.call_args.args[1]
            self.assertEqual(prepared["late_energy"], .675)
            self.assertIs(coefficients, field)
            self.assertEqual(room["late_energy"], .8)
            with self.assertRaisesRegex(ValueError, "neutral late energy"):
                rebuild.calibrated_neutral(room, field, recipe, measured_energy=.8)
            field[0, 0] = 0.
            with self.assertRaisesRegex(ValueError, "FIR digest mismatch"):
                rebuild.build("ray", "neutral", settings)
            mix.assert_called_once()

    def test_audition_rate_pair_matches_audible_late_transfer_power(self):
        package = ROOT / "resources/rooms/candidates/treated-spatial-audition"
        pink_dir = {}
        pink_omni = {}
        for rate in (48000, 96000):
            folder = package / str(rate)
            room = json.loads((folder / "room.json").read_bytes())
            entry = room["assets"]["late"]
            late = read_audition_late(folder, entry).astype(np.float64)
            scaled = late * np.sqrt(room["late_energy"] / late.shape[1])
            n = 1 << (max(late.shape[-1], rate) - 1).bit_length()
            hz = np.fft.rfftfreq(n, 1 / rate)
            active = (hz >= 20) & (hz <= 20000)
            weights = 1. / hz[active]
            power_dir = np.mean(np.abs(np.fft.rfft(scaled, n=n, axis=-1)[:, :, active]) ** 2, axis=(0, 1))
            power_omni = np.mean(np.abs(np.fft.rfft(scaled.sum(axis=1), n=n, axis=-1)[:, active]) ** 2, axis=0)
            pink_dir[rate] = float(np.average(power_dir, weights=weights))
            pink_omni[rate] = float(np.average(power_omni, weights=weights))
        self.assertLess(abs(10 * np.log10(pink_dir[96000] / pink_dir[48000])), 0.05)
        self.assertLess(abs(10 * np.log10(pink_omni[96000] / pink_omni[48000])), 0.05)

    def test_only_the_expected_lfs_pointer_skips_audition_measurement(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            path = folder / "late.f32"
            digest = hashlib.sha256(bytes(4096)).hexdigest()
            entry = dict(file=path.name, bytes=4096, dtype="<f4", shape=[1024], sha256=digest)
            pointer = f"version https://git-lfs.github.com/spec/v1\noid sha256:{digest}\nsize 4096\n".encode()
            path.write_bytes(pointer)
            with self.assertRaises(unittest.SkipTest):
                read_audition_late(folder, entry)
            for corrupt in (bytes(16), pointer.replace(digest.encode(), b"0" * 64), pointer.replace(b"4096", b"2048")):
                path.write_bytes(corrupt)
                with self.assertRaisesRegex(AssertionError, "expected 4096 bytes"):
                    read_audition_late(folder, entry)

    def test_balance_uses_the_calibration_tail_of_the_input_layout(self):
        def channels(*labels):
            return [dict(speaker_label=label, is_lfe=label.startswith("LFE")) for label in labels]
        layouts = {"7.1.4": channels("M+000", "LFE1"), "22.2": channels("M+000", "LFE1", "LFE2")}
        trims = {"7.1.4": [dict(delay_frames=10), dict(delay_frames=30)],
                 "22.2": [dict(delay_frames=5), dict(delay_frames=3), dict(delay_frames=2)]}
        cal = dict(layouts=trims, lfe_fir=dict(shape=[128]))
        prepared = 1000 + 30 + 128 - 1
        self.assertEqual(binaural_balance.expected_tail_frames(prepared, cal, layouts), 1000 + 3 + 128 - 1)
        cal["spatial_lfe"] = {k: dict(fir=dict(shape=[n])) for k, n in [("LFE1", 48), ("LFE2", 72)]}
        self.assertEqual(binaural_balance.expected_tail_frames(prepared, cal, layouts), 1000 + 2 + 72 - 1)
        single_layout = dict(layouts={"7.1.4": trims["7.1.4"]}, lfe_fir=cal["lfe_fir"])
        self.assertEqual(binaural_balance.expected_tail_frames(prepared, single_layout, layouts), 1000)
        self.assertEqual(binaural_balance.expected_tail_frames(1000, None, layouts), 1000)

    def test_balance_rejects_an_impulse_response_ending_at_input_eof(self):
        def truncate(command, **kwargs):
            out = command[command.index("-o") + 1]
            binaural_balance.wavfile.write(out, 48000, np.ones((2400, 2), np.float32))
            return subprocess.CompletedProcess(command, 0)
        with tempfile.TemporaryDirectory() as tmp, patch.object(binaural_balance.subprocess, "run", truncate):
            with self.assertRaisesRegex(ValueError, "expected 2500 frames including the 100-frame tail, got 2400"):
                binaural_balance.measure_pose("cli", "room", "hrir", ["M+000"], 48000, Path(tmp), 0, 100)

    def test_balance_requires_mirrored_ear_levels_and_a_measured_yaw_response(self):
        angles = {"M+030": 30, "M-030": -30, "M+090": 90, "M-090": -90}

        def report(turn, side_gain=0., frozen=False):
            def measure(cli, manifest, hrir, labels, rate, work, yaw, tail):
                feeds = {}
                for feed in binaural_balance.FEEDS:
                    name = "/".join(feed)
                    ild = 3 * np.sin(np.deg2rad(angles.get(name, 0) - (0 if frozen else yaw)))
                    level = side_gain if name == "M+090" else 0.
                    feeds[name] = {binaural_balance.MID: dict(left_db=level + ild / 2, right_db=level - ild / 2,
                                                               left_minus_right_db=ild)}
                return dict(feeds=feeds)
            prepared = b'{"hrir_hash":"test","tail_frames":100}'
            with patch.object(binaural_balance, "measure_pose", measure), patch.object(
                    binaural_balance.subprocess, "check_output", return_value=prepared):
                return binaural_balance.receiver_report("cli", "room", "hrir", {"sample_rate": 48000},
                                                        {"22.2": []}, None, turn)

        for turn in (0, 30, 135, 180):
            self.assertTrue(binaural_balance.balance_passed(report(turn), .1))
        attenuated = report(30, side_gain=-6.)
        self.assertAlmostEqual(attenuated["max_abs_midband_bias_db"], 0.)
        self.assertAlmostEqual(attenuated["max_abs_mirror_ear_difference_db"], 6.)
        self.assertFalse(binaural_balance.balance_passed(attenuated, .1))
        for turn in (30, 180):
            fixed = report(turn, frozen=True)
            self.assertAlmostEqual(fixed["max_abs_mirror_ear_difference_db"], 0.)
            self.assertFalse(binaural_balance.balance_passed(fixed, .1))

    def test_native_96k_material_and_eq_keep_ultrasonic_transfer(self):
        root = ROOT / 'resources/rooms/reference-7x6x3.2-corrected-v1'
        original = np.fromfile(root / 'bands.f64', dtype='<f8').reshape(8, 512)
        bands = fullband.native_bands(original)
        self.assertEqual(bands.shape, (8, 1024))
        spectrum = np.fft.rfft(bands, axis=-1)
        frequencies = np.fft.rfftfreq(1024, 1/96000)
        np.testing.assert_allclose(abs(spectrum.sum(axis=0))[frequencies >= 24000], 1, atol=1e-12)
        eq = fullband.native_eq(np.fromfile(root / 'eq.f64', dtype='<f8'))
        self.assertEqual(len(eq), 32768)
        frequencies = np.fft.rfftfreq(len(eq), 1/96000)
        np.testing.assert_allclose(abs(np.fft.rfft(eq))[frequencies >= 300], 1, atol=1e-12)

    def test_native_high_late_field_matches_declared_target_and_is_reproducible(self):
        original = np.fromfile(ROOT / 'resources/rooms/reference-7x6x3.2-corrected-v1/late.f32',
                               dtype='<f4').reshape(32, -1)
        field, report = fullband.native_late(original)
        repeated, repeated_report = fullband.native_late(original)
        np.testing.assert_array_equal(field, repeated)
        self.assertEqual(report, repeated_report)
        self.assertGreater(field.shape[1], 96000)
        n = 1 << (field.shape[1] - 1).bit_length()
        frequencies = np.fft.rfftfreq(n, 1/96000)
        power = abs(np.fft.rfft(field.sum(axis=0), n=n))**2
        measured = power[(frequencies >= 26000) & (frequencies <= 44000)].mean()
        self.assertAlmostEqual(measured / report['target_omni_power'], 1, delta=1e-4)

    def test_common_orthogonal_mix_preserves_instantaneous_energy_and_omni_sum(self):
        rng = np.random.Generator(np.random.PCG64(81))
        original = rng.normal(size=(8, 913)) * np.exp(-np.arange(913) / 500.)
        weights = rng.normal(size=8)
        normalized = weights * np.sqrt(8) / np.linalg.norm(weights)
        result, error = generate.orthogonal_mix(original, weights)
        np.testing.assert_allclose(np.sum(result ** 2, axis=0), np.sum(original ** 2, axis=0), rtol=1e-13)
        np.testing.assert_allclose(np.sum(result, axis=0), normalized @ original, atol=1e-13)
        self.assertLess(error, 1e-13)
        self.assertFalse(np.allclose(np.sum(result ** 2, axis=1), np.sum(original ** 2, axis=1)))
        # There is no independent per-direction normalization or shortened tail.
        self.assertEqual(result.shape, original.shape)
        identity, _ = generate.orthogonal_mix(original, np.ones(8))
        np.testing.assert_array_equal(identity, original)

    def test_decay_adjustment_is_shared_by_every_direction(self):
        original = np.arange(4 * 517, dtype=float).reshape(4, 517) / 1024.
        first, _ = generate.orthogonal_mix(original, [1, 2, 3, 4])
        tilted, _ = generate.orthogonal_mix(original, [1, 2, 3, 4], -.4)
        np.testing.assert_allclose(tilted, first * np.exp(.4 * np.arange(517) / 48000.))
        native, _ = generate.orthogonal_mix(original, [1, 2, 3, 4], -.4, sample_rate=96000)
        np.testing.assert_allclose(native, first * np.exp(.4 * np.arange(517) / 96000.))
        for weights, rate in [([0]*4, 0), ([1]*3, 0), ([1, 2, 3, np.nan], 0), ([1]*4, np.inf)]:
            with self.assertRaises(ValueError):
                generate.orthogonal_mix(original, weights, rate)

    def test_schroeder_fit_has_known_decay_and_does_not_depend_on_gain(self):
        time = np.arange(48000, dtype=float) / 48000.
        response = np.cos(2*np.pi*2000*time) * np.exp(-np.log(1000)*time/.28)
        for interval in [-25, -35]:
            fit = acoustics.fit_decay(response, high=interval)
            self.assertAlmostEqual(fit['rt60_seconds'], .28, delta=.001)
            self.assertGreater(fit['fit_r2'], .999)
            quieter = acoustics.fit_decay(response * .0001, high=interval)
            self.assertAlmostEqual(quieter['rt60_seconds'], fit['rt60_seconds'], places=10)
        self.assertIsNone(acoustics.fit_decay(np.zeros(48000)))

    def test_operational_response_retains_absolute_gain(self):
        response = np.zeros(65536)
        response[937] = 1
        np.testing.assert_allclose(acoustics.frequency_levels(response), 0, atol=1e-12)
        np.testing.assert_allclose(acoustics.frequency_levels(response * 2), 20*np.log10(2), atol=1e-12)
        narrow = acoustics.band_levels(*acoustics.power_spectrum(response * 2),
                                       acoustics.TWELFTH_CENTERS, acoustics.TWELFTH_EDGE_RATIO)
        np.testing.assert_allclose(narrow, 20*np.log10(2), atol=1e-12)
        self.assertEqual(len(narrow), 35)

    def test_supplementary_high_decay_distinguishes_two_independent_slopes(self):
        for rate in (48000, 96000):
            with patch.object(acoustics, 'RATE', rate):
                centres = acoustics.FR_CENTERS[[-4, -1]]
                t = np.arange(rate) / rate
                response = sum(np.cos(2*np.pi*f*t) * np.exp(-np.log(1000)*t/rt)
                               for f, rt in zip(centres, [.28, .18]))
                filters = [acoustics.signal.butter(4, [f/acoustics.BAND_EDGE_RATIO, f*acoustics.BAND_EDGE_RATIO],
                                                  btype='bandpass', fs=rate, output='sos') for f in centres]
                rows = acoustics.decay_bands(response, [8000, 16000], centres, filters, [0., 0.])
                for row, expected in zip(rows, [.28, .18]):
                    self.assertAlmostEqual(row['t20']['rt60_seconds'], expected, delta=.002)
                    self.assertAlmostEqual(row['t30']['rt60_seconds'], expected, delta=.002)

    def test_masks_use_the_stricter_published_high_frequency_limit(self):
        nominal, lower, upper, fr_lower = acoustics.limits(100)
        self.assertEqual(nominal, .25)
        self.assertEqual(lower[0], None)
        self.assertAlmostEqual(upper[0], .55)
        self.assertAlmostEqual(upper[-1], .30)
        self.assertAlmostEqual(lower[-1], .15)
        self.assertAlmostEqual(fr_lower[-1], -6.)

    def test_reflected_decay_recovers_low_level_late_rt_without_direct_ringing_bias(self):
        rate = 48000
        with patch.object(acoustics, 'RATE', rate):
            nominal, lower, upper, _ = acoustics.limits(7.0 * 6.0 * 3.2)
            filters = [acoustics.signal.butter(4, [f / acoustics.BAND_EDGE_RATIO, f * acoustics.BAND_EDGE_RATIO],
                                               fs=rate, btype='bandpass', output='sos') for f in acoustics.FR_CENTERS[1:]]
            unit = np.zeros(rate * 2)
            unit[0] = 1.
            floor = [acoustics.fit_decay(acoustics.signal.sosfilt(sos, unit))['rt60_seconds'] for sos in filters]
            t = np.arange(rate, dtype=np.float64) / rate
            rts = np.interp(np.log(acoustics.RT_CENTERS), np.log([63., 200.]), [0.45, 0.28])
            tail = sum(np.cos(2 * np.pi * f * t) * np.exp(-np.log(1000) * t / rt)
                       for f, rt in zip(acoustics.RT_CENTERS, rts))
            tail *= np.sqrt(10 ** (-16 / 10) / np.dot(tail, tail))
            total = np.pad(tail, (1440, 0))
            reflected = total.copy()
            total[0] = 1.
            _, _, tot_means, tot_pass = acoustics.evaluate_decay(total, filters, floor, lower, upper, nominal)
            _, _, ref_means, ref_pass = acoustics.evaluate_decay(reflected, filters, floor, lower, upper, nominal)
            self.assertFalse(tot_pass)
            self.assertTrue(ref_pass)
            self.assertAlmostEqual(ref_means['t20'], 0.28, delta=0.01)
            self.assertGreater(abs(tot_means['t20'] - 0.28), 0.03)

    def test_v1_audition_manifests_pin_controls_tools_and_nominal_predelay(self):
        controls_bytes = (V1_AUDITION / "controls.json").read_bytes()
        controls = json.loads(controls_bytes)
        direction_balance = controls["direction_balance"]
        mix_sha = hashlib.sha256((ROOT / "scripts/room/direction_mix.py").read_bytes()).hexdigest()
        expected_guards = {"48000": 0, "96000": 532}
        for rate, template_path in V1_TEMPLATES.items():
            room = json.loads((V1_AUDITION / rate / "room.json").read_bytes())
            template_bytes = template_path.read_bytes()
            template = json.loads(template_bytes)
            provenance = room["generation"]
            self.assertEqual(provenance["template_manifest_sha256"], hashlib.sha256(template_bytes).hexdigest())
            self.assertEqual(provenance["common_guard_samples"], expected_guards[rate])
            self.assertEqual(provenance["requested_late_predelay_seconds"], controls["late_predelay_seconds"])
            self.assertAlmostEqual(
                room["late_predelay_seconds"] + provenance["common_guard_samples"] / int(rate),
                0.03,
                places=12,
            )
            expected_energy = template["late_energy"] * (10.0 ** (controls["late_gain_db"] / 10.0))
            self.assertAlmostEqual(room["late_energy"], expected_energy, places=12)
            self.assertEqual(provenance["late_postprocess"]["settings"], hashlib.sha256(controls_bytes).hexdigest())
            self.assertEqual(
                provenance["late_postprocess"]["tool"],
                hashlib.sha256((V1_AUDITION / "rebuild_late.py").read_bytes()).hexdigest(),
            )
            balance = provenance["late_direction_balance"]
            self.assertEqual(balance["tool_sha256"], mix_sha)
            self.assertEqual(balance["input_late_sha256"], direction_balance["input_late_sha256"][rate])
            self.assertEqual(balance["input_late_sha256"], template["assets"]["late"]["sha256"])
            self.assertNotEqual(room["assets"]["late"]["sha256"], balance["input_late_sha256"])
            self.assertEqual(room["assets"]["eq"]["shape"], [1])
            self.assertEqual(room["assets"]["eq"]["bytes"], 8)
            calibration = room["speaker_calibration"]
            self.assertEqual(calibration["version"], 2)
            self.assertEqual(set(calibration["layouts"].keys()), {"7.1.4", "9.1.6", "22.2"})
            self.assertEqual(set(calibration["spatial_lfe"].keys()), {"LFE1", "LFE2"})

    def test_v1_audition_rebuild_matches_published_late_bytes(self):
        controls = json.loads((V1_AUDITION / "controls.json").read_bytes())
        for rate, template_path in V1_TEMPLATES.items():
            with self.subTest(rate=rate):
                template_assets = json.loads(template_path.read_bytes())["assets"]
                for key in ("late", "late_directions"):
                    materialized_room_asset(template_path.parent, template_assets[key])
                folder = V1_AUDITION / rate
                room = json.loads((folder / "room.json").read_bytes())
                published = read_audition_late(folder, room["assets"]["late"])
                rebuilt, _ = v1_rebuild.rebuild_from_template(template_path, controls)
                np.testing.assert_array_equal(published.view(np.uint8), rebuilt.view(np.uint8))

    def test_v1_audition_failed_output_can_be_retried_without_overwriting(self):
        def short_write(destination):
            destination.write(b"partial")
            raise OSError("short write")

        @contextmanager
        def fail_on_close(path, mode):
            with open(path, mode) as destination:
                yield destination
            raise OSError("close failed")

        partial = Mock()
        partial.tofile.side_effect = short_write
        field = np.array([0.25, -0.5], dtype="<f4")
        with tempfile.TemporaryDirectory() as tmp:
            output = Path(tmp) / "late.f32"
            with self.assertRaisesRegex(OSError, "short write"):
                v1_rebuild.write_new_late(output, partial)
            self.assertFalse(output.exists())
            with patch.object(Path, "open", fail_on_close), self.assertRaisesRegex(OSError, "close failed"):
                v1_rebuild.write_new_late(output, field)
            self.assertFalse(output.exists())
            v1_rebuild.write_new_late(output, field)
            with self.assertRaises(FileExistsError):
                v1_rebuild.write_new_late(output, partial)
            self.assertEqual(output.read_bytes(), field.tobytes())

    def test_v1_audition_rate_pair_matches_audible_late_transfer_power(self):
        pink_dir = {}
        pink_omni = {}
        for rate in (48000, 96000):
            folder = V1_AUDITION / str(rate)
            room = json.loads((folder / "room.json").read_bytes())
            late = read_audition_late(folder, room["assets"]["late"]).astype(np.float64)
            scaled = late * np.sqrt(room["late_energy"] / late.shape[0])
            n = 1 << (max(late.shape[-1], rate) - 1).bit_length()
            hz = np.fft.rfftfreq(n, 1 / rate)
            active = (hz >= 20) & (hz <= 20000)
            weights = 1. / hz[active]
            power_dir = np.mean(np.abs(np.fft.rfft(scaled, n=n, axis=-1)[:, active]) ** 2, axis=0)
            power_omni = np.abs(np.fft.rfft(scaled.sum(axis=0), n=n)[active]) ** 2
            pink_dir[rate] = float(np.average(power_dir, weights=weights))
            pink_omni[rate] = float(np.average(power_omni, weights=weights))
        self.assertLess(abs(10 * np.log10(pink_dir[96000] / pink_dir[48000])), 0.05)
        self.assertLess(abs(10 * np.log10(pink_omni[96000] / pink_omni[48000])), 0.05)


if __name__ == '__main__':
    unittest.main()
