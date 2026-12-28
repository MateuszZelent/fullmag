"""Conforming edge bisection on a curved magnetic/air interface."""

from dataclasses import replace
from itertools import combinations
import json
import unittest

import numpy as np

from fullmag.meshing._gmsh_types import MeshData
from fullmag.meshing._quadratic_mesh import QuadraticGeometry
from fullmag.meshing._quadratic_refinement import refine_region
from fullmag.meshing._shell_topology import ShellGeometry

_NM = 1e-9
_WINDOW = ((0.5e-9, 0., 0.125e-9), (0.6e-9, 0.1e-9, 0.24e-9))


def interface(shift=0.125, *, scale=(1., 1., 1.), offset=(0., 0., 0.), work_geometry=None):
    nodes = np.array([[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1], [0, 0, -1.]])
    edges = [e for e in combinations(range(5), 2) if e != (3, 4)]
    points = nodes[edges].mean(1)
    points[0, 2] += shift
    nodes, points = nodes * scale + offset, points * scale + offset
    if work_geometry is not None:
        work_geometry.positions_nm = np.vstack((nodes, points))
    return MeshData.from_legacy_tet4(
        nodes=nodes * _NM,
        elements=[[0, 1, 2, 3], [2, 1, 0, 4]], element_markers=[1, 0],
        boundary_faces=[[0, 2, 1], [1, 2, 3], [0, 3, 2], [0, 1, 3],
                        [1, 0, 4], [2, 4, 0], [2, 1, 4]],
        boundary_markers=[200] + [100] * 6,
        facet_roles=["material_interface"] + ["exterior"] * 6,
        vertex_identity=dict(schema_version="mesh_vertex_identity.v1",
                             issuer="gmsh_node_tags.v1", vertex_ids=[7, 9, 11, 13, 15]),
        quadratic_geometry=QuadraticGeometry(edges, points * _NM),
    )


def mapped(points):
    """The two parent maps agree at z=0. Coordinates here are in nm."""
    x, y, z = points.T
    return np.column_stack((x, y, z + 0.5 * x * (1 - x - y - abs(z)))) * _NM


class TestQuadraticRefinement(unittest.TestCase):
    def assert_restriction(self, mesh, reference):
        geometry = mesh.quadratic_geometry
        np.testing.assert_allclose(mesh.nodes, mapped(reference), rtol=0, atol=1e-24)
        expected = mapped(reference[geometry.edges].mean(1))
        np.testing.assert_allclose(geometry.points_m, expected, rtol=0, atol=1e-24)
        quality = geometry.validate(mesh.nodes, mesh.elements, mesh.element_markers)
        self.assertGreater(quality.lower_bound.min(), 0.10)
        volumes = np.bincount(mesh.element_markers, weights=quality.volume_m3)
        np.testing.assert_allclose(volumes, np.array([1.125, 0.875]) * _NM**3 / 6,
                                   rtol=1e-13, atol=0)

    def test_curved_midpoint_inclusive_bounds_split_both_sides(self):
        source = interface().with_occ_build(1)
        fingerprint = source.topology_fingerprint_v3()
        mesh, details = refine_region(source, marker=1, params=dict(splits=1, bounds=_WINDOW))
        self.assertEqual(source.topology_fingerprint_v3(), fingerprint)
        self.assertNotEqual(mesh.topology_fingerprint_v3(), fingerprint)
        self.assertIsNone(mesh.vertex_identity)
        self.assertIsNone(mesh.occ_build)
        self.assertFalse(np.shares_memory(mesh.nodes, source.nodes))
        np.testing.assert_array_equal(mesh.elements, [
            [5, 1, 2, 3], [0, 5, 2, 3], [2, 1, 5, 4], [2, 5, 0, 4],
        ])
        np.testing.assert_array_equal(mesh.element_markers, [1, 1, 0, 0])
        np.testing.assert_array_equal(mesh.boundary_faces[:2], [[0, 2, 5], [5, 2, 1]])
        np.testing.assert_array_equal(mesh.facet_roles, ["material_interface"]*2 + ["exterior"]*8)
        np.testing.assert_array_equal(mesh.boundary_markers, [200]*2 + [100]*8)
        self.assert_restriction(mesh, np.vstack((source.nodes / _NM, [0.5, 0, 0])))
        self.assertEqual(details["candidates"], 1)
        self.assertEqual(details["splits"], 1)
        self.assertEqual(details["rejected"], 0)
        self.assertEqual(details["cells_before"], 2)
        self.assertEqual(details["cells_after"], 4)
        self.assertGreater(details["min_relative_det_j"], 0.10)
        self.assertAlmostEqual(details["magnetic_volume_m3"] / _NM**3, 0.875 / 6)
        json.dumps(details, allow_nan=False)

    def test_quality_and_parts_follow_child_cells(self):
        source = replace(interface(), cell_mesh_parts=["magnetic", "transition_air"])
        mesh, _ = refine_region(source, marker=1, params=dict(splits=1, bounds=_WINDOW))
        np.testing.assert_array_equal(mesh.cell_mesh_parts, ["magnetic"]*2 + ["transition_air"]*2)
        self.assertIsNotNone(mesh.quality)
        self.assertEqual(mesh.quality.n_elements, 4)
        self.assertEqual(set(mesh.per_domain_quality), {0, 1})
        for marker, expected in enumerate((1.125, 0.875)):
            report = mesh.per_domain_quality[marker]
            self.assertEqual(report.n_elements, 2)
            self.assertEqual(set(report.quality_by_family), {"tet4"})
            self.assertEqual(report.quality_by_family["tet4"]["gamma"]["status"], "available")
            self.assertAlmostEqual(report.volume_mean / _NM**3, expected / 12)

    def test_multiple_splits_use_original_edges_and_stable_order(self):
        source = interface()
        params = dict(splits=3, outside_xy=0.1e-9)
        mesh, details = refine_region(source, marker=1, params=params)
        self.assertEqual(details["candidates"], 5)
        # Three equal chords, ranked by the global vertex pairs 12, 13, 23.
        self.assert_restriction(mesh, np.vstack((source.nodes / _NM,
                                                [0.5, 0.5, 0], [0.5, 0, 0.5], [0, 0.5, 0.5])))
        again, other = refine_region(source, marker=1, params=params)
        self.assertEqual(details, other)
        self.assertEqual(mesh.topology_fingerprint_v3(), again.topology_fingerprint_v3())
        # Only a subsequent operation can select the new edge from 0 to the midpoint of 12.
        box = ((0.24e-9, 0.24e-9, 0.06e-9), (0.26e-9, 0.26e-9, 0.07e-9))
        next_mesh, _ = refine_region(mesh, marker=1, params=dict(splits=1, bounds=box))
        self.assert_restriction(next_mesh, np.vstack((source.nodes / _NM, [0.5, 0.5, 0],
                                                      [0.5, 0, 0.5], [0, 0.5, 0.5], [0.25, 0.25, 0])))

    def test_equal_chords_at_world_offset_use_occ_tie_break(self):
        # The two longest chords 13 and 23 have equal length in model units.
        # Subtraction in SI would reverse them by a single rounding unit.
        source = interface(scale=(1., 1., 1.3), offset=(3., 0., 0.))
        mesh, _ = refine_region(source, marker=1, params=dict(splits=1, outside_xy=1e-9))
        np.testing.assert_array_equal(mesh.nodes[-1], source.nodes[[1, 3]].mean(0))

    def test_original_occ_precision_survives_ordered_operations(self):
        # 15 nm cannot make a binary64 round trip through SI. Keep the two
        # longest chords equal by retaining the original OCC coordinates.
        work = ShellGeometry()
        source = interface(scale=(1., 1., 1.3), offset=(15., 0., 0.), work_geometry=work)
        coords = work.positions_nm.copy()
        mesh = source
        for expected in ([15.5, 0., 0.65], [15., 0.5, 0.65]):
            mesh, _ = refine_region(mesh, marker=1, params=dict(splits=1, outside_xy=1e-9),
                                    work_geometry=work)
            np.testing.assert_array_equal(work.positions_nm[mesh.n_nodes - 1], expected)
            np.testing.assert_array_equal(work.positions_nm * _NM,
                                          np.vstack((mesh.nodes, mesh.quadratic_geometry.points_m)))
        np.testing.assert_array_equal(work.positions_nm[:source.n_nodes], coords[:source.n_nodes])
        previous = work.positions_nm.copy()
        with self.assertRaisesRegex(ValueError, "OCC"):
            refine_region(source, marker=1, params=dict(splits=1, outside_xy=1e-9),
                          work_geometry=work)
        np.testing.assert_array_equal(previous, work.positions_nm)

    def test_ramp_can_prioritize_shorter_chord_further_from_origin(self):
        source = interface(scale=(1.1, 1., 1.3), offset=(-0.55, 0., 0.))
        params = dict(splits=1, bounds=((-2e-9,)*3, (2e-9,)*3))
        base, _ = refine_region(source, marker=1, params=params)
        weighted, _ = refine_region(source, marker=1, params={**params, "priority_ramp": (0., 0.5e-9)})
        np.testing.assert_array_equal(base.nodes[-1], source.nodes[[1, 3]].mean(0))
        np.testing.assert_array_equal(weighted.nodes[-1], source.nodes[[2, 3]].mean(0))

    def test_invalid_requests_do_not_expand_the_selection(self):
        source = interface()
        for params in (dict(splits=1), dict(splits=1, outside_xy=1., bounds=_WINDOW),
                       dict(splits=False, bounds=_WINDOW), dict(splits=0, bounds=_WINDOW),
                       dict(splits=1.5, bounds=_WINDOW), dict(splits=1, outside_xy=-1.),
                       dict(splits=1, outside_xy=np.nan), dict(splits=1, bounds=_WINDOW[::-1]),
                       dict(splits=1, bounds=_WINDOW, priority_ramp=(2e-9, 2e-9))):
            with self.subTest(params=params), self.assertRaises(ValueError):
                refine_region(source, marker=1, params=params)
        with self.assertRaisesRegex(ValueError, "edge"):
            refine_region(source, marker=1, params=dict(splits=1, outside_xy=0.5e-9))
        with self.assertRaisesRegex(ValueError, "edge"):
            refine_region(source, marker=1, params=dict(splits=2, bounds=_WINDOW))
        with self.assertRaisesRegex(ValueError, "marker"):
            refine_region(source, marker=2, params=dict(splits=1, bounds=_WINDOW))
        with self.assertRaisesRegex(ValueError, "quadratic"):
            refine_region(replace(source, quadratic_geometry=None), marker=1,
                          params=dict(splits=1, bounds=_WINDOW))

    def test_weak_parent_or_inadmissible_star_fails_without_partial_mesh(self):
        with self.assertRaisesRegex(ValueError, "0.1"):
            refine_region(interface(0.23), marker=1, params=dict(splits=1, bounds=_WINDOW))
        # The parent lower bound is 0.101. The first proposed child has a unit
        # affine ratio and cannot satisfy the 0.102 conservative split guard.
        source = interface(0.22475)
        digest = source.topology_fingerprint_v3()
        with self.assertRaisesRegex(ValueError, "admissible"):
            refine_region(source, marker=1, params=dict(splits=1, bounds=_WINDOW))
        self.assertEqual(source.topology_fingerprint_v3(), digest)
