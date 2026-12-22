"""R3 evidence parsing and refusal cases. No native solver or Gmsh required."""

import hashlib
import json
from pathlib import Path
import tempfile
import unittest

import numpy as np

from r3 import (SCENARIOS, bind_response, budget, equilibrium_evidence,
                response_evidence, scenario_study)


class R3Tests(unittest.TestCase):
    def test_response_must_reuse_the_static_solver_node_order(self):
        from convergence import match_mesh
        from r3 import MU0, _check_response_plan
        from test_convergence import packed_coupon, receipt

        raw, packed = packed_coupon()
        m = np.tile([1., 0., 0.], (5, 1))
        m[-1] = 0.
        digest = match_mesh(raw, packed)["solver_topology_sha256"]
        native = receipt("cpu")
        native["execution_engine"] = "native_fem.frequency_domain.production_cpu"
        plan = dict(kind="fem_frequency_response", mesh=packed, enable_demag=True, enable_exchange=True,
                    frequencies_hz=dict(values_hz=[14.26e9]), equilibrium_magnetization=m.tolist(),
                    excitation=dict(field_au_per_m=[0., 0., 1e-3/MU0]))
        meta = dict(execution_plan=dict(backend_plan=plan), execution_provenance=native)
        self.assertEqual(_check_response_plan(meta, m, dict(mesh=raw), digest), native["execution_engine"])
        plan["mesh"] = raw
        with self.assertRaisesRegex(ValueError, "order"):
            _check_response_plan(meta, m, dict(mesh=raw), digest)

    def test_scenarios_pin_the_pilot_and_eight_layer_reconstruction(self):
        points = set()
        for key, (case, field, angle, rf) in SCENARIOS.items():
            study, _ = scenario_study(key)
            source = study.to_ir(stage_index=0, include_geometry_assets=False)
            self.assertEqual(source["geometry"]["entries"][0]["layers"], 2 if case == "R1" else 8)
            self.assertEqual(source["study"]["stop"]["torque_tolerance_apm"], .003)
            if rf:
                self.assertEqual((field, angle), (.79, 45))
                response = study.to_ir(stage_index=1, include_geometry_assets=False)
                self.assertEqual(response["study"]["solver_policy"], {
                    "rtol": 1e-5, "restart_iterations": 128, "max_iterations": 512,
                })
                source["geometry_assets"] = {"fem_domain_mesh_asset": {"mesh": "pinned"}}
                bind_response(source, response, np.eye(3))
                self.assertIs(response["geometry_assets"], source["geometry_assets"])
                self.assertEqual(response["magnets"][0]["initial_magnetization"]["values"], np.eye(3).tolist())
                response["energy_terms"] = []
                with self.assertRaises(ValueError):
                    bind_response(source, response, np.eye(3))
            elif case == "R2-both":
                points.add((field, angle))
        self.assertEqual(points, {(.2, 0), (.2, 45), (.8, 0), (.8, 45)})

    def test_memory_admission_reserves_space_for_live_services(self):
        with tempfile.TemporaryDirectory() as name:
            cgroup = Path(name)
            (cgroup / "memory.max").write_text(str(2048 << 20))
            (cgroup / "memory.current").write_text(str(1024 << 20))
            self.assertEqual(budget(cgroup), 512 << 20)
            (cgroup / "memory.current").write_text(str(1900 << 20))
            self.assertEqual(budget(cgroup), 0)
            (cgroup / "memory.max").write_text("max")
            self.assertEqual(budget(cgroup), 4096 << 20)

    def test_completion_and_refresh_must_both_match(self):
        m = np.eye(3)
        digest = hashlib.sha256(b"RecomputedFemLinearizationCertificate.m0.v1\0" +
                                (3).to_bytes(8, "little") + m.astype("<f8").tobytes()).hexdigest()
        cert = dict(schema_version="RecomputedFemLinearizationCertificate.v1", status="matched",
                    node_count=3, equilibrium_content_sha256="sha256:" + digest,
                    mesh_topology_sha256="mesh", content_sha256="sha256:" + "d"*64)
        done = dict(status="completed", converged=True, reason="torque", metric="max_torque_apm",
                    metric_value=.002, threshold=.003)
        from r3 import MU0
        row = dict(step=14, max_torque_T=.002*MU0)
        def evidence(completion=done, refresh=cert, last=row):
            return equilibrium_evidence(completion, refresh, m, "mesh", last, 14)
        self.assertEqual(evidence()["torque_a_m"], .002)
        for mutation in (dict(status="failed"), dict(metric_name="unrelated"), dict(metric_value=False)):
            with self.subTest(mutation=mutation), self.assertRaises(ValueError):
                evidence({**done, **mutation})
        for change in (dict(step=13), dict(max_torque_T=.004*MU0), dict(max_torque_T=.001*MU0)):
            with self.subTest(change=change), self.assertRaises(ValueError):
                evidence(last={**row, **change})
        for mutation in (dict(converged=False), dict(reason="max_steps"), dict(metric_value=.004),
                         dict(metric_value=float("nan")), dict(threshold=1)):
            with self.assertRaises(ValueError):
                evidence({**done, **mutation})
        for changed in (dict(mesh_topology_sha256="other"), dict(status="not_matched"),
                        dict(equilibrium_content_sha256="other")):
            with self.assertRaises(ValueError):
                evidence(refresh={**cert, **changed})

    def test_complex_field_uses_only_the_pinned_magnetic_node_order(self):
        with tempfile.TemporaryDirectory() as name:
            root = Path(name)
            manifest = dict(schema_version="frequency_domain_manifest.v1", status="ready", complete=True,
                            resolved_execution=dict(resolved_execution_lane="production_cpu",
                                                    requested_execution_lane="production_cpu", production_solver=True),
                            diagnostics=dict(validation_fallback_used=False, rhs_l2_norm=1.,
                                             completed_frequency_point_count=1, solver_relative_tolerance=1e-5,
                                             last_recomputed_relative_residual_l2_norm=1e-6,
                                             residual_consistency_status="ok",
                                             demag_tangent_operator_source="matrix_free_demag_tangent_provider"))
            chunk = "response/field_payloads.zarr/frequency_0000/vector_xyz_complex/0.0.0"
            xyz = np.vstack((np.zeros((1, 3)), np.eye(3), np.zeros((1, 3))))*1e-9 + [2.1e-6, 0, 0]
            xyz[4] = xyz[2]
            tet = np.array([[0, 1, 4, 3]])
            point = dict(schema_version="frequency_response_point.v1", frequency_index=0,
                         frequency_hz=14.26e9, relative_residual_l2_norm=1e-6, zarr_dtype="<f8",
                         zarr_shape=[4, 3, 2], zarr_chunk_shape=[4, 3, 2], zarr_chunk_path=chunk,
                         component_basis="global_xyz", zarr_compressor=None)
            data = np.zeros((4, 3, 2), dtype="<f8")
            data[:, 2, :] = [1., -1.]
            (root / chunk).parent.mkdir(parents=True)
            data.tofile(root / chunk)
            m = np.zeros_like(xyz)
            m[np.unique(tet), 0] = 1.
            for path, obj in (("frequency_domain/manifest.v1.json", manifest),
                              ("response/frequency_points/frequency_0000.json", point)):
                (root / path).parent.mkdir(parents=True, exist_ok=True)
                (root / path).write_text(json.dumps(obj))
            values = response_evidence(root, xyz, tet, m)
            self.assertAlmostEqual(values["total_m6"] / (2*(1e-27/6)**2), 1.)
            self.assertEqual(values["physical_validation"], "NOT VERIFIED")
            data[1, 0, 1] = 1.e-3
            data.tofile(root / chunk)
            with self.assertRaisesRegex(ValueError, "tangent"):
                response_evidence(root, xyz, tet, m)
            data[1, 0, 1] = 0.
            data.tofile(root / chunk)
            for mutation in (dict(relative_residual_l2_norm=.1), dict(relative_residual_l2_norm=1e-7),
                             dict(frequency_hz=1),
                             dict(zarr_chunk_path="../other"), dict(zarr_shape=[5, 3, 2])):
                (root / path).write_text(json.dumps({**point, **mutation}))
                with self.assertRaises(ValueError):
                    response_evidence(root, xyz, tet, m)
            (root / path).write_text(json.dumps(point))
            with self.assertRaises(ValueError):
                response_evidence(root, xyz, tet, np.ones_like(m))
            (root / chunk).write_bytes(b"partial")
            with self.assertRaises(ValueError):
                response_evidence(root, xyz, tet, m)
