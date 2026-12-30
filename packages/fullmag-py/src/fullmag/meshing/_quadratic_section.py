"""Sample the four quadratic faces of a Tet4, keeping the parent cell identity."""
from __future__ import annotations

from collections.abc import Mapping
from itertools import combinations

import numpy as np

from ._quadratic_mesh import QuadraticGeometry, _TET, _keys, _local_keys, _lookup


# Corner indices followed by Bernstein controls for edges 01, 02, 12.
_FACES = ((1, 2, 3, 7, 8, 9), (0, 3, 2, 6, 5, 9),
          (0, 1, 3, 4, 6, 8), (0, 2, 1, 5, 4, 7))
_EDGES = tuple(combinations(range(3), 2))
_EPS = 1e-10
_AMBIGUOUS = "Probe is ambiguous along a face or at a tangency. Move it slightly."


def _mid(a, b):
    return ((a[0]+b[0])*.5, (a[1]+b[1])*.5, (a[2]+b[2])*.5)


def _split(p):
    """de Casteljau subdivision, preserving the orientation of all four faces."""
    a, b, c, ab, ac, bc = p
    aa, bb = _mid(a, ab), _mid(b, ab)
    ad, cc = _mid(a, ac), _mid(c, ac)
    bd, cd = _mid(b, bc), _mid(c, bc)
    u, v, w = _mid(aa, bb), _mid(ad, cc), _mid(bd, cd)
    uv, uw, vw = _mid(aa, _mid(ac, bc)), _mid(bb, _mid(ac, bc)), _mid(cc, _mid(ab, bc))
    return ((a, u, v, aa, ad, uv), (u, b, w, bb, uw, bd),
            (v, w, c, vw, cc, cd), (u, w, v, uw, uv, vw))


def _straddles(p, k):
    return any(q[k] <= 0 for q in p) and any(q[k] >= 0 for q in p)


def _plane(p, axis, depth, lines):
    if not _straddles(p, axis):
        return
    if depth:
        for child in _split(p):
            _plane(child, axis, depth-1, lines)
        return
    pts = [tuple(x) for x in p[:3] if x[axis] == 0]
    for i, j in _EDGES:
        a, b = p[i], p[j]
        if a[axis] * b[axis] < 0:
            t = a[axis] / (a[axis]-b[axis])
            pts.append(tuple(0. if k == axis else (1-t)*a[k]+t*b[k] for k in range(3)))
    if len(pts) == 2 and pts[0] != pts[1]:
        lines.add(tuple(sorted(pts)))


def _cell_lines(points, axis):
    # A contact consisting of one vertex or an edge alone has no section area.
    lines = set()
    for face in _FACES:
        p = [points[i] for i in face]
        if any(a[axis] != 0 for a in p):
            _plane(p, axis, 3, lines)
    if len(lines) < 3:
        return []
    if not any(a[axis] < 0 for a in points) or not any(a[axis] > 0 for a in points):
        if not any(all(points[i][axis] == 0 for i in f) for f in _FACES):
            return []
    return sorted(lines)


def _cross(a, b):
    return a[0]*b[1]-a[1]*b[0]


def _crossings(p, depth, hits, work):
    # The first two coordinates vanish on the infinite line. The third is t.
    if not _straddles(p, 0) or not _straddles(p, 1):
        return
    work[0] += 1
    if work[0] > 4096:
        raise ValueError(_AMBIGUOUS)
    if depth:
        for child in _split(p):
            _crossings(child, depth-1, hits, work)
        return
    a, b, c = p[:3]
    x, y, z = _cross(b, c), _cross(c, a), _cross(a, b)
    det = x+y+z
    scale = max(abs(q[k]) for q in p for k in (0, 1))
    if abs(det) <= 1e-14*scale**2:
        if max(abs(x), abs(y), abs(z)) <= 1e-14*scale**2:
            raise ValueError(_AMBIGUOUS)
        return
    if min(x/det, y/det, z/det) >= -1e-9:
        hits.append(((x*a[2]+y*b[2]+z*c[2])/det, det > 0))


def _intervals(points):
    hits = []
    for face in _FACES:
        _crossings([points[i] for i in face], 18, hits, [0])
    crossings = []
    for t, direction in sorted(hits):
        if crossings and t-crossings[-1][0] <= _EPS:
            if crossings[-1][1] != direction:
                raise ValueError(_AMBIGUOUS)
            continue
        if crossings and crossings[-1][1] == direction:
            raise ValueError(_AMBIGUOUS)
        crossings.append((t, direction))
    if len(crossings) % 2:
        raise ValueError(_AMBIGUOUS)
    for (lo, _), (hi, _) in zip(crossings[::2], crossings[1::2]):
        lo, hi = max(0., lo), min(1., hi)
        if hi-lo > _EPS:
            yield lo, hi


def controls(mesh, batches):
    """Include extrema outside the Lagrange point box in all broad-phase queries."""
    g = mesh.quadratic_geometry
    if isinstance(g, Mapping):
        g = QuadraticGeometry.from_ir(g)
    if not isinstance(g, QuadraticGeometry):
        raise ValueError("Invalid quadratic geometry edge table")
    keys = _keys(*g.edges.T)
    cells = np.asarray(mesh.elements)
    first = 0
    for xyz, markers in batches:
        batch = cells[first:first+len(xyz)]
        ids = _lookup(keys, _local_keys(batch.astype(np.uint32), _TET), "Section")
        mid = (xyz[:, _TET[0]] + xyz[:, _TET[1]]) * .5
        net = np.concatenate((xyz, 2*g.points_m[ids]-mid), axis=1)
        if not np.isfinite(net).all():
            raise ValueError("Invalid quadratic control point")
        yield net, markers
        first += len(xyz)


def curved_section(mesh, batches, axis, offset):
    """Only original cell faces contribute lines. Do not draw internal child edges."""
    lines, counts, regions = [], [], []
    for net, markers in controls(mesh, batches):
        net[:, :, axis] -= offset
        d = net[:, :, axis]
        for i in np.flatnonzero((d.min(axis=1) <= 0) & (d.max(axis=1) >= 0)):
            segments = _cell_lines(net[i].tolist(), axis)
            if segments:
                lines.extend(segments)
                counts.append(len(segments))
                regions.append(int(markers[i]))
    data = np.asarray(lines, dtype=float).reshape(-1, 2, 3)
    data[:, :, axis] = offset
    return dict(lines_m=data, edge_counts=counts, markers=regions)


def candidates(mesh, batches, a, b, extent):
    """Reuse the envelope of a family of parallel probes across the entire scan."""
    lo, hi = np.minimum(a, b)-extent, np.maximum(a, b)+extent
    for net, markers in controls(mesh, batches):
        keep = np.all((net.min(axis=1) <= hi) & (net.max(axis=1) >= lo), axis=1)
        if keep.any():
            yield net[keep], markers[keep]


def curved_intervals(a, b, selected):
    direction = b-a
    axis = int(np.argmax(np.abs(direction)))
    u, v = (axis+1) % 3, (axis+2) % 3
    index = 0
    for net, markers in selected:
        x = net-a
        t = x[:, :, axis]/direction[axis]
        projected = np.stack((x[:, :, u]-t*direction[u], x[:, :, v]-t*direction[v], t), axis=2)
        keep = np.all((projected.min(axis=1) <= [0, 0, 1]) &
                      (projected.max(axis=1) >= [0, 0, 0]), axis=1)
        for i in np.flatnonzero(keep):
            for lo, hi in _intervals(projected[i].tolist()):
                yield lo, hi, int(markers[i]), index+int(i)
        index += len(net)
