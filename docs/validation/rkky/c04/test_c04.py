"""Run with python -B -m unittest discover -s docs/validation/rkky/c04."""

from copy import deepcopy
import json
import math
import unittest

import calibration as c
from assess import check_execution, score, min_pivot, ENGINES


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
        self.assertIs(q["observed_point_inside_prediction"], False)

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

    def test_optic_continuum_at_free_and_coupled_faces(self):
        from assess import continuum_optic, PY

        bias = (PY["mode_anisotropy_Oe"] + 300) * 1e-4
        free = PY["gamma_GHz_T"] * math.sqrt(bias * (bias + 4e-7 * math.pi * PY["ms_A_m"]))
        self.assertAlmostEqual(continuum_optic(300, 0, 0), free, places=12)
        # Manufacture an exact Robin boundary condition at kappa*t=0.4.
        x = 0.4
        a, t, ms = PY["exchange_J_m"], PY["t_m"], PY["ms_A_m"]
        j = -a * x * math.tanh(x) / t
        k = bias - 2 * a * (x / t) ** 2 / ms
        exact = PY["gamma_GHz_T"] * math.sqrt(k * (k + 4e-7 * math.pi * ms))
        self.assertAlmostEqual(continuum_optic(300, j / 2, j / 4), exact, places=12)
        with self.assertRaises(ValueError):
            continuum_optic(300, -j, 0)
        with self.assertRaises(ValueError):
            continuum_optic(0, -0.5e-3, 0)

    def test_common_rotation_saddle_is_rejected(self):
        # The interface cannot stabilize the common rotation when both
        # onsite curvatures are negative.
        with self.assertRaisesRegex(ValueError, "unstable stationary"):
            min_pivot([-3.696e-6, -3.696e-6], [8.2e-4])
        self.assertGreater(min_pivot([3.696e-6, 3.696e-6], [8.2e-4]), 0)

    def test_subresolution_neighbor_cannot_leak_into_calibration(self):
        law = deepcopy(dict(c.laws())["py30"])
        p = next(p for p in law["points"] if c.nm(p) == 0.49)
        law["points"].insert(law["points"].index(p) + 1, dict(p, d_m=0.4901e-9))
        with self.assertRaisesRegex(ValueError, "neighbouring"):
            c.split(law, [0.49])

    def test_missing_gpu_evidence_is_never_an_engine_label(self):
        for lane in (("fdm", "gpu"), ("fem", "gpu")):
            law = self.model["cases"]["py30"]["law"]
            record = dict(
                precision="double",
                used_gpu=True,
                engine=ENGINES[lane],
                fallback=False,
                series_id=law["series_id"],
                law_sha256="a" * 64,
            )
            for rec in (None, {}, {"fallback_count": 0, "accounting_valid": True}):
                with self.assertRaises(ValueError):
                    check_execution(dict(record, gpu_execution_receipt=rec), lane, law, {})

    def test_incomplete_matrices_rejected_independently(self):
        original = json.loads((c.ROOT / "qualification.json").read_text())
        for suffix, error in [
            ("_material_qualification", "incomplete C04 group"),
            ("_map_qualification", "incomplete spatial energy evidence"),
            ("cli/check_cli_c03", "invalid public CLI evidence"),
            ("cli/check_cli_box", "incomplete public Box evidence"),
        ]:
            modified = deepcopy(original)
            group = next(g for g in modified["tests"] if g["name"].endswith(suffix))
            if suffix == "_map_qualification":
                group["observations"] = [
                    s for s in group["observations"] if not s.startswith("C03 density ")
                ]
            else:
                group["observations"].pop()
            with self.assertRaisesRegex(ValueError, error):
                score(modified)

    def test_mutated_evidence(self):
        original = json.loads((c.ROOT / "qualification.json").read_text())
        for patch in [
            {"libraries": {}},
            {"package_source_commit": "e" * 40},
            {"c04_inputs_sha256": {}},
            {"package_sha256": "0" * 64},
        ]:
            with self.assertRaises(ValueError):
                score({**original, **patch})
        for prop, value in [
            ("precision", "single"),
            ("fallback", True),
            ("used_gpu", False),
            ("gpu_execution_receipt", None),
            ("engine", "other"),
        ]:
            modified = deepcopy(original)
            for group in modified["tests"]:
                if not group["name"].endswith("cuda_material_qualification"):
                    continue
                for i, line in enumerate(group["observations"]):
                    if '"series":' in line:
                        row = json.loads(line[4:])
                        row[prop] = value
                        group["observations"][i] = "C04 " + json.dumps(row)
            with self.assertRaises(ValueError, msg=prop):
                score(modified)
        for group in original["tests"]:
            if group["name"].endswith("cuda_material_qualification"):
                for i, line in enumerate(group["observations"]):
                    if '"series":' in line:
                        row = json.loads(line[4:])
                        row["angle_receipts"][2]["fallback"] = True
                        group["observations"][i] = "C04 " + json.dumps(row)
                        with self.assertRaisesRegex(ValueError, "fallback"):
                            score(original)
                        return
        self.fail("no CUDA coefficient row")

    def test_held_measurements_are_part_of_the_receipt(self):
        from tempfile import TemporaryDirectory
        from unittest.mock import patch
        import assess
        import shutil

        receipt = json.loads((c.ROOT / "qualification.json").read_text())
        for name in ("fig2b_vna_fmr.csv", "../ru-py-2007.json", "co_ru_fig3.csv"):
            with TemporaryDirectory() as tmp:
                folder = c.Path(tmp) / "c04"
                shutil.copytree(c.ROOT, folder)
                shutil.copyfile(
                    c.ROOT.parent / "ru-py-2007.json", folder.parent / "ru-py-2007.json"
                )
                path = folder / name
                if name == "co_ru_fig3.csv":
                    lines = path.read_text().splitlines()
                    out = [lines[0]]
                    for line in lines[1:]:
                        fields = line.split(",")
                        fields[2] = str(-float(fields[2]))
                        out.append(",".join(fields))
                    path.write_text("\n".join(out) + "\n")
                elif name.endswith(".csv"):
                    path.write_text(path.read_text().replace(",5.15,", ",99.99,", 1))
                else:
                    law = json.loads(path.read_text())
                    next(p for p in law["points"] if c.nm(p) == 0.49)["j1"] *= -1
                    path.write_text(c.encode(law))
                with patch.object(c, "ROOT", folder), patch.object(assess, "ROOT", folder):
                    with self.assertRaisesRegex(ValueError, "source measurements"):
                        score(receipt)

    def test_recorded_evidence(self):
        receipt = c.ROOT / "qualification.json"
        original = json.loads(receipt.read_text())
        result = score(original)
        self.assertEqual(result["material_status"], "not_qualified")
        self.assertEqual(result["resolved_signs"], 5)
        self.assertEqual(result["sign_matches"], 5)
        self.assertEqual(result["jointly_resolved_signs"], 3)
        self.assertEqual(result["robust_sign_matches"], 3)
        for lane in result["lanes"].values():
            self.assertEqual(len(lane["loop"]), 42)
            self.assertEqual(len(lane["refinement"]), 5)
            self.assertLess(max(map(abs, lane["zero_field"].values())), 1e-3)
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
