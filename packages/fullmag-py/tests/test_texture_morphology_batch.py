"""Batched contour clipping must preserve the scalar P1 construction."""
import numpy as np

from fullmag.analysis.textures.morphology import _clip_mixed_triangles, _clip_triangle_positive


def test_batched_mixed_triangles_match_scalar_clipping_and_direction():
    rng = np.random.default_rng(5912)
    points = rng.normal(size=(500, 3, 2)) * 1.0e-9
    values = rng.uniform(-1.0, 1.0, size=(500, 3))
    # Exercise exact contour vertices and the near-zero denominator fallback.
    values[:4] = [[0, -1, 1], [1e-32, -1e-32, -2e-32], [-1e-32, 0, 1e-32], [1, 0, -1]]
    mixed = np.any(values >= 0, axis=1) & ~np.all(values >= 0, axis=1)
    points, values = points[mixed], values[mixed]
    sub, counts, starts, ends = _clip_mixed_triangles(points, values)
    for i, (triangle, scalar) in enumerate(zip(points, values)):
        expected, segment = _clip_triangle_positive(triangle, scalar)
        assert counts[i] == len(expected)
        np.testing.assert_array_equal(sub[i, :counts[i]], np.asarray(expected))
        np.testing.assert_array_equal(starts[i], segment[0])
        np.testing.assert_array_equal(ends[i], segment[1])
