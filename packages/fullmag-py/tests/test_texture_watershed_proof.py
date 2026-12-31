"""Certified watershed results must match the original priority queue."""
import heapq
import math

import numpy as np

from fullmag.analysis.textures.segmentation import _expand_proven_nonperiodic_watershed


def reference(seed_owner, tail, neighbors, centroids, peaks):
    owner = seed_owner.copy()
    queue = []

    def enqueue(t, b):
        u, v = peaks[b]
        for j, _ in neighbors[t]:
            if owner[j] < 0 and tail[j]:
                x, y = centroids[j]
                heapq.heappush(queue, (math.hypot(float(x) + 0.0 - u, float(y) + 0.0 - v),
                                       b, j, (0, 0)))

    for t, b in enumerate(owner):
        if b >= 0:
            enqueue(t, int(b))
    while queue:
        _, b, t, _ = heapq.heappop(queue)
        if owner[t] >= 0:
            continue
        owner[t] = b
        enqueue(t, b)
    return owner


def mesh(width, height):
    rows = []
    for y in range(height):
        for x in range(width):
            rows.append(tuple((ny * width + nx, (0, 0))
                              for nx, ny in ((x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1),
                                             (x - 1, y - 1), (x + 1, y + 1))
                              if 0 <= nx < width and 0 <= ny < height))
    return tuple(rows)


def test_certified_watershed_matches_priority_queue_on_ties_masks_and_disconnected_paths():
    rng = np.random.default_rng(8149)
    width, height = 13, 11
    neighbors = mesh(width, height)
    centers = np.array([(x, y) for y in range(height) for x in range(width)], dtype=np.float64)
    certified = 0
    for case in range(250):
        count = int(rng.integers(2, 15))
        seeds = rng.choice(len(centers), size=count, replace=False)
        owner = np.full(len(centers), -1, dtype=np.int64)
        owner[seeds] = np.arange(count)
        # Some basins have more than one immutable core triangle.
        if case % 3 == 0:
            extra = rng.choice(np.flatnonzero(owner < 0), size=3, replace=False)
            owner[extra] = rng.integers(count, size=len(extra))
        tail = rng.random(len(centers)) < (0.50 + 0.49 * (case % 5) / 4)
        peaks = [tuple(x) for x in centers[seeds]]
        if case % 4 == 0:
            peaks = [tuple(x) for x in centers[seeds] + rng.normal(0, 0.25, size=(count, 2))]
        if case % 7 == 0:
            peaks[1] = peaks[0]  # coincident peaks retain the original tie order
        expected = reference(owner, tail, neighbors, centers, peaks)
        result = _expand_proven_nonperiodic_watershed(owner, tail, neighbors, centers, peaks)
        if result is not None:
            certified += 1
            np.testing.assert_array_equal(result, expected)
    assert certified > 100


def test_nonzero_image_shift_uses_general_watershed():
    neighbors = (((1, (1, 0)),), ((0, (-1, 0)), (2, (0, 0))), ((1, (0, 0)),))
    owner = np.array([0, -1, 1], dtype=np.int64)
    centers = np.array([[0., 0.], [1., 0.], [2., 0.]])
    assert _expand_proven_nonperiodic_watershed(owner, np.ones(3, dtype=bool),
                                                neighbors, centers, [(0., 0.), (2., 0.)]) is None


def test_unproven_nearest_path_uses_original_release_order():
    # The nearest seed for triangle 1 cannot reach it at its nearest distance.
    # A distant seed can claim it first, and a later short edge can then win
    # triangle 2. Triangle 4 is independently certifiable from seed 0.
    neighbors = (((1, (0, 0)), (4, (0, 0))),
                 ((0, (0, 0)), (2, (0, 0))),
                 ((1, (0, 0)), (3, (0, 0))),
                 ((2, (0, 0)),),
                 ((0, (0, 0)),))
    centers = np.array([[0., 0.], [9., 0.], [1., 0.], [10., 0.], [0.5, 0.]])
    owner = np.array([0, -1, -1, 1, -1], dtype=np.int64)
    tail = np.ones(5, dtype=bool)
    peaks = [(0., 0.), (10., 0.)]
    result = _expand_proven_nonperiodic_watershed(owner, tail, neighbors, centers, peaks)
    assert result is not None
    np.testing.assert_array_equal(result, reference(owner, tail, neighbors, centers, peaks))
