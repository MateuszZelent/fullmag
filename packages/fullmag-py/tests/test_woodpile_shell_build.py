"""The shared-domain builder must apply the *authored* shell operations once."""

from __future__ import annotations

import importlib.util
import math
import os
import unittest
from copy import deepcopy
from hashlib import sha256
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

import fullmag as fm

from fullmag.meshing.asset_pipeline import realize_fem_domain_mesh_asset_from_components_with_report
from fullmag.model.discretization import FEM
from fullmag.model.geometry import Difference, Woodpile


def _stack(coating):
    r = 125 + coating
    rod = Woodpile(
        layers=1, rods_per_layer=1, length=(1600 + 2 * r) * 1e-9,
        radius=r * 1e-9, half_height=(350 + coating) * 1e-9, pitch=1000e-9,
    )
    return rod.transform(
        translation=(0, 0, -175e-9), rotation_quat=(0, 0, math.sqrt(0.5), math.sqrt(0.5))
    ).union(rod.translate((0, 0, 175e-9)))


class TestShellBuild(unittest.TestCase):
    def setUp(self):
        self.body = Difference(_stack(30), _stack(0), name="Ni")
        self.universe = dict(mode="manual", size=[5e-6] * 3, airbox_hmax=1e-6, airbox_growth_rate=1.95)
        self.ops = [
            dict(kind="woodpile_shell", params=dict(
                cap_start=720e-9, cap_maximum_element_size=85e-9, transition_distance=150e-9,
                grading_half_size=[955e-9, 955e-9, 555e-9], interface_tolerance=10e-9,
            )),
            dict(kind="refine_region", params=dict(splits=4, outside_xy=720e-9)),
        ]
        self.item = dict(
            geometry="Ni", object_id="woodpile-ni", operations=self.ops, mode="custom",
            hmax=115e-9, hmin=20e-9, maximum_element_size=115e-9, minimum_element_size=20e-9,
        )
        self.workflow = dict(
            build_requested=True, build_target="domain", domain_mesh_mode="generated_shared_domain_mesh",
            operations=[dict(deepcopy(op), geometry="Ni", object_id="woodpile-ni") for op in self.ops],
            per_geometry=[self.item],
        )

    def build(self, *, order="quadratic", **kwargs):
        return realize_fem_domain_mesh_asset_from_components_with_report(
            [self.body], FEM(order=1, hmax=115e-9, geometry_order=order),
            mesh_workflow=self.workflow, study_universe=self.universe,
            geometry_object_ids={"Ni": "woodpile-ni"}, **kwargs,
        )

    def _study(self):
        fm.reset()
        self.addCleanup(fm.reset)
        study = fm.study("shell archive")
        study.engine("fem")
        study.device("cpu", precision="double")
        study.fem_geometry_order("quadratic")
        study.universe(mode="manual", size=self.universe["size"])
        study.universe.mesh(maximum_element_size=1e-6, maximum_element_growth_rate=1.95)
        body = study.geometry(self.body, name="sample", geometry_name="Ni", object_id="woodpile-ni")
        body.Ms = 400e3
        body.Aex = 8e-12
        body.alpha = 0.008
        body.m = fm.texture.uniform(1, 0, 0)
        body.mesh(maximum_element_size=115e-9, minimum_element_size=20e-9)
        body.mesh.woodpile_shell(**self.ops[0]["params"]).refine_region(**self.ops[1]["params"])
        return study, body

    def _round_trip_archive(self, path):
        from fullmag.meshing.persistence import load_mesh_artifact

        archive = load_mesh_artifact(path)
        digest = sha256(path.read_bytes()).hexdigest()
        with patch("fullmag.meshing._curved_workflow.build_shell", side_effect=AssertionError("regenerated")):
            for method in ("load", "save_or_load"):
                with self.subTest(method=method):
                    study, body = self._study()
                    result = getattr(study.mesh, method)(path)
                    self.assertEqual(result.action, "loaded")
                    study.build_mesh()
                    ir = study.to_ir()
                    metadata = ir["problem_meta"]["runtime_metadata"]
                    self.assertEqual(metadata["mesh_workflow"]["domain_mesh_sha256"], digest)
                    domain = ir["geometry_assets"]["fem_domain_mesh_asset"]
                    self.assertEqual(domain["mesh_source"], str(path))
                    self.assertEqual(domain["mesh"]["quadratic_geometry"], archive.mesh.quadratic_geometry.to_ir())
                    self.assertEqual(domain["build_report"], archive.build_report)
                    body.mesh(maximum_element_size=130e-9)
                    with self.assertRaisesRegex(ValueError, "authoring|configuration"):
                        study.to_ir()

    @unittest.skipUnless(importlib.util.find_spec("gmsh"), "Gmsh runtime required")
    @patch.dict(os.environ, FULLMAG_FEM_MESH_CACHE_DIR="")
    def test_live_shell_archive_reaches_full_problem_ir(self):
        with TemporaryDirectory() as root:
            study, _ = self._study()
            path = study.mesh.save(Path(root) / "shell.fullmag-mesh")
            self._round_trip_archive(path)

    @staticmethod
    def _save_small_shell(study, root):
        """Substitute only the initial CAD mesh. Perform the actual refinement."""
        from test_quadratic_refinement import interface

        def initial_mesh(geometry, *, work_geometry, **kwargs):
            mesh = interface(scale=(12.,) * 3, offset=(750., 0., 0.), work_geometry=work_geometry)
            return mesh, {"cells_after": mesh.n_elements}

        with patch("fullmag.meshing._gmsh_woodpile_shell.generate_woodpile_shell", side_effect=initial_mesh):
            return study.mesh.save(Path(root) / "shell.fullmag-mesh")

    @patch.dict(os.environ, FULLMAG_FEM_MESH_CACHE_DIR="")
    def test_shell_archive_checks_inputs_and_pins_the_file_even_on_cache_hits(self):
        from fullmag.meshing.persistence import MeshArtifactCorruptionError

        with TemporaryDirectory() as root:
            study, _ = self._study()
            path = self._save_small_shell(study, root)
            self._round_trip_archive(path)
            study, _ = self._study()
            study.mesh.load(path)
            problem = study.to_problem()
            problem.to_ir()
            workflow = problem.runtime_metadata["mesh_workflow"]
            for view in (workflow, workflow["per_geometry"][0]):
                view["operations"][-1]["params"]["splits"] = 5
            with self.assertRaisesRegex(ValueError, "authoring|configuration"):
                problem.to_ir()
            for view in (workflow, workflow["per_geometry"][0]):
                view["operations"][-1]["params"]["splits"] = 4
            path.write_bytes(path.read_bytes() + b"changed")
            with self.assertRaisesRegex(MeshArtifactCorruptionError, "SHA256"):
                problem.to_ir()

    @patch.dict(os.environ, FULLMAG_FEM_MESH_CACHE_DIR="")
    def test_pinned_shell_round_trips_as_one_native_load(self):
        from fullmag.runtime.loader import LoadedProblem
        from fullmag.runtime.scene_document import build_scene_document_from_builder
        from fullmag.runtime.script_builder import (
            export_builder_draft, materialize_loaded_problem, render_loaded_problem_as_script,
            render_scene_document_as_script,
        )

        with TemporaryDirectory() as root:
            study, _ = self._study()
            path = self._save_small_shell(study, root)
            digest = sha256(path.read_bytes()).hexdigest()
            script = Path(root) / "shell.py"
            for build_after_load in (False, True):
                study, _ = self._study()
                study.mesh.load(path, expected_sha256=digest)
                if build_after_load:
                    study.build_mesh()
                loaded = LoadedProblem(problem=study.to_problem(), source_path=script,
                                       script_source="", entrypoint_kind="flat_workspace")
                scene = build_scene_document_from_builder(export_builder_draft(loaded))
                self.assertNotIn("shared_domain_mesh_source", scene["study"])
                restored = materialize_loaded_problem(scene, source_root=root, lightweight_assets=True)
                self.assertEqual(restored.problem.runtime_metadata["mesh_persistence"]["sha256"], digest)
                self.assertEqual(restored.problem.runtime_metadata["mesh_workflow"],
                                 loaded.problem.runtime_metadata["mesh_workflow"])
                for text in (render_loaded_problem_as_script(loaded),
                             render_scene_document_as_script(scene, _source_root=root)):
                    self.assertEqual(text.count("study.mesh.load("), 1)
                    self.assertNotIn("study.domain_mesh(", text)
                    self.assertEqual(text.count("study.build_mesh()"), int(build_after_load))
                    if build_after_load:
                        self.assertLess(text.index("study.mesh.load("), text.index("study.build_mesh()"))
                    script.write_text(text, encoding="utf-8")
                    replay = fm.load_problem_from_script(script, lightweight_assets=True)
                    self.assertEqual(replay.problem.runtime_metadata["mesh_persistence"]["sha256"], digest)

    @patch.dict(os.environ, FULLMAG_FEM_MESH_CACHE_DIR="")
    def test_shell_archive_requires_applied_operations_and_native_origin(self):
        from fullmag.meshing.persistence import load_mesh_artifact, save_mesh_artifact

        with TemporaryDirectory() as root:
            study, _ = self._study()
            path = self._save_small_shell(study, root)
            original = load_mesh_artifact(path)
            for mismatch in ("origin", "splits", "status"):
                with self.subTest(mismatch=mismatch):
                    report = deepcopy(original.build_report)
                    provenance = {"origin": "gmsh_import" if mismatch == "origin" else "generated"}
                    if mismatch == "splits":
                        report["operation_statuses"][-1]["details"]["splits"] = 9
                    if mismatch == "status":
                        report["operation_statuses"][-1]["status"] = "skipped"
                    save_mesh_artifact(
                        path, mesh=original.mesh, mesh_name=original.mesh_name, provenance=provenance,
                        authoring_document=original.authoring_document, region_markers=original.region_markers,
                        boundary_map=original.boundary_map, build_report=report,
                    )
                    study, _ = self._study()
                    with self.assertRaisesRegex(ValueError, "woodpile_shell"):
                        study.mesh.load(path, expected_sha256=sha256(path.read_bytes()).hexdigest())

    def test_control_room_build_reconstructs_ordered_operations_on_stable_owner(self):
        from fullmag.meshing.geometry_mesh_build import build_geometry_only_mesh

        owner = "woodpile-ni"
        geometry = self.body.to_ir()
        geometry["name"] = owner
        self.ops.append(dict(kind="refine_region", params=dict(
            bounds=[[-1e-6, -1e-6, -1e-6], [1e-6, 1e-6, 1e-6]], splits=1,
        )))
        policy = dict(
            self.item, geometry=owner, geometry_name=owner, hmax="1.15e-7", hmin="",
            maximum_element_size="1.15e-7", minimum_element_size="2e-8", growth_rate="",
            curvature_factor="", mode="custom", build_requested=False,
        )
        options = dict(
            per_geometry=[policy], domain_mesh_mode="generated_shared_domain_mesh",
            size_factor=1., size_from_curvature=0, narrow_regions=0,
            smoothing_steps=1, optimize_iterations=1, adaptive_enabled=False,
            adaptive_theta=0.3, adaptive_policy="auto", adaptive_max_passes=2,
        )
        payload = dict(
            geometries=[geometry], geometry_object_ids={owner: owner}, declared_universe=self.universe,
            order=1, geometry_order="quadratic", hmax=115e-9, mesh_options=options,
        )
        with patch("fullmag.meshing._curved_workflow.build_shell", side_effect=RuntimeError("at CAD")) as build:
            with self.assertRaisesRegex(RuntimeError, "at CAD"):
                build_geometry_only_mesh(payload)
            body, recipe, _ = build.call_args.args
            self.assertEqual(body.geometry_name, owner)
            self.assertEqual((recipe.hmax, recipe.hmin), (115e-9, 20e-9))
            self.assertEqual([r["splits"] for r in recipe.refinements], [4, 1])
            for name in (owner, "Ni 30 nm"):
                policy["object_name"] = name
                if name != owner:
                    options["object_name_aliases"] = {name: owner}
                with self.assertRaisesRegex(RuntimeError, "at CAD"):
                    build_geometry_only_mesh(payload)
                self.assertEqual(build.call_args.args[1], recipe)
            options["size_from_curvature"] = 20
            with self.assertRaisesRegex(ValueError, "size_from_curvature"):
                build_geometry_only_mesh(payload)
            self.assertEqual(build.call_count, 3)

    def test_shell_display_metadata_cannot_change_target(self):
        from fullmag.meshing._curved_workflow import geometry_build_workflow

        entry = dict(self.item, geometry="woodpile-ni", object_name="Ni 30 nm")
        for aliases in ({"Ni 30 nm": "another"}, ["woodpile-ni"], {"other": "woodpile-ni"}):
            with self.subTest(aliases=aliases), self.assertRaisesRegex(ValueError, "object_name"):
                geometry_build_workflow(dict(per_geometry=[entry], object_name_aliases=aliases))

    def test_refuses_linear_geometry_before_entering_gmsh(self):
        with self.assertRaisesRegex(ValueError, "quadratic"):
            self.build(order="linear")

    def test_refuses_mismatched_target_and_duplicated_metadata(self):
        self.workflow["operations"][1]["object_id"] = "another"
        with self.assertRaisesRegex(ValueError, "object_id|inconsistent"):
            self.build()
        self.workflow["operations"][1]["object_id"] = "woodpile-ni"
        self.ops[1]["params"]["splits"] = 1
        with self.assertRaisesRegex(ValueError, "inconsistent"):
            self.build()

    def test_rejects_mixed_operations_and_unsupported_options(self):
        self.item["curvature_factor"] = 0.4
        with self.assertRaisesRegex(ValueError, "curvature_factor"):
            self.build()
        del self.item["curvature_factor"]
        self.ops.append(dict(kind="smooth", params={}))
        self.workflow["operations"].append(dict(self.ops[-1], geometry="Ni", object_id="woodpile-ni"))
        with self.assertRaisesRegex(ValueError, "smooth"):
            self.build()

    def test_rejects_incompatible_sources(self):
        self.workflow["domain_mesh_mode"] = "explicit_shared_domain_mesh"
        with self.assertRaisesRegex(ValueError, "generated_shared_domain_mesh"):
            self.build()

    def test_rejects_ambiguous_size_and_airbox(self):
        self.item["maximum_element_size"] *= 2
        with self.assertRaisesRegex(ValueError, "maximum_element_size"):
            self.build()
        self.item["maximum_element_size"] = self.item["hmax"]
        self.universe["airbox_hmin"] = 50e-9
        with self.assertRaisesRegex(ValueError, "airbox_hmin"):
            self.build()

    @unittest.skipUnless(importlib.util.find_spec("gmsh"), "Gmsh runtime required")
    def test_live_build_keeps_air_and_reports_the_final_mesh(self):
        mesh, markers, report = self.build()
        self.assertIsNotNone(mesh.quadratic_geometry)
        self.assertEqual(markers, [{"geometry_name": "Ni", "marker": 1}])
        self.assertEqual(set(mesh.element_markers), {0, 1})
        self.assertFalse(report.degraded)
        applied = [row for row in report.operation_statuses if row.kind in {"woodpile_shell", "refine_region"}]
        self.assertEqual([row.kind for row in applied], ["woodpile_shell", "refine_region"])
        self.assertTrue(all(row.status == "applied" and row.scope == "Ni" for row in applied))
        self.assertEqual(applied[1].details["splits"], 4)
        self.assertEqual(applied[1].details["cells_after"], mesh.n_elements)
        self.assertGreater(applied[1].details["min_relative_det_j"], 0.10)
        self.assertTrue(report.magnetic_submesh_signatures)

class TestRefinementExample(unittest.TestCase):
    def tearDown(self):
        fm.reset()

    def test_build_after_load_does_not_change_the_imported_mesh(self):
        from fullmag import world
        from fullmag.meshing.persistence import MeshArtifact, mesh_authoring_fingerprint

        fm.reset()
        study = fm.study("imported")
        study.engine("fem")
        study.geometry(fm.Box(1., 1., 1.), name="film").mesh(maximum_element_size=0.1)
        doc = world._current_mesh_authoring_document()
        active = MeshArtifact(
            mesh=None, mesh_name="test", authoring_document=doc,
            authoring_fingerprint=mesh_authoring_fingerprint(doc), topology_fingerprint="",
            region_markers=[], object_region_markers=[], boundary_map={},
        )
        with patch("fullmag.meshing.persistence.load_mesh_artifact", return_value=active):
            study.mesh.load("film.fullmag-mesh")
        study.build_mesh()
        self.assertIs(world._state._active_mesh_artifact, active)

    def test_shell_and_interchange_import_cannot_be_combined(self):
        study = fm.study("conflict")
        study.engine("fem")
        body = study.geometry(Difference(_stack(30), _stack(0), name="Ni"), name="Ni")
        body.mesh.woodpile_shell(
            cap_start=720e-9, cap_maximum_element_size=85e-9, transition_distance=150e-9,
            grading_half_size=(955e-9, 955e-9, 555e-9), interface_tolerance=10e-9,
        )
        with self.assertRaisesRegex(ValueError, "woodpile_shell"):
            study.mesh.import_("not-read.mphtxt")

    def test_changed_budget_invalidates_a_generated_mesh_before_another_build(self):
        from fullmag import world
        from fullmag.meshing.persistence import MeshArtifact, mesh_authoring_fingerprint

        study = fm.study("repeat")
        study.engine("fem")
        study.fem_geometry_order("quadratic")
        study.universe(mode="manual", size=(5e-6,) * 3)
        study.universe.mesh(maximum_element_size=1e-6, maximum_element_growth_rate=1.95)
        body = study.geometry(Difference(_stack(30), _stack(0), name="Ni"), name="Ni")
        body.mesh(maximum_element_size=115e-9, minimum_element_size=20e-9)
        body.mesh.woodpile_shell(
            cap_start=720e-9, cap_maximum_element_size=85e-9, transition_distance=150e-9,
            grading_half_size=(955e-9, 955e-9, 555e-9), interface_tolerance=10e-9,
        )
        with patch.object(world, "build_geometry_assets_for_request", return_value=None) as build:
            study.build_mesh()
            doc = world._current_mesh_authoring_document()
            world._state._active_mesh_artifact = MeshArtifact(
                mesh=None, mesh_name="test", authoring_document=doc,
                authoring_fingerprint=mesh_authoring_fingerprint(doc), topology_fingerprint="",
                region_markers=[], object_region_markers=[], boundary_map={}, provenance={"origin": "generated"},
            )
            study.build_mesh()
            self.assertEqual(build.call_count, 1)
            body.mesh.refine_region(splits=4, outside_xy=720e-9)
            study.build_mesh()
            self.assertEqual(build.call_count, 2)

    def test_self_contained_levels_reach_build_with_their_own_budgets(self):
        class BeforeCad(Exception):
            pass

        path = Path(__file__).resolve().parents[3] / "examples/fem_woodpile_ni28_refinement.py"
        script = path.read_text(encoding="utf-8")
        with patch.dict(os.environ, FULLMAG_FEM_MESH_CACHE_DIR=""), patch(
            "fullmag.meshing._curved_workflow.build_shell", side_effect=BeforeCad
        ) as build:
            for level, budgets in enumerate([[], [6500], [14500], [14500, 1000]]):
                source = script.replace("LEVEL = 0\n", f"LEVEL = {level}\n")
                with self.subTest(level=level), self.assertRaises(BeforeCad):
                    exec(compile(source, str(path), "exec"), {})
                shape, recipe, air = build.call_args.args
                self.assertEqual(shape.geometry_name, "Ni")
                self.assertEqual([r["splits"] for r in recipe.refinements], budgets)
                self.assertEqual((recipe.hmin, recipe.hmax), (25e-9, 136e-9))
                self.assertEqual((air.maximum_element_size, air.grading_ratio), (18e-6, 1.95))
                if level == 3:
                    self.assertIn("bounds", recipe.refinements[-1])
            self.assertEqual(build.call_count, 4)
