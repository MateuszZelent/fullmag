"""Small, deterministic FMMT and native endpoint fixtures. No solver or API."""
from contextlib import redirect_stderr
from hashlib import sha256
from io import StringIO
import json
from pathlib import Path
import struct
import tempfile
import unittest
from unittest.mock import patch

import numpy as np

import native_comparison as check


XYZ = np.array([[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1], [0, 0, -1]], "<f8") * 1e-8
CELLS = np.array([[0, 1, 2, 3], [0, 2, 1, 4]], "<u4")
EDGES = np.array([[0, 1], [0, 2], [0, 3], [1, 2], [1, 3], [2, 3], [0, 4], [2, 4], [1, 4]], "<u4")
CPU = dict(backend="fem", device="cpu", mode="strict", precision="double")
B = np.array([.8, .8, 0.]) / np.sqrt(2)
VOLUME = 1e-24 / 6


def save(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data))


def digest(data):
    return "sha256:" + sha256(data).hexdigest()


def topology():
    data = struct.pack("<4sBBH10I16x", b"FMMT", 2, 1, 0, 5, 2, 1, 8, 3, 2, 1, 64, 2, 1)
    data += XYZ.tobytes()
    for block in ([1, 1], [0, 4, 8], CELLS, [1], [2], [0, 3], [0, 1, 2], [1, 0], [1]):
        data += bytes(-len(data) % 8) + np.asarray(block, "<u4").tobytes()
    return data + bytes(-len(data) % 8) + struct.pack("<QQQ", 0, 1, 0)


def fixture(root, order):
    case, name, run = root / f"p{order}", f"ni_p{order}", f"run-live-test-{order}"
    case.mkdir()
    source = f'study = fm.study("{name}")\nstudy.fem_magnetization_order({order})\n'
    pair = source.replace(name, "SAME_STUDY").replace(f"order({order})", "order(ORDER)")
    sha = sha256(source.encode()).hexdigest()
    for directory in (root, case):
        (directory / (name + ".py")).write_text(source)
    save(case / "job.json", dict(name=name, object_id="woodpile-ni", order=order, rf=False, device="cpu",
                                 target_h_nm=7, static_field_T=.8, source_sha256=sha, mesh_sha256=None,
                                 paired_source_sha256=sha256(pair.encode()).hexdigest()))
    save(case / "applied.json", dict(source_sha256=sha, scene_revision=1))
    save(case / "model-control.json", dict(
        study=dict(kind="relaxation", algorithm="projected_gradient_bb",
                   stop=dict(torque_tolerance_apm=.003, max_steps=500)),
        backend_policy=dict(requested_backend="fem", execution_precision="double",
                            discretization_hints={"fem": {"order": order, "hmax": 7e-9}}),
        energy_terms=[dict(kind="exchange"), dict(kind="demag", realization="poisson_robin"),
                      dict(kind="zeeman", B=B.tolist())]))
    study = dict(backend="fem", fem_magnetization_order=order, external_field=B.tolist(), exchange_enabled=True,
                 demag_enabled=True, demag_realization="poisson_robin", pbc=None, solver={"gamma": "243284.935094"},
                 **{"requested_" + k: v for k, v in CPU.items()})
    save(case / "scene.json", dict(revision=1, study=study, objects=[dict(id="woodpile-ni", material_ref="Ni",
         magnetization_ref="m", geometry={"geometry_kind": "Box"})], materials=[dict(id="Ni",
         properties=dict(Aex=8e-12, Ms=400000., alpha=.008))], magnetization_assets=[dict(id="m",
         preset_kind="uniform", preset_params=dict(direction=(B/.8).tolist()))]))
    for tag in ("build", "after"):
        data = topology()
        (case / f"{tag}.fmmt").write_bytes(data)
        save(case / f"{tag}.json", dict(sha256=sha256(data).hexdigest(), manifest=dict(
            source_scene_revision=1, generation_id="123", topology_schema_version=2,
            topology_counts=dict(node_count=5, element_count=2, boundary_face_count=1),
            mesh_parts=[dict(role="magnetic_object", object_id="woodpile-ni", element_start=0, element_count=1)])))
    command = dict(command_id="c", request_id="q", execution_binding=dict(run_id=run, step_id="relax"))
    save(case / "compute-ack.json", dict(**command, accepted=True))
    save(case / "compute-terminal.json", dict(**command, kind="relax", run_id=run, status="completed",
         completion_status="completed", precondition=dict(domain_generation_id="123", scene_revision=1)))
    attempt = root / (name + ".zarr") / run / "relax-attempt-1"
    save(attempt / "fullmag-run.json", dict(schema="fullmag.run_manifest.v1", status="completed",
         run_id=run+"-1", requested=CPU, resolved=CPU, started_at="2026-12-21T11:00:00Z",
         finished_at="2026-12-21T11:00:01Z", error=None))
    save(attempt / "output-storage.json", dict(schema="fullmag.output_storage.resolved.v1", state="succeeded",
         resolved=dict(run_id=run+"-1", data_format="zarr", output_dir=str(attempt))))
    resolution = dict(authored_request=CPU, effective_request=CPU, resolved_execution=CPU, fallback_occurred=False)
    provenance = dict(execution_engine="fem_cpu_native", precision="double", execution_mode="strict",
                      demag_operator_kind="fem_poisson_robin", lossy_fallback_used=False,
                      resolved_energy_minimizer="projected_gradient_bb", execution_resolution=resolution,
                      build_identity=dict(source_snapshot_sha256="b"*64))
    count = 5 if order == 1 else 14
    mask = [True]*4 + [False] + ([True]*6+[False]*3 if order == 2 else [])
    layout = dict(backend="fem", fe_order=order, n_nodes=count, n_elements=2, topology_fingerprint="sha256:"+"a"*64)
    if order == 1:
        layout["field_semantics"] = dict(format="fullmag.fem_p1_m_field_semantics.v1", active_node_mask=mask)
    else:
        layout.update(geometry_node_count=5, p2_magnetization=dict(
            schema_version="fullmag.fem.bernstein-magnetization.v1", active_node_mask=mask,
            ordering="vertices_then_mfem_edges", basis="bernstein", order=2, vertex_count=5, edge_count=9,
            map_sha256=digest(EDGES)))
    vals = np.zeros((count, 3), "<f8")
    vals[mask] = B/.8
    geo = b"fullmag.fem_native_indexed_geometry.v1\0" + struct.pack("<QQ", 5, 2) + XYZ.tobytes()
    geo += b"".join(struct.pack("<5I16x", 1, *tet) for tet in CELLS)
    snapshot = dict(values_sha256=digest(vals), native_indexed_geometry_sha256=digest(geo), snapshot_step=0)
    ids = list(range(count))
    schema = "fullmag.fem_local_node_index_map.v1"
    mapping = dict(schema_version=schema, local_node_count=count, mfem_local_dof_count=count, mfem_true_dof_count=count,
                   core_periodic_class_count=count, core_periodic_map_revision=0, canonical_node_to_mfem_local_dof=ids,
                   local_node_to_core_class=ids, core_class_representatives=ids)
    snapshot.update(schema_version="fullmag.fem_local_node_snapshot_receipt.v1",
        representation=dict(state_space="local_node_aos", local_node_count=count, true_node_count=count,
                            periodic_map_revision=0), native_node_map_sha256=digest(
            schema.encode()+bytes(1)+struct.pack("<5Q", count, count, count, count, 0)
            + 3*struct.pack(f"<Q{count}I", count, *ids)))
    save(attempt / "solver/m_final.json", dict(layout=layout, observable="m", unit="1", step=0,
         state_identity=dict(backend="fem", schema_version="magnetization_state.v1", sample_count=count),
         values=vals.tolist(), provenance=provenance, native_state_snapshot=snapshot,
         native_node_map=mapping))
    table = attempt / "main.zarr/stages/stage_0000_relax/table"
    completion = dict(status="completed", reason="torque", converged=True, threshold=.003,
                      metric="max_torque_apm", metric_value=.001)
    save(table / ".zattrs", dict(completion=completion, provenance=provenance,
         completion_stage_identity=dict(stage_id="relax", stage_index=0, target="main"),
         quantities=["step", "mx", "my", "mz", "e_ex", "e_demag", "e_total", "max_torque_T"]))
    save(table / ".zarray", dict(zarr_format=2, shape=[1, 8], chunks=[1, 8], dtype="<f8",
         filters=None, compressor=None, order="C", dimension_separator="."))
    np.asarray([0., *(B/.8), 0., 0., -400000*.8*VOLUME, .001*4e-7*np.pi], "<f8").tofile(table / "0.0")
    return case, attempt, table


class NativeComparisonTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.a, _, _ = fixture(self.root, 1)
        self.b, self.attempt, self.table = fixture(self.root, 2)

    def compare(self):
        return check.compare_cases(self.a, self.b, self.root)

    def test_exact_common_polynomial_and_air_support(self):
        report = self.compare()
        self.assertTrue(report["qualified"])
        self.assertFalse(report["fmr_equilibrium_certified"])
        self.assertEqual(report["p2"]["completion"]["metric_unit"], "A/m")
        self.assertAlmostEqual(report["rms_delta_m"], 0.)
        self.assertEqual(report["p2"]["active_coefficients"], 10)
        self.assertEqual(report["p2"]["coefficients"], 14)
        self.assertIsNone(report["caps"])
        self.assertAlmostEqual(report["p1"]["parallel"], 1.)
        self.assertEqual(report["publication_reproduction"], "NOT VERIFIED")

    def test_buffered_zarr_table_checks_every_row_and_reads_the_terminal_state(self):
        meta = json.loads((self.table / ".zarray").read_bytes())
        meta["shape"] = meta["chunks"] = [15, 8]
        save(self.table / ".zarray", meta)
        chunk = self.table / "0.0"
        rows = np.tile(np.fromfile(chunk, "<f8"), (15, 1))
        rows[:, 0] = np.arange(15)
        rows[:-1, -1] = .01 * check.MU0
        rows.tofile(chunk)
        final = self.attempt / "solver/m_final.json"
        state = json.loads(final.read_bytes())
        state["step"] = state["native_state_snapshot"]["snapshot_step"] = 14
        save(final, state)
        self.assertEqual(self.compare()["p2"]["step"], 14)
        rows[:-1].tofile(chunk)
        with self.assertRaises(ValueError):
            self.compare()
        rows[7, 0] = 8
        rows.tofile(chunk)
        with self.assertRaises(ValueError):
            self.compare()

    def test_edge_only_mode_and_quadratic_exchange(self):
        coeff = np.zeros((1, 10, 3))
        coeff[0, 4, 2] = 1.
        self.assertAlmostEqual(check.mean_square(coeff)[0], 2/105)
        coeff[:] = 0.
        coeff[0, 1, 2] = 1.
        self.assertAlmostEqual(check.gradient_square(XYZ[CELLS[:1]], coeff)[0]*1e-16, .4)
        self.assertAlmostEqual(check.mean_square(coeff)[0], 1/35)

    def test_corrupt_field_and_incomplete_attempt_are_rejected(self):
        file = self.attempt / "solver/m_final.json"
        original = file.read_bytes()
        for path, invalid in ((("layout", "p2_magnetization", "map_sha256"), "sha256:"+"0"*64),
                              (("layout", "p2_magnetization", "active_node_mask", 4), True),
                              (("layout", "fe_order"), 1), (("layout", "n_nodes"), 5),
                              (("native_state_snapshot", "native_node_map_sha256"), "sha256:"+"f"*64),
                              (("native_node_map", "mfem_true_dof_count"), 5),
                              (("native_node_map", "core_class_representatives", 1), 0),
                              (("native_state_snapshot", "native_indexed_geometry_sha256"), "sha256:"+"f"*64),
                              (("values",), [[1., 0., 0.]]*5), (("values", 4), [1., 0., 0.])):
            state = json.loads(original)
            obj = state
            for key in path[:-1]:
                obj = obj[key]
            obj[path[-1]] = invalid
            save(file, state)
            with self.subTest(path=path), self.assertRaises(ValueError):
                self.compare()
        file.write_bytes(original)
        (self.table / "0.0").unlink()
        with self.assertRaises((ValueError, FileNotFoundError)):
            self.compare()

    def test_cap_samples_use_bernstein_and_never_extrapolate(self):
        mesh = check.read_mesh(self.b)
        dofs, _, _ = check.space(mesh, 2)
        m = np.zeros((14, 3))
        m[5, 2] = 1.
        midpoint = (XYZ[0]+XYZ[1]) / 2
        self.assertAlmostEqual(check.probe_values(mesh, dofs, m, [midpoint])[0, 2], .5)
        with self.assertRaises(ValueError):
            check.probe_values(mesh, dofs, m, [XYZ[4]])
        self.assertEqual(len(np.unique(check.cap_points(), axis=0)), 56)

    def test_wrong_device_or_build_stale_data_and_failed_commands_are_rejected(self):
        for file, path, value in (
            (self.attempt / "fullmag-run.json", ("resolved", "device"), "cuda"),
            (self.attempt / "output-storage.json", ("state",), "pending"),
            (self.attempt / "solver/m_final.json", ("provenance", "build_identity", "source_snapshot_sha256"), "d"*64),
            (self.attempt / "solver/m_final.json", ("step",), 99),
            (self.b / "compute-terminal.json", ("status",), "failed"),
            (self.b / "scene.json", ("study", "solver", "gamma"), "1.0"),
        ):
            original = file.read_bytes()
            data = json.loads(original)
            obj = data
            for key in path[:-1]:
                obj = obj[key]
            obj[path[-1]] = value
            save(file, data)
            with self.subTest(path=path), self.assertRaises(ValueError):
                self.compare()
            file.write_bytes(original)

    def test_cap_volume_fraction_and_degree_elevation(self):
        h = np.array([[.5, -.5, -.5, -.5], [1., -2., 3., -4.], [1., 1., 0., -1.]])
        p2 = check.clip_weights(h, 10)
        np.testing.assert_allclose(p2 + check.clip_weights(-h, 10), .1, rtol=0, atol=1e-14)
        self.assertAlmostEqual(p2[0].sum(), 1/8)
        self.assertAlmostEqual(p2[0, 0], .05)
        identity = np.eye(4)
        elevation = np.vstack([identity, identity[EDGES[:6]].mean(axis=1)])
        np.testing.assert_allclose(p2 @ elevation, check.clip_weights(h, 4), rtol=0, atol=1e-14)

    def test_fixed_cap_rings_and_shared_polynomial(self):
        points = check.cap_ring_points(20)
        self.assertEqual(points.shape, (56, 16, 3))
        np.testing.assert_allclose(points.mean(axis=1), check.cap_points(), rtol=0, atol=1e-20)
        np.testing.assert_allclose(np.linalg.norm(points-check.cap_points()[:, None], axis=2), 20e-9,
                                   rtol=0, atol=1e-20)
        mesh = check.read_mesh(self.b)
        dofs, _, _ = check.space(mesh, 2)
        p1 = np.eye(5, 3)
        p2 = np.vstack([p1, p1[EDGES].mean(axis=1)])
        self.assertAlmostEqual(check.integrals(mesh, dofs, p2, p1=p1)["rms_m"], 0.)
        p2[5, 2] += 1
        self.assertAlmostEqual(check.integrals(mesh, dofs, p2, p1=p1)["rms_mz"]**2, 2/105)

    def set_stop(self, **overrides):
        attrs = json.loads((self.table / ".zattrs").read_bytes())
        c = dict(status="completed", reason="gradient", converged=False, metric="numerical_stagnation",
                 metric_name="representability_stationary", metric_value=1., threshold=1.)
        attrs["completion"] = {**c, **overrides}
        save(self.table / ".zattrs", attrs)

    def test_max_steps_keeps_count_separate_from_last_torque_and_disqualifies_pair(self):
        self.set_stop(reason="max_steps", metric="steps", metric_name="steps", metric_value=500., threshold=500.)
        shape = json.loads((self.table / ".zarray").read_bytes())
        shape["shape"][0] = 501
        save(self.table / ".zarray", shape)
        row = np.fromfile(self.table / "0.0", "<f8")
        for step in range(1, 501):
            row[0], row[-1] = step, (501-step)*.012*4e-7*np.pi
            row.tofile(self.table / f"{step}.0")
        final = self.attempt / "solver/m_final.json"
        state = json.loads(final.read_bytes())
        state["step"] = state["native_state_snapshot"]["snapshot_step"] = 500
        save(final, state)
        with self.assertRaises(ValueError):
            self.compare()
        report = check.compare_cases(self.a, self.b, self.root, diagnostic=True)
        self.assertFalse(report["qualified"])
        self.assertFalse(report["fmr_equilibrium_certified"])
        self.assertEqual(report["comparison_kind"], "diagnostic_final_iterates")
        self.assertTrue(report["p1"]["qualified"])
        self.assertFalse(report["p2"]["qualified"])
        self.assertEqual(report["p2"]["completion"]["metric_unit"], "1")
        self.assertEqual(report["p2"]["completion"]["metric_value"], 500)
        self.assertEqual(report["p2"]["step"], 500)
        self.assertAlmostEqual(report["p2"]["torque_table_apm"], .012)
        self.assertIsNone(report["p2"]["torque_stop_apm"])
        self.assertIsNone(report["p2"]["torque_difference_apm"])
        self.assertAlmostEqual(report["rms_delta_m"], 0.)
        (self.table / "253.0").unlink()
        with self.assertRaises(FileNotFoundError):
            check.compare_cases(self.a, self.b, self.root, diagnostic=True)

    def test_stationary_below_tolerance_is_diagnostic_only_and_cli_returns_three(self):
        self.set_stop()
        with self.assertRaises(ValueError):
            self.compare()
        dest = self.root / "diagnostic.json"
        argv = ["check", "--storage", str(self.root), str(self.b), "--diagnostic", "--output", str(dest)]
        with patch("sys.argv", argv), redirect_stderr(StringIO()), self.assertRaises(SystemExit) as exc:
            check.main()
        self.assertEqual(exc.exception.code, 3)
        report = json.loads(dest.read_bytes())
        self.assertFalse(report["qualified"])
        self.assertFalse(report["fmr_equilibrium_certified"])
        self.assertEqual(report["p2"]["completion"]["metric_name"], "representability_stationary")
        self.assertEqual(report["p2"]["completion"]["metric_unit"], "1")
        self.assertAlmostEqual(report["p2"]["torque_table_apm"], .001)
        self.assertIsNone(report["p2"]["torque_stop_apm"])

    def test_diagnostics_still_reject_inconsistent_completion_and_bad_data(self):
        for invalid in (
            dict(status="failed"), dict(converged=True), dict(metric_name="numerical_stagnation"),
            dict(metric="max_torque_apm"), dict(metric_unit="A/m"), dict(threshold=0.), dict(metric_value=True),
            dict(reason="max_steps", metric="steps", metric_name="steps", metric_value=500., threshold=500.),
            dict(reason="torque", metric="max_torque_apm", metric_name="max_torque_apm",
                 metric_value=.001, threshold=.003),
        ):
            self.set_stop(**invalid)
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                check.compare_cases(self.a, self.b, self.root, diagnostic=True)
        self.set_stop()
        original = np.fromfile(self.table / "0.0", "<f8")
        for i, bad in ((-1, -1.), (1, np.nan), (4, 1e-14), (6, 0.)):
            changed = original.copy()
            changed[i] = bad
            changed.tofile(self.table / "0.0")
            with self.subTest(index=i), self.assertRaises(ValueError):
                check.compare_cases(self.a, self.b, self.root, diagnostic=True)
        original.tofile(self.table / "0.0")
        final = self.attempt / "solver/m_final.json"
        state = json.loads(final.read_bytes())
        state["layout"]["p2_magnetization"]["map_sha256"] = "sha256:"+"f"*64
        save(final, state)
        with self.assertRaises(ValueError):
            check.compare_cases(self.a, self.b, self.root, diagnostic=True)

    def test_bad_torque_energy_mean_or_missing_convergence_fails(self):
        path = self.table / "0.0"
        original = np.fromfile(path, "<f8")
        for index, value in ((1, 0.), (4, 1e-18), (6, 0.), (7, .004*4e-7*np.pi), (7, 0.), (2, np.nan)):
            changed = original.copy()
            changed[index] = value
            changed.tofile(path)
            with self.subTest(index=index), self.assertRaises(ValueError):
                self.compare()
        original.tofile(path)
        attrs = json.loads((self.table / ".zattrs").read_bytes())
        attrs["completion"]["converged"] = False
        save(self.table / ".zattrs", attrs)
        with self.assertRaises(ValueError):
            self.compare()

    def test_mismatched_configuration_and_mesh_are_rejected(self):
        for name, key, value in (("job.json", "static_field_T", .794), ("build.json", "sha256", "0"*64),
                                 ("job.json", "paired_source_sha256", "0"*64),
                                 ("compute-terminal.json", "run_id", "unrelated")):
            path = self.b / name
            original = path.read_bytes()
            data = json.loads(original)
            data[key] = value
            save(path, data)
            with self.subTest(key=key), self.assertRaises(ValueError):
                self.compare()
            path.write_bytes(original)


if __name__ == "__main__":
    unittest.main()
