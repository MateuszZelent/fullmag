"""Independent limits of the C04 surface-charge reference (SI except geometry in nm)."""

import json
import unittest
from pathlib import Path

import reference as ref


class ReferenceTest(unittest.TestCase):
    def test_cube_and_translation(self):
        for xyz in [(0, 0, 0), (2, -7, 45)]:
            cube = [tuple((a, a + 3) for a in xyz) + (1,)]
            for k in range(3):
                self.assertAlmostEqual(
                    ref.factor(cube, cube, k, volume=27), 1 / 3, delta=2e-12
                )

    def test_trace_reciprocity_and_quadrature_refinement(self):
        for rough in (False, True):
            lower = ref.blocks(0, rough)
            for other, trace in [(lower, 1), (ref.blocks(31.48, rough), 0)]:
                values = [ref.factor(lower, other, k) for k in range(3)]
                self.assertAlmostEqual(sum(values), trace, delta=2e-10)
                for k, value in enumerate(values):
                    self.assertAlmostEqual(
                        value, ref.factor(other, lower, k, 16, 32), delta=2e-11
                    )

    def test_historical_error_and_sign(self):
        reads = json.loads((Path(__file__).parent / "before.json").read_text())
        self.assertEqual(len(reads), 12)
        for point in reads:
            case = point["case"]
            m = [0, 0, 1] if case["mode"] == "normal" else [1, 0, 0]
            m2 = [-1, 0, 0] if case["mode"] == "antiparallel" else m
            energy = ref.demag([m, m2], case["rough"], 800000)
            self.assertAlmostEqual(point["reference_J"] / energy, 1, delta=1e-12)
            self.assertAlmostEqual(
                point["relative"], point["measured_J"] / energy - 1, delta=1e-12
            )
            if case["mode"] == "normal" and case["rough"]:
                self.assertLess(point["relative"], -1.6e-4)


if __name__ == "__main__":
    unittest.main()
