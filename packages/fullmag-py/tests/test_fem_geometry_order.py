"""Study-wide CAD geometry order survives Python, scene and IR round trips."""

from itertools import product
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import fullmag as fm
from fullmag.model.problem import _fem_mesh_cache_key
from fullmag.runtime.scene_document import (
    build_builder_from_scene_document,
    build_scene_document_from_builder,
)
from fullmag.runtime.scene_document_ir import scene_document_to_execution_config
from fullmag.runtime.script_builder import (
    export_builder_draft,
    render_loaded_problem_as_script,
    render_scene_document_as_script,
)
from fullmag.runtime.script_builder.render import render_domain_fragment
from test_fem_magnetization_order import SCRIPT


class FemGeometryOrderTest(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)

    def load(self, source, name="model.py"):
        path = self.root / name
        path.write_text(source, encoding="utf-8")
        return fm.load_problem_from_script(path, lightweight_assets=True)

    def check_ir(self, ir, geometry_order, magnetic_order):
        hints = ir["backend_policy"]["discretization_hints"]["fem"]
        self.assertEqual(hints["order"], magnetic_order)
        self.assertEqual(hints.get("geometry_order"), geometry_order)
        workflow = ir["problem_meta"]["runtime_metadata"]["mesh_workflow"]["fem"]
        self.assertEqual(workflow["order"], 1)
        self.assertEqual(workflow.get("geometry_order"), geometry_order)

    def test_round_trip_in_both_stages_and_edits(self):
        for geometry, magnetic in ((None, 1), ("auto", 2), ("quadratic", 1), ("linear", 2)):
            with self.subTest(geometry=geometry, magnetic=magnetic):
                command = f"study.fem_magnetization_order({magnetic})"
                if geometry:
                    command += f"\nstudy.fem_geometry_order({geometry!r})"
                loaded = self.load(SCRIPT.format(selection=command))
                scene = build_scene_document_from_builder(export_builder_draft(loaded))
                self.assertEqual(scene["study"].get("fem_geometry_order"), geometry)
                self.assertEqual(build_builder_from_scene_document(scene).get("fem_geometry_order"), geometry)
                for i, script in enumerate((render_loaded_problem_as_script(loaded),
                                            render_scene_document_as_script(scene))):
                    self.assertEqual(script.count("fem_geometry_order("), int(geometry is not None))
                    stages = self.load(script, f"roundtrip{i}.py").stages
                    self.assertEqual(len(stages), 2)
                    for stage in stages:
                        self.check_ir(stage.problem.to_ir(include_geometry_assets=False), geometry, magnetic)
                config = scene_document_to_execution_config(
                    scene, requested_backend="fem", requested_device="cpu",
                    requested_precision="double", requested_mode="strict", source_root=self.root,
                )
                self.check_ir(config["ir"], geometry, magnetic)

    def test_browser_coupon_preserves_all_mapped_operators_across_order_edits(self):
        source = Path(__file__).resolve().parents[3] / "examples" / "fem_quadratic_geometry_qa.py"
        loaded = fm.load_problem_from_script(source, lightweight_assets=True)
        scene = build_scene_document_from_builder(export_builder_draft(loaded))
        self.assertTrue(scene["study"]["wait_for_solve"])
        self.assertEqual([(s["stage_id"], s["kind"]) for s in scene["study"]["stages"]],
                         [("relax", "relax"), ("response", "frequency_response")])
        expected = [
            {"kind": "exchange"},
            {"kind": "zeeman", "B": [0.1, 0.0, 0.0]},
            {"kind": "demag", "realization": "poisson_robin"},
        ]
        initial = loaded.stages[0].problem.to_ir(include_geometry_assets=False)
        self.assertCountEqual(initial["energy_terms"], expected)
        self.check_ir(initial, "auto", 1)
        for geometry, magnetic in (("auto", 1), ("linear", 1), ("linear", 2), ("quadratic", 2)):
            with self.subTest(geometry=geometry, magnetic=magnetic):
                scene["study"].update(fem_geometry_order=geometry, fem_magnetization_order=magnetic)
                config = scene_document_to_execution_config(
                    scene, requested_backend="fem", requested_device="cpu",
                    requested_precision="double", requested_mode="strict", source_root=self.root,
                )
                self.check_ir(config["ir"], geometry, magnetic)
                self.assertCountEqual(config["ir"]["energy_terms"], expected)

    def test_two_level_preconditioner_survives_scene_and_script(self):
        choices = ("bernstein_two_level", "bernstein_poisson", "bernstein_poisson_ras", "bernstein_poisson_fp32")
        for method, choice in product((None, "auto"), choices):
            with self.subTest(method=method, choice=choice):
                request = f'solver_preconditioner="{choice}", '
                if method:
                    request += 'solver_method="auto", '
                source = SCRIPT.format(
                    selection='study.fem_geometry_order("quadratic")\nstudy.fem_magnetization_order(2)'
                ).replace('frequencies_hz=[14.26e9]', request + 'frequencies_hz=[14.263e9]')
                loaded = self.load(source)
                scene = build_scene_document_from_builder(export_builder_draft(loaded))
                self.assertEqual(scene["study"]["stages"][-1]["frequency_solver_preconditioner"],
                                 choice)
                for i, script in enumerate((render_loaded_problem_as_script(loaded),
                                            render_scene_document_as_script(scene))):
                    stage = self.load(script, f"two_level_{i}.py").stages[-1]
                    ir = stage.problem.to_ir(include_geometry_assets=False)
                    self.check_ir(ir, "quadratic", 2)
                    policy = ir["study"]["solver_policy"]
                    self.assertEqual(policy["preconditioner"], choice)
                    self.assertEqual(policy.get("method"), method)
                    self.assertNotIn("solver_preconditioner_workspace_bytes", script)
                    self.assertNotIn("preconditioner_workspace_bytes", policy)
                for bad in ('frequencies_hz=[14.26e9, 14.27e9]', 'frequencies_hz=[14.26e9]'):
                    invalid = source.replace('frequencies_hz=[14.263e9]', bad)
                    if '14.27e9' not in bad:
                        invalid = invalid.replace('include_demag=True', 'include_demag=False')
                    with self.assertRaisesRegex(ValueError, choice):
                        self.load(invalid, "unsupported.py")

    def test_coupled_workspace_round_trips_as_integer_bytes(self):
        for choice, budget in (("bernstein_poisson", 1), ("bernstein_poisson_ras", 6 << 30),
                               ("bernstein_poisson_fp32", 64 << 30)):
            with self.subTest(choice=choice, budget=budget):
                source = SCRIPT.format(
                    selection='study.fem_geometry_order("quadratic")\nstudy.fem_magnetization_order(2)'
                ).replace("frequencies_hz=[14.26e9]", f'frequencies_hz=[14.26e9], solver_preconditioner="{choice}", '
                          f'solver_preconditioner_workspace_bytes={budget}')
                loaded = self.load(source)
                scene = build_scene_document_from_builder(export_builder_draft(loaded))
                key = "frequency_solver_preconditioner_workspace_bytes"
                stage = scene["study"]["stages"][-1]
                self.assertIs(type(stage[key]), int)
                self.assertEqual(stage[key], budget)
                for i, script in enumerate((render_loaded_problem_as_script(loaded),
                                            render_scene_document_as_script(scene))):
                    self.assertIn(f"solver_preconditioner_workspace_bytes={budget}", script)
                    result = self.load(script, f"workspace_{i}.py").stages[-1]
                    policy = result.problem.to_ir(include_geometry_assets=False)["study"]["solver_policy"]
                    self.assertEqual(policy["preconditioner_workspace_bytes"], budget)
                    self.assertEqual(policy["preconditioner"], choice)
                # The pipeline payload is authoritative when present. Flat scenes
                # instead use study.stages directly. Exercise both UI edit paths.
                payload = scene["study"]["study_pipeline"]["nodes"][-1]["payload"]
                self.assertEqual(payload[key], budget)
                for target in (payload, stage):
                    if target is stage:
                        del scene["study"]["study_pipeline"]
                    target[key] = 12345678901
                    self.assertIn("solver_preconditioner_workspace_bytes=12345678901",
                                  render_scene_document_as_script(scene))
                    config = scene_document_to_execution_config(
                        scene, requested_backend="fem", requested_device="cpu",
                        requested_precision="double", requested_mode="strict", source_root=self.root,
                    )
                    self.assertEqual(config["study_pipeline"]["nodes"][-1]["payload"][key], 12345678901)
                    del target[key]
                    self.assertNotIn("solver_preconditioner_workspace_bytes", render_scene_document_as_script(scene))
                    for wrong in (True, 1.5, 0, (64 << 30) + 1):
                        target[key] = wrong
                        with self.assertRaisesRegex((TypeError, ValueError), "workspace_bytes"):
                            render_scene_document_as_script(scene)

    def test_workspace_rejects_non_integer_limits_and_uncoupled_preconditioners(self):
        for choice in (None, "auto", "none", "graph_demag_coarse", "demag_coarse", "block_jacobi", "bernstein_two_level"):
            with self.subTest(choice=choice), self.assertRaisesRegex(ValueError, "workspace_bytes"):
                fm.FrequencyResponseSolverPolicy(preconditioner=choice, preconditioner_workspace_bytes=1)
        for wrong in (True, False, "42", 1.0, 0, -1, (64 << 30) + 1):
            with self.subTest(wrong=wrong), self.assertRaisesRegex((TypeError, ValueError), "workspace_bytes"):
                fm.FrequencyResponseSolverPolicy(preconditioner="bernstein_poisson_fp32",
                                                 preconditioner_workspace_bytes=wrong)
        with self.assertRaisesRegex(ValueError, "workspace_bytes"):
            fm.frequency_response_stage(frequencies_hz=[14.26e9], solver_preconditioner_workspace_bytes=64)

    def test_poisson_ras_requires_an_explicit_preconditioner(self):
        self.assertEqual(fm.FrequencyResponseSolverPolicy().to_ir(), {})
        self.assertEqual(
            fm.FrequencyResponseSolverPolicy(preconditioner="auto").to_ir(),
            {"preconditioner": "auto"},
        )
        with self.assertRaisesRegex(ValueError, "solver_preconditioner"):
            fm.FrequencyResponseSolverPolicy(preconditioner="poisson_ras")
        source = SCRIPT.format(
            selection='study.fem_geometry_order("quadratic")\nstudy.fem_magnetization_order(2)'
        ).replace(
            "frequencies_hz=[14.26e9]",
            'frequencies_hz=[14.26e9], solver_method="schur_reduced", '
            'solver_preconditioner="bernstein_poisson_ras"',
        )
        with self.assertRaisesRegex(ValueError, "bernstein_poisson_ras"):
            self.load(source)

    def test_choice_is_not_coerced_or_changed_between_stages(self):
        for order in ("", "P2", 1, 2, False, [], {}):
            with self.assertRaisesRegex(ValueError, "geometry_order"):
                fm.FEM(order=1, hmax=1e-8, geometry_order=order)
        source = SCRIPT.format(selection="study.fem_geometry_order('linear')").replace(
            "study.stages.add_frequency_response(",
            "study.fem_geometry_order('quadratic')\nstudy.stages.add_frequency_response(",
        )
        with self.assertRaisesRegex(ValueError, "fem_geometry_order.*before"):
            self.load(source)

    def test_changing_geometry_invalidates_cache_independently_of_field(self):
        body = fm.Box(30e-9, 30e-9, 10e-9)

        def key(order, field):
            fem = fm.FEM(order=1, hmax=5e-9, geometry_order=order, magnetization_order=field)
            return _fem_mesh_cache_key(body, fem)

        self.assertEqual(key("quadratic", 1), key("quadratic", 2))
        self.assertEqual(len({key(g, 1) for g in ("auto", "linear", "quadratic")}), 3)

    def test_explicit_geometry_is_checked_before_typed_build_publication(self):
        import os
        from unittest.mock import patch
        from fullmag.model.problem import build_geometry_assets_for_request
        from test_quadratic_mesh_data import unit_tet

        for requested, mapped in (("linear", True), ("quadratic", False)):
            with self.subTest(requested=requested), patch.dict(
                os.environ, {"FULLMAG_FEM_MESH_CACHE_DIR": ""}
            ), patch(
                "fullmag.meshing.asset_pipeline.realize_fem_domain_mesh_asset_from_components_with_report",
                return_value=(unit_tet(quadratic=mapped), [{"geometry_name": "body", "marker": 1}], None),
            ):
                sink = []
                with self.assertRaisesRegex(ValueError, "conflicts with fem_geometry_order"):
                    build_geometry_assets_for_request(
                        requested_backend=fm.BackendTarget.FEM,
                        geometries=[fm.Box(size=(2., 2., 2.), name="body")],
                        discretization=fm.DiscretizationHints(
                            fem=fm.FEM(order=1, hmax=1., geometry_order=requested),
                        ),
                        study_universe={"mode": "manual", "size": [12.] * 3, "center": [0.] * 3},
                        _include_domain_mesh_ir=False, _realized_domain_mesh_sink=sink,
                    )
                self.assertEqual(sink, [])

    def test_ui_build_nests_edge_positions_in_mesh_ir(self):
        from unittest.mock import Mock, patch
        from test_geometry_mesh_build import _payload
        from test_quadratic_mesh_data import unit_tet
        from fullmag.meshing.geometry_mesh_build import build_geometry_only_mesh

        mesh = unit_tet(quadratic=True)
        report = Mock(build_mode="shared", object_region_markers=[])
        report.to_dict.return_value = {
            "fallbacks_triggered": [], "effective_airbox_target": None,
            "effective_per_object_targets": [], "used_size_field_kinds": [],
            "operation_statuses": [],
        }
        with patch(
            "fullmag.meshing.geometry_mesh_build.realize_fem_domain_mesh_asset_from_components_with_report",
            return_value=(mesh, [], report),
        ) as build:
            wire = build_geometry_only_mesh(_payload(geometry_order="quadratic"))
        self.assertEqual(wire["mesh"]["quadratic_geometry"], mesh.quadratic_geometry.to_ir())
        self.assertNotIn("quadratic_geometry", wire)
        self.assertEqual(build.call_args.kwargs["geometry_order"], "quadratic")
        self.assertEqual(build.call_args.args[1].geometry_order, "quadratic")
        self.assertEqual(wire["mesh_provenance"]["geometry_order"], "quadratic")
        self.assertEqual(wire["mesh_provenance"]["resolved_geometry_order"], 2)

    def test_geometry_fragment_does_not_change_magnetization(self):
        code = render_domain_fragment(
            "runtime_solver", {"include_study_header": False, "fem_geometry_order": "auto"},
        )
        self.assertEqual(code.strip().replace('"', "'"), "study.fem_geometry_order('auto')")
