"""Lightweight checks for the CPU benchmark. These tests run without a solver binary."""
import contextlib
import io
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest import mock

import numpy as np

import quadratic_reference as ref
from quadratic_fixture import prepare


class QuadraticReferenceTests(unittest.TestCase):
    def test_stage_provenance_matches_script_run_and_requested_equilibrium(self):
        from validate_quadratic_response import verify_stage_provenance

        digest = "a" * 64
        run = dict(run_id="r", source=dict(sha256=digest))

        def metadata(active, kind, **intent):
            runtime = dict(active_stage_id=active, producer_stage_kind=kind, producer_run_id="r", **intent)
            return dict(source_hash=digest, build_identity={"git_commit": "b" * 40},
                        problem_meta=dict(source_hash=digest, runtime_metadata=runtime))

        relax = metadata("relax", "flat_relax")
        rf = metadata("rf", "flat_frequency_response", frequency_response_equilibrium_request="relaxed_initial_state")
        verify_stage_provenance(run, relax, rf)
        for obj, change in (
                (relax, dict(source_hash="0" * 64)),
                (rf, dict(build_identity={"git_commit": "c" * 40})),
                (rf["problem_meta"], dict(source_hash="0" * 64)),
                (relax["problem_meta"]["runtime_metadata"], dict(producer_run_id="other")),
                (rf["problem_meta"]["runtime_metadata"], dict(producer_stage_kind="flat_relax")),
                (rf["problem_meta"]["runtime_metadata"], dict(frequency_response_equilibrium_request="provided"))):
            with self.subTest(change=change), mock.patch.dict(obj, change), self.assertRaises(ValueError):
                verify_stage_provenance(run, relax, rf)

    def test_poisson_counter_matches_real_stiffness_actions_for_one_point(self):
        from validate_quadratic_response import verify_poisson_count

        metrics = dict(demag_tangent_operator_source="matrix_free_demag_tangent_provider",
                       completed_frequency_point_count=1, complex_stiffness_apply_count=0,
                       stiffness_apply_count=11)
        verify_poisson_count(metrics, metrics, 11)
        with self.assertRaises(ValueError):
            verify_poisson_count(metrics, metrics, 1)
        for change in (dict(stiffness_apply_count=10), dict(stiffness_apply_count=11.0),
                       dict(complex_stiffness_apply_count=1), dict(completed_frequency_point_count=2),
                       dict(demag_tangent_operator_source="none")):
            other = {**metrics, **change}
            for pair in ((metrics, other), (other, metrics)):
                with self.subTest(change=change), self.assertRaises(ValueError):
                    verify_poisson_count(*pair, 11)

    def test_rf_handoff_requires_the_measured_bound_for_this_state(self):
        from validate_quadratic_response import verify_handoff

        key = "sha256:" + "b" * 64
        plan = {"mapped_uniform_handoff_sha256": key, "demag_realization": "poisson_dirichlet"}
        proof = dict(handoff_sha256=key, demag_realization="poisson_dirichlet",
                     max_torque_apm=0.001, poisson_upper_apm=0.002,
                     exchange_discrepancy_apm=0.001, upper_apm=0.003)

        def validate(**changes):
            return verify_handoff({"mapped_equilibrium": {**proof, **changes}}, plan)

        self.assertEqual(validate(), 0.003)
        for change in (dict(demag_realization="fredkin_koehler"),
                       dict(handoff_sha256="stale"), dict(max_torque_apm=0.0025),
                       dict(exchange_discrepancy_apm=0.00101), dict(upper_apm=0.0031),
                       dict(poisson_upper_apm=float("nan")), dict(max_torque_apm=-1.)):
            with self.assertRaises(ValueError):
                validate(**change)

    def test_frozen_magnetic_volume_and_interface_counts(self):
        with tempfile.TemporaryDirectory() as name:
            for case, volume, outer, interface in (
                ("ball", 1.371348588959331e-23, 20, 20),
                ("shell", 1.979184041497888e-22, 156, 28),
            ):
                for order in (1, 2):
                    with self.subTest(case=case, order=order):
                        script, evidence = prepare(Path(name), case, order)
                        self.assertLess(abs(evidence["magnetic_volume_m3"]/volume - 1), 1e-12)
                        self.assertEqual(evidence["outer_faces"], outer)
                        self.assertEqual(evidence["interface_faces"], interface)
                        self.assertFalse(script.with_suffix(".zarr").exists())
            prepare(Path(name), "shell", 2, two_level=True)
            script, _ = prepare(Path(name), "shell", 2, coupled=True)
            self.assertIn('solver_preconditioner="bernstein_poisson"', script.read_text())
            script, _ = prepare(Path(name), "shell", 2, coupled=True, ras=True)
            self.assertIn('solver_preconditioner="bernstein_poisson_ras"', script.read_text())
            with self.assertRaises(ValueError):
                prepare(Path(name), "shell", 1, coupled=True)
            with self.assertRaises(ValueError):
                prepare(Path(name), "shell", 1, two_level=True)

    def test_refined_shell_requires_more_than_one_ras_core(self):
        x, t, nt, _ = ref.grid("refined")
        exterior, interface = ref.surfaces(t, nt)
        self.assertEqual((len(t), nt, len(x)), (864, 192, 1521))
        self.assertEqual((len(np.unique(t[:nt, :4])), len(np.unique(t[:nt]))), (75, 405))
        self.assertEqual((len(exterior), len(interface)), (336, 128))
        np.testing.assert_array_equal(ref.B0("refined"), ref.B0("shell"))
        with tempfile.TemporaryDirectory() as name:
            script, evidence = prepare(Path(name), "refined", 2, coupled=True, ras=True)
            self.assertIn('solver_preconditioner="bernstein_poisson_ras"', script.read_text())
            self.assertEqual(evidence["magnetic_cells"], 192)
            direct, second = prepare(Path(name), "refined", 2, coupled=True, fp32=True)
            self.assertIn('solver_preconditioner="bernstein_poisson_fp32"', direct.read_text())
            self.assertIn('solver_preconditioner_workspace_bytes=1073741824', direct.read_text())
            self.assertEqual(evidence["magnetic_volume_m3"], second["magnetic_volume_m3"])
            with self.assertRaises(ValueError):
                prepare(Path(name), "refined", 2, coupled=True, fp32=True, ras=True)
            # Same sector, with smaller boundary interpolation error.
            volume = np.pi / 8 * (155**2 - 125**2) * 60e-27
            self.assertLess(abs(evidence["magnetic_volume_m3"] / volume - 1), 5e-6)

    def test_execution_receipt_cannot_claim_a_different_or_unused_coarse_operator(self):
        from run_quadratic_response import check_two_level
        record = dict(
            requested_solver_preconditioner="bernstein_two_level",
            resolved_solver_preconditioner="bernstein_p2_p1_gs_right",
            krylov_preconditioner_kind="bernstein_p2_p1_gs_right",
            preconditioning_side="right",
            krylov_preconditioner_applied=True,
            krylov_preconditioner_setup_status="ok",
            right_preconditioner_apply_count=7,
            bernstein_coarse_vertices=16,
            bernstein_active_edges=47,
        )
        self.assertEqual(check_two_level(record), 7)
        for key, wrong in (
            ("right_preconditioner_apply_count", True), ("right_preconditioner_apply_count", 1.5),
            ("krylov_preconditioner_applied", 1), ("krylov_preconditioner_kind", "none"),
            ("bernstein_active_edges", 46), ("right_preconditioner_apply_count", 0),
            ("preconditioning_side", "left"), ("resolved_solver_preconditioner", "auto"),
        ):
            with self.subTest(key=key), self.assertRaises(ValueError):
                check_two_level({**record, key: wrong})

        mixed = dict(record, requested_solver_preconditioner="bernstein_poisson",
                     resolved_solver_preconditioner="bernstein_poisson_right",
                     krylov_preconditioner_kind="bernstein_poisson_right",
                     bernstein_poisson_free_dofs=225, bernstein_poisson_coarse_dofs=16,
                     bernstein_poisson_workspace_bytes=46080, bernstein_poisson_budget_bytes=5 << 30)
        self.assertEqual(check_two_level(mixed, coupled=True), 7)
        ras = dict(mixed, requested_solver_preconditioner="bernstein_poisson_ras",
                   resolved_solver_preconditioner="bernstein_poisson_ras_right",
                   krylov_preconditioner_kind="bernstein_poisson_ras_right",
                   bernstein_ras_parts=1, bernstein_ras_max_dofs=351,
                   bernstein_ras_cached_parts=1, bernstein_ras_refactor_count=0,
                   bernstein_ras_peak_estimate_bytes=65536)
        self.assertEqual(check_two_level(ras, coupled=True, ras=True), 7)
        refined = dict(ras, bernstein_poisson_free_dofs=847, bernstein_poisson_coarse_dofs=75,
                       bernstein_coarse_vertices=75, bernstein_active_edges=330,
                       bernstein_ras_parts=2, bernstein_ras_cached_parts=2,
                       bernstein_ras_max_dofs=1240)
        self.assertEqual(check_two_level(refined, coupled=True, ras=True, refined=True), 7)
        direct = dict(mixed, requested_solver_preconditioner="bernstein_poisson_fp32",
                      resolved_solver_preconditioner="bernstein_poisson_fp32_right",
                      krylov_preconditioner_kind="bernstein_poisson_fp32_right",
                      bernstein_poisson_free_dofs=847, bernstein_poisson_coarse_dofs=75,
                      bernstein_coarse_vertices=75, bernstein_active_edges=330,
                      bernstein_poisson_budget_bytes=1 << 30, bernstein_fp32_factor_count=1,
                      bernstein_fp32_apply_count=7, bernstein_fp32_dofs=1657,
                      bernstein_fp32_factor_bytes=32768, bernstein_fp32_peak_estimate_bytes=65536)
        self.assertEqual(check_two_level(direct, coupled=True, fp32=True, refined=True), 7)
        for key, wrong in (("bernstein_fp32_factor_count", True), ("bernstein_fp32_factor_count", 2),
                           ("bernstein_fp32_apply_count", 6), ("bernstein_fp32_dofs", 1656),
                           ("bernstein_fp32_factor_bytes", 46081), ("bernstein_ras_parts", 1),
                           ("bernstein_fp32_peak_estimate_bytes", 46079),
                           ("bernstein_fp32_peak_estimate_bytes", (1 << 30) + 1),
                           ("bernstein_poisson_budget_bytes", 5 << 30)):
            with self.subTest(key=key), self.assertRaises(ValueError):
                check_two_level({**direct, key: wrong}, coupled=True, fp32=True, refined=True)
        for record in (ras, dict(refined, bernstein_ras_max_dofs=1657),
                       dict(refined, bernstein_ras_parts=1), dict(refined, bernstein_poisson_free_dofs=225)):
            with self.assertRaises(ValueError):
                check_two_level(record, coupled=True, ras=True, refined=True)
        for key, wrong in (("bernstein_ras_parts", True), ("bernstein_ras_max_dofs", 350),
                           ("bernstein_ras_max_dofs", 352),
                           ("bernstein_ras_cached_parts", True), ("bernstein_ras_cached_parts", 0),
                           ("bernstein_ras_refactor_count", False), ("bernstein_ras_refactor_count", 1),
                           ("bernstein_ras_peak_estimate_bytes", 46079),
                           ("bernstein_ras_peak_estimate_bytes", (5 << 30) + 1),
                           ("krylov_preconditioner_kind", "bernstein_poisson_right")):
            with self.assertRaises(ValueError):
                check_two_level({**ras, key: wrong}, coupled=True, ras=True)
        for key in ("bernstein_ras_cached_parts", "bernstein_ras_refactor_count",
                    "bernstein_ras_peak_estimate_bytes"):
            with self.subTest(key=key), self.assertRaises(ValueError):
                check_two_level({k: v for k, v in ras.items() if k != key}, coupled=True, ras=True)
            with self.subTest(key=key), self.assertRaises(ValueError):
                check_two_level({**mixed, key: ras[key]}, coupled=True)
        with self.assertRaises(ValueError):
            check_two_level({**mixed, "bernstein_poisson_workspace_bytes": True}, coupled=True)
        for key in ("bernstein_poisson_free_dofs", "bernstein_poisson_coarse_dofs",
                    "bernstein_poisson_workspace_bytes"):
            with self.assertRaises(ValueError):
                check_two_level({**mixed, key: 0}, coupled=True)
        with self.assertRaises(ValueError):
            check_two_level(record, coupled=True)

    def test_moment_residual_requires_an_actual_poisson_count_and_consistent_norms(self):
        from validate_quadratic_response import moment_residual
        metric = dict(schema_version="fullmag.fem.frequency_response_moment_residual.v1",
                      frequency_index=0, frequency_hz=14.263e9, accepted=True,
                      weight_source="control_moments_am2", dynamic_demag_apply_count=12,
                      dynamic_poisson_apply_count=12, rhs_w_norm=2., residual_w_norm=3e-10,
                      relative_residual_w_norm=1.5e-10)
        self.assertEqual(moment_residual(metric)["dynamic_poisson_applies"], 12)
        with self.assertRaises(ValueError):
            moment_residual(dict(metric, dynamic_poisson_apply_count=1, dynamic_demag_apply_count=True))
        for key, wrong in (("relative_residual_w_norm", 1.5e-12), ("accepted", False),
                           ("dynamic_poisson_apply_count", 0), ("dynamic_demag_apply_count", 10),
                           ("rhs_w_norm", float("inf")), ("weight_source", "unit")):
            with self.subTest(key=key), self.assertRaises(ValueError):
                moment_residual({**metric, key: wrong})

    def test_metadata_requires_actual_booleans_and_numeric_payloads(self):
        from validate_quadratic_response import fields, real

        with self.assertRaises(ValueError):
            fields({"mask": [True, 0]}, "P2", mask=[True, False])
        with self.assertRaises(ValueError):
            fields({"indices": [[0, True]]}, "Q2", indices=[[0, 1]])
        with self.assertRaises(ValueError):
            real([0., True, 1.], (3,), "m")

    def test_auto_requires_native_execution_evidence(self):
        from run_quadratic_response import check_auto

        record = dict(krylov_preconditioner_kind="mfem_tangent_graph_demag_coarse_right",
                      right_preconditioner_apply_count=97, krylov_preconditioner_applied=True,
                      krylov_preconditioner_setup_status="ok")
        self.assertEqual(check_auto(record), 97)
        for key, wrong in (("right_preconditioner_apply_count", True),
                           ("krylov_preconditioner_applied", 1),
                           ("krylov_preconditioner_kind", "bernstein_poisson_right"),
                           ("krylov_preconditioner_setup_status", "not_configured"),
                           ("requested_solver_preconditioner", "bernstein_two_level")):
            with self.subTest(key=key), self.assertRaises(ValueError):
                check_auto({**record, key: wrong})

    def test_malformed_diagnostics_do_not_erase_the_primary_failure(self):
        from run_quadratic_response import capture_diagnostics

        with tempfile.TemporaryDirectory() as name:
            root = Path(name)
            path = root / "artifacts/response/diagnostics/solver.v1.json"
            path.parent.mkdir(parents=True)
            path.write_text('{"status":"solve_error","relative_residual_l2_norm":NaN}')
            record = {"cli_exit_code": 15}
            capture_diagnostics(record, root / "receipt.json", root)
            self.assertIn("receipt_error", record)
            self.assertIn("solver_error", record)
            self.assertEqual(record["solver"], {"status": "solve_error"})
            self.assertEqual(record["cli_exit_code"], 15)
            json.dumps(record, allow_nan=False)

    def test_timeout_keeps_wait4_peak_rss(self):
        import run_quadratic_response as runner

        timeout = (27, 9, mock.Mock(ru_maxrss=1234))
        with (tempfile.TemporaryDirectory() as name,
              mock.patch.object(runner.subprocess, "Popen") as popen,
              mock.patch.object(runner.os, "wait4", side_effect=[(0, 0, None), timeout]),
              mock.patch.object(runner.time, "monotonic", side_effect=[0., 421., 422.])):
            result, record = runner.measured_cli(["test"], Path(name))
        popen.return_value.__enter__.return_value.kill.assert_called_once()
        self.assertEqual(result.returncode, -9)
        self.assertIs(record["cli_timed_out"], True)
        self.assertEqual(record["cli_elapsed_s"], 422.)
        self.assertEqual(record["cli_maxrss_kib"], 1234)

    def test_refused_cases_keep_resources_and_diagnostics_without_reading_a_wave(self):
        import run_quadratic_response as runner

        def fake_prepare(output, case, order, **_):
            script = output / f"{case}{order}.py"
            return script, {"script_sha256": "test"}

        def refused(argv, work):
            (work / "receipt.json").write_text(json.dumps({
                "ids": {"run_id": "test-run"},
                "outcome": {"status": "failed", "exit_code": 1, "error": "refused"},
            }))
            path = argv[-1].with_suffix(".zarr") / "artifacts/response/diagnostics/solver.v1.json"
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(json.dumps(dict(
                status="solve_error", stop_reason="max_iterations", complete=False,
                krylov_preconditioner_kind="mfem_tangent_graph_demag_coarse_right",
                right_preconditioner_apply_count=512, total_iteration_count=512,
                last_recomputed_relative_residual_l2_norm=2e-6, residual_consistency_relative_gap=.01,
                moment_residual={"accepted": False, "relative_residual_w_norm": 3e-6},
            )))
            return subprocess.CompletedProcess(argv, 1, "", ""), dict(cli_elapsed_s=2., cli_maxrss_kib=42)

        with tempfile.TemporaryDirectory() as name:
            cli = Path(name) / "debug/fullmag"
            cli.parent.mkdir()
            cli.touch()
            output = Path(name) / "comparison"
            with (mock.patch.dict(runner.os.environ, FM_TEMP_DIR=name, CARGO_TARGET_DIR=name,
                                  FULLMAG_MANAGED_FEM_DEVICE="cpu"),
                  mock.patch("sys.argv", ["test", "--cli", str(cli), "--output", str(output)]),
                  mock.patch.object(runner, "prepare", fake_prepare),
                  mock.patch.object(runner, "measured_cli", refused),
                  mock.patch("validate_quadratic_response.validate_native") as wave,
                  contextlib.redirect_stderr(io.StringIO()),
                  self.assertRaisesRegex(RuntimeError, "Missing quadratic FEM comparisons")):
                runner.main()
            wave.assert_not_called()
            cases = json.loads((output / "comparison.json").read_text())
            from run_fem_positive_mass_contract import CONTRACT_PROFILES
            self.assertEqual(len(cases), 9)
            self.assertEqual(set(cases), set(CONTRACT_PROFILES["accepted-control-cpu"]["quadratic_fixtures"]))
            self.assertEqual(cases["refined_p2_fp32"]["requested_preconditioner"], "bernstein_poisson_fp32")
            self.assertEqual(cases["refined_p2_ras"]["requested_preconditioner"], "bernstein_poisson_ras")
            self.assertEqual(cases["shell_p2_ras"]["requested_preconditioner"], "bernstein_poisson_ras")
            for record in cases.values():
                self.assertIn("failure", record)
                self.assertNotIn("checks", record)
                self.assertEqual(record["cli_exit_code"], 1)
                self.assertEqual(record["cli_elapsed_s"], 2.)
                self.assertEqual(record["cli_maxrss_kib"], 42)
                self.assertEqual(record["cli_status"], "failed")
                self.assertEqual(record["cli_error"], "refused")
                solver = record["solver"]
                self.assertEqual(solver["status"], "solve_error")
                self.assertEqual(solver["stop_reason"], "max_iterations")
                self.assertEqual(solver["residual_consistency_relative_gap"], .01)
                self.assertEqual(solver["right_preconditioner_apply_count"], 512)
                self.assertEqual(solver["moment_residual"]["relative_residual_w_norm"], 3e-6)
                self.assertIs(solver["moment_residual"]["accepted"], False)
            self.assertEqual(cases["shell_p2"]["requested_preconditioner"], "auto")

    def test_rf_receipt_requires_the_production_engine_in_both_copies(self):
        from run_quadratic_response import verify_run, file_hash
        resolved = dict(backend="fem", device="cpu", precision="double", mode="strict",
                        engine_id="fem_frequency_response_production_cpu",
                        runtime_family="fem-frequency-response-production-cpu", fallback=None)
        with tempfile.TemporaryDirectory() as name:
            path = Path(name)
            script = path / "input.py"
            script.write_bytes(b"# Q2 RF")
            digest = file_hash(script)
            source = dict(script_sha256=digest)

            def verify(a, b):
                run = dict(status="completed", exit_code=0, source=dict(sha256=digest),
                           run_id="rf", resolved=a)
                (path / "fullmag-run.json").write_bytes(json.dumps(run).encode())
                report = dict(outcome=dict(exit_code=0), ids=dict(run_id="rf"),
                              results=dict(next_to_script=True), resolved=b)
                return verify_run(script, source, report, path)

            self.assertEqual(verify(resolved, resolved), "rf")
            for changes in (dict(engine_id="fem_cpu_native"), dict(device="gpu"),
                            dict(runtime_family="other"), dict(fallback="cpu"), dict(precision="single")):
                other = {**resolved, **changes}
                for pair in [(other, resolved), (resolved, other)]:
                    with self.assertRaises(ValueError):
                        verify(*pair)

    def test_roundoff_does_not_hide_unreliable_residuals(self):
        from validate_quadratic_response import verify_residual_gap

        def verify(tracked, true, **changes):
            data = dict(last_tracked_relative_residual_l2_norm=tracked,
                        residual_consistency_status="degraded",
                        residual_consistency_relative_gap_threshold=0.1,
                        residual_consistency_relative_gap=abs(true - tracked) / max(tracked, true, 1e-300))
            return verify_residual_gap({**data, **changes}, true, 1e-9)

        verify(5.097076472314024e-15, 3.424788863090353e-15)
        verify(0., 0., residual_consistency_status="ok")
        for args in [(1e-10, 2e-10), (1e-16, 2e-13), (-1e-16, 2e-16), (np.inf, 0.)]:
            with self.assertRaises(ValueError):
                verify(*args)
        for changes in [dict(residual_consistency_status="ok"),
                        dict(residual_consistency_relative_gap=0.),
                        dict(residual_consistency_relative_gap_threshold=1.)]:
            with self.assertRaises(ValueError):
                verify(2e-16, 1e-16, **changes)

    def test_domain_reordering_preserves_oriented_facets_and_curved_controls(self):
        from validate_quadratic_response import topology, coefficient_map
        grid = ref.grid("shell")
        x, tet, nt, edges = grid
        # The shell in the frozen archive starts in the air. The 16 Ni
        # vertices are compacted to a prefix by the shared-domain planner.
        ni = [29, 30, 33, 34, 37, 38, 41, 42, 53, 54, 57, 58, 61, 62, 65, 66]
        vertices = ni + [i for i in range(96) if i not in ni]
        inverse = np.argsort(vertices)
        points = {tuple(sorted(inverse[p])): x[96+i] for i, p in enumerate(edges)}
        faces = np.vstack(ref.surfaces(tet, nt)[::-1])
        mesh = dict(
            nodes=x[vertices].tolist(),
            quadratic_geometry=dict(edges=[list(map(int, p)) for p in sorted(points)],
                                    points_m=[points[p].tolist() for p in sorted(points)]),
            cells=dict(types=["tet4"]*270, offsets=list(range(0, 1081, 4)),
                       nodes=inverse[tet[:, :4]].ravel().tolist(), global_ordinals=list(range(270)),
                       mesh_parts=[]),
            facets=dict(types=["tri3"]*184, offsets=list(range(0, 553, 3)),
                        nodes=inverse[faces].ravel().tolist(), global_ordinals=list(range(156, 184))+list(range(156)),
                        roles=["material_interface"]*28+["exterior"]*156),
            element_markers=[1]*18+[0]*252, boundary_markers=[20]*28+[10]*156)
        # Frozen CPU shell P2 handoff. Its digest is recomputed from the actual
        # static inputs, so two stale copies of the receipt cannot cross-certify.
        from validate_quadratic_response import static_digest
        mask, _, fingerprint = coefficient_map(grid, 2)
        plan = dict(mesh=mesh, fe_order=2, hmax=5e-9,
                    material=dict(saturation_magnetisation=400000., exchange_stiffness=8e-12),
                    external_field=[435229.4435871833, 435229.4435871832, 0.],
                    air_box_config=dict(factor=13.092771309908242, grading=1.4, boundary_marker=10,
                                        bc_kind="dirichlet", shape="bbox", factor_source="study_universe",
                                        boundary_marker_source="certified_gamma_out"),
                    demag_realization="poisson_dirichlet", exchange_bc="neumann")
        state = "sha256:882ff68cf1d8b972a1312c5853396d86aeb4369b334fe45709797e836fca451e"
        bound = "sha256:0370376bb461ee52ce82118dfc8cd8e7643334173cbc639f3797208a833bcb5f"
        self.assertEqual(static_digest(plan, state, mask, fingerprint), bound)
        self.assertNotEqual(static_digest(plan, "sha256:" + "f" * 64, mask, fingerprint), bound)
        self.assertNotEqual(static_digest(plan, state, mask[::-1], fingerprint), bound)
        self.assertNotEqual(static_digest(plan, state, mask, None), bound)
        self.assertNotEqual(static_digest({**plan, "hmax": 7e-9}, state, mask, fingerprint), bound)

        # Native geometry and edge-map receipts from the 45 degree shell.
        self.assertEqual(topology(mesh, grid),
                         "sha256:e5df23cfabdf13c93fa9638e731113255b9a018bbec042d9f0344c47669d1cf0")
        self.assertEqual(coefficient_map(grid, 2)[2],
                         "sha256:e52b57f5a25e0ae8fd6b1b68f1cefe8b330b38d42fa56ffb5109c660b9d0e8e7")
        for sequence in [mesh["nodes"], mesh["quadratic_geometry"]["points_m"],
                         mesh["facets"]["global_ordinals"], mesh["facets"]["nodes"]]:
            sequence[0], sequence[1] = sequence[1], sequence[0]
            with self.assertRaises(ValueError):
                topology(mesh, grid)
            sequence[0], sequence[1] = sequence[1], sequence[0]

    def test_native_map_is_a_permutation_on_magnetic_coefficients_only(self):
        from validate_quadratic_response import coefficient_map
        for case in ("ball", "shell"):
            grid = ref.grid(case)
            _, cells, nt, edges = grid
            for order in (1, 2):
                mask, active, fingerprint = coefficient_map(grid, order)
                expected = np.unique(cells[:nt, :4 if order == 1 else 10])
                np.testing.assert_array_equal(np.sort(active), expected)
                self.assertEqual(mask.sum(), len(expected))
                self.assertEqual(fingerprint is None, order == 1)
                if order == 2:
                    self.assertGreater(len(edges), len(expected))
                    self.assertFalse(np.array_equal(active, expected))

    def test_native_rf_volumes_have_the_right_distribution_and_map(self):
        from validate_quadratic_response import coefficient_map, rf_volumes

        for case in ("ball", "shell"):
            grid = ref.grid(case)
            volume = ref.volume_by_faces(*grid[:3])
            for order in (1, 2):
                with self.subTest(case=case, order=order):
                    weights, ids = ref.integrate(case, order, 5)[:2]
                    mask, active, fingerprint = coefficient_map(grid, order)
                    native = weights[np.searchsorted(ids, active)]
                    record = dict(
                        schema_version="fullmag.fem.frequency_response_magnetic_volumes.v1",
                        topology_fingerprint="fixture", magnetization_order=order,
                        coefficient_map_sha256=fingerprint,
                        magnetic_node_indices=np.flatnonzero(mask).tolist(),
                        volumes_m3=native.tolist(),
                    )

                    def validate(**changes):
                        return rf_volumes({**record, **changes}, "fixture", order, fingerprint,
                                          mask, np.argsort(active), weights, volume)

                    self.assertLessEqual(validate()["max_rf_weight_relative"], 1e-12)
                    if case == "ball":
                        # All 20 magnetic cells are congruent. Dividing their
                        # volumes equally between controls gives the correct
                        # total even though the Q2 Jacobian is not constant.
                        _, tet, nt, _ = grid
                        local = tet[:nt, :4 if order == 1 else 10]
                        split = np.bincount(local.ravel())[active] * (volume / local.size)
                        self.assertLess(abs(split.sum()/volume - 1), 1e-12)
                        with self.assertRaisesRegex(ValueError, "RF weight"):
                            validate(volumes_m3=split.tolist())
                    # Also reject a small conservative transfer in either mesh.
                    bad = native.copy()
                    shift = 2e-10 * min(bad[:2])
                    bad[0] += shift
                    bad[1] -= shift
                    self.assertLess(abs(bad.sum()/volume - 1), 1e-12)
                    with self.assertRaisesRegex(ValueError, "RF weight"):
                        validate(volumes_m3=bad.tolist())
                    for change in (
                        dict(volumes_m3=[0.] + native[1:].tolist()),
                        dict(volumes_m3=[np.nan] + native[1:].tolist()),
                        dict(volumes_m3=native[:-1].tolist()),
                        dict(magnetic_node_indices=record["magnetic_node_indices"][::-1]),
                        dict(coefficient_map_sha256="stale"),
                        dict(topology_fingerprint="different"),
                    ):
                        with self.assertRaises(ValueError):
                            validate(**change)

    def test_volume_from_zeeman_energy_requires_a_consistent_uniform_moment(self):
        from validate_quadratic_response import relax_volume

        plan = dict(material=dict(saturation_magnetisation=ref.Ms),
                    external_field=[0.8 / ref.mu, 0., 0.])
        m = np.array([[1., 0., 0.], [0.8, 0.6, 0.]])
        weights = np.array([1., 3.]) * 1e-23
        volume = 4e-23
        energy = -ref.Ms * 0.8 * (1. + 3.*0.8) * 1e-23
        terminal = dict(mx=0.85, my=0.45, mz=0., e_ext=energy, e_drive=0.)
        result = relax_volume(plan, terminal, m, weights, volume)
        self.assertLess(abs(result["native_relax_volume_m3"]/volume - 1), 1e-12)
        for change in (dict(e_ext=energy * (1. + 2e-12)), dict(mx=0.), dict(my=0.44),
                       dict(e_ext=np.nan), dict(e_drive=energy)):
            with self.assertRaises(ValueError):
                relax_volume(plan, {**terminal, **change}, m, weights, volume)
        with self.assertRaises(ValueError):
            relax_volume({**plan, "ms_element_field": [ref.Ms, 2*ref.Ms]},
                         terminal, m, weights, volume)

    def test_native_xyz_residual_rejects_bad_wave_despite_good_solver_diagnostics(self):
        from validate_quadratic_response import reference_residuals_at_native_z, RESPONSE_REL

        # Two uncoupled spins have identical responses but very different moments.
        m = np.array([[1., 0., 0.], [1., 0., 0.]])
        h = ref.B0("ball")
        v = np.array([1., 100.]) * 1e-24
        operator = np.zeros((6, 6))
        z, good = ref.RF(operator, m, h, v)
        self.assertLess(good["true_residual"], 1e-12)
        self.assertLess(good["weighted_residual"], 1e-12)
        l2, weighted = reference_residuals_at_native_z(operator, m, h, v, z)
        self.assertLess(max(l2, weighted), 1e-12)

        # A stale report and the amplitude check alone would both pass.
        for index, perturbation, failed in ((0, 2e-6j, "L2"), (1, 1.2e-9, "moment")):
            wrong = z.copy()
            wrong[index] *= 1 + perturbation
            self.assertLess(np.linalg.norm(wrong - z) / np.linalg.norm(z), RESPONSE_REL)
            with self.assertRaisesRegex(ValueError, failed):
                reference_residuals_at_native_z(operator, m, h, v, wrong)

    def test_strong_response_and_geometry_control(self):
        for case in ("ball", "shell"):
            x, t, nt, _ = ref.grid(case)
            volume = ref.volume_by_faces(x, t, nt)
            for order in (1, 2):
                with self.subTest(case=case, order=order):
                    data = ref.integrate(case, order, 7)
                    v, active, matrix = data[:3]
                    self.assertLess(abs(v.sum()/volume - 1), 1e-12)
                    # Use a nonuniform unit field. The derivative test does
                    # not depend on the success of an equilibrium search.
                    a = 0.02 * x[active, 1] / np.max(np.abs(x[active, 1]))
                    if case == "shell":
                        a += np.pi/4
                    m = np.c_[np.cos(a), np.sin(a), np.zeros_like(a)]
                    h = ref.B0(case)
                    z, checks = ref.RF(matrix, m, h, v, finite=True)
                    self.assertLess(checks["solution_from_independent_derivative"], 1e-6)
                    self.assertLess(checks["weighted_residual"], 1e-10)
                    chords = ref.integrate(case, order, 7, flatK=True)
                    if case == "shell":
                        other, _ = ref.RF(chords[2], m, h, v)
                        self.assertGreater(np.linalg.norm(z - other) / np.linalg.norm(z), 1e-4)
                    else:
                        ratio = ref.energy(chords, m) / ref.energy(data, m)
                        self.assertGreater(abs(ratio - 1), 1e-5)


if __name__ == "__main__":
    unittest.main()
