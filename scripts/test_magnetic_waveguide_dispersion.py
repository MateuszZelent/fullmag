import os
import sys
from pathlib import Path
import tempfile
import unittest

import numpy as np

HERE = Path(__file__).parent
sys.path.insert(0, str(HERE / "analysis"))
import measure_magnetic_waveguide_dispersion as measure
import prepare_magnetic_waveguide_dispersion as prepare

ROOT = Path(os.environ.get("FULLMAG_TEST_REPO_ROOT", Path(__file__).resolve().parents[1]))
TEMPLATES = ROOT / "examples/magnetic_textures/qualification/waves"


class DispersionTests(unittest.TestCase):
    def test_signed_phase_and_reflection(self):
        t = np.arange(400) * 1e-12
        x = measure.POSITIONS_S_M
        d = x - x[0]
        k, alpha = 0.07e9, .003e9
        wave = np.cos(2*np.pi*60e9*t[:, None] - k*d) * np.exp(-alpha*d)
        reflected = .05 * np.cos(2*np.pi*60e9*t[:, None] + k*d) * np.exp(alpha*d)
        r = measure.fit_dispersion(t, x, wave + reflected, np.zeros_like(wave))
        row = next(r for r in r["frequencies"] if abs(r["frequency_hz"]-60e9) < 1)
        self.assertTrue(row["candidate"], row)
        self.assertLess(abs(row["k_rad_m"] / k - 1), .02)
        self.assertLess(row["relative_fit_residual"], .02)
        self.assertLess(row["backward_forward_ratio"], .3)
        backward = np.cos(2*np.pi*60e9*t[:, None] + k*d)
        r = measure.fit_dispersion(t, x, backward, np.zeros_like(backward))
        row = next(r for r in r["frequencies"] if abs(r["frequency_hz"]-60e9) < 1)
        self.assertFalse(row["candidate"])
        self.assertIn("backward_wave_not_negligible", row["rejection_reasons"])

    def test_noise_and_invalid_clock(self):
        t = np.arange(400) * 1e-12
        x = measure.POSITIONS_S_M
        b = np.ones((len(t), len(x))) * 1e-5
        r = measure.fit_dispersion(t, x, b, b)
        self.assertEqual(r["candidate_count"], 0)
        with self.assertRaises(ValueError):
            measure.fit_dispersion(t**2, x, b, b)
        with self.assertRaises(ValueError):
            measure.fit_dispersion(t, x, b, b, cutoff=1e12)

    def test_models_are_independent_and_pulse_is_not_sinusoid(self):
        out = Path("/opt/fullmag/script-output/magnetic_textures/qualification/dispersion")
        pulse = prepare.render(TEMPLATES, "dispersion_pulse", out, "gpu")
        baseline = prepare.render(TEMPLATES, "dispersion_baseline", out, "gpu")
        compile(pulse, "pulse", "exec")
        compile(baseline, "baseline", "exec")
        self.assertIn("fm.SincPulse(cutoff_hz=120.0e9, t0=50.0e-12)", pulse)
        self.assertIn("HAS_WAVE = CASE in", baseline)
        self.assertIn("CASE = 'W0'", baseline)
        self.assertIn("PROBE_SAMPLE_DT_S = 1.0e-12", pulse)
        self.assertIn("dispersion_pulse.zarr", pulse)
        self.assertIn("dispersion_baseline.zarr", baseline)


if __name__ == "__main__":
    unittest.main()
