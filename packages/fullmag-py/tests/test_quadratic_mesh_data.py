"""Preservation of coordinate order in the canonical FEM mesh transport."""

from dataclasses import replace
import json
from pathlib import Path
import tempfile
import unittest

import numpy as np

from fullmag.meshing._gmsh_types import MeshData
from fullmag.meshing._quadratic_mesh import QuadraticGeometry


def unit_tet(*, quadratic=False):
    return MeshData.from_legacy_tet4(
        nodes=[[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1]],
        elements=[[0, 1, 2, 3]], element_markers=[13],
        boundary_faces=[[2, 1, 0], [1, 2, 3], [0, 1, 3], [0, 3, 2]],
        boundary_markers=[2, 3, 4, 5],
        **({"quadratic_geometry": geometry()} if quadratic else {}),
    )


def geometry(x=0.625):
    return QuadraticGeometry(
        [[0, 1], [0, 2], [0, 3], [1, 2], [1, 3], [2, 3]],
        [[x, 0, 0], [0, .5, 0], [0, 0, .5], [.5, .5, 0], [.5, 0, .5], [0, .5, .5]],
    )


class TestQuadraticMeshData(unittest.TestCase):
    def test_ir_keeps_field_nodes_separate_and_linear_output_unchanged(self):
        flat = unit_tet()
        raised = unit_tet(quadratic=True)
        self.assertIsNone(flat.quadratic_geometry)
        base = flat.to_ir("tet")
        self.assertNotIn("quadratic_geometry", base)
        ir = raised.to_ir("tet")
        records = ir.pop("quadratic_geometry")
        self.assertNotIn("geometry_diagnostics", base["mesh_statistics"])
        geometry_report = ir["mesh_statistics"].pop("geometry_diagnostics")
        self.assertEqual(geometry_report["resolved_order"], 2)
        self.assertAlmostEqual(geometry_report["min_det_j_m3"], 0.5, places=12)
        self.assertEqual(ir, base)
        self.assertEqual(records["edges"][1], [0, 2])
        self.assertEqual(records["points_m"][0], [0.625, 0.0, 0.0])
        copy = QuadraticGeometry.from_ir(records)
        self.assertEqual(copy.to_ir(), records)
        for malformed in [[], {}, {**records, "extra": True}, {"edges": records["edges"]}]:
            with self.assertRaises(ValueError):
                QuadraticGeometry.from_ir(malformed)

    def test_digest_binds_every_point(self):
        flat = unit_tet()
        raised = unit_tet(quadratic=True)
        moved = replace(raised, quadratic_geometry=geometry(0.624))
        for digest in (MeshData.topology_fingerprint_v2, MeshData.topology_fingerprint_v3):
            self.assertEqual(digest(raised), geometry().fingerprint(digest(flat)))
            self.assertNotEqual(digest(moved), digest(raised))

    def test_roundtrip_json_and_binary(self):
        with tempfile.TemporaryDirectory() as folder:
            for raised in (False, True):
                mesh = unit_tet(quadratic=raised)
                for ext in (".json", ".npz"):
                    path = Path(folder) / ("tet" + ext)
                    mesh.save(path)
                    result = MeshData.load(path)
                    self.assertEqual(result.to_ir("tet"), mesh.to_ir("tet"))
                    self.assertEqual(result.topology_fingerprint_v3(), mesh.topology_fingerprint_v3())
                    if ext == ".npz":
                        with np.load(path, allow_pickle=False) as data:
                            self.assertEqual("geometry_edges" in data.files, raised)
                            self.assertEqual("geometry_points_m" in data.files, raised)

    def test_incomplete_or_conflicting_npz_fails(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "tet.npz"
            unit_tet(quadratic=True).save(path)
            with np.load(path, allow_pickle=False) as data:
                arrays = dict(data)
            for missing in ("geometry_edges", "geometry_points_m"):
                np.savez(path, **{k: v for k, v in arrays.items() if k != missing})
                with self.assertRaisesRegex(ValueError, "geometry"):
                    MeshData.load(path)
            np.savez(path, **arrays, quadratic_geometry=np.array("conflict"))
            with self.assertRaisesRegex(ValueError, "geometry"):
                MeshData.load(path)

    def test_inverted_element_in_json_cannot_be_accepted(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "tet.json"
            unit_tet(quadratic=True).save(path)
            payload = json.loads(path.read_text())
            payload["quadratic_geometry"]["points_m"][0][0] = 0.8
            path.write_text(json.dumps(payload))
            with self.assertRaisesRegex(ValueError, "cell 0.*marker 13"):
                MeshData.load(path)

    def test_scale_moves_lagrange_points_in_the_same_units_as_vertices(self):
        from fullmag.meshing._gmsh_infra import _scale_mesh_nodes

        mesh = unit_tet(quadratic=True)
        scale = np.array([3, 5, 7])*1e-9
        scaled = _scale_mesh_nodes(mesh, scale)
        np.testing.assert_array_equal(scaled.quadratic_geometry.points_m,
                                      mesh.quadratic_geometry.points_m * scale)
        self.assertAlmostEqual(
            scaled.quadratic_geometry.quality(scaled.nodes, scaled.elements).volume_m3[0]
            / scale.prod(), 1/6, places=14
        )

    def test_extract_and_reattach_air_use_the_same_geometry(self):
        from fullmag.meshing.asset_pipeline import (
            _extract_frozen_magnetic_submesh,
            _magnetic_submesh_signatures,
            _merge_frozen_magnetic_submesh_with_air_mesh,
        )

        # The low-index vertex belongs to the air, forcing a change of numbering.
        v = np.array([[0, 0, -1.], [0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1]])
        air = MeshData.from_legacy_tet4(
            nodes=v[:4], elements=[[0, 1, 2, 3]], element_markers=[0],
            boundary_faces=[[2, 1, 3]], boundary_markers=[10],
        )
        corners = np.array([[0, 1, 2, 3], [1, 2, 3, 4]])
        edges = [[i,j] for i in range(5) for j in range(i+1, 5) if (i,j) != (0,4)]
        points = v[edges].mean(1)
        points[3, 2] = .125
        shared = MeshData.from_legacy_tet4(
            nodes=v, elements=corners, element_markers=[0, 13],
            boundary_faces=[[2, 3, 1]], boundary_markers=[10],
            facet_roles=["material_interface"],
            quadratic_geometry=QuadraticGeometry(edges, points),
        )
        regions = [{"geometry_name": "cap", "marker": 13}]
        frozen = _extract_frozen_magnetic_submesh(shared, regions, geometry_name="cap")
        np.testing.assert_array_equal(frozen.mesh.quadratic_geometry.edges, geometry().edges)
        np.testing.assert_array_equal(frozen.mesh.quadratic_geometry.points_m[0], [.5, 0, .125])
        rebuilt = _merge_frozen_magnetic_submesh_with_air_mesh(frozen, air)
        self.assertEqual(len(rebuilt.quadratic_geometry.edges), 9)
        q = rebuilt.quadratic_geometry.quality(rebuilt.nodes, rebuilt.elements)
        np.testing.assert_allclose(q.volume_m3, [0.875/6, 1.125/6])
        self.assertEqual(_magnetic_submesh_signatures(rebuilt, regions),
                         _magnetic_submesh_signatures(shared, regions))
        self.assertNotEqual(_magnetic_submesh_signatures(replace(rebuilt, quadratic_geometry=None),
                                                        regions),
                            _magnetic_submesh_signatures(rebuilt, regions))
        # A second source defining a different midpoint cannot override the frozen side.
        air_geo = QuadraticGeometry(edges[:3] + edges[3:5] + [edges[6]],
                                   v[edges[:3] + edges[3:5] + [edges[6]]].mean(1))
        with self.assertRaisesRegex(ValueError, "conflicting"):
            _merge_frozen_magnetic_submesh_with_air_mesh(
                frozen, replace(air, quadratic_geometry=air_geo),
            )

    def test_reject_unsupported_topology_instead_of_dropping_geometry(self):
        mesh = unit_tet(quadratic=True)
        with self.assertRaisesRegex(ValueError, "periodic"):
            replace(mesh, periodic_boundary_pairs=[{"pair_id": "periodic"}])
        with self.assertRaisesRegex(TypeError, "QuadraticGeometry"):
            replace(mesh, quadratic_geometry=geometry().to_ir())
