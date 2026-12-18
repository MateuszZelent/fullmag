"""Lightweight tests for the qualification plan and measurements, without Gmsh."""

import math
import unittest

import numpy as np

from qualify import CASES, analyze, author, compare, field_coverage, profile_lines, summarize_cells


class QualificationTests(unittest.TestCase):
    def test_matrix_has_one_eight_nine_and_256(self):
        for name, count in (("A", 0), ("B", 1), ("D9", 9), ("D8", 8), ("D256", 256)):
            case = CASES[name]
            self.assertEqual(len(case.active()), count)
            spec = case.spec
            self.assertEqual(len(spec.crossings()), 256 if name == "D256" else 9)
        self.assertEqual(CASES["R2-both"].spec.layers, 8)
        self.assertEqual(len(CASES["R2-both"].active()), 63 + 48)
        self.assertEqual(CASES["F-gap"].spec.contact_state, "gap")
        self.assertEqual(CASES["F-tangent"].spec.contact_state, "tangent")
        self.assertAlmostEqual(CASES["F4-C0.5"].spec.penetration / 1e-9, 4)

    def test_dsl_to_field_stack_and_rebinding(self):
        from fullmag.meshing._size_field_plan import _build_field_stack

        for name in ("B", "D9", "D8", "D256", "R2-both"):
            case = CASES[name]
            shape, workflow, universe = author(case)
            self.assertEqual(shape.spec, case.spec)
            self.assertGreater(universe["airbox_hmax"], case.hmax)
            stack = _build_field_stack(
                [shape], default_hmax=case.hmax, per_geometry=workflow["per_geometry"],
            )
            active = {field["hit_id"] for field in stack
                      if field.get("rule_id") and field.get("_gmsh_status") != "skipped"}
            self.assertEqual(active, case.active())
        for name in ("F-gap", "F-tangent"):
            case = CASES[name]
            shape, workflow, _ = author(case)
            with self.assertRaisesRegex(ValueError, "topology changed"):
                _build_field_stack([shape], default_hmax=case.hmax, per_geometry=workflow["per_geometry"])

    def test_counts_only_realized_hits_and_reports_missing(self):
        case = CASES["D8"]
        rows = [{"rule_id": "joints", "hit_id": hit, "status": "applied"} for hit in case.active()]
        self.assertEqual(field_coverage(case, rows)["applied"], 8)
        self.assertFalse(field_coverage(case, rows)["complete"])
        rows.append({"rule_id": "joints", "hit_id": "L0:R0/L1:R0", "status": "skipped", "reason": "excluded"})
        self.assertTrue(field_coverage(case, rows)["complete"])
        rows[0]["status"] = "requested"
        self.assertFalse(field_coverage(case, rows)["complete"])
        self.assertEqual(field_coverage(case, rows)["applied"], 7)
        self.assertFalse(field_coverage(CASES["A"], None)["complete"])

    def test_measurement_distinguishes_empty_inverted_and_regular(self):
        points = np.array([[0, 0, 0], [1, 0, 0], [.5, math.sqrt(3)/2, 0],
                           [.5, math.sqrt(3)/6, math.sqrt(2/3)]]) * 1e-9
        cells = np.array([[0, 1, 2, 3], [0, 2, 1, 3]])
        stats = summarize_cells(points, cells)
        self.assertAlmostEqual(stats["max_edge_m"][0] * 1e9, 1)
        self.assertAlmostEqual(stats["mean_ratio"][0], 1)
        self.assertLess(stats["signed_volume_m3"][1], 0)
        data = analyze(CASES["A"], points, cells, np.array([1, 0]))
        self.assertEqual(data["inverted_or_degenerate"], 1)
        self.assertEqual(data["unmeasured_hits"], 8)
        self.assertEqual(data["zones"]["L0:R1/L1:R1"]["core"]["count"], 1)
        self.assertIsNone(data["zones"]["L0:R0/L1:R0"]["core"]["median_m"])

    def test_shell_probes_cross_outer_and_inner_walls(self):
        spec = CASES["R1"].spec
        for line in profile_lines(spec):
            self.assertFalse(spec.contains(line["start"]))
            self.assertFalse(spec.contains(line["end"]))
            self.assertTrue(spec.contains((line["inner"] + line["outer"]) / 2))
            self.assertAlmostEqual(np.linalg.norm(line["outer"] - line["inner"]) / 1e-9, 30)
        self.assertGreater(len(list(profile_lines(spec))), 2)
        stack = CASES["R2-both"].spec
        for line in profile_lines(stack):
            with self.subTest(line=line["name"]):
                self.assertFalse(stack.contains(line["start"]))
                self.assertFalse(stack.contains(line["end"]))
                self.assertTrue(stack.contains((line["inner"] + line["outer"]) / 2))

    def test_solid_connectivity_requires_a_complete_shared_face(self):
        from qualify import face_components

        cells = np.array([[0, 1, 2, 3], [3, 1, 0, 4], [4, 3, 5, 6], [6, 8, 7, 9]])
        self.assertEqual(face_components(cells), 3)
        self.assertEqual(face_components(cells[:2]), 1)
        self.assertEqual(face_components(cells[:0]), 0)
        with self.assertRaisesRegex(ValueError, "non-manifold"):
            face_components(np.vstack((cells, [3, 0, 1, 11])))

    def test_cap_normals_include_curved_quadrants_on_each_end(self):
        for key in ("R1", "R2-both"):
            spec = CASES[key].spec
            for rod in spec.rods():
                for sign in (-1, 1):
                    prefix = f"{rod.id}/{sign}/arc/"
                    self.assertGreaterEqual(sum(p["name"].startswith(prefix) for p in profile_lines(spec)), 2)

    def test_comparison_checks_unselected_nodes(self):
        baseline = {hit.id: {"core": {"median_m": 5e-9}} for hit in CASES["A"].spec.crossings()}
        candidate = {key: {"core": {"median_m": 5e-9}} for key in baseline}
        candidate["L0:R1/L1:R1"]["core"]["median_m"] = 2e-9
        self.assertTrue(compare(baseline, candidate)["pass"])
        candidate["L0:R0/L1:R0"]["core"]["median_m"] = None
        self.assertFalse(compare(baseline, candidate)["pass"])


if __name__ == "__main__":
    unittest.main()
