"""Regression tests for the saved-field mode input audit."""
from pathlib import Path
import sys
import tempfile
import unittest

import numpy as np

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts/analysis"))
import verify_magnetic_texture_modes as audit


class ModeInputAuditTests(unittest.TestCase):
    def test_clock_duplicates_and_conflicts(self):
        t = np.r_[np.arange(17) * 20e-12, 320e-12]
        values = np.column_stack((np.arange(18, dtype=float), np.ones(18)))
        values[-1] = values[-2]
        clean_t, clean_v, info = audit.spectral_samples(t, values)
        self.assertEqual(len(clean_t), 17)
        self.assertEqual(clean_v.shape, (17, 2))
        self.assertEqual(info["duplicates_removed"], 1)
        values[-1, 0] += 1
        self.assertEqual(audit.spectral_samples(t, values)[2]["status"], "conflicting_duplicate_times")

    def test_jitter_is_reported_and_large_gaps_are_rejected(self):
        t = np.arange(20) * 1e-10
        t[1] += 1e-13
        values = np.column_stack((t, 2*t))
        grid, _, info = audit.spectral_samples(t, values)
        self.assertEqual(info["status"], "linearly_resampled")
        np.testing.assert_allclose(np.diff(grid), np.median(np.diff(grid)), rtol=1e-12)
        t[10:] += 1e-10
        self.assertEqual(audit.spectral_samples(t, values)[2]["status"], "irregular_clock")
        with self.assertRaises(ValueError):
            audit.clock_summary([0, 2, 1])

    def test_local_response_uses_measured_clock_and_excludes_nyquist(self):
        t = np.arange(17) * 20e-12
        x = np.arange(-20, 21) * 2e-9
        y = x.copy()
        frames = np.zeros((len(t), len(y), len(x), 3))
        frames[..., 2] = 1
        frames[..., 0] = np.cos(2*np.pi*4*np.arange(len(t))/len(t))[:, None, None] * 0.01
        result, payload = audit.local_response(frames, t, x, y, (0, 0))
        self.assertEqual(result["peak_bin"], 4)
        self.assertAlmostEqual(result["peak_hz"] / 1e9, 4 / (17 * 20e-12) / 1e9)
        self.assertEqual(payload[1].shape[-1], 3)
        self.assertEqual(audit.local_response(frames[:5], t[:5], x, y, (0, 0))[0]["status"],
                         "insufficient_uniform_samples")
        with self.assertRaises(ValueError):
            audit.trajectory_spectrum(t, np.zeros((len(t), 3)))

    def test_classifier_reports_diagnostics_without_equilibrium_claim(self):
        x = np.arange(-13, 14) * 2e-9
        xx, yy = np.meshgrid(x, x)
        r = np.hypot(xx, yy)
        theta = 2*np.arctan(np.exp((12e-9 - r) / 4e-9))
        phi = np.arctan2(yy, xx)
        m0 = np.stack((np.sin(theta)*np.cos(phi), np.sin(theta)*np.sin(phi), np.cos(theta)), axis=-1)
        mode = np.cross(np.broadcast_to([0, 0, 1], m0.shape), m0).astype(complex)
        result = audit.classify_response((m0, mode, x, x), 1e9)
        self.assertFalse(result["reference_is_verified_equilibrium"])
        self.assertIn("uniform_field_weights", result["rf_overlap_diagnostic"])
        self.assertTrue(np.isfinite(result["reference_topology"]["Q"]))

    def test_store_identity_includes_names_and_contents(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "a").write_bytes(b"one")
            initial = audit.store_sha256(root)
            (root / "a").write_bytes(b"two")
            self.assertNotEqual(initial, audit.store_sha256(root))
            (root / "a").rename(root / "b")
            changed = audit.store_sha256(root)
            (root / "b").rename(root / "a")
            self.assertNotEqual(changed, audit.store_sha256(root))


if __name__ == "__main__":
    unittest.main()
