"""Lightweight tests for the qualification plan and measurements, without Gmsh."""

import math
from multiprocessing.util import Finalize
import time
import unittest

import numpy as np

from qualify import CASES, analyze, author, compare, field_coverage, mesh_violations, profile_lines, summarize_cells


def _slow_teardown(case):
    Finalize(None, time.sleep, args=(.8,), exitpriority=2)
    raise ValueError("native probe diagnostic")


class QualificationTests(unittest.TestCase):
    def test_worker_teardown_within_budget_keeps_original_diagnostic(self):
        from qualify import bounded_trial

        report = bounded_trial("A", 15, 4096 * 1024**2, measurement=_slow_teardown)
        self.assertEqual(report["status"], "error")
        self.assertEqual(report["reason"], "ValueError: native probe diagnostic")
        self.assertEqual(report["exit_code"], 0)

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

    def test_secondary_resolution_series_and_scale_use_the_declared_profiles(self):
        for prefix in ("Compact-", "F0.5-", "F1-", "F4-"):
            for name in ("B", "C1", "C0.5"):
                case = CASES[prefix + name]
                self.assertEqual(case.spec, CASES[prefix + "B"].spec)
                self.assertEqual(case.local, CASES[name].local)
                self.assertEqual(case.hmax, CASES[name].hmax)
                params = author(case)[1]["per_geometry"][0]["size_fields"][0]["params"]
                self.assertAlmostEqual(params["target"]["radius"] * 1e9, 10)
                self.assertAlmostEqual(params["transition"] * 1e9, 10)
        self.assertAlmostEqual(CASES["C0.5"].radius * 1e9, 20)
        for name, count in (("D256", 256), ("D289", 289)):
            case = CASES[name]
            self.assertEqual(len(case.active()), count)
            self.assertAlmostEqual(case.radius * 1e9, 12)
            self.assertAlmostEqual(case.hmax * 1e9, 8)
            self.assertAlmostEqual(case.local * 1e9, 3)
        for name in ("D256", "D289", "R2-base", "R2-global", "R2-both", "R2-joints", "R2-caps"):
            from fullmag.meshing._size_field_plan import _mesh_options_from_runtime_metadata

            shape, workflow, universe = author(CASES[name])
            options = _mesh_options_from_runtime_metadata(
                workflow, geometries=[shape], default_hmax=universe["airbox_hmax"], component_aware=True,
            )
            self.assertEqual(options.algorithm_3d, 10)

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
            if name == "R2-both":
                joints = [field for field in stack if field.get("rule_id") == "joints"]
                self.assertTrue(all(f["resolved_target"]["inner_state"] == "overlap" for f in joints))
        for name in ("F-gap", "F-tangent"):
            case = CASES[name]
            shape, workflow, _ = author(case)
            with self.assertRaisesRegex(ValueError, "topology changed"):
                _build_field_stack([shape], default_hmax=case.hmax, per_geometry=workflow["per_geometry"])

    def test_counts_only_realized_hits_and_reports_missing(self):
        case = CASES["D8"]
        rows = [dict(rule_id="joints", hit_id=hit, status="applied", coverage={"complete": True},
                     measurement={"status": "measured", "count": 1}) for hit in case.active()]
        self.assertEqual(field_coverage(case, rows)["applied"], 8)
        self.assertFalse(field_coverage(case, rows)["complete"])
        rows.append(dict(rule_id="joints", hit_id="L0:R0/L1:R0", status="skipped", reason="excluded",
                         coverage={"complete": True}, measurement={"status": "excluded"}))
        self.assertTrue(field_coverage(case, rows)["complete"])
        for change in (dict(coverage={"complete": False}), dict(measurement={"status": "unmeasured"}),
                       dict(measurement={"status": "measured", "count": 0}), dict(coverage=None)):
            self.assertFalse(field_coverage(case, [{**rows[0], **change}, *rows[1:]])["complete"])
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

    def test_air_and_contact_window_does_not_shrink_with_the_refinement_field(self):
        # A 4 nm penetration puts the diagonal corner at 25.46 nm. Check all
        # phases against the same survey, with a separate 10–20 nm ramp.
        unit = np.array([[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]])
        points = np.vstack([unit + [x, 0., 0.] for x in (0., 14., 24., 27., 31.)]) * 1e-9
        cells = np.arange(20).reshape(-1, 4)
        for key in ("F4-B", "F4-C1", "F4-C0.5"):
            data = analyze(CASES[key], points, cells, np.array([1, 1, 1, 0, 0]))
            zone = data["zones"]["L0:R1/L1:R1"]
            self.assertEqual(zone["air"]["count"], 1)
            self.assertEqual(zone["transition"]["count"], 1)
            self.assertEqual(zone["core"]["count"], 1)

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

    def test_inner_crossing_radius_is_the_boundary_of_the_combined_cavity(self):
        from qualify import _inner_crossing_radius
        for key in ("R1", "R2-both"):
            spec = CASES[key].spec
            radius = _inner_crossing_radius(spec)
            for hit in spec.crossings():
                point = np.asarray(hit.center)
                direction = np.array([1., -1., 0.])
                self.assertFalse(spec.contains(point + (radius - 1e-10) * direction))
                self.assertTrue(spec.contains(point + (radius + 1e-10) * direction))

    def test_solid_connectivity_requires_a_complete_shared_face(self):
        from qualify import face_components

        cells = np.array([[0, 1, 2, 3], [3, 1, 0, 4], [4, 3, 5, 6], [6, 8, 7, 9]])
        self.assertEqual(face_components(cells), 3)
        self.assertEqual(face_components(cells[:2]), 1)
        self.assertEqual(face_components(cells[:0]), 0)
        with self.assertRaisesRegex(ValueError, "non-manifold"):
            face_components(np.vstack((cells, [3, 0, 1, 11])))

    def test_missing_zones_and_shifted_inner_wall_fail_even_for_correct_thickness(self):
        import copy
        case = CASES["R1"]
        hit, = case.spec.crossings()
        measured = dict(count=1, median_m=1e-8, p95_m=2e-8, min_mean_ratio=.5)
        zone = dict(membrane=False, state="overlap", core=measured, rim=measured, transition=measured,
                    air=measured, contour_error_m=0., inner_contour_error_m=0.,
                    diagonals=[{"intervals_m": [[1e-7, 1.4e-7]]} for _ in range(4)])
        profiles = {p["name"]: dict(thickness_m=case.spec.shell_thickness,
                                     outer_error_m=0., inner_error_m=0.) for p in profile_lines(case.spec)}
        data = dict(inverted_or_degenerate=0, magnetic_components=1, air_components=2,
                    unmeasured_hits=0, zones={hit.id: zone}, shell_profiles=profiles,
                    caps={f"{r.id}/{sign}": measured for r in case.spec.rods() for sign in (-1, 1)})
        self.assertFalse(mesh_violations(case, data, {"complete": True}))
        for path, invalid in ((("zones", hit.id, "rim"), {"count": 0}),
                              (("zones", hit.id, "transition"), {"count": 0}),
                              (("zones", hit.id, "inner_contour_error_m"), 11e-9),
                              (("shell_profiles", "L0:R0/1", "inner_error_m"), 5e-9),
                              (("shell_profiles", "L0:R0/1", "outer_error_m"), 5e-9),
                              (("caps",), {}), (("shell_profiles",), {}), (("zones",), {})):
            bad = copy.deepcopy(data)
            row = bad
            for key in path[:-1]:
                row = row[key]
            row[path[-1]] = invalid
            with self.subTest(path=path):
                self.assertTrue(mesh_violations(case, bad, {"complete": True}))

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
