"""Independent, lightweight regression checks for the native convergence gate."""

import copy
import unittest

import numpy as np

from convergence import (AEX, MS, WAVELENGTH, assess, convergence, integrate_p1, match_mesh,
                         probe_ir, verify_device)
from qualify import CASES


def receipt(device):
    request = dict(backend="fem", device=device, precision="double", mode="strict")
    mask = 1 | (1 << 6) | (1 << 8)
    return dict(
        execution_engine="fem_native_gpu" if device == "gpu" else "fem_cpu_native",
        precision="double",
        execution_resolution=dict(authored_request=request, resolved_execution=request,
                                  effective_request=request, fallback_occurred=False),
        fem_gpu_execution_receipt=dict(
            executed="cuda_fem_static_probe", accounting_valid=True,
            resolved="device_resident", execution_class="device_resident", device_ordinal=0,
            hot_loop_compute_h2d_bytes=0, hot_loop_compute_d2h_bytes=0, hot_loop_compute_host_sync_count=0,
            integrator="not_used", fallback_count=0, accepted_step_count=0,
            rejected_attempt_count=0, failed_attempt_count=0,
            resolved_host_operator_mask=0, resolved_unknown_operator_mask=0,
            executed_host_operator_mask=0, executed_unknown_operator_mask=0,
            required_operator_mask=mask, resolved_device_operator_mask=mask,
            executed_device_operator_mask=mask, precision="double",
        ) if device == "gpu" else None,
    )


def packed_coupon():
    # The planner puts the magnetic region before air and renumbers nodes.
    xyz = np.vstack(([0., 0., -1.], [0., 0., 0.], np.eye(3))) * 1e-9
    raw = dict(nodes=xyz.tolist(), element_markers=[0, 1], boundary_markers=[7, 9],
               cells=dict(types=["tet4"]*2, offsets=[0, 4, 8], global_ordinals=[19, 42],
                          mesh_parts=["air", "sample"], nodes=[1, 3, 2, 0, 1, 2, 3, 4]),
               facets=dict(types=["tri3"]*2, offsets=[0, 3, 6], global_ordinals=[21, 14],
                           roles=["outer", "interface"], nodes=[1, 3, 0, 1, 2, 4]))
    packed = dict(nodes=xyz[[1, 2, 3, 4, 0]].tolist(), element_markers=[1, 0], boundary_markers=[9, 7],
                  cells=dict(types=["tet4"]*2, offsets=[0, 4, 8], global_ordinals=[42, 19],
                             mesh_parts=["sample", "air"], nodes=[0, 1, 2, 3, 0, 2, 1, 4]),
                  facets=dict(types=["tri3"]*2, offsets=[0, 3, 6], global_ordinals=[14, 21],
                              roles=["interface", "outer"], nodes=[0, 1, 3, 0, 2, 4]))
    return raw, packed


class ConvergenceTests(unittest.TestCase):
    def test_packing_preserves_every_ordinal_and_one_bijective_node_map(self):
        raw, packed = packed_coupon()
        proof = match_mesh(raw, packed)
        self.assertTrue(proof["renumbered"])
        self.assertEqual(proof["max_coordinate_difference_m"], 0.)
        self.assertNotEqual(proof["topology_sha256"], proof["solver_topology_sha256"])
        self.assertEqual(proof["solver_topology_sha256"], match_mesh(packed, packed)["topology_sha256"])
        for section, key, value in (
            ("cells", "global_ordinals", [42, 42]), ("cells", "global_ordinals", [42, 20]),
            ("cells", "mesh_parts", ["air", "sample"]), ("cells", "offsets", [0, 3, 8]),
            ("cells", "nodes", [0, 1, 2, 3, 1, 2, 0, 4]),
            ("cells", "nodes", [0, 1, 2, 3, 0, 2, 1, 3]),
            ("facets", "roles", ["outer", "interface"]), ("facets", "nodes", [0, 1, 4, 0, 2, 3]),
            ("facets", "global_ordinals", [21, 14]), ("facets", "nodes", [-1, 1, 3, 0, 2, 4]),
        ):
            corrupt = copy.deepcopy(packed)
            corrupt[section][key] = value
            with self.subTest(section=section, key=key, value=value), self.assertRaises(ValueError):
                match_mesh(raw, corrupt)

    def test_strict_native_probe_is_authored_without_running_it(self):
        for device in ("cpu", "gpu"):
            ir = probe_ir(CASES["B"], device, include_geometry_assets=False)
            meta = ir["problem_meta"]["runtime_metadata"]
            self.assertEqual(meta["static_field_probe"], {"quantity": "H_ex"})
            self.assertEqual(ir["energy_terms"], [{"kind": "exchange"}])
            mag = ir["magnets"][0]["initial_magnetization"]
            self.assertEqual(mag["preset_kind"], "spiral")
            self.assertAlmostEqual(mag["preset_params"]["wavelength"] / 1e-9, 300)
            self.assertEqual(meta["runtime_selection"]["device"], device)

    def test_device_proof_rejects_foreign_or_missing_exchange(self):
        for device in ("gpu", "cpu"):
            native = receipt(device)
            self.assertEqual(verify_device(native, device)["device"], device)
            with self.assertRaises(ValueError):
                verify_device(native, "cpu" if device == "gpu" else "gpu")
            native["execution_resolution"]["fallback_occurred"] = True
            with self.assertRaises(ValueError):
                verify_device(native, device)
        for key, value in (("executed_device_operator_mask", 320), ("fallback_count", 1),
                           ("executed_host_operator_mask", 1), ("accounting_valid", False),
                           ("executed", "cuda_fem"), ("accepted_step_count", 1)):
            native = receipt("gpu")
            native["fem_gpu_execution_receipt"][key] = value
            with self.assertRaises(ValueError):
                verify_device(native, "gpu")

    def test_mesh_proof_covers_coordinates_connectivity_ownership_and_boundary(self):
        tet = dict(nodes=[[0., 0., 0.], [1e-9, 0., 0.], [0., 1e-9, 0.], [0., 0., 1e-9]],
                   cells=dict(types=["tet4"], nodes=[0, 1, 2, 3], offsets=[0, 4], global_ordinals=[0]),
                   facets=dict(types=["tri3"], nodes=[0, 1, 2], offsets=[0, 3], roles=["outer"], global_ordinals=[0]),
                   element_markers=[1], boundary_markers=[1])
        self.assertEqual(len(match_mesh(tet, copy.deepcopy(tet))["topology_sha256"]), 64)
        for path in (("nodes", 1, 0), ("cells", "nodes", 1), ("facets", "nodes", 1),
                     ("element_markers", 0), ("boundary_markers", 0)):
            corrupt = copy.deepcopy(tet)
            cursor = corrupt
            for key in path[:-1]:
                cursor = cursor[key]
            cursor[path[-1]] += 1
            with self.assertRaises(ValueError):
                match_mesh(tet, corrupt)

    def test_assess_binds_a_single_static_observation_to_its_asset_and_run(self):
        xyz = np.vstack((np.zeros((1, 3)), np.eye(3), [0., 0., -1.])) * 1e-9
        mesh = dict(nodes=xyz.tolist(), cells=dict(types=["tet4", "tet4"], offsets=[0, 4, 8],
                                                  nodes=[0, 1, 2, 3, 0, 2, 1, 4], global_ordinals=[0, 1]),
                    facets=dict(nodes=[], offsets=[0], roles=[], types=[], global_ordinals=[]), element_markers=[1, 0], boundary_markers=[])
        theta = 2*np.pi*xyz[:, 0] / WAVELENGTH
        m = np.stack((np.cos(theta), np.sin(theta), np.zeros_like(theta)), axis=1)
        report = {"effective_per_object_targets": {"sample": {"hmax": 5e-9}},
                  "effective_airbox_target": {"hmax": 30e-9},
                  "size_fields_realized": [{"rule_id": "joints", "hit_id": "L0:R1/L1:R1",
                                            "status": "applied", "owner_object_id": "sample",
                                            "measurement": {"status": "measured", "count": 1},
                                            "coverage": {"complete": True},
                                            "params": {"SizeMin": 2e-9, "SizeMax": 5e-9, "Transition": 1e-8},
                                            "resolved_target": {"kind": "ball", "center": [0., 0., 0.],
                                                                "radius": 2e-8, "state": "overlap"}}]}
        asset = dict(mesh=mesh, region_markers=[{"marker": 1}], build_report=report)
        plan = dict(kind="fem", fe_order=1, enable_exchange=True, enable_demag=False, mesh=mesh,
                    initial_magnetization=m.tolist(), mesh_build_report=report)
        storage = {"run_id": "test-run", "output_dir": "/test"}
        context = dict(resolved_output_storage=storage, static_field_probe={"quantity": "H_ex"})
        meta = dict(status="completed", accepted_solver_steps=0, scalar_rows=1,
                    problem_meta=dict(runtime_metadata=context), execution_provenance=receipt("cpu"),
                    execution_plan=dict(backend_plan=plan), static_field_probe=dict(
                        quantity="H_ex", unit="A/m", step=0, time_s=0., magnetic_volume_m3=1e-27/6,
                        average=[0., 0., 0.]))
        expected = AEX * 1e-9 / 6 * (2 - 2*np.cos(theta[1]))
        result = dict(status="completed", final_magnetization=m.tolist(), resolved_output_storage=storage,
                      steps=[dict(step=0, time=0., dt=0., e_ex=expected)])
        measured = assess(CASES["B"], "cpu", asset, meta, result)
        self.assertEqual(measured["run_id"], "test-run")
        expected_background = dict(body_hmax_m=5e-9, airbox_hmax_m=30e-9)
        self.assertEqual(measured["background_targets"], dict(asset=expected_background, solver=expected_background))
        for override in (dict(effective_per_object_targets={"wrong": {"hmax": 5e-9}}),
                         dict(effective_airbox_target={"maximum_element_size": 300e-9}),
                         dict(effective_per_object_targets={"sample": {"maximum_element_size": 50e-9}})):
            changed = copy.deepcopy(meta)
            changed["execution_plan"]["backend_plan"]["mesh_build_report"].update(override)
            with self.subTest(override=override), self.assertRaises(ValueError):
                assess(CASES["B"], "cpu", asset, changed, result)
        with self.assertRaises(ValueError):
            assess(CASES["E"], "cpu", asset, meta, result)
        global_asset = dict(asset, build_report={
            "size_fields_realized": [], "effective_per_object_targets": {"sample": {"hmax": 2e-9}},
            "effective_airbox_target": {"hmax": 30e-9},
        })
        global_meta = copy.deepcopy(meta)
        global_meta["execution_plan"]["backend_plan"]["mesh_build_report"] = global_asset["build_report"]
        self.assertIsNone(assess(CASES["E"], "cpu", global_asset, global_meta, result)["applied_target"])
        # Rust serializes public size names and omits the empty Vec for the global control.
        serialized = global_meta["execution_plan"]["backend_plan"]["mesh_build_report"] = {
            "effective_per_object_targets": {"sample": {"maximum_element_size": 2e-9}},
            "effective_airbox_target": {"maximum_element_size": 30e-9},
        }
        check = assess(CASES["E"], "cpu", global_asset, global_meta, result)
        self.assertAlmostEqual(check["size_parameters"]["airbox_hmax_m"] / 1e-9, 30)
        for override in (dict(effective_airbox_target={"maximum_element_size": 31e-9}),
                         dict(effective_airbox_target={"maximum_element_size": 30e-9, "hmax": 25e-9}),
                         dict(effective_per_object_targets={"sample": {"maximum_element_size": 4e-9}}),
                         dict(size_fields_realized=None), dict(size_fields_realized=report["size_fields_realized"])):
            with self.subTest(override=override), self.assertRaisesRegex(ValueError, "global"):
                wrong = copy.deepcopy(global_meta)
                wrong["execution_plan"]["backend_plan"]["mesh_build_report"] = {**serialized, **override}
                assess(CASES["E"], "cpu", global_asset, wrong, result)
        with self.assertRaisesRegex(ValueError, "global"):
            missing = copy.deepcopy(global_asset)
            del missing["build_report"]["size_fields_realized"]
            assess(CASES["E"], "cpu", missing, global_meta, result)
        global_asset["build_report"]["effective_per_object_targets"]["sample"]["hmax"] = 5e-9
        with self.assertRaisesRegex(ValueError, "global"):
            assess(CASES["E"], "cpu", global_asset, global_meta, result)
        with self.assertRaisesRegex(ValueError, "target"):
            assess(CASES["C1"], "cpu", asset, meta, result)
        for bad in (dict(resolved_output_storage={"run_id": "foreign"}), dict(steps=[]),
                    dict(steps=[dict(step=0, dt=0., time=0., e_ex=expected * 4)]),
                    dict(final_magnetization=np.roll(m, 1, axis=0).tolist())):
            with self.subTest(altered=tuple(bad)), self.assertRaises(ValueError):
                assess(CASES["B"], "cpu", asset, meta, {**result, **bad})

    def test_tet4_energy_and_moment_have_si_units_and_use_fixed_window(self):
        xyz = np.vstack((np.zeros((1, 3)), np.eye(3))) * 1e-9
        nodes = np.vstack((xyz, xyz + [100e-9, 0, 0]))
        cells = np.arange(8).reshape((2, 4))
        m = np.array([[1., 0, 0], [0., 1, 0], [1., 0, 0], [1., 0, 0]] + [[0., 0., 1.]] * 4)
        result = integrate_p1(nodes, cells, m)
        volume = 1e-27 / 6
        self.assertAlmostEqual(result["energy_p1_j"] / (AEX * volume * 2e18), 1.)
        np.testing.assert_allclose(np.array(result["moment_a_m2"]) / (MS * volume), [.75, .25, 1])
        np.testing.assert_allclose(result["reduced_moment"], [.375, .125, .5])
        np.testing.assert_allclose(result["mean_m_window"], [.75, .25, 0.])
        self.assertAlmostEqual(result["window_m3"] / volume, 1.)
        with self.assertRaises(ValueError):
            integrate_p1(nodes, cells[:, [0, 2, 1, 3]], m)

    def test_global_control_is_separate_from_local_convergence(self):
        from convergence import compare_global

        local = dict(status="measured", energy_j=2e-18, moment_a_m2=[0., 0., 0.],
                     reduced_moment=[0., 0., 0.], mean_m_window=[1., 0., 0.],
                     nodes=10, elapsed_s=3., peak_rss_bytes=200, topology_sha256="b"*64)
        shared = dict(local, nodes=20, elapsed_s=4., peak_rss_bytes=160, topology_sha256="e"*64)
        result = compare_global(local, shared)
        self.assertTrue(result["comparable"])
        self.assertEqual(result["cost_B_over_E"], dict(nodes=.5, elapsed_s=.75, peak_rss_bytes=1.25))
        self.assertFalse(compare_global(local, dict(shared, energy_j=2.2e-18))["comparable"])
        self.assertIsNone(compare_global(local, {"status": "budget_exceeded"})["comparable"])
        self.assertIsNone(compare_global(local, local)["comparable"])

    def test_two_finest_levels_must_agree_and_three_meshes_must_be_distinct(self):
        measured = dict(status="measured", energy_j=2e-18, moment_a_m2=[0., 0., 0.],
                        reduced_moment=[0., 0., 0.], mean_m_window=[1., 0., 0.], median_edge_m=1e-9)
        rows = {k: dict(measured, topology_sha256=str(i)*64, median_edge_m=2e-9 / (2**i))
                for i, k in enumerate(("B", "C1", "C0.5"))}
        rows["C1"]["moment_a_m2"] = [5e-20, 0., 0.]
        self.assertTrue(convergence(rows)["passed"])
        rows["C1"]["reduced_moment"] = [0., .1, 0.]
        self.assertFalse(convergence(rows)["passed"])
        rows["C1"]["reduced_moment"] = [0., 0., 0.]
        rows["C1"]["energy_j"] = 2.2e-18
        self.assertFalse(convergence(rows)["passed"])
        rows["C1"]["energy_j"] = 2e-18
        rows["C1"]["topology_sha256"] = rows["B"]["topology_sha256"]
        self.assertFalse(convergence(rows)["passed"])
        rows["C1"] = {"status": "error"}
        self.assertFalse(convergence(rows)["passed"])
