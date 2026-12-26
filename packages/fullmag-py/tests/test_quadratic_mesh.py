"""Two tetrahedra on opposite sides of a curved material/air interface."""
import unittest
from itertools import combinations

import numpy as np

from fullmag.meshing._quadratic_mesh import (
    QuadraticGeometry,
    quadratic_geometry_from_tet10,
)


def interface():
    vertices = np.array([[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1], [0, 0, -1.0]])
    cells = np.array([[0, 1, 2, 3], [2, 1, 0, 4]])
    # Very sparse opaque input tags. Neither global nor local edge order.
    tags = np.array([[17, 60, 84, 99, 80, 52], [99, 60, 12, 17, 22, 38]], dtype=np.uint64)
    tags += 2**40
    mid = np.stack([vertices[cell[list(combinations(range(4), 2))]].mean(1)
                    for cell in cells])
    mid[0, 0, 2] = mid[1, 3, 2] = 0.125
    return vertices, cells, tags, mid


class TestQuadraticMesh(unittest.TestCase):
    def test_one_point_for_each_shared_edge_including_air(self):
        v, cells, tags, mid = interface()
        geo = quadratic_geometry_from_tet10(
            v, cells, tags, mid,
            boundary_faces=[[2, 0, 1]], boundary_edge_node_ids=tags[0, [1, 3, 0]][None],
        )
        self.assertEqual(geo.edges.tolist(), [list(e) for e in combinations(range(5), 2)
                                              if e != (3, 4)])
        np.testing.assert_array_equal(geo.points_m[0], [0.5, 0, 0.125])
        quality = geo.quality(v, cells)
        # dz'/dz = 1 - 0.5 x above, 1 + 0.5 x below.
        np.testing.assert_allclose(quality.volume_m3, [0.875/6, 1.125/6], atol=1e-14)
        np.testing.assert_allclose(quality.lower_bound, [0.5, 1], atol=1e-14)
        self.assertTrue(quality.positive.all())

    def test_flip_can_be_confined_to_air(self):
        v, cells, tags, mid = interface()
        mid[0, 0, 2] = mid[1, 3, 2] = -0.3
        geo = quadratic_geometry_from_tet10(v, cells, tags, mid)
        np.testing.assert_array_equal(geo.quality(v, cells).positive, [True, False])
        with self.assertRaisesRegex(ValueError, "cell 1.*marker 0"):
            geo.validate(v, cells, [42, 0])

    def test_unit_conversion_and_local_permutation(self):
        v, cells, tags, mid = interface()
        geo = quadratic_geometry_from_tet10(v * 1e-9, cells, tags, mid * 1e-9)
        np.testing.assert_allclose(geo.points_m[0], np.array([0.5, 0, 0.125]) * 1e-9)
        q = geo.validate(v * 1e-9, cells[::-1, [1, 2, 0, 3]], [0, 42])
        np.testing.assert_allclose(q.volume_m3, np.array([1.125, 0.875])*1e-27/6, atol=0,
                                   rtol=1e-13)

    def test_conflicting_shared_edge_is_never_averaged(self):
        v, cells, tags, mid = interface()
        mid[1, 3, 2] = np.nextafter(0.125, 1)
        with self.assertRaisesRegex(ValueError, "conflicting positions"):
            quadratic_geometry_from_tet10(v, cells, tags, mid)

    def test_duplicate_or_split_node_identity(self):
        for i, j, change, reason in [(1, 3, 42, "multiple node"), (0, 2, 80, "reused")]:
            v, cells, tags, mid = interface()
            tags[i, j] = 2**40 + change
            with self.assertRaisesRegex(ValueError, reason):
                quadratic_geometry_from_tet10(v, cells, tags, mid)

    def test_face_order_and_membership(self):
        v, cells, tags, mid = interface()
        for face, face_ids in [([0, 1, 2], tags[0, :3]), ([0, 3, 4], tags[0, [2, 0, 3]])]:
            with self.assertRaisesRegex(ValueError, "Tri6"):
                quadratic_geometry_from_tet10(
                    v, cells, tags, mid, boundary_faces=[face],
                    boundary_edge_node_ids=face_ids[None],
                )
        with self.assertRaisesRegex(ValueError, "Tri6"):
            quadratic_geometry_from_tet10(v, cells, tags, mid, boundary_faces=[[0, 1, 2]])

    def test_geometry_is_owned_and_read_only(self):
        v, cells, tags, mid = interface()
        geo = quadratic_geometry_from_tet10(v, cells, tags, mid)
        edges, coords = geo.edges.copy(), geo.points_m.copy()
        copy = QuadraticGeometry(edges, coords)
        edges[0] = [3, 4]
        coords[0, 0] = np.nan
        np.testing.assert_array_equal(copy.points_m, geo.points_m)
        np.testing.assert_array_equal(copy.edges, geo.edges)
        for array in (copy.edges, copy.points_m):
            with self.assertRaises(ValueError):
                array.setflags(write=True)

    def test_canonical_edge_table_validation(self):
        v, cells, tags, mid = interface()
        geo = quadratic_geometry_from_tet10(v, cells, tags, mid)
        for first in [[1, 0], [-1, 1], [0, 0], [0, 2], [0, 3], [0, 2**32], [0, 1.25]]:
            with self.assertRaises(ValueError, msg=str(first)):
                QuadraticGeometry([first, *geo.edges[1:].tolist()], geo.points_m)
        for pts in [geo.points_m[1:], np.full((9, 3), np.inf), geo.points_m + 1j]:
            with self.assertRaises(ValueError):
                QuadraticGeometry(geo.edges, pts)
        with self.assertRaisesRegex(ValueError, "missing"):
            QuadraticGeometry(geo.edges[:-1], geo.points_m[:-1]).quality(v, cells)
        with self.assertRaisesRegex(ValueError, "unused"):
            geo.quality(v, cells[:1])

    def test_malformed_local_arrays(self):
        v, cells, tags, mid = interface()
        for bad in (cells * -1, cells * 2, cells.astype(float), cells[:, :3],
                    [[0, 1, 2, 3], [2, 1, 0, 2]]):
            with self.assertRaises(ValueError):
                quadratic_geometry_from_tet10(v, bad, tags, mid)
        for bad in (tags - np.uint64(0) + 0.01, tags[:1], tags[:, 1:]):
            with self.assertRaises(ValueError):
                quadratic_geometry_from_tet10(v, cells, bad, mid)
        for bad in (mid.flat[:], mid[:1], mid + 1j, np.full_like(mid, np.nan)):
            with self.assertRaises(ValueError):
                quadratic_geometry_from_tet10(v, cells, tags, bad)

    def test_shared_rust_fingerprint_fixture(self):
        v, cells, tags, mid = interface()
        mid[0, 0] = [0.625, 0, 0]
        geo = quadratic_geometry_from_tet10(v[:4], cells[:1], tags[:1], mid[:1])
        parent = "sha256:" + "00"*32
        digest = geo.fingerprint(parent)
        self.assertEqual(digest,
                         "sha256:612607cd305ee8770c06c13c1c46657c76e4c323797b8179635a3773db74dfac")
        self.assertNotEqual(digest, geo.fingerprint("sha256:" + "11"*32))
        moved = geo.points_m.copy()
        moved[0, 0] = np.nextafter(0.625, 1)
        self.assertNotEqual(digest, QuadraticGeometry(geo.edges, moved).fingerprint(parent))
