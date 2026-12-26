"""Source inspection and FEM handoff for dimensionless STL coordinates."""
import json
from pathlib import Path
import struct
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import numpy as np

import fullmag as fm
from fullmag.meshing._size_field_plan import _build_field_stack
from test_stl_shell_domains import (
    _HAS_GMSH, _HAS_TRIMESH, _cube_triangles, _hollow_triangles, _write_ascii_stl,
)


class StlInspectionTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.path = Path(temp.name) / "shell.stl"

    def body(self, triangles, **params):
        _write_ascii_stl(self.path, triangles)
        return fm.ImportedGeometry(str(self.path), name="sample", **params)

    def test_scaled_bounds_exact_nesting_no_implicit_coating(self):
        shape = self.body(_hollow_triangles(), units="nm", scale=(1., 2., 3.))
        report = fm.mesh_diagnostics.inspect_stl(shape)
        self.assertEqual(report["shell_count"], 2)
        self.assertEqual(report["cavity_count"], 1)
        self.assertEqual([s["parent"] for s in report["shells"]], [None, 0])
        self.assertEqual([s["depth"] for s in report["shells"]], [0, 1])
        np.testing.assert_allclose(report["extent_m"], np.array([2., 4., 6.]) * 1e-9, atol=0)
        self.assertAlmostEqual(report["enclosed_material_volume_m3"] / 1e-27, 42.)
        self.assertFalse(report["cad_history"])
        json.dumps(report, allow_nan=False)
        outer = self.body(_cube_triangles((0., 0., 0.), (2., 2., 2.)), units="um")
        report = fm.mesh_diagnostics.inspect_stl(outer)
        self.assertEqual(report["cavity_count"], 0)
        self.assertAlmostEqual(report["enclosed_material_volume_m3"] / 1e-18, 8.)
        self.assertNotIn("shell_thickness", report)

    def test_bad_scale_and_invalid_source_are_rejected_without_repair(self):
        for scale in (True, [1., False, 2.], "111", [1., 2.], 0., 1e309):
            with self.subTest(scale=scale), self.assertRaises((TypeError, ValueError)):
                fm.ImportedGeometry(str(self.path), scale=scale)
        cube = _cube_triangles((0., 0., 0.), (2., 2., 2.))
        for triangles, reason in (
            (cube[:-1], "open"),
            (cube + [cube[0]], "duplicate"),
            (cube + _cube_triangles((1., 1., 1.), (3., 3., 3.)), "intersect"),
            (cube + _cube_triangles((2., 2., 2.), (3., 3., 3.)), "touch"),
        ):
            with self.subTest(reason=reason), self.assertRaisesRegex(ValueError, reason):
                fm.mesh_diagnostics.inspect_stl(self.body(triangles, units="um"))

    def test_stl_has_manual_zones_but_no_cad_crossing_history(self):
        shape = self.body(_hollow_triangles(), units="um")
        rule = {"id":"manual", "name":"Contact", "enabled":True, "frame":"world",
                "hmax":2e-7, "transition":0., "target":{"kind":"box",
                "center":[1e-6, 1e-6, 1e-6], "size":[2e-6]*3}}
        with fm.execution_context():
            study = fm.study("import")
            study.engine("fem")
            obj = study.geometry(shape, name="sample")
            obj.mesh.local_rule(**rule)
            self.assertEqual(obj._mesh_spec.size_fields, [{"kind": "LocalRule", "params": rule}])
            with self.assertRaisesRegex(ValueError, "parametric woodpile"):
                obj.mesh.local_rule(id="cross", name="Joint", hmax=1e-7,
                                    target={"kind": "crossing", "hit_id": "L0:R1/L1:R1"})
        def stack():
            return _build_field_stack([shape], default_hmax=4e-7, per_geometry=[{
                "geometry":"sample", "size_fields":[{"kind":"LocalRule", "params":rule}],
            }])
        zone, = [f for f in stack() if f.get("rule_id") == "manual"]
        self.assertEqual(zone["params"]["VIn"], 2e-7)
        self.assertEqual(zone["params"]["XMin"], 0.)
        rule["target"] = {"kind": "crossing", "hit_id": "L0:R1/L1:R1"}
        with self.assertRaisesRegex(ValueError, "parametric woodpile"):
            stack()

    def test_binary_nanoscale_source_keeps_duplicate_faces_until_build_preflight(self):
        from fullmag.meshing import asset_pipeline, surface_assets

        def encoded(triangles):
            return bytes(80) + struct.pack("<I", len(triangles)) + b"".join(
                struct.pack("<12fH", 0., 0., 0., *face.ravel(), 0) for face in triangles
            )

        def construct(*, vertices, faces, process):
            self.assertFalse(process)
            self.assertEqual(len(vertices), 16)
            return SimpleNamespace(vertices=vertices, faces=faces, triangles=vertices[faces],
                                   bounds=[vertices.min(axis=0), vertices.max(axis=0)], is_watertight=False)

        triangles = _hollow_triangles()
        self.path.write_bytes(encoded(triangles))
        shape = fm.ImportedGeometry(str(self.path), units="nm", name="shell")
        self.assertEqual(fm.mesh_diagnostics.inspect_stl(shape)["shell_count"], 2)
        self.path.write_bytes(encoded(triangles + [triangles[0]]))
        importer = SimpleNamespace(Trimesh=construct)
        with patch.object(surface_assets, "_import_trimesh", return_value=importer):
            bounds = surface_assets.load_surface_asset(self.path)
            self.assertEqual(bounds.bounds_max, (2., 2., 2.))
        surface = surface_assets._geometry_to_trimesh(shape, importer)
        self.assertEqual(len(surface.faces), len(triangles) + 1)
        np.testing.assert_allclose(np.max(surface.vertices, axis=0), [2e-9] * 3, atol=0)
        with patch.object(asset_pipeline, "_import_trimesh", return_value=importer):
            with self.assertRaisesRegex(ValueError, "duplicate"):
                asset_pipeline.realize_fem_domain_mesh_asset_from_components_with_report(
                    [shape], fm.FEM(order=1, hmax=4e-10),
                    study_universe={"mode": "manual", "size": [6e-9] * 3,
                                    "center": [1e-9] * 3, "airbox_hmax": 1.6e-9},
                )

    @unittest.skipUnless(_HAS_GMSH and _HAS_TRIMESH, "Gmsh and trimesh required")
    def test_imported_preflight_and_manual_zone_reach_shared_build_report(self):
        from fullmag.meshing.asset_pipeline import realize_fem_domain_mesh_asset_from_components_with_report
        shape = self.body(_hollow_triangles(), units="um")
        rule = {"id":"manual", "name":"Wall sample", "enabled":True, "frame":"world",
                "hmax":2e-7, "transition":0., "target":{"kind":"box",
                "center":[.25e-6, 1e-6, 1e-6], "size":[.5e-6, 2e-6, 2e-6]}}
        def build():
            return realize_fem_domain_mesh_asset_from_components_with_report(
                [shape], fm.FEM(order=1, hmax=4e-7), geometry_object_ids={"sample":"solid-id"},
                study_universe={"mode":"manual", "size":[6e-6]*3, "center":[1e-6]*3, "airbox_hmax":1.6e-6},
                mesh_workflow={"per_geometry":[{"geometry":"sample","object_id":"solid-id",
                    "size_fields":[{"kind":"LocalRule", "params":rule}]}]},
            )
        _, _, report = build()
        stl, = [s for s in report.operation_statuses if s.kind == "stl_shells"]
        self.assertEqual(stl.scope, "solid-id")
        self.assertEqual(stl.details["cavity_count"], 1)
        field, = [f for f in report.size_fields_realized if f.get("rule_id") == "manual"]
        self.assertEqual(field["status"], "applied")
        self.assertGreater(field["measurement"]["magnetic_count"], 0)
        triangles = _hollow_triangles()
        _write_ascii_stl(self.path, triangles + [triangles[0]])
        with self.assertRaisesRegex(ValueError, "duplicate"):
            build()
