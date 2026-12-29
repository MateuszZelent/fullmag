"""Candidate-only OCC refinement. No solver or CAD perturbation is allowed."""

import importlib.util
import unittest
from types import SimpleNamespace
from unittest.mock import patch

import numpy as np

from fullmag.meshing import _gmsh_adaptive as adaptive
from fullmag.meshing._gmsh_cad_distance import measure_cad_deviation
from fullmag.meshing._gmsh_fields import MeshOptionsApplicationReport, _apply_mesh_options
from fullmag.meshing._gmsh_types import AirboxOptions, MeshOptions
from fullmag.meshing._gmsh_occ import generate_shared_domain_mesh_via_occ
from fullmag.meshing._gmsh_quadratic import apply_occ_geometry
from fullmag.meshing._quadratic_mesh import QuadraticJacobianError
from fullmag.model.geometry import Cylinder

from test_gmsh_quadratic import FakeGmsh, linear_mesh


class _Model(FakeGmsh):
    def __init__(self):
        super().__init__()
        self.options.update({"Mesh.MeshSizeMin": 0.0, "Mesh.MeshSizeMax": 1.0,
                             "Mesh.MeshSizeFactor": 1.0, "Geometry.Tolerance": 1e-8})
        self.fields = {}
        self.field = SimpleNamespace(
            add=self._add,
            setNumber=lambda tag, key, value: self.fields[tag].update({key: value}),
            setNumbers=lambda tag, key, values: self.fields[tag].update({key: list(values)}),
            setAsBackgroundMesh=lambda tag: setattr(self, "background", tag),
        )
        self.clears = 0
        self.keep_bad = self.lose_group = False
        self.good = self.points[self.edge_tags[0, 1]].copy()
        self.points[self.edge_tags[0, 1]][0] = -0.5  # Fixed exterior edge, inverted corner.

    def setOrder(self, order):
        assert order == 2
        self.order = 2

    def _add(self, kind):
        tag = len(self.fields) + 100
        self.fields[tag] = {"kind": kind}
        return tag

    def getEntities(self, dim=-1):
        if dim == 3:
            return super().getEntities(3)
        return [(1, 11), (2, 1), *super().getEntities(3)]

    def getPhysicalGroups(self):
        return [(3, 50)] if self.lose_group and self.clears else [(3, 50), (3, 71)]

    def getPhysicalName(self, dim, tag):
        return "air" if tag == 71 else "magnet"

    def getEntitiesForPhysicalGroup(self, dim, tag):
        return [tag]

    def getElementTypes(self, dim, tag):
        return [1 if dim == 1 else 2 if dim == 2 else 4]

    def clear(self):
        self.clears += 1
        self.order = 1
        if not self.keep_bad:
            self.points[self.edge_tags[0, 1]] = self.good.copy()


def _generate(gmsh, read=linear_mesh, order="auto"):
    return adaptive.generate_certified_occ_mesh(
        gmsh, read, geometry_order=order, scale_to_m=1e-6,
        sizing=MeshOptionsApplicationReport(
            algorithm_3d_effective=1, background_field=84, minimum_field=83,
        ),
    )


class AdaptiveTests(unittest.TestCase):
    def test_repair_uses_post_projection_cells_and_preserves_background_and_materials(self):
        gmsh = _Model()
        attempts = []

        def extract():
            attempts.append(gmsh.order)
            return linear_mesh()

        with patch.object(adaptive, "measure_cad_deviation", return_value=()) as measure:
            accepted = _generate(gmsh, extract)
        self.assertEqual(attempts, [1, 1])
        self.assertEqual(gmsh.clears, 1)
        self.assertEqual(measure.call_count, 1)
        self.assertTrue(accepted.quadratic_geometry.validate(
            accepted.nodes, accepted.elements, accepted.element_markers,
        ).positive.all())
        np.testing.assert_array_equal(accepted.element_markers, [50, 0])
        np.testing.assert_array_equal(accepted.boundary_markers, [10, 4])
        top = gmsh.fields[gmsh.background]
        self.assertEqual(top["kind"], "Max")
        self.assertIn(83, top["FieldsList"])
        upper = gmsh.fields[next(tag for tag in top["FieldsList"] if tag != 83)]
        self.assertEqual(upper["kind"], "Min")
        self.assertIn(84, upper["FieldsList"])
        balls = [v for v in gmsh.fields.values() if v["kind"] == "Ball"]
        self.assertGreater(len(balls), 0)
        self.assertAlmostEqual(balls[0]["VIn"], 0.5)  # OCC coordinates, not metres.
        self.assertGreater(balls[0]["Radius"], 1.0)

    def test_build_statistics_use_only_the_final_samples_and_final_domain_markers(self):
        from dataclasses import replace
        from pathlib import Path
        from tempfile import TemporaryDirectory
        from fullmag.meshing._gmsh_cad_distance import CadDeviation
        from fullmag.meshing.persistence import (
            _deserialize_mesh, _serialize_mesh, mesh_data_from_ir,
        )
        from fullmag.meshing.remesh_cli import _mesh_result_payload

        gmsh = _Model()
        samples = (CadDeviation(1, 21, 100, 1e-10, 6), CadDeviation(2, 35, 101, 2e-10, 12))
        with patch.object(adaptive, "measure_cad_deviation", return_value=samples) as measure:
            accepted = _generate(gmsh)
        self.assertEqual(measure.call_count, 1)
        mesh = replace(accepted, element_markers=np.asarray([7, 0]))
        stats = mesh.statistics_ir("domain")
        report = stats["geometry_diagnostics"]
        self.assertEqual(report["resolved_order"], 2)
        self.assertEqual(report["attempt_count"], 2)
        self.assertEqual(report["schema_version"], "mesh_geometry_diagnostics.v1")
        self.assertEqual(report["curve"]["samples"], 6)
        self.assertEqual(report["surface"]["samples"], 12)
        self.assertEqual(report["surface"]["maximum_m"], 2e-10)
        self.assertAlmostEqual(report["resolution_m"], 1e-14, delta=1e-25)
        self.assertAlmostEqual(report["curve"]["upper_estimate_m"], 1e-10 + 1e-14, delta=1e-24)
        self.assertAlmostEqual(report["surface"]["upper_estimate_m"], 2e-10 + 1e-14, delta=1e-24)
        self.assertEqual({s["marker"]: s["element_count"] for s in stats["scopes"]
                          if s["marker"] is not None}, {7: 1, 0: 1})
        self.assertTrue(all(not isinstance(v, (list, np.ndarray)) for v in report.values()))
        quality = mesh.quadratic_geometry.quality(mesh.nodes, mesh.elements)
        corners = mesh.nodes[mesh.elements]
        affine = np.linalg.det(corners[:, 1:] - corners[:, :1])
        safe = quality.lower_bound - quality.roundoff_margin
        self.assertGreater(report["min_det_j_m3"], 0.)
        self.assertAlmostEqual(report["min_det_j_m3"] / np.min(affine * safe), 1., places=13)
        self.assertAlmostEqual(report["min_relative_det_j"], np.min(safe), places=14)
        # Reclassification preserves sampling. A transformed curve does not.
        scaled = replace(mesh, nodes=mesh.nodes * 2,
                         quadratic_geometry=mesh.quadratic_geometry.transformed(scale=2))
        transformed = scaled.statistics_ir("other")["geometry_diagnostics"]
        self.assertNotIn("surface", transformed)
        self.assertNotIn("attempt_count", transformed)
        self.assertAlmostEqual(transformed["min_det_j_m3"] / report["min_det_j_m3"], 8.)
        ir = mesh.to_ir("domain")
        self.assertEqual(ir["mesh_statistics"]["geometry_diagnostics"], report)
        for restored in [mesh_data_from_ir(ir), _deserialize_mesh(_serialize_mesh(mesh))]:
            self.assertEqual(restored.statistics_ir("domain")["geometry_diagnostics"], report)
        with TemporaryDirectory() as directory:
            for ext in (".npz", ".json"):
                path = Path(directory) / ("mesh" + ext)
                mesh.save(path)
                restored = type(mesh).load(path)
                self.assertEqual(restored.statistics_ir("domain")["geometry_diagnostics"], report)
            payload = _mesh_result_payload(
                mesh, mesh_name="domain", generation_mode="shared_domain_manual_remesh",
                mesh_provenance={"shared_domain_build_report": {"build_mode": "manual"}},
                topology_artifact_dir=directory, size_field_stats=None,
                region_markers=[{"marker": 7, "geometry_name": "body"}],
            )
            self.assertEqual(payload["mesh_statistics"]["geometry_diagnostics"], report)

    def test_linear_build_and_unmeasured_import_never_invent_cad_samples(self):
        gmsh = _Model()
        mesh = _generate(gmsh, order="linear")
        linear = mesh.statistics_ir("body")["geometry_diagnostics"]
        self.assertEqual((linear["resolved_order"], linear["attempt_count"]), (1, 1))
        self.assertGreater(linear["min_det_j_m3"], 0.)
        self.assertNotIn("surface", linear)
        imported = apply_occ_geometry(FakeGmsh(), linear_mesh(), geometry_order="quadratic",
                                      scale_to_m=1e-6)
        report = imported.statistics_ir("imported")["geometry_diagnostics"]
        self.assertEqual(report["resolved_order"], 2)
        self.assertNotIn("attempt_count", report)
        self.assertNotIn("curve", report)

    def test_real_background_composition_exposes_its_lower_branch_for_retries(self):
        gmsh = _Model()
        report = _apply_mesh_options(
            gmsh, 1.0, 1, MeshOptions(),
            preexisting_field_ids=[80, 81], preexisting_lower_bound_field_ids=[83, 84],
        )
        self.assertEqual(report.background_field, gmsh.background)
        self.assertEqual(gmsh.fields[report.minimum_field]["FieldsList"], [83, 84])
        self.assertEqual(gmsh.fields[report.minimum_field]["kind"], "Max")
        self.assertIn(report.minimum_field, gmsh.fields[gmsh.background]["FieldsList"])

    def test_size_factor_and_anisotropic_import_are_applied_in_source_coordinates(self):
        gmsh = _Model()
        gmsh.options["Mesh.MeshSizeFactor"] = 2.
        scale = np.array([3e-9, 2e-6, 1e-8])
        _, patches, _ = adaptive._patches(
            gmsh, linear_mesh(scale), np.array([0]), scale,
        )
        center, radius, target = patches[0]
        np.testing.assert_allclose(center, [0.25, 0.25, 0.25])
        self.assertAlmostEqual(radius, np.sqrt(2.))
        self.assertAlmostEqual(target, np.sqrt(2.) / 4.)

    def test_no_retry_for_unrelated_failures_linear_or_affine(self):
        gmsh = _Model()
        original = linear_mesh()
        linear = _generate(gmsh, lambda: original, "linear")
        gmsh.kinds.clear()
        affine = _generate(gmsh, lambda: original)
        for mesh in (linear, affine):
            self.assertIs(mesh.nodes, original.nodes)
            self.assertIs(mesh.cell_nodes, original.cell_nodes)
            self.assertIsNone(mesh.quadratic_geometry)
            self.assertEqual(mesh.occ_build.attempt_count, 1)
        self.assertIsNone(original.occ_build)
        gmsh.kinds[(2, 1)] = "Cylinder"
        gmsh.tri6[0, 0] = 9999
        with self.assertRaisesRegex(ValueError, "node tags"):
            _generate(gmsh)
        self.assertEqual(gmsh.clears, 0)

    def test_blocked_size_missing_group_and_repeated_failure_are_diagnostic(self):
        for case, reason in (("minimum", "MeshSizeMin"), ("group", "CAD ownership"),
                             ("repeat", "no progress")):
            with self.subTest(case=case):
                gmsh = _Model()
                if case == "minimum":
                    gmsh.options["Mesh.MeshSizeMin"] = 1.0
                gmsh.lose_group = case == "group"
                gmsh.keep_bad = case == "repeat"
                with self.assertRaisesRegex(ValueError, reason) as ctx:
                    _generate(gmsh)
                self.assertIn("marker", str(ctx.exception))
                self.assertLessEqual(gmsh.clears, 1)

    def test_limits_are_enforced_before_another_elevation(self):
        with patch.object(adaptive, "_MAX_RETRIES", 0):
            with self.assertRaisesRegex(ValueError, "retry limit.*marker"):
                _generate(_Model())
        with patch.object(adaptive, "_MAX_PATCHES", 0):
            with self.assertRaisesRegex(ValueError, "local fields.*marker"):
                _generate(_Model())
        with patch.object(adaptive, "_cell_cap", return_value=1):
            with self.assertRaisesRegex(ValueError, "cell budget.*marker"):
                _generate(_Model())

    @unittest.skipUnless(importlib.util.find_spec("gmsh"), "Gmsh is optional")
    def test_real_occ_retries_on_same_fragments_and_rebuilds_air_interface(self):
        from test_cad_entities import rule

        original = adaptive.apply_occ_geometry
        attempts = []

        def fail_first(api, mesh, **kwargs):
            result = original(api, mesh, **kwargs)
            attempts.append((mesh.n_elements, tuple(api.model.getEntities(3))))
            if len(attempts) == 1:
                idx = np.flatnonzero(mesh.element_markers == 1)[:1]
                self.assertEqual(len(idx), 1)
                raise QuadraticJacobianError("marker 1 forced retry", idx)
            return result

        selected = dict(kind="CadSelection", owner="magnet", rule_id="edge",
                        params=dict(Shape=rule()["target"], SizeMin=5e-9, Transition=12e-9))
        options = MeshOptions(size_fields=[selected])
        with patch.object(adaptive, "apply_occ_geometry", side_effect=fail_first):
            result = generate_shared_domain_mesh_via_occ(
                [Cylinder(radius=20e-9, height=40e-9, name="magnet")],
                hmax=6e-9, geometry_order="quadratic", options=options,
                cad_object_ids={"magnet": "magnet"}, cad_materials={"magnet": "Ni"},
                airbox=AirboxOptions(size=(120e-9,)*3, center=(0.,)*3,
                                     maximum_element_size=15e-9),
            )
        self.assertGreaterEqual(len(attempts), 2)
        self.assertEqual(attempts[0][1], attempts[-1][1])
        self.assertIn("magnet", result.component_volume_tags)  # Final CAD owner.
        self.assertIn(10, result.mesh.boundary_markers)
        hits = options.size_fields[0]["_cad_hits"]
        self.assertTrue(hits)
        self.assertEqual(len(hits), len({hit["hit_id"] for hit in hits}))
        self.assertTrue(all("measurement" in hit for hit in hits))
        mesh = result.mesh
        self.assertGreaterEqual(len(np.unique(mesh.element_markers)), 2)
        report = mesh.statistics_ir("domain")["geometry_diagnostics"]
        self.assertEqual(report["attempt_count"], len(attempts))
        self.assertEqual(report["resolved_order"], 2)
        self.assertGreater(report["surface"]["samples"], 0)
        self.assertGreater(report["min_det_j_m3"], 0.)
        self.assertTrue(mesh.quadratic_geometry.validate(
            mesh.nodes, mesh.elements, mesh.element_markers,
        ).positive.all())


class DistanceTests(unittest.TestCase):
    def setUp(self):
        model = FakeGmsh()
        self.mesh = apply_occ_geometry(
            model, linear_mesh(), geometry_order="quadratic", scale_to_m=1e-6,
        )
        self.model = model
        model.getBoundary = lambda entities, **kw: [(entities[0][0]-1, 21)]
        model.getElementsByType = lambda kind, tag: (
            [101], [29, 11, 101] if kind == 8 else [29, 11, 73, 101, 102, 103]
        )
        model.isInside = lambda dim, tag, uv, parametric: len(uv)//dim if parametric else 0
        model.options["Geometry.Tolerance"] = 1e-8

        def project(dim, tag, xyz):
            p = np.asarray(xyz).reshape(-1, 3).copy()
            if dim == 1:  # Arc centered at (0.5, 2.475), radius 2.525.
                v = p[:, :2] - [0.5, 2.475]
                p[:, :2] = [0.5, 2.475] + v * (2.525 / np.linalg.norm(v, axis=1))[:, None]
                params = np.arctan2(v[:, 1], v[:, 0])
            else:  # xz plane, displaced interior of the quadratic triangle.
                p[:, 1] = 0.0
                params = p[:, [0, 2]].ravel()
            return p.ravel(), params
        model.getClosestPoint = project

    def test_interpolation_between_exact_arc_nodes_and_face_gap_are_in_si(self):
        reports = measure_cad_deviation(self.model, self.mesh, scale_to_m=1e-6)
        results = {r.dimension: r for r in reports}
        gap = abs(np.hypot(0.25, 2.5125) - 2.525)
        self.assertAlmostEqual(results[1].maximum_m / 1e-6, gap, places=13)
        self.assertAlmostEqual(results[2].maximum_m / 1e-6, 0.025, places=13)
        self.assertEqual(results[2].entity, 21)
        with self.assertRaisesRegex(ValueError, "exceeds.*m"):
            measure_cad_deviation(self.model, self.mesh, scale_to_m=1e-6, tolerance_m=1e-8)

    def test_invalid_projection_or_trim_is_never_zero_error(self):
        with self.assertRaisesRegex(ValueError, "resolution"):
            measure_cad_deviation(self.model, self.mesh, scale_to_m=1e-6, tolerance_m=1e-16)
        self.model.isInside = lambda *a, **k: 0
        with self.assertRaisesRegex(ValueError, "trim"):
            measure_cad_deviation(self.model, self.mesh, scale_to_m=1e-6)
        self.model.getClosestPoint = lambda *a: (np.array([np.nan]), np.array([]))
        with self.assertRaisesRegex(ValueError, "projection"):
            measure_cad_deviation(self.model, self.mesh, scale_to_m=1e-6)
