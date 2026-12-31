"""Regression checks for exact-order full-detector fast paths."""
from types import SimpleNamespace

import numpy as np
import pytest

from fullmag.analysis.textures.detectors import _gather_unwrapped_basin_vertices
from fullmag.analysis.textures.morphology import compute_region_morphology


def reference_gather(basin, triangles, mag):
    seen, uv, mn = set(), [], []
    for tri, corners in zip(triangles.triangles[basin.basin_triangle_indices],
                            basin.unwrapped_basin_corners_uv_m):
        for v, point in zip(tri, corners):
            key = (int(v), int(round(float(point[0]) * 1e15)), int(round(float(point[1]) * 1e15)))
            if key not in seen:
                seen.add(key)
                uv.append(tuple(point))
                mn.append(float(mag[v, 2]))
    return np.asarray(uv, dtype=np.float64), np.asarray(mn, dtype=np.float64)


@pytest.mark.parametrize("periodic,shift", [(False, 0), (False, 1), (True, 1)])
def test_gather_preserves_first_occurrence_and_seam_images(periodic, shift):
    vertices = np.array([[0., 0.], [1e-9, 0.], [0., 1e-9], [1e-9, 1e-9]])
    tris = np.array([[2, 0, 1], [1, 3, 2], [0, 2, 1]], dtype=np.int64)
    corners = vertices[tris].copy()
    corners[2] += shift * 3e-9
    basin = SimpleNamespace(basin_triangle_indices=np.arange(3), unwrapped_basin_corners_uv_m=corners,
                            basin_triangle_shifts=np.zeros((3, 2), dtype=np.int64))
    triang = SimpleNamespace(triangles=tris, vertices_uv_m=vertices,
                             periodic_domain=SimpleNamespace(is_periodic=periodic))
    mag = np.arange(12, dtype=np.float64).reshape(4, 3)
    for actual, expected in zip(_gather_unwrapped_basin_vertices(basin, triang, mag),
                                reference_gather(basin, triang, mag)):
        np.testing.assert_array_equal(actual, expected)


def test_negative_triangles_do_not_change_morphology():
    corners = np.array([[[0., 0.], [1., 0.], [0., 1.]],
                        [[1., 0.], [1., 1.], [0., 1.]],
                        [[2., 0.], [3., 0.], [2., 1.]]]) * 1e-9
    vals = np.array([[1., -1., 0.], [1., 1., -1.], [-1., -2., -3.]])
    def measure(n):
        return compute_region_morphology(triangle_indices=np.arange(n),
            unwrapped_triangle_corners_uv_m=corners[:n], triangle_vertex_scalar=vals[:n],
            triangle_on_boundary=np.array([False, False, True])[:n], characteristic_h_m=1e-9)
    a, b = measure(2), measure(3)
    for field in ("area_m2", "equivalent_radius_m", "centroid_uv_m", "semi_axes_m",
                  "orientation_rad", "perimeter_m", "circularity", "is_clipped"):
        assert getattr(a, field) == getattr(b, field)
    for field in ("outer_contour", "inner_contour"):
        left, right = getattr(a, field), getattr(b, field)
        if left is None:
            assert right is None
        else:
            np.testing.assert_array_equal(left.points_uv_m, right.points_uv_m)
            assert left.perimeter_m == right.perimeter_m
            assert left.is_closed == right.is_closed
