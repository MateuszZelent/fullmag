"""Regression tests for the conditional, field-only port measurement."""
import sys
import tempfile
from types import SimpleNamespace
import unittest
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).parent / "analysis"))
from measure_magnetic_waveguide_ports import (analyze, calibration, clearance, directional,
                                               harmonic_phasors, recorded_drive_at_probes)


class PortTests(unittest.TestCase):
    def setUp(self):
        self.x = np.array([250, 258, 266, 274, 526, 534, 542, 550])*1e-9
        self.t = np.arange(401)*1e-12
        self.c = {"k_plus_rad_m": 57e6, "k_minus_rad_m": -57e6, "alpha_per_m": 0.0}
        self.freq = 62.5e9

    def test_temporal_and_spatial_sign(self):
        c = self.c
        spatial = (2e-8*np.exp(-1j*c["k_plus_rad_m"]*self.x[:4])
                   + 3e-9j*np.exp(-1j*c["k_minus_rad_m"]*self.x[:4]))
        signal = np.real(np.exp(2j*np.pi*self.freq*self.t[:, None])*spatial)
        ph, residual = harmonic_phasors(self.t, signal, [self.freq])
        self.assertLess(float(np.max(residual)), 1e-20)
        d = directional(self.x[:4], ph[0], c)
        self.assertEqual(d["quality"], "ok")
        self.assertAlmostEqual(abs(d["plus"])/2e-8, 1)
        self.assertAlmostEqual(abs(d["minus"])/3e-9, 1)

    def test_alias_and_unresolved_bands_rejected(self):
        with self.assertRaises(ValueError):
            directional(self.x[:4], np.ones(4), {**self.c, "k_plus_rad_m": 4e8})
        with self.assertRaises(ValueError):
            harmonic_phasors(self.t, np.ones((len(self.t), 4)), [self.freq, self.freq+1e8])
        with self.assertRaises(ValueError):
            harmonic_phasors(self.t, np.ones((len(self.t), 4)), [600e9])

    def test_missing_or_misaligned_core_never_extrapolated(self):
        s = {"selected_track_id": "core", "times_s": self.t[:-1], "s_m": np.full(400, 400e-9),
             "radii_m": np.full(400, 10e-9), "charges_q": np.full(400, -1.0),
             "projection_ambiguous": np.zeros(400, dtype=bool)}
        self.assertIsNotNone(clearance(self.x[:4], self.t, s, 1, 200, 8e-9)[1])
        s.update(times_s=self.t, s_m=np.full(401, 260e-9), radii_m=np.full(401, 10e-9),
                 charges_q=np.full(401, -1.0), projection_ambiguous=np.zeros(401, dtype=bool))
        self.assertEqual(clearance(self.x[:4], self.t, s, 1, 200, 8e-9)[1], "probe_too_close_to_core")

    def test_uncalibrated_frequency_is_not_extrapolated(self):
        row = {"frequency_hz": self.freq, "k_rad_m": 57e6, "attenuation_per_m": 0,
               "group_velocity_estimate_m_s": 1000, "candidate": True}
        f = {"schema": "fullmag.empty_guide_dispersion_probe.v1", "frequency_resolution_hz": 1e9,
             "frequencies": [row]}
        r = {"schema": "fullmag.empty_guide_directional_dispersion.v1", "direction": "negative_x",
             "frequency_resolution_hz": 1e9, "frequencies": [{**row, "k_rad_m": -57e6,
             "group_velocity_estimate_m_s": -1000}]}
        self.assertEqual(calibration(f, r, self.freq, {})["k_minus_rad_m"], -57e6)
        with self.assertRaises(ValueError):
            calibration(f, r, self.freq+1e9, {})
        with self.assertRaises(ValueError):
            calibration(f, {**r, "direction": "positive_x"}, self.freq, {})

    def test_recorded_drive_stencils_and_clock(self):
        import zarr
        from fullmag.analysis.textures.transport import StraightWaveguide
        with tempfile.TemporaryDirectory() as tmp:
            root = zarr.open_group(tmp, mode="w")
            m = root.create_dataset("stage/fields/m", shape=(3, 24), dtype="f8")
            drive = root.create_dataset("stage/fields/H_drive", shape=(3, 24), dtype="f8")
            m.attrs["time_s"] = [0., 1., 2.]
            drive.attrs["time_s"] = [0., 1., 2.]
            drive[1, 0] = 4.
            stream = SimpleNamespace(source=SimpleNamespace(path=tmp, dataset_id="stage/fields/m"),
                                     support=SimpleNamespace(object_id="guide"))
            guide = StraightWaveguide((0., 0.), (1., 0.), 4., 2.)
            geom = {"grid_shape": [4, 2, 1], "spacing_m": [1., 1., 1.],
                    "origin_m": [0., -1., -.5], "layer_index": 0}
            settings = {"left_s_m": [.5], "right_s_m": [2.5], "transverse_samples": 2}
            self.assertEqual(recorded_drive_at_probes(stream, guide, settings, geom, [0., 1., 2.]), [4., 0.])
            drive.attrs["time_s"] = [0., 1., 3.]
            with self.assertRaises(ValueError):
                recorded_drive_at_probes(stream, guide, settings, geom, [0., 1., 2.])

    def test_qualified_directional_comparison_and_drive_guard(self):
        phase = np.exp(2j*np.pi*self.freq*self.t[:, None])
        forward = np.real(phase*np.exp(-1j*self.c["k_plus_rad_m"]*self.x))*2e-8
        backward = np.real(phase*np.exp(-1j*self.c["k_minus_rad_m"]*self.x))*2e-8
        zero = np.zeros_like(forward)
        fields = {"w0": zero, "w1": forward, "w1_reverse": backward, "w1_trap": forward,
                  "w2": zero, "w3": forward, "w4": forward, "w5": backward}
        track = {"selected_track_id": "core", "times_s": self.t, "s_m": np.full(len(self.t), 400e-9),
                 "radii_m": np.full(len(self.t), 10e-9), "charges_q": np.full(len(self.t), -1.0),
                 "projection_ambiguous": np.zeros(len(self.t), dtype=bool)}
        tracks = dict.fromkeys(("w2", "w3", "w4", "w5"), track)
        drives = dict.fromkeys(("w1", "w1_reverse", "w1_trap", "w3", "w4", "w5"), [0., 0.])
        result = analyze(self.t, self.x, fields, tracks, {self.freq: self.c},
                         window_samples=200, drive_peaks=drives)
        for window in result["windows"]:
            band = window["bands"][0]
            self.assertFalse(band["rejections"])
            ratio = band["comparisons"]["w4_minus_w2_directional_field_ratios"]["transmitted_over_empty_same_plane"]
            self.assertAlmostEqual(ratio["amplitude"], 1.)
        drives["w4"] = [1., 0.]
        result = analyze(self.t, self.x, fields, tracks, {self.freq: self.c},
                         window_samples=200, drive_peaks=drives)
        for window in result["windows"]:
            band = window["bands"][0]
            self.assertNotIn("w4_minus_w2_directional_field_ratios", band["comparisons"])
            self.assertIn("left:w4:missing_or_nonzero_recorded_drive", band["comparison_rejections"]["w4"])
            self.assertIn("w5_minus_w2_directional_field_ratios", band["comparisons"])

    def test_no_comparison_when_core_intersects_probe(self):
        phase = np.exp(2j*np.pi*self.freq*self.t[:, None])
        forward = np.exp(-1j*self.c["k_plus_rad_m"]*self.x)[None, :]
        backward = np.exp(-1j*self.c["k_minus_rad_m"]*self.x)[None, :]
        f = np.real(phase*forward)*2e-8
        b = np.real(phase*backward)*2e-8
        fields = {"w0": np.zeros_like(f), "w1": f, "w1_reverse": b, "w1_trap": f,
                  "w2": np.zeros_like(f), "w3": f, "w4": f, "w5": b}
        track = {"selected_track_id": "core", "times_s": self.t, "s_m": np.full(len(self.t), 260e-9),
                 "radii_m": np.full(len(self.t), 10e-9), "charges_q": np.full(len(self.t), -1.0),
                 "projection_ambiguous": np.zeros(len(self.t), dtype=bool)}
        result = analyze(self.t, self.x, fields, dict.fromkeys(("w2", "w3", "w4", "w5"), track),
                         {self.freq: self.c}, window_samples=200)
        for window in result["windows"]:
            self.assertTrue(window["bands"][0]["rejections"])
            self.assertFalse(window["bands"][0]["comparisons"])


if __name__ == "__main__":
    unittest.main()
