"""Transfer a verified final magnetization to an identical MPI spatial mesh."""
from __future__ import annotations

import hashlib
import math
import re

import numpy as np

from .microlab_mpi_spatial import SCHEMA, SpatialModel

_TET = np.dtype([("vertices", "<u8", 4), ("a", "<f8"), ("ms", "<f8")])
_DIGEST = re.compile(r"[0-9a-f]{64}")
_TOL = 1e-8


def _require(condition, message):
    if not condition:
        raise ValueError(f"Invalid MPI state handoff: {message}.")


def _vector(value, length, label):
    array = np.asarray(value)
    _require(array.shape == (length,) and array.dtype.kind in "fiu"
             and np.isfinite(array).all(), label)
    return array.astype(np.float64, copy=False)


def _dimensions(value, label, maximum):
    _require(isinstance(value, (list, tuple)) and len(value) == 3
             and all(type(n) is int and 1 <= n <= maximum for n in value), label)
    return tuple(value)


def _digest(value):
    return isinstance(value, str) and _DIGEST.fullmatch(value) is not None


def _model(model):
    _require(isinstance(model, SpatialModel) and model.get("schema") == SCHEMA, "spatial model required")
    payload = model.payload
    _require(isinstance(payload, (bytes, bytearray)) and type(model.get("payload_bytes")) is int
             and model["payload_bytes"] == len(payload)
             and model.get("payload_sha256") == hashlib.sha256(payload).hexdigest(), "model payload identity")
    alpha, steps, dt = model.get("alpha"), model.get("steps"), model.get("dt_s")
    _require(type(alpha) in (float, int) and math.isfinite(alpha) and 0 <= alpha <= 10, "damping")
    _require(type(steps) is int and 1 <= steps <= 100000 and type(dt) in (float, int)
             and math.isfinite(dt) and 1e-21 <= dt <= 1e-9, "sample interval or count")
    engine = model.get("engine")
    if engine == "fdm":
        cells = _dimensions(model.get("cells"), "FDM grid", 512)
        count = math.prod(cells)
        spacing = _vector(model.get("spacing_m"), 3, "FDM spacing")
        _require(count <= 1048576 and np.all(spacing > 0) and model.get("nvertices") == 0
                 and model.get("ntets") == 0 and len(payload) == count * 40, "FDM dimensions")
        # FDM wire coordinates are local to the grid. The bridge attaches its
        # physical origin as a Python attribute, outside the wire descriptor.
        origin = _vector(getattr(model, "grid_origin_m", None), 3, "FDM physical origin")
        records = np.frombuffer(payload, dtype="<f8").reshape(count, 5)
        _require(np.isfinite(records).all() and np.all(records[:, 0] >= 0)
                 and np.all(records[:, 0] <= 1e-6) and np.all(records[:, 1] >= 0) and np.all(records[:, 1] <= 1e8)
                 and np.all(records[records[:, 1] == 0] == 0), "FDM materials or air state")
        active = records[:, 1] > 0
        _require(active.any() and np.all(np.abs(np.linalg.norm(records[active, 2:], axis=1) - 1) <= _TOL),
                 "FDM magnetization")
        return engine, (cells, spacing, origin), records[:, :2].tobytes(), active, np.arange(count, dtype=np.uint64)

    _require(engine == "fem", "backend")
    nv, nt = model.get("nvertices"), model.get("ntets")
    _require(type(nv) is int and 4 <= nv <= 100000 and type(nt) is int and 1 <= nt <= 200000
             and model.get("cells") == [0, 0, 0] and model.get("spacing_m") == [0., 0., 0.]
             and len(payload) == (nv + nt) * 48, "Tet4 dimensions")
    vertices = np.frombuffer(payload, dtype="<f8", count=nv * 6).reshape(nv, 6)
    tets = np.frombuffer(payload, dtype=_TET, count=nt, offset=nv * 48)
    ids = tets["vertices"]
    _require(np.isfinite(vertices).all() and np.isfinite(tets["a"]).all()
             and np.isfinite(tets["ms"]).all() and np.all(tets["a"] >= 0)
             and np.all(tets["a"] <= 1e-6) and np.all(tets["ms"] >= 0) and np.all(tets["ms"] <= 1e8)
             and np.all(tets["a"][tets["ms"] == 0] == 0) and np.all(ids < nv),
             "Tet4 material or vertex data")
    ordered = np.sort(ids, axis=1)
    _require(np.all(np.diff(ordered, axis=1) != 0) and len(np.unique(ordered, axis=0)) == nt,
             "duplicate Tet4")
    xyz = vertices[:, :3]
    _require(len(np.unique(xyz, axis=0)) == nv and len(np.unique(ids)) == nv, "duplicate or unused vertices")
    edges = xyz[ids[:, 1:]] - xyz[ids[:, :1]]
    scale = np.max(np.abs(edges), axis=(1, 2))
    _require(np.all(scale > 0), "degenerate Tet4")
    det = np.linalg.det(edges / scale[:, None, None])
    _require(np.isfinite(det).all() and np.all(det > 1e-14), "invalid Tet4 orientation")
    magnetic = tets["ms"] > 0
    active = np.zeros(nv, dtype=bool)
    active[ids[magnetic].ravel()] = True
    _require(active.any() and np.all(vertices[~active, 3:] == 0)
             and np.all(np.abs(np.linalg.norm(vertices[active, 3:], axis=1) - 1) <= _TOL),
             "FEM magnetization")
    # Include the ordered coordinates and complete ordered material records.
    geometry = (nv, nt, xyz.tobytes(), tets.tobytes())
    return engine, geometry, None, active, np.flatnonzero(active).astype(np.uint64)


def _field(field, previous, parsed):
    engine, geometry, _, active, ids = parsed
    _require(isinstance(field, dict) and field.get("observable") == "m" and field.get("unit") == "1",
             "magnetization field")
    identity, provenance, layout = (field.get(k) for k in ("state_identity", "provenance", "layout"))
    _require(isinstance(identity, dict) and identity.get("schema_version") == "magnetization_state.v1"
             and identity.get("backend") == engine and type(identity.get("sample_count")) is int
             and identity["sample_count"] == len(ids) and _digest(identity.get("layout_sha256")),
             "field identity")
    _require(isinstance(provenance, dict) and provenance.get("model_sha256") == previous["payload_sha256"],
             "field model provenance")
    _require(type(field.get("step")) is int and field["step"] == previous.get("steps")
             and type(field.get("time")) in (float, int) and math.isfinite(field["time"])
             and math.isclose(field["time"], previous["steps"] * previous["dt_s"], rel_tol=1e-10),
             "field is not the final sample")
    _require(isinstance(layout, dict) and layout.get("backend") == engine, "field layout")
    if engine == "fdm":
        cells, spacing, origin = geometry
        mask = np.asarray(layout.get("active_mask"))
        _require(layout.get("active_mask_present") is True and layout.get("grid_cells") == list(cells)
                 and layout.get("total_cell_count") == len(ids) and mask.dtype.kind == "b"
                 and mask.shape == active.shape and np.array_equal(mask, active)
                 and np.array_equal(_vector(layout.get("cell_size"), 3, "field spacing"), spacing)
                 and np.array_equal(_vector(layout.get("origin_m"), 3, "field origin"), origin)
                 and _digest(layout.get("grid_fingerprint")), "FDM field layout")
    else:
        nv, nt, xyz, tets = geometry
        # Rust fingerprints ordered coordinates, then each Tet4's indices and
        # one byte indicating whether that cell is magnetic.
        tet = np.frombuffer(tets, dtype=_TET)
        fingerprint = hashlib.sha256()
        fingerprint.update(xyz)
        for record in tet:
            fingerprint.update(record["vertices"].tobytes())
            fingerprint.update(bytes([int(record["ms"] > 0)]))
        global_ids = np.asarray(layout.get("global_vertex_ids"))
        _require(layout.get("fe_order") == 1 and layout.get("geometry_node_count") == nv
                 and layout.get("n_elements") == nt and layout.get("n_nodes") == len(ids)
                 and global_ids.dtype.kind in "iu" and np.array_equal(global_ids, ids)
                 and layout.get("topology_fingerprint") == fingerprint.hexdigest(), "Tet4 field layout")
    values = np.asarray(field.get("values"))
    _require(values.dtype.kind in "fiu" and values.shape == (len(ids), 3)
             and np.isfinite(values).all(), "field values")
    values = values.astype(np.float64, copy=False)
    on = active[ids.astype(np.int64)] if engine == "fdm" else np.ones(len(ids), dtype=bool)
    _require(np.all(values[~on] == 0) and np.all(np.abs(np.linalg.norm(values[on], axis=1) - 1) <= _TOL),
             "field magnetization norm")
    return ids, values


def apply_handoff(model, previous_model, field):
    """Return a new spatial model with the previous final state in global ID order.

    Geometry and material identity must match exactly. FDM models must carry
    their physical `grid_origin_m` attribute in addition to the wire payload.
    """
    current, previous = _model(model), _model(previous_model)
    _require(current[0] == previous[0] and model["alpha"] == previous_model["alpha"],
             "backend or damping changed")
    if current[0] == "fdm":
        cg, pg = current[1], previous[1]
        _require(cg[0] == pg[0] and np.array_equal(cg[1], pg[1]) and np.array_equal(cg[2], pg[2])
                 and current[2] == previous[2], "FDM geometry or material changed")
    else:
        _require(current[1] == previous[1], "Tet4 geometry, ordering or material changed")
    _require(np.array_equal(current[3], previous[3]) and np.array_equal(current[4], previous[4]),
             "active map or global numbering changed")
    ids, values = _field(field, previous_model, previous)
    payload = bytearray(model.payload)
    if current[0] == "fdm":
        records = np.frombuffer(payload, dtype="<f8").reshape(-1, 5)
        records[:, 2:] = values
    else:
        vertices = np.frombuffer(payload, dtype="<f8", count=model["nvertices"] * 6).reshape(-1, 6)
        vertices[:, 3:] = 0
        vertices[ids.astype(np.int64), 3:] = values
    result = SpatialModel(dict(model), bytes(payload))
    if current[0] == "fdm":
        result.grid_origin_m = tuple(current[1][2])
    return result
