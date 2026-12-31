"""Tests for the analytic check of the no-demag FMR controller fixture."""
from __future__ import annotations

import math
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))

from fmr_field_map_check import FIELDS, FREQUENCIES, GAMMA0, MS, MU0, measure, reference, width_hz


class MacrospinComparison(unittest.TestCase):
    def test_static_susceptibility_and_resonance_scale(self):
        for bx in FIELDS:
            static_chi, static_power = reference(bx, 0)
            field = math.hypot(bx, 0.010) / MU0
            self.assertAlmostEqual(static_chi.real, MS / field)
            self.assertEqual(static_chi.imag, 0)
            self.assertEqual(static_power, 0)
            chi, power = zip(*(reference(bx, f) for f in FREQUENCIES))
            report = measure(bx, chi, power)
            self.assertLess(abs(report["peak_hz"] - GAMMA0 * field / math.tau), 1e7)
            self.assertTrue(all(p > 0 for p in power))

    def test_time_domain_impulse_converges_with_the_correct_phase(self):
        from fmr_field_map_check import impulse_spectrum

        for bx in FIELDS:
            frequency = [reference(bx, f)[0] for f in FREQUENCIES]
            peak = max(map(abs, frequency))
            errors = []
            for step in (2e-12, 1e-12):
                time = impulse_spectrum(bx, step)
                self.assertEqual(len(time), len(frequency))
                errors.append(max(abs(a - b) for a, b in zip(time, frequency)) / peak)
                self.assertLess(time[max(range(len(time)), key=lambda j: abs(time[j]))].imag, 0)
            self.assertLess(errors[1], errors[0])
            self.assertLess(errors[1], 5e-6)

    def test_incomplete_band_pair_rejected(self):
        with self.assertRaisesRegex(ValueError, "301 samples"):
            measure(FIELDS[0], [1j] * 300, [1] * 300)

    def test_missing_crossing_rejected(self):
        with self.assertRaisesRegex(ValueError, "crossing"):
            width_hz([1] * len(FREQUENCIES))

    def test_wrong_phase_or_normalization_rejected(self):
        chi, power = zip(*(reference(FIELDS[0], f) for f in FREQUENCIES))
        with self.assertRaisesRegex(ValueError, "mismatch"):
            measure(FIELDS[0], [c.conjugate() for c in chi], power)
        with self.assertRaisesRegex(ValueError, "mismatch"):
            measure(FIELDS[0], chi, [p * 0.5 for p in power])


if __name__ == "__main__":
    unittest.main()
