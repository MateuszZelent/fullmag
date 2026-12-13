"""Post-processing observables for uniformly magnetized sphere magnetostatics (demag-sphere-analytic).

Integrates the native executed H_demag vector field and E_demag scalar over the magnetic sphere
elements (lumped Tet4 volumes on FEM, active magnetic cell volumes on FDM) and computes exact
analytical errors against H_demag = -(1/3) M and E_demag = (1/6) mu0 Ms^2 V.
"""

from __future__ import annotations

import csv
import json
import math
import struct
from pathlib import Path
from typing import Any


def _tet4_abs_volume(p0: list[float], p1: list[float], p2: list[float], p3: list[float]) -> float:
    ax, ay, az = p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]
    bx, by, bz = p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]
    cx, cy, cz = p3[0] - p0[0], p3[1] - p0[1], p3[2] - p0[2]
    det = ax * (by * cz - bz * cy) - ay * (bx * cz - bz * cx) + az * (bx * cy - by * cx)
    return abs(det) / 6.0


def _fem_magnetic_node_weights(mesh: dict[str, Any], parts: list[dict[str, Any]]) -> list[float]:
    nodes = mesh["nodes"]
    cells = mesh["cells"]
    types = cells["types"]
    offsets = cells["offsets"]
    conn = cells["nodes"]
    n_cells = len(types)
    magnetic = [False] * n_cells
    markers = mesh.get("element_markers") or []

    for part in parts:
        if part.get("role") != "magnetic_object":
            continue
        sel = part.get("element_selector") or {}
        kind = sel.get("kind")
        if kind == "element_marker_set":
            wanted = set(sel.get("markers") or [])
            for idx in range(min(n_cells, len(markers))):
                if markers[idx] in wanted:
                    magnetic[idx] = True
        elif kind == "element_range":
            start = int(sel.get("start", 0))
            count = int(sel.get("count", 0))
            for idx in range(max(0, start), min(n_cells, start + count)):
                magnetic[idx] = True

    if not any(magnetic):
        magnetic = [True] * n_cells

    weights = [0.0] * len(nodes)
    for idx in range(n_cells):
        if not magnetic[idx]:
            continue
        i0, i1 = int(offsets[idx]), int(offsets[idx + 1])
        cell_nodes = [int(c) for c in conn[i0:i1]]
        if types[idx] == "tet4" and len(cell_nodes) == 4:
            vol = _tet4_abs_volume(
                nodes[cell_nodes[0]],
                nodes[cell_nodes[1]],
                nodes[cell_nodes[2]],
                nodes[cell_nodes[3]],
            )
            share = vol / 4.0
            for nid in cell_nodes:
                weights[nid] += share
    return weights


def _read_h_demag_vectors(root: Path, count: int) -> list[tuple[float, float, float]]:
    zarr_dir = root / "fields" / "H_demag.zarr"
    if zarr_dir.is_dir():
        meta = json.loads((zarr_dir / ".zarray").read_text(encoding="utf-8"))
        dtype = str(meta.get("dtype", "<f8"))
        fmt_char = "f" if dtype.endswith("f4") else "d"
        width = 4 if fmt_char == "f" else 8
        endian = ">" if dtype.startswith(">") else "<"
        last_key = "0.0.0"
        samples_csv = zarr_dir / "samples.csv"
        if samples_csv.is_file():
            with samples_csv.open(encoding="utf-8", newline="") as handle:
                for row in csv.DictReader(handle):
                    if row.get("chunk_key"):
                        last_key = str(row["chunk_key"])
        raw = (zarr_dir / last_key).read_bytes()
        expected_bytes = 3 * count * width
        if len(raw) != expected_bytes:
            raise ValueError(f"Expected {expected_bytes} bytes in H_demag chunk, got {len(raw)}")
        unpacked = struct.unpack(f"{endian}{3 * count}{fmt_char}", raw)
        xs = unpacked[0:count]
        ys = unpacked[count : 2 * count]
        zs = unpacked[2 * count : 3 * count]
        return [(float(xs[i]), float(ys[i]), float(zs[i])) for i in range(count)]

    json_dir = root / "fields" / "H_demag"
    if json_dir.is_dir():
        snaps = sorted(json_dir.glob("step_*.json"))
        if snaps:
            doc = json.loads(snaps[-1].read_text(encoding="utf-8"))
            vals = doc.get("values") or []
            if vals and isinstance(vals[0], (list, tuple)):
                return [(float(v[0]), float(v[1]), float(v[2])) for v in vals]
            if len(vals) == 3 * count:
                return [
                    (float(vals[3 * i]), float(vals[3 * i + 1]), float(vals[3 * i + 2]))
                    for i in range(count)
                ]
    raise FileNotFoundError(f"Native H_demag field not found under {root}")


def compute_observables(results: list[dict[str, Any]], script_globals: dict[str, Any]) -> dict[str, Any]:
    mu0 = float(script_globals.get("MU0", 4.0e-7 * math.pi))
    radius = float(script_globals.get("RADIUS", 50.0e-9))
    ms = float(script_globals.get("MS", 800.0e3))

    exact_volume = (4.0 / 3.0) * math.pi * (radius ** 3)
    exact_n = 1.0 / 3.0
    exact_hz = -exact_n * ms
    exact_h_vec = (0.0, 0.0, exact_hz)
    exact_e_demag = (1.0 / 6.0) * mu0 * (ms ** 2) * exact_volume

    stage = results[-1]
    res_obj = stage["result"]
    steps = stage.get("steps") or getattr(res_obj, "steps", None) or []
    if not steps:
        raise ValueError("Expected at least one step sample for demag-sphere-analytic")
    e_demag_val = float(getattr(steps[-1], "e_demag"))

    root = Path(res_obj.output_dir)
    if not (root / "metadata.json").is_file() and (root / "artifacts" / "metadata.json").is_file():
        root = root / "artifacts"

    metadata = json.loads((root / "metadata.json").read_text(encoding="utf-8"))
    layout = metadata.get("artifact_layout") or {}
    plan = (metadata.get("execution_plan") or {}).get("backend_plan") or {}
    backend = str(layout.get("backend") or plan.get("kind") or "fem")

    if backend == "fem":
        mesh = plan["mesh"]
        weights = _fem_magnetic_node_weights(mesh, plan.get("mesh_parts") or [])
        sample_count = len(mesh["nodes"])
    else:
        cell_size = layout.get("cell_size") or plan.get("cell_size")
        cell_vol = float(cell_size[0]) * float(cell_size[1]) * float(cell_size[2])
        mask = layout.get("active_mask") or plan.get("active_mask")
        if isinstance(mask, list) and mask:
            sample_count = len(mask)
            weights = [cell_vol if bool(flag) else 0.0 for flag in mask]
        else:
            grid_cells = layout.get("grid_cells") or (plan.get("grid") or {}).get("cells")
            sample_count = int(grid_cells[0]) * int(grid_cells[1]) * int(grid_cells[2])
            weights = [cell_vol] * sample_count

    h_vecs = _read_h_demag_vectors(root, sample_count)
    weighted_vol = sum(w for w in weights if w > 0.0)
    if weighted_vol <= 0.0:
        raise ValueError("Zero active magnetic volume in demag-sphere-analytic")

    mean_hx = sum(w * h[0] for w, h in zip(weights, h_vecs) if w > 0.0) / weighted_vol
    mean_hy = sum(w * h[1] for w, h in zip(weights, h_vecs) if w > 0.0) / weighted_vol
    mean_hz = sum(w * h[2] for w, h in zip(weights, h_vecs) if w > 0.0) / weighted_vol

    err_sq = sum(
        w * ((h[0] - exact_h_vec[0]) ** 2 + (h[1] - exact_h_vec[1]) ** 2 + (h[2] - exact_h_vec[2]) ** 2)
        for w, h in zip(weights, h_vecs)
        if w > 0.0
    )
    ref_sq = weighted_vol * (exact_hz ** 2)
    h_rel_l2_err = math.sqrt(err_sq / ref_sq)
    e_rel_err = abs(e_demag_val - exact_e_demag) / abs(exact_e_demag)
    n_eff = (2.0 * e_demag_val) / (mu0 * ms * ms * weighted_vol)
    n_rel_err = abs(n_eff - exact_n) / exact_n

    vol_rel_err = abs(weighted_vol - exact_volume) / exact_volume
    fidelity_checks = [
        {
            "check_id": "prescribed_sphere_volume_envelope",
            "label": "Discretized magnetic sphere volume within 10% of (4/3) pi R^3",
            "expected": 0.10,
            "observed": vol_rel_err,
            "passed": vol_rel_err <= 0.10,
            "severity": "error",
        }
    ]

    return {
        "observables": {
            "e_demag_final": e_demag_val,
            "e_demag_analytic_j": exact_e_demag,
            "e_demag_rel_err": e_rel_err,
            "h_demag_vec_apm": [mean_hx, mean_hy, mean_hz],
            "h_demag_z_apm": mean_hz,
            "h_demag_rel_l2_err": h_rel_l2_err,
            "n_demag_eff": n_eff,
            "n_demag_rel_err": n_rel_err,
            "magnetic_volume_m3": weighted_vol,
        },
        "fidelity_checks": fidelity_checks,
    }
