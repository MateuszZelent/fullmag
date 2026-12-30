"""Static views of published Tet4 meshes. No remeshing or material inference."""
from __future__ import annotations

from itertools import combinations
from typing import Any

import numpy as np

from ._quadratic_section import candidates, curved_intervals, curved_section


def _batches(mesh):
    if np.any(np.asarray(mesh.cell_types) != "tet4"):
        raise ValueError("Section and probe require Tet4 cells")
    nodes = np.asarray(mesh.nodes)
    cells = np.asarray(mesh.elements)
    markers = np.asarray(mesh.element_markers)
    if (nodes.ndim != 2 or nodes.shape[1] != 3 or cells.shape != (len(markers), 4)
            or len(mesh.cell_types) != len(markers) or cells.dtype.kind not in "ui"):
        raise ValueError("Inconsistent Tet4 data or markers")
    for first in range(0, len(cells), 32768):
        batch = cells[first:first + 32768]
        if batch.min() < 0 or batch.max() >= len(nodes):
            raise ValueError("Invalid Tet4 connectivity")
        xyz = np.asarray(nodes[batch], dtype=np.float64)
        if not np.all(np.isfinite(xyz)):
            raise ValueError("Nonfinite mesh coordinate")
        yield xyz, markers[first:first + len(batch)]


def section_mesh(mesh: Any, *, axis: int, offset: float) -> dict:
    """Return world-space edge segments in m, plus a marker and edge count per cut cell."""
    if type(axis) is not int or axis not in range(3) or not np.isfinite(offset):
        raise ValueError("Expected axis 0, 1 or 2 and a finite offset in metres")
    if getattr(mesh, "quadratic_geometry", None) is not None:
        return curved_section(mesh, _batches(mesh), axis, offset)
    lines, counts, regions = [], [], []
    u, v = (axis + 1) % 3, (axis + 2) % 3
    for xyz, markers in _batches(mesh):
        d = xyz[:, :, axis] - offset
        for i in np.flatnonzero((d.min(axis=1) <= 0) & (d.max(axis=1) >= 0)):
            p = list(xyz[i, d[i] == 0])
            for a, b in combinations(range(4), 2):
                if d[i, a] * d[i, b] < 0:
                    t = d[i, a] / (d[i, a] - d[i, b])
                    point = (1-t) * xyz[i, a] + t * xyz[i, b]
                    point[axis] = offset
                    p.append(point)
            if len(p) < 3:
                continue
            center = np.mean(p, axis=0)
            p.sort(key=lambda q: np.arctan2(q[v]-center[v], q[u]-center[u]))
            lines.extend(zip(p, p[1:]+p[:1]))
            counts.append(len(p))
            regions.append(int(markers[i]))
    return dict(lines_m=np.asarray(lines, dtype=float).reshape(-1, 2, 3),
                edge_counts=counts, markers=regions)


def line_probe(mesh: Any, *, start, end) -> list[dict]:
    """Ordered runs on a finite SI segment. A None marker denotes outside the mesh."""
    a, b = np.asarray(start, dtype=float), np.asarray(end, dtype=float)
    if a.shape != (3,) or b.shape != (3,) or not np.all(np.isfinite([a,b])):
        raise ValueError("Expected finite 3D endpoints in metres")
    length = float(np.linalg.norm(b-a))
    if not length or not np.isfinite(length):
        raise ValueError("Probe endpoints must be finite and distinct")
    if getattr(mesh, "quadratic_geometry", None) is not None:
        selected = candidates(mesh, _batches(mesh), a, b, 0.)
        return _runs(curved_intervals(a, b, selected), length)
    epsilon = 1e-10
    intervals = []
    for xyz, markers in _batches(mesh):
        keep = np.all((xyz.min(axis=1) <= np.maximum(a,b))
                      & (xyz.max(axis=1) >= np.minimum(a,b)), axis=1)
        p = xyz[keep]
        if not len(p):
            continue
        try:
            # One solve per cell for both endpoint barycentric coordinates.
            points = np.linalg.solve((p[:, 1:] - p[:, :1]).transpose(0,2,1),
                                     (np.array([a,b]) - p[:, :1]).transpose(0,2,1))
        except np.linalg.LinAlgError as error:
            raise ValueError("Degenerate element on probe") from error
        weights = np.concatenate((points, 1-points.sum(axis=1,keepdims=True)), axis=1)
        w0 = weights[:,:,0]
        delta = weights[:,:,1] - w0
        parallel = np.abs(delta) <= epsilon
        t = np.divide(-w0, delta, out=np.zeros_like(w0), where=~parallel)
        lo = np.maximum(0, np.where(delta > epsilon, t, 0).max(axis=1))
        hi = np.minimum(1, np.where(delta < -epsilon, t, 1).min(axis=1))
        valid = (hi-lo > epsilon) & ~np.any(parallel & (w0 < -epsilon), axis=1)
        intervals.extend(zip(lo[valid].tolist(),hi[valid].tolist(),markers[keep][valid].tolist()))
    return _runs(((lo, hi, marker, i) for i, (lo, hi, marker) in enumerate(intervals)), length)


def _runs(intervals, length):
    epsilon = 1e-10
    runs: list[dict] = []
    cursor = 0.
    parents = set()
    for lo, hi, marker, parent in sorted(intervals):
        if lo < cursor - epsilon:
            raise ValueError("Probe is ambiguous on a shared face or overlapping cells. Move it slightly.")
        if lo > cursor + epsilon:
            runs.append(dict(marker=None, length_m=(lo-cursor)*length, cells=0))
        if not runs or runs[-1]["marker"] != marker:
            runs.append(dict(marker=int(marker), length_m=0., cells=0))
            parents.clear()
        parents.add(parent)
        runs[-1]["length_m"] += (hi-lo)*length
        runs[-1]["cells"] = len(parents)
        cursor = hi
    if cursor < 1-epsilon:
        runs.append(dict(marker=None, length_m=(1-cursor)*length, cells=0))
    return runs


def minimum_chord(mesh: Any, *, start, end, axis: int, span: float, count: int, marker: int) -> dict:
    """Find the shortest complete chord of one marker on parallel Tet4 probes.

    Positions and span are in metres. Shift the segment by up to half the
    span either way along a world axis. A missing observation returns no best
    chord. Probe errors invalidate the scan instead of removing an observation.
    """
    if (type(axis) is not int or axis not in range(3) or type(count) is not int
            or count not in range(3, 34, 2) or type(marker) is not int or marker < 0
            or isinstance(span, bool) or not np.isfinite(span) or span <= 0):
        raise ValueError("Expected a world axis, positive span, odd count from 3 to 33 and nonnegative marker")
    a, b = np.asarray(start, dtype=float), np.asarray(end, dtype=float)
    if a.shape != (3,) or b.shape != (3,) or not np.all(np.isfinite([a, b])):
        raise ValueError("Expected finite 3D endpoints in metres")
    length = float(np.linalg.norm(b - a))
    if not length or np.linalg.norm(np.delete(b - a, axis)) <= 1e-10 * length:
        raise ValueError("Expected distinct endpoints and a scan axis not parallel to the probe")
    unit = (b - a) / length
    measured = clipped = 0
    best = None
    selected = None
    if getattr(mesh, "quadratic_geometry", None) is not None:
        extent = np.zeros(3)
        extent[axis] = span/2
        selected = list(candidates(mesh, _batches(mesh), a, b, extent))
    for index in range(count):
        delta = np.zeros(3)
        delta[axis] = (index / (count - 1) - .5) * span
        if selected is None:
            runs = line_probe(mesh, start=a + delta, end=b + delta)
        else:
            runs = _runs(curved_intervals(a + delta, b + delta, selected), length)
        cursor = 0.
        found = False
        for i, run in enumerate(runs):
            distance = run["length_m"]
            if run["marker"] == marker:
                if i == 0 or i == len(runs) - 1:
                    clipped += 1
                else:
                    found = True
                    if best is None or distance < best["length_m"]:
                        first = a + delta + unit * cursor
                        best = dict(index=index, offset_m=float(delta[axis]), length_m=distance,
                                    cells=run["cells"], start_m=first.tolist(),
                                    end_m=(first + unit * distance).tolist())
            cursor += distance
        measured += int(found)
    return dict(count=count, measured=measured, clipped=clipped, best=best)
