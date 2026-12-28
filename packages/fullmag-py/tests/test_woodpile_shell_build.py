"""The shared-domain builder must apply the *authored* shell operations once."""

from __future__ import annotations

import importlib.util
import math
import os
import unittest
from copy import deepcopy
from pathlib import Path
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
