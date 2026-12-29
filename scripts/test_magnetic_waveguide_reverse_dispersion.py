"""Offline checks for directional dispersion preparation and qualification."""
import os
from pathlib import Path
import sys
import tempfile
import unittest

import numpy as np

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE / "analysis"))
import measure_magnetic_waveguide_reverse_dispersion as measure
import prepare_magnetic_waveguide_reverse_dispersion as prepare
from prepare_magnetic_waveguide_smoke import RECIPE_SCHEMA

ROOT = Path(os.environ.get("FULLMAG_TEST_REPO_ROOT", HERE.parent))
TEMPLATES = ROOT / "examples/magnetic_textures/qualification/waves"


class ReverseDispersionTests(unittest.TestCase):
    def recipe(self):
        return {"schema": RECIPE_SCHEMA, "drive_frequency_hz": 62.5e9, "probe_spacing_m": 8e-9,
                "sample_period_s": 1e-12, "duration_s": .8e-9, "max_abs_k_rad_m": .08e9,
                "dispersion_evidence_sha256": "a" * 64}

    def test_reverse_model_is_standalone_and_output_is_not_forward(self):
        root = Path("/opt/fullmag/script-output/magnetic_textures/qualification/dispersion_reverse")
        source = prepare.render_reverse(TEMPLATES, "dispersion_reverse_pulse", root, "gpu")
        compile(source, "reverse", "exec")
        self.assertIn("SOURCE_SIGN = 1.0", source)
        self.assertIn("fm.SincPulse(cutoff_hz=120.0e9, t0=50.0e-12)", source)
        self.assertIn('"drive_direction": int(-SOURCE_SIGN)', source)
        self.assertIn(str(root / "dispersion_reverse_pulse.zarr"), source)
        baseline = prepare.render_reverse(TEMPLATES, "dispersion_reverse_baseline", root, "gpu")
        self.assertIn("CASE = 'W0'", baseline)
        self.assertNotIn("fm.SincPulse(", baseline)
        with tempfile.TemporaryDirectory() as tmp:
            out, launch = Path(tmp) / "models", Path(tmp) / "launch"
            rows = prepare.prepare(TEMPLATES, out, launch, root, "gpu")
            for row in rows:
                label = row["label"]
                self.assertEqual(list((launch / label).iterdir()), [launch / label / (label + ".py")])
                self.assertEqual((out / (label + ".py")).read_bytes(), (launch / label / (label + ".py")).read_bytes())
            with self.assertRaises(FileExistsError):
                prepare.prepare(TEMPLATES, out, launch, root, "gpu")

    def test_signed_phase_direction_and_bound(self):
        t = np.arange(400) * 1e-12
        x = measure.REVERSE_POSITIONS_S_M
        k = .057e9
        negative_x = 1e-7 * np.cos(2*np.pi*60e9*t[:, None] + k*x)
        result = measure.reverse_fit(t, x, negative_x, np.zeros_like(negative_x))
        row = next(r for r in result["frequencies"] if abs(r["frequency_hz"] - 60e9) < 1)
        self.assertTrue(row["candidate"], row)
        self.assertLess(abs(row["k_rad_m"] / -k - 1), .02)
        positive_x = 1e-7 * np.cos(2*np.pi*60e9*t[:, None] - k*x)
        wrong = measure.reverse_fit(t, x, positive_x, np.zeros_like(positive_x))
        row = next(r for r in wrong["frequencies"] if abs(r["frequency_hz"] - 60e9) < 1)
        self.assertFalse(row["candidate"])
        fwd = {"schema": "fullmag.empty_guide_dispersion_probe.v1", "frequency_resolution_hz": 2.5e9,
               "frequencies": [{"frequency_hz": 62.34e9, "k_rad_m": .057e9, "candidate": True,
                                "relative_fit_residual": .03, "backward_forward_ratio": .02}]}
        rev = {"schema": measure.SCHEMA, "direction": "negative_x", "frequency_resolution_hz": 2.5e9,
               "frequencies": [{"frequency_hz": 62.34e9, "k_rad_m": -.061e9, "candidate": True,
                                "relative_fit_residual": .04, "backward_forward_ratio": .03}]}
        self.assertTrue(measure.compare_directional_reports(fwd, rev, self.recipe())["bound_supported_for_both_directions"])
        rev["frequencies"][0]["k_rad_m"] = -.09e9
        self.assertFalse(measure.compare_directional_reports(fwd, rev, self.recipe())["bound_supported_for_both_directions"])
        rev["frequencies"][0]["k_rad_m"] = .061e9
        self.assertFalse(measure.compare_directional_reports(fwd, rev, self.recipe())["bound_supported_for_both_directions"])
        rev["frequency_resolution_hz"] = 20e9
        self.assertFalse(measure.compare_directional_reports(fwd, rev, self.recipe())["bound_supported_for_both_directions"])


if __name__ == "__main__":
    unittest.main()
