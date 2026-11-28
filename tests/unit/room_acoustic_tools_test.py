"""Independent invariants for room preparation and acoustic measurement tools."""
import hashlib
import importlib.util
from pathlib import Path
import unittest
from unittest.mock import patch
import numpy as np

ROOT = Path(__file__).resolve().parents[2]


def module(name, file):
    spec = importlib.util.spec_from_file_location(name, ROOT / 'scripts/room' / file)
    result = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(result)
    return result


generate = module('room_generator', 'generate-room.py')
acoustics = module('room_acoustics', 'check-acoustics.py')
binaural_balance = module('binaural_balance', 'check-binaural-balance.py')
direction_mix = module('direction_mix', 'direction_mix.py')
fullband = module('room_fullband', 'generate-96k.py')


class AcousticTools(unittest.TestCase):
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
        matched = binaural_balance.midband_bias(measure(1.))
        np.testing.assert_allclose(list(matched.values()), 0., atol=1e-10)
        biased = binaural_balance.midband_bias(measure(10 ** (.22 / 20)))
        np.testing.assert_allclose(list(biased.values()), .22, atol=1e-10)
        turned = binaural_balance.midband_bias(measure(2.), measure(.5))
        np.testing.assert_allclose(list(turned.values()), 0., atol=1e-10)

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


if __name__ == '__main__':
    unittest.main()
