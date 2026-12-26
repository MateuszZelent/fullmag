"""Run with python -B -m unittest discover -s docs/validation/rkky/c04."""

from copy import deepcopy
import json
import math
import unittest

import calibration as c
from assess import score


class Calibration(unittest.TestCase):
    def setUp(self):
        self.model, self.results = c.design()

    def test_exact_frozen_inputs(self):
        self.assertEqual((c.ROOT / "training.json").read_text(), c.encode(self.model))
        self.assertEqual(len(self.model["modes"]), 8)
        for probe in self.model["modes"]:
            self.assertEqual(set(probe), {"mode", "H_Oe"})

    def test_removed_rows_do_not_influence_training(self):
        for name, law in c.laws():
            held = c.PROTOCOL["held_out_nm"][name]
            fitted, rows = c.split(law, held)
            self.assertEqual(fitted, self.model["cases"][name]["law"])
            self.assertFalse(set(held) & {c.nm(k) for k in fitted["points"]})
            for row in rows:
                row["j1"] += 1
                row["j2"] -= 1
            self.assertEqual(fitted, c.split(law, held)[0])

    def test_block_removed_simultaneously(self):
        case = self.results["co3_7"]
        self.assertTrue(all(q["bracket_nm"] == [0.57, 1.16] for q in case["coefficients_J_m2"]))
        self.assertAlmostEqual(case["zero"]["prediction_nm"], 0.57 + 0.59 * 0.83 / 1.27)
        self.assertTrue(case["zero"]["inside"])
        self.assertFalse(case["zero"]["fully_contained"])
        self.assertEqual(
            [q["observation_sign"] for q in case["coefficients_J_m2"]], ["negative", "positive"]
        )
        self.assertTrue(
            all(q["prediction_sign"] == "indeterminate" for q in case["coefficients_J_m2"])
        )
        self.assertTrue(all(q["term"] == "j1" for q in case["coefficients_J_m2"]))

    def test_unknown_is_not_zero(self):
        self.assertEqual(c.interval_sign([0, 1]), "indeterminate")
        self.assertEqual(c.interval_sign([-1, 0]), "indeterminate")
        self.assertEqual(c.interval_sign(None), "unknown")
        self.assertTrue(
            all(q["sign_match"] is None for q in self.results["co2"]["coefficients_J_m2"])
        )
        q = self.results["py30"]["coefficients_J_m2"][1]
        self.assertEqual((q["d_nm"], q["term"]), (0.49, "j2"))
        self.assertIsNone(q["amplitude_overlap"])

    def test_no_extrapolation_bad_blocks_or_ambiguous_units(self):
        law = self.model["cases"]["py30"]["law"]
        for held in ([], [0.43], [2.79], [0.61, 0.61], [0.12], [0.49]):
            with self.assertRaises(ValueError):
                c.split(law, held)
        for k, x in [
            ("thickness_unit", "nm"),
            ("material", "Ir"),
            ("thickness_uncertainty_m", -1.0),
            ("version", "v0"),
        ]:
            with self.assertRaises(ValueError):
                c.split({**law, k: x}, [0.61])
        for k, x in [("d_m", 0), ("j2", math.inf), ("j1_error", -1.0), ("j2", math.nan)]:
            bad = deepcopy(law)
            bad["points"][2][k] = x
            with self.assertRaises(ValueError):
                c.split(bad, [0.61])

    def test_envelope_and_crossing_guard(self):
        a, b = [dict(d_m=d * 1e-9, j1=j, j1_error=0.1) for d, j in [(1, -1), (2, 1)]]
        for x, y in zip(c.envelope(a, b, 1.5, "j1", 0.1), [-0.5, 0.5]):
            self.assertAlmostEqual(x, y)
        self.assertIsNone(c.envelope(a, b, 1.5, "j1", 0.3))
        self.assertIsNone(c.envelope(a, b, 1.5, "j1", None))
        with self.assertRaises(ValueError):
            c.crossing(a, dict(b, j1=-0.1), 0.1)

    def test_partial_and_dirty_receipts_rejected(self):
        r = dict(
            source={"source": {"git_dirty": False, "git_sha": "a" * 40}},
            passed=True,
            suite="all",
            case=None,
            cpu="test",
            gpu="test",
            tests=[],
            c04_training_sha256=c.hashlib.sha256(c.encode(self.model).encode()).hexdigest(),
        )
        for patch in (
            {},
            {"suite": "operators"},
            {"passed": False},
            {"c04_training_sha256": "b" * 64},
            {"source": {"source": {"git_dirty": True}}},
        ):
            with self.assertRaises(ValueError):
                score({**r, **patch})

    def test_recorded_evidence(self):
        receipt = c.ROOT / "qualification.json"
        original = json.loads(receipt.read_text())
        result = score(original)
        self.assertEqual(result["material_status"], "not_qualified")
        self.assertEqual(result["resolved_signs"], 5)
        self.assertEqual(result["sign_matches"], 5)
        group = next(g for g in original["tests"] if g["name"].endswith("_material_qualification"))
        for prop, bad in [
            ("engine", "unverified"),
            ("fallback", True),
            ("precision", "single"),
            ("j1", math.nan),
            ("law_sha256", "0" * 64),
        ]:
            modified = deepcopy(original)
            target = next(g for g in modified["tests"] if g["name"] == group["name"])
            for i, line in enumerate(target["observations"]):
                if '"mode":' in line:
                    row = json.loads(line[4:])
                    row[prop] = bad
                    target["observations"][i] = "C04 " + json.dumps(row)
                    break
            with self.assertRaises(ValueError, msg=prop):
                score(modified)
        damaged = deepcopy(original)
        damaged["tests"] = [g for g in damaged["tests"] if g["name"] != "mtj planner"]
        with self.assertRaisesRegex(ValueError, "missing regression"):
            score(damaged)
        bad = deepcopy(original)
        target = next(g for g in bad["tests"] if g["name"] == group["name"])
        for i, line in enumerate(target["observations"]):
            if '"equilibrium":' in line:
                row = json.loads(line[4:])
                row["planes_xy"][0][0] += 0.1
                target["observations"][i] = "C04 " + json.dumps(row)
                break
        with self.assertRaisesRegex(ValueError, "uniform plane"):
            score(bad)
        group["observations"].pop()
        with self.assertRaises(ValueError):
            score(original)
