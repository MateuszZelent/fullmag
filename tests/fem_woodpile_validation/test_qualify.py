"""Lightweight tests for the qualification plan and measurements, without Gmsh."""

from contextlib import redirect_stdout
from io import StringIO
import json
import math
from multiprocessing.util import Finalize
import time
import unittest
from unittest.mock import patch

import numpy as np

from qualify import CASES, analyze, author, compare, field_coverage, mesh_violations, profile_lines, summarize_cells


def _slow_teardown(case):
    Finalize(None, time.sleep, args=(.8,), exitpriority=2)
    raise ValueError("native probe diagnostic")


def _unverified_budget(case):
    return {"status": "budget_exceeded"}


class QualificationTests(unittest.TestCase):
    def test_ni_edges_cover_full_moving_intersection_and_all_controls(self):
        from verify_ni_edges import loops

        for depth in (410., 430.):
            # The four ellipse extrema of each outer crossing alternate in z.
            # At 430 nm the top and bottom escape the original 211 nm window.
            r = 155 * math.sqrt(1 - ((depth - 380) / 380) ** 2)
            xyz, edges, perimeters = [], [], {}
            for i, x in enumerate((-1000, 0, 1000)):
                for j, y in enumerate((-1000, 0, 1000)):
                    start = len(xyz)
                    middle = -250 * math.sqrt(2)
                    xyz.extend([(x, y + r, middle + depth / 2), (x + r, y, middle - depth / 2),
                                (x, y - r, middle + depth / 2), (x - r, y, middle - depth / 2)])
                    edges.extend((start + n, start + (n + 1) % 4) for n in range(4))
                    perimeters[((2, i, 0), (3, j, 0))] = {n: math.hypot(math.sqrt(2)*r, depth)
                                                         for n in range(4)}
            stats = loops((np.array(xyz), np.array(edges)), perimeters, penetration_nm=depth)
            self.assertEqual(len(stats), 9)
            for loop in stats.values():
                self.assertEqual(loop["segments"], 4)
                self.assertAlmostEqual(loop["ratio"], 1.)
            with self.assertRaises((ValueError, AssertionError)):
                loops((np.array(xyz), np.array(edges)), perimeters, penetration_nm=760.)

    def test_trial_memory_accounts_for_the_managed_backend(self):
        from pathlib import Path
        from tempfile import TemporaryDirectory
        from qualify import trial_memory_mib

        with TemporaryDirectory() as directory:
            control = Path(directory)
            maximum = control / "memory.max"
            current = control / "memory.current"
            membership = control / "self.cgroup"
            membership.write_text("0::/\n")
            maximum.write_text(str(11 << 30))
            current.write_text(str(2 << 30))

            def effective(requested=8192):
                return trial_memory_mib(requested, cgroup=control, membership=membership)

            self.assertEqual(effective(), 8192)
            self.assertEqual(effective(4096), 4096)
            current.write_text(str(4 << 30))
            self.assertEqual(effective(), 6656)
            nested = control / "worker"
            nested.mkdir()
            (nested / "memory.max").write_text(str(6 << 30))
            (nested / "memory.current").write_text(str(2 << 30))
            membership.write_text("0::/worker\n")
            self.assertEqual(effective(), 3584)
            (nested / "memory.max").write_text("max")
            self.assertEqual(effective(), 6656)
            membership.write_text("0::/\n")
            current.write_text(str(11 << 30))
            self.assertEqual(effective(), 0)
            current.write_text("invalid")
            self.assertEqual(effective(), 0)
            maximum.write_text("max")
            self.assertEqual(effective(), 0)
            self.assertEqual(effective(4096), 4096)
            maximum.unlink()
            self.assertEqual(effective(), 0)

    def test_dense_trials_report_the_effective_budget_and_skip_without_headroom(self):
        from qualify import main

        argv = ["qualify.py", "--output", "-", "--memory-mib", "8192",
                "--case", "C0.5", "F0.5-C0.5"]
        with patch("sys.argv", argv), patch("qualify.trial_memory_mib", side_effect=[6656, 128]), \
                patch("qualify.bounded_trial", return_value={"status": "measured"}) as worker:
            stdout = StringIO()
            with redirect_stdout(stdout):
                self.assertEqual(main(), 1)
        worker.assert_called_once_with("C0.5", 600, 6656 << 20)
        payload, = [line.removeprefix("WOODPILE_REPORT ") for line in stdout.getvalue().splitlines()
                    if line.startswith("WOODPILE_REPORT ")]
        report = json.loads(payload)
        self.assertEqual(report["memory_mib"], 8192)
        self.assertEqual(report["trials"]["C0.5"]["memory_limit_mib"], 6656)
        self.assertEqual(report["trials"]["F0.5-C0.5"]["status"], "budget_unavailable")
        self.assertEqual(report["trials"]["F0.5-C0.5"]["memory_limit_mib"], 128)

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

    def test_shell_hits_must_keep_the_requested_targets_and_sizes(self):
        from fullmag.meshing._size_field_plan import _build_field_stack

        for name in ("R1", "R2-both"):
            case = CASES[name]
            shape, workflow, _ = author(case)
            stack = _build_field_stack([shape], default_hmax=case.hmax, per_geometry=workflow["per_geometry"])
            rows = [dict(field, status="applied", coverage={"complete": True},
                         measurement={"status": "measured", "count": 1})
                    for field in stack if field.get("rule_id")]
            self.assertTrue(field_coverage(case, rows)["complete"])
            for hit in (rows[0], rows[-1]):
                for target, change in ((hit["params"], dict(SizeMin=case.hmax)),
                                       (hit["params"], dict(Transition=1e-9)),
                                       (hit["resolved_target"], dict(center=[1., 0., 0.])),
                                       (hit["resolved_target"], dict(radius=1e-9)),
                                       (hit, dict(owner_object_id="another"))):
                    with self.subTest(name=name, hit=hit["hit_id"], change=change), patch.dict(target, change):
                        self.assertFalse(field_coverage(case, rows)["complete"])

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

    def test_penetration_core_and_ramp_use_disjoint_fixed_windows_including_background(self):
        # The 11 nm cell belongs to the ramp and the historical survey only.
        # At 4 nm penetration the diagonal corner is 25.46 nm from the centre.
        unit = np.array([[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]])
        points = np.vstack([unit + [x, 0., 0.] for x in (0., 11., 14., 24., 27., 31.)]) * 1e-9
        cells = np.arange(24).reshape(-1, 4)
        for key in ("F0.5-A", "F1-A", "F4-A", "F4-B", "F4-C1", "F4-C0.5", "Compact-B"):
            with self.subTest(key=key):
                data = analyze(CASES[key], points, cells, np.array([1, 1, 1, 1, 0, 0]))
                zone = data["zones"]["L0:R1/L1:R1"]
                self.assertEqual(zone["air"]["count"], 1)
                self.assertEqual(zone["core"]["count"], 1)
                self.assertEqual(zone["transition"]["count"], 2)
                self.assertEqual(zone["survey_12nm"]["count"], 2)
                self.assertEqual(data["probe_windows_m"]["transition"], [10e-9, 20e-9])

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

    @staticmethod
    def _trial(name):
        case = CASES[name]
        zones = {}
        for hit in case.spec.crossings():
            h = 2e-9 if hit.id in case.active() else 5e-9
            zones[hit.id] = dict(center_m=hit.center, core=dict(count=8, median_m=h, p95_m=1.2*h),
                                 transition=dict(count=9, median_m=5e-9, p95_m=6e-9))
        return dict(status="measured", geometry=case.spec.to_dict(), hmax_m=case.hmax, zones=zones,
                    probe_windows_m=dict(core=min(case.radius, 12e-9),
                                         transition=[case.radius, case.radius + 10e-9], survey=30e-9))

    def test_comparison_rejects_mismatched_geometry_windows_and_missing_measurements(self):
        baseline, candidate = self._trial("A"), self._trial("B")
        self.assertTrue(compare(baseline, candidate)["pass"])
        for wrong in (self._trial("Compact-B"), self._trial("F1-B"),
                      dict(candidate, probe_windows_m=None), dict(candidate, status="budget_exceeded")):
            self.assertFalse(compare(baseline, wrong)["pass"])
        self.assertFalse(compare(self._trial("F1-A"), self._trial("F4-B"))["pass"])
        control = candidate["zones"]["L0:R0/L1:R0"]
        for region, metric in (("core", "median_m"), ("transition", "p95_m")):
            with patch.dict(control[region], {metric: None}):
                self.assertFalse(compare(baseline, candidate)["pass"])

    def test_command_checks_penetration_controls_and_excluded_corner_in_either_order(self):
        from qualify import main

        trials = {name: self._trial(name) for name in ("F4-B", "F4-A", "D9", "D8", "B", "A")}
        trials["F4-B"]["zones"]["L0:R0/L1:R0"]["core"]["median_m"] = 2e-9
        with patch("sys.argv", ["qualify", "--output", "-", "--case", *trials]), \
                patch("qualify.bounded_trial", side_effect=lambda name, *_: trials[name]), \
                redirect_stdout(StringIO()) as output:
            self.assertEqual(main(), 1)
        report = json.loads(output.getvalue().split("WOODPILE_REPORT ")[1])
        self.assertTrue(report["locality"]["pass"])
        self.assertFalse(report["comparisons"]["F4-B/F4-A"]["pass"])
        selected = report["comparisons"]["D9/D8"]
        self.assertTrue(selected["pass"])
        self.assertAlmostEqual(selected["p95_ratios"]["L0:R0/L1:R0"], .4)
        self.assertEqual(selected["transition_median_ratios"]["L0:R1/L1:R1"], 1.)

    def test_worker_cannot_claim_a_limit_to_skip_the_global_check(self):
        from qualify import bounded_trial

        report = bounded_trial("E", 15, 4096 * 1024**2, measurement=_unverified_budget)
        self.assertEqual(report["status"], "error")
        self.assertIn("without exceeding", report["reason"])

    def test_elapsed_limit_distinguishes_timeout_from_memory_pressure(self):
        from qualify import bounded_trial

        report = bounded_trial("A", .02, 4096 * 1024**2, measurement=_slow_teardown)
        self.assertEqual(report["status"], "budget_exceeded")
        self.assertEqual(report["limits_exceeded"], ["elapsed_s"])
        self.assertEqual(report["budget"]["elapsed_s"], .02)
        self.assertGreaterEqual(report["elapsed_s"], .02)

    def test_rss_limit_is_not_a_measurement(self):
        from qualify import bounded_trial

        report = bounded_trial("A", 15, 1, measurement=_slow_teardown)
        self.assertEqual(report["status"], "budget_exceeded")
        self.assertEqual(report["limits_exceeded"], ["peak_rss_bytes"])
        self.assertEqual(report["budget"]["peak_rss_bytes"], 1)
        self.assertGreater(report["peak_rss_bytes"], 1)
        self.assertGreater(report["elapsed_s"], 0.)


if __name__ == "__main__":
    unittest.main()
