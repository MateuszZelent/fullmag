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
        # Topology stays unchanged, while volume and edge reports identify
        # their actual measure. This displacement only reparametrizes an edge.
        curved = ir.pop("mesh_statistics")
        linear = base.pop("mesh_statistics")
        self.assertEqual(ir, base)
        self.assertEqual(linear["global"]["volume"]["definition"],
                         "absolute_canonical_tetrahedral_decomposition")
        self.assertEqual(curved["global"]["volume"]["definition"],
                         "quadratic_tet10_jacobian_integral")
        self.assertAlmostEqual(curved["global"]["volume"]["total"],
                               linear["global"]["volume"]["total"], places=14)
        self.assertEqual(records["edges"][1], [0, 2])
        self.assertEqual(records["points_m"][0], [0.625, 0.0, 0.0])
        copy = QuadraticGeometry.from_ir(records)
        self.assertEqual(copy.to_ir(), records)
        for malformed in [[], {}, {**records, "extra": True}, {"edges": records["edges"]}]:
            with self.assertRaises(ValueError):
                QuadraticGeometry.from_ir(malformed)

    def test_relative_bounds_follow_the_final_markers_and_survive_reordering(self):
        base = unit_tet()
        # Independent translates with a different edge bow. For midpoint
        # x = 1/2 + d the affine-relative minimum is 1 - 4d before roundoff.
        offsets = np.array([[0., 0, 0], [3., 0, 0], [6., 0, 0]])
        maps = [geometry(v) for v in (.50, .625, .5625)]
        mesh = MeshData.from_legacy_tet4(
            nodes=np.vstack([base.nodes + off for off in offsets]),
            elements=[[4*i+j for j in range(4)] for i in range(3)],
            element_markers=[7, 0, 7],
            boundary_faces=np.vstack([base.boundary_faces + 4*i for i in range(3)]),
            boundary_markers=np.tile(base.boundary_markers, 3),
            quadratic_geometry=QuadraticGeometry(
                np.vstack([g.edges + 4*i for i, g in enumerate(maps)]),
                np.vstack([g.points_m + off for g, off in zip(maps, offsets)]),
            ),
        )

        def bounds(m):
            return m.statistics_ir("domain")["geometry_diagnostics"]["relative_det_j_by_marker"]

        report = bounds(mesh)
        self.assertEqual(set(report), {"0", "7"})
        self.assertEqual(report["7"]["element_count"], 2)
        for key, value in (("min", .75), ("p05", .7625), ("median", .875)):
            self.assertAlmostEqual(report["7"][key], value, places=11)
            self.assertAlmostEqual(report["0"][key], .5, places=11)
        # Transport and reclassification must not inherit stale marker summaries.
        report["7"]["min"] = -1.
        self.assertGreater(bounds(mesh)["7"]["min"], 0.)
        perm = [1, 2, 0]
        reordered = replace(mesh, cell_nodes=mesh.elements[perm].ravel(),
                            element_markers=mesh.element_markers[perm].copy())
        self.assertEqual(bounds(mesh), bounds(reordered))
        # Moving the curved cell changes the minimum even with unchanged counts.
        mesh.element_markers[:] = [0, 7, 7]
        self.assertAlmostEqual(bounds(mesh)["0"]["min"], 1., places=11)
        self.assertAlmostEqual(bounds(mesh)["7"]["min"], .5, places=11)
        mesh.element_markers[:] = [0, 7, 0]
        self.assertEqual(bounds(mesh)["0"], bounds(reordered)["7"])
        self.assertEqual(bounds(mesh)["7"], bounds(reordered)["0"])

    def test_quadratic_measures_and_exterior_incidence(self):
        # The two maps have det J = h^3 (1 + 0.8 eta) in physical
        # coordinates. The shared, explicitly labelled face is reversed.
        for h in (1., 1.e-8):
            nodes = h * np.array([[0, 0, 0], [1, 0, 0], [0, 1, 0],
                                  [0, 0, 1], [0, 0, -1]], dtype=float)
            edges = [[i, j] for i in range(4) for j in range(i + 1, 5)
                     if (i, j) != (3, 4)]
            points = nodes[edges].mean(axis=1)
            points[edges.index([1, 2]), 0] = 0.7 * h
            mesh = MeshData.from_legacy_tet4(
                nodes=nodes, elements=[[0, 1, 2, 3], [0, 2, 1, 4]],
                element_markers=[13, 0],
                boundary_faces=[[2, 1, 0], [0, 1, 3], [1, 2, 3], [0, 2, 3],
                                [0, 1, 4], [1, 2, 4], [0, 2, 4]],
                boundary_markers=[20] + [10] * 6,
                facet_roles=["material_interface"] + ["exterior"] * 6,
                quadratic_geometry=QuadraticGeometry(edges, points),
            )
            stats = mesh.to_ir("curved")["mesh_statistics"]
            by_id = {scope["id"]: scope for scope in stats["scopes"]}
            self.assertEqual(stats["global"]["boundary_face_count"], 6)
            self.assertEqual(by_id["boundary:gamma_out"]["boundary_face_count"], 6)
            self.assertEqual(by_id["boundary:mag_air_interface"]["boundary_face_count"], 1)
            for marker in (0, 13):
                scope = by_id[f"marker:{marker}"]
                self.assertEqual(scope["boundary_face_count"], 4)
                self.assertEqual(scope["volume"]["definition"],
                                 "quadratic_tet10_jacobian_integral")
                self.assertAlmostEqual(scope["volume"]["total"] / h**3, 1/5, places=13)
                self.assertAlmostEqual(scope["characteristic_size"]["mean"] / h,
                                       (6 * np.sqrt(2) / 5)**(1/3), places=13)
                self.assertEqual(scope["edge_length"]["definition"], "corner_chords_per_cell")
                self.assertEqual(sum(b["count"] for b in scope["volume"]["histogram"]), 1)
            self.assertAlmostEqual(stats["global"]["volume"]["total"] / h**3, 2/5, places=13)

            # A second incident cell with the same marker still makes an
            # internal facet. The number of distinct owner markers is not enough.
            same = replace(mesh, element_markers=[13, 13])
            self.assertEqual(same.statistics_ir("curved")["global"]["boundary_face_count"], 6)

    def test_tet10_volume_reaches_legacy_quality_and_size_reports(self):
        from fullmag.meshing._gmsh_types import MeshQualityReport
        from fullmag.meshing.asset_pipeline import _element_metric_summary_for_mask

        original = MeshQualityReport(
            n_elements=1, sicn_min=.6, sicn_max=.6, sicn_mean=.6, sicn_p5=.6,
            sicn_histogram=[1], gamma_min=.5, gamma_mean=.5, gamma_histogram=[1],
            avg_quality=.5, volume_min=1/6, volume_max=1/6, volume_mean=1/6,
            volume_std=0., element_volume=[1/6], element_gamma=[.5],
        )
        points = geometry(.5).points_m.copy()
        points[3, 0] = .7
        mesh = replace(unit_tet(), quadratic_geometry=QuadraticGeometry(geometry().edges, points),
                       quality=original, per_domain_quality={13: original})
        self.assertEqual(original.element_volume, [1/6])
        self.assertAlmostEqual(mesh.quality.element_volume[0], 1/5)
        self.assertEqual(mesh.quality.element_gamma, [.5])
        self.assertAlmostEqual(mesh.to_ir("tet")["per_domain_quality"]["13"]["volume_min"], 1/5)
        self.assertAlmostEqual(mesh.statistics_ir("tet")["worst_elements"][0]["volume"], 1/5)
        summary = _element_metric_summary_for_mask(mesh, np.array([True]))
        self.assertAlmostEqual(summary["characteristic_size"][0], (6 * np.sqrt(2) / 5)**(1/3))

    def test_measure_cache_tracks_mutated_input(self):
        mesh = unit_tet(quadratic=True)
        self.assertAlmostEqual(mesh.statistics_ir("tet")["global"]["volume"]["total"], 1/6)
        # Coordinate arrays supplied by a caller can be mutable views.
        mesh.nodes[:] *= 1.05
        q = mesh.quadratic_geometry.validate(mesh.nodes, mesh.elements, mesh.element_markers)
        self.assertNotAlmostEqual(q.volume_m3[0], 1/6)
        self.assertAlmostEqual(mesh.statistics_ir("tet")["global"]["volume"]["total"],
                               q.volume_m3[0], places=14)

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
