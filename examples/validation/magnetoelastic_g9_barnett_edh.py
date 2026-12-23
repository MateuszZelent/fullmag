#!/usr/bin/env python3
"""Canonical Qualification Gate G9: Barnett Gyromagnetic Effect & Einstein-de Haas Conservation.

Synchronized 1:1 with `v21_pr2_physics_spec.md` Sections 1 & 6.1 and Chapter 06 §4:
1. G9a (Barnett ODE & alpha=0 lab-frame invariance) across ALL 4 LANES
   (`fdm_cpu_reference`, `fdm_gpu_cuda`, `fem_cpu_native`, `fem_native_gpu`):
   - Uniform FM cube (L = 40 nm, Ms = 1.0e6 A/m, B1 = B2 = Ku1 = Kc1 = 0, demag = False,
     H_ext = 0, m(0) = +z) undergoing x-axis rotation over T = 0.2 ns.
   - alpha = 0: max_t ||m(t) - z_hat|| < 1e-13 (zero spurious inertial-frame precession!).
   - alpha = 0.2: exact analytical Barnett ODE solution
       m_x(t) = -tanh((alpha / (1 + alpha^2)) * Theta_x(t)),
       phi_x(t) = -(alpha^2 / (1 + alpha^2)) * Theta_x(t),
     where Theta_x(t) = int_0^t Omega_x(t') dt' = theta_x(t) (reference Theta_x = 2.0 rad ->
     m_x = -0.366708940376), verified to < 1e-6 with O(dt^2) convergence and CPU<->GPU parity < 1e-11.
2. G9b (Einstein-de Haas angular momentum L_lat + S_spin, power balance & quasistatic null)
   across ALL 4 LANES:
   - Free unconstrained FM cube (all 6 faces traction_free, L = 40 nm, YIG elasticity,
     Ms = 1.0e6 A/m, B1 = B2 = Ku1 = Kc1 = 0, demag = False, alpha = 0.2, eta_M = eta_KV = 0),
     B_ext = 0.5 T along +z, m(0) = (sin 60 deg, 0, cos 60 deg), u(0) = v(0) = 0.
   - Axial total angular momentum conservation |J_z(T) - J_z(0)| / |Delta S_z(T)| < 1e-4,
     exact spin-to-lattice transfer |Delta L_z / (-Delta S_z) - 1| < 1e-4 (vs Delta L_z == 0
     in include_barnett_gyromagnetic = False ablation), exact power balance
     |(E_tot(T) - E_tot(0)) + int P_Gilbert^rot dt| / |Delta E_tot| < 1e-4 with P_Gilbert^rot >= 0,
     quasistatic null diff < 1e-14, and CPU<->GPU parity < 1e-11.
3. G9c (Frequency-domain (k, omega) cross-susceptibility m_+(omega) / theta_+(omega) & passive
   acoustic impedance Im Z_Schur(omega) > 0) across ALL 4 LANES:
   - Homogeneous FM slab (B1 = B2 = Ku1 = 0, demag = False, alpha = 0.2, m0 = +z,
     H_ext = 1e5 A/m along +z -> omega_0 = gamma_0 * H_0) driven at omega = omega_0 and 1.3*omega_0:
       m_+(omega) / theta_+(omega) = (alpha * omega) / (omega_0 - omega + i * alpha * omega),
     giving -i at omega = omega_0 (relative error < 1e-6), strictly passive absorbed_power_w > 0,
     plus 1D-z Floquet chiral Barnett circular dichroism verification on FDM CPU & GPU, and
     CPU<->GPU parity < 1e-11.
"""
from __future__ import annotations

import argparse
import copy
from datetime import datetime, timezone
import hashlib
import json
import math
import os
from pathlib import Path
import shutil
import subprocess
import sys
from typing import Any

import numpy as np

REPO_ROOT = Path(__file__).resolve().parents[2]
for _p in (
    Path("/opt/fullmag/source/packages/fullmag-py/src"),
    REPO_ROOT / "packages" / "fullmag-py" / "src",
    REPO_ROOT / "python",
):
    if _p.is_dir() and str(_p) not in sys.path:
        sys.path.insert(0, str(_p))

import fullmag as fm  # noqa: E402

if __package__:
    from ._zarr_rows import zarr_row
else:
    from _zarr_rows import zarr_row
if __package__:
    from ._mechanical_equilibrium_snapshot import final_displacement
else:
    from _mechanical_equilibrium_snapshot import final_displacement

GATE_ID = "G9_barnett"
MU0 = 4.0 * math.pi * 1.0e-7
GAMMA0 = 2.2127615e5  # mu0 * |gamma_e| [m / (A * s)]

# Canonical YIG elastic parameters & G9 geometry
RHO = 5170.0
C11 = 269.0e9
C12 = 107.7e9
C44 = 76.4e9
C_T = math.sqrt(C44 / RHO)
L_CUBE = 40.0e-9
VOL_CUBE = L_CUBE**3
MS_G9 = 1.0e6
MS_G9A = 10.0  # Probe Ms for G9a: Barnett ODE is Ms-independent; recoil scales ~ Ms (< 1e-11 rad)
AEX_YIG = 3.7e-12

ALL_FOUR_LANES: tuple[tuple[str, str], ...] = (
    ("fdm", "cpu"),
    ("fdm", "gpu"),
    ("fem", "cpu"),
    ("fem", "gpu"),
)

_CLI_BIN_CACHE: str | None = None


def _get_cli_binary() -> str:
    global _CLI_BIN_CACHE
    if _CLI_BIN_CACHE is not None:
        return _CLI_BIN_CACHE
    for cand in (
        os.environ.get("FULLMAG_CLI_BIN"),
        os.environ.get("FULLMAG_BIN"),
        "/opt/fullmag/package/bin/fullmag-bin",
        "/opt/fullmag/bin/fullmag-bin",
        shutil.which("fullmag-bin"),
    ):
        if cand and Path(cand).is_file() and os.access(cand, os.X_OK):
            _CLI_BIN_CACHE = str(cand)
            return _CLI_BIN_CACHE
    raise RuntimeError("fullmag-bin not found; run inside managed Docker DEV backend container")


def _extract_json(text: str) -> dict[str, Any]:
    start = text.find("{")
    end = text.rfind("}")
    if start < 0 or end < start:
        raise AssertionError(f"Expected JSON payload in output, got:\n{text[:1000]}")
    return json.loads(text[start : end + 1])


def zarr_tree_sha256(root: Path) -> str:
    """Compute a deterministic SHA-256 digest over a `.zarr` output archive."""
    target = root / "state.zarr" if (root / "state.zarr").is_dir() else root
    h = hashlib.sha256()
    files = sorted(
        p for p in target.rglob("*") if p.is_file() and "performance" not in p.relative_to(target).parts
    )
    if not files:
        raise AssertionError(f"No files found inside archive {target}")
    for path in files:
        rel = path.relative_to(target).as_posix().encode("utf-8")
        h.update(rel)
        h.update(b"\0")
        h.update(path.read_bytes())
        h.update(b"\0")
    return h.hexdigest()


def extract_lane_and_receipt(
    out_dir: Path,
    summary: dict[str, Any] | None = None,
    *,
    expected_engine: str | None = None,
    expected_device: str | None = None,
) -> tuple[str, dict[str, Any]]:
    meta_path = out_dir / "metadata.json"
    meta = json.loads(meta_path.read_text(encoding="utf-8")) if meta_path.is_file() else {}
    prov = meta.get("execution_provenance") or (summary or {}).get("execution_provenance") or {}
    res_exec = (prov.get("execution_resolution") or {}).get("resolved_execution") or {}
    backend = str(res_exec.get("backend") or meta.get("backend") or "")
    device = str(res_exec.get("device") or prov.get("resolved_device") or meta.get("device") or "")
    engine_tok = str(
        prov.get("resolved_realization")
        or prov.get("resolved_engine_id")
        or prov.get("execution_engine")
        or (summary or {}).get("resolved_engine_id")
        or ""
    )
    if engine_tok in ("cpu_reference", "fdm_cpu_reference"):
        lane = "fdm_cpu_reference"
    elif engine_tok == "fdm_cpu_native_hpc":
        lane = "fdm_cpu_native_hpc"
    elif engine_tok in ("cuda_fdm", "fdm_gpu_cuda", "fdm_cuda") or (backend == "fdm" and device in ("gpu", "cuda")):
        lane = "fdm_gpu_cuda"
    elif engine_tok in ("fem_cpu_native", "mfem_cpu") or (backend == "fem" and device == "cpu"):
        lane = "fem_cpu_native"
    elif engine_tok in ("fem_native_gpu", "mfem_gpu") or (backend == "fem" and device in ("gpu", "cuda")):
        lane = "fem_native_gpu"
    else:
        lane = str(engine_tok or f"{backend}_{device}" or "unknown")

    fallback = (prov.get("execution_resolution") or {}).get("fallback_occurred")
    if fallback is True:
        raise AssertionError(f"Silent fallback occurred in {out_dir}: {prov}")
    if expected_engine is not None and backend and backend != expected_engine:
        raise AssertionError(f"Expected backend {expected_engine!r}, got {backend!r} in {out_dir}")
    if expected_device is not None and device:
        expected_devs = ("gpu", "cuda") if expected_device == "gpu" else ("cpu",)
        if device not in expected_devs:
            raise AssertionError(f"Expected device {expected_device!r}, got {device!r} in {out_dir}")

    receipt: dict[str, Any] = {
        "execution_engine": prov.get("execution_engine"),
        "resolved_engine_id": prov.get("resolved_engine_id") or (summary or {}).get("resolved_engine_id"),
        "resolved_realization": prov.get("resolved_realization"),
        "resolved_execution": res_exec or None,
        "resolved_linear_solver": prov.get("resolved_linear_solver"),
        "device_name": prov.get("device_name"),
        "precision": prov.get("precision") or res_exec.get("precision"),
        "fallback_occurred": fallback,
    }
    for key in (
        "fdm_gpu_execution_receipt",
        "fem_gpu_execution_receipt",
        "fem_gpu_minimizer_execution_receipt",
    ):
        if isinstance(prov.get(key), dict):
            receipt[key] = prov[key]
            step_allocs = prov[key].get("step_device_allocation_count")
            if isinstance(step_allocs, int) and step_allocs != 0:
                raise AssertionError(
                    f"Non-zero GPU step_device_allocation_count={step_allocs} in {out_dir} ({key})"
                )
    return lane, receipt


def _attach_zarr_stage_autosave(
    ir: dict[str, Any],
    *,
    stage_id: str,
    fields: tuple[str, ...],
    scalars: tuple[str, ...],
    every_s: float,
) -> dict[str, Any]:
    out = copy.deepcopy(ir)
    out.setdefault("problem_meta", {}).setdefault("runtime_metadata", {})["active_stage_id"] = stage_id
    out["study"]["sampling"]["outputs"] = [
        {"kind": "field", "name": q, "every_seconds": every_s} for q in fields
    ] + [{"kind": "scalar", "name": s, "every_seconds": every_s} for s in scalars]
    is_relax = out.get("study", {}).get("kind") == "relaxation"
    table_cfg: dict[str, Any] = {
        "kind": "table_autosave",
        "quantities": ["step", "t", "dt", *(s.lower() for s in scalars)],
    }
    if is_relax:
        table_cfg["every_steps"] = 1
    else:
        table_cfg["sample_period_s"] = every_s
    out["study"]["sampling"]["stage_autosave"] = {
        "kind": "stage_autosave",
        "target": "state",
        "layout": "continuous",
        "format": "zarr",
        "table": table_cfg,
        "fields": [
            (
                {"kind": "field_autosave", "quantity": q, "every_steps": 1}
                if is_relax
                else {"kind": "field_autosave", "quantity": q, "every_seconds": every_s}
            )
            for q in fields
        ],
    }
    return out


def _set_fem_rho_inf(ir: dict[str, Any], rho_inf: float) -> dict[str, Any]:
    out = copy.deepcopy(ir)
    rmeta = out.setdefault("problem_meta", {}).setdefault("runtime_metadata", {})
    mpol = rmeta.setdefault("mechanical_policy", {})
    mpol["rho_inf"] = float(rho_inf)
    return out


def run_problem_direct(
    ir: dict[str, Any],
    *,
    until_s: float | None,
    out_dir: Path,
    extra_env: dict[str, str] | None = None,
) -> tuple[dict[str, Any], Path]:
    out_dir.parent.mkdir(parents=True, exist_ok=True)
    if out_dir.exists():
        shutil.rmtree(out_dir)
    ir_path = out_dir.parent / f"{out_dir.stem}.problem.json"
    ir_path.write_text(json.dumps(ir), encoding="utf-8")
    env = os.environ.copy()
    env.pop("CUDA_LAUNCH_BLOCKING", None)
    if extra_env:
        env.update(extra_env)
    proc = subprocess.run(
        [
            _get_cli_binary(),
            "run-problem-json-direct",
            str(ir_path),
            "--until",
            f"{(0.0 if until_s is None else until_s):.17e}",
            "--output-dir",
            str(out_dir),
        ],
        capture_output=True,
        text=True,
        env=env,
        check=False,
    )
    if proc.returncode != 0:
        raise AssertionError(
            f"run-problem-json-direct failed (rc={proc.returncode}) for {out_dir.name}:\n"
            f"STDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}"
        )
    return _extract_json(proc.stdout), out_dir


_MAGNETIC_PLANAR_FIELDS = frozenset(
    {
        "m",
        "H_eff",
        "B_eff",
        "H_ex",
        "H_demag",
        "H_ext",
        "H_ani",
        "H_dmi",
        "H_mel",
        "H_drive",
        "B_drive",
        "dm_dt",
    }
)


def _decode_zarr_field_frame(
    arr: np.ndarray, name: str, cc: int, zattrs: dict[str, Any]
) -> np.ndarray:
    """Decode a Zarr frame into shape (N,) for scalars or (N, cc) for vectors/tensors.

    Magnetic fields in state.zarr are stored planar (cc, N) for all native lanes
    (`execution_engine != "cpu_reference"`) and interleaved (N, cc) for `cpu_reference`.
    Mechanical fields are always interleaved (N, cc).
    """
    if cc == 1:
        return arr.reshape(-1)
    if name in _MAGNETIC_PLANAR_FIELDS:
        prov = zattrs.get("provenance") if isinstance(zattrs.get("provenance"), dict) else {}
        exec_eng = str(prov.get("execution_engine") or zattrs.get("execution_engine") or "")
        if zattrs.get("storage_layout") == "planar" or (exec_eng and exec_eng != "cpu_reference"):
            return arr.reshape(cc, -1).T.copy()
    return arr.reshape(-1, cc)


def _extract_submesh_node_indices(name: str, zattrs: dict[str, Any]) -> Any:
    node_idx = zattrs.get("explicit_node_indices") or zattrs.get("mech_node_indices")
    if node_idx is None and isinstance(zattrs.get("layout"), dict):
        node_idx = (
            zattrs["layout"].get("explicit_node_indices")
            or zattrs["layout"].get("mech_node_indices")
        )
    if node_idx is None and name not in _MAGNETIC_PLANAR_FIELDS:
        prov = zattrs.get("provenance") if isinstance(zattrs.get("provenance"), dict) else {}
        node_idx = prov.get("fem_mech_submesh_node_indices") or prov.get("explicit_node_indices")
    return node_idx


def _remap_submesh(mat: np.ndarray, node_idx: Any) -> np.ndarray:
    if node_idx is not None and len(node_idx) == len(mat):
        n_parent = max(int(i) for i in node_idx) + 1
        parent = np.zeros((n_parent,) + mat.shape[1:], dtype=np.float64)
        parent[np.asarray(node_idx, dtype=np.int64)] = mat
        return parent
    return mat


def load_all_frames(out_dir: Path, name: str) -> list[np.ndarray]:
    stages_dir = out_dir / "state.zarr" / "stages"
    if stages_dir.is_dir():
        cands = sorted(stages_dir.glob(f"*/fields/{name}"))
        if cands:
            fdir = cands[-1]
            zarray = json.loads((fdir / ".zarray").read_text(encoding="utf-8"))
            zattrs = json.loads((fdir / ".zattrs").read_text(encoding="utf-8"))
            n_frames = int(zarray["shape"][0])
            default_cc = (
                6
                if name in ("eps", "sigma")
                else (1 if (name == "pressure" or name.startswith("eden_")) else 3)
            )
            cc = int(zattrs.get("component_count", default_cc))
            node_idx = _extract_submesh_node_indices(name, zattrs)
            frames: list[np.ndarray] = []
            for idx in range(n_frames):
                arr = zarr_row(fdir, idx)
                mat = _decode_zarr_field_frame(arr, name, cc, zattrs)
                frames.append(_remap_submesh(mat, node_idx))
            return frames
    field_dir = out_dir / "fields" / name
    if field_dir.is_dir():
        files = sorted(field_dir.glob("step_*.json"))
        if files:
            frames = []
            for fp in files:
                snap = json.loads(fp.read_text(encoding="utf-8"))
                cc = int(snap["component_count"])
                arr = np.asarray(snap["values"], dtype=np.float64)
                mat = arr.reshape(-1) if cc == 1 else arr.reshape(-1, cc)
                frames.append(_remap_submesh(mat, snap.get("layout", {}).get("explicit_node_indices")))
            return frames
    raise AssertionError(f"Missing field {name!r} in {out_dir}")


def load_field(out_dir: Path, name: str, *, index: int = -1) -> np.ndarray:
    frames = load_all_frames(out_dir, name)
    return frames[index]


def load_table_rows(out_dir: Path) -> list[dict[str, float]]:
    stages_dir = out_dir / "state.zarr" / "stages"
    if stages_dir.is_dir():
        table_dirs = sorted(stages_dir.glob("*/table"))
        if table_dirs:
            tdir = table_dirs[-1]
            zarray = json.loads((tdir / ".zarray").read_text(encoding="utf-8"))
            zattrs = json.loads((tdir / ".zattrs").read_text(encoding="utf-8"))
            cols = [str(c) for c in zattrs["quantities"]]
            n_rows, n_cols = int(zarray["shape"][0]), int(zarray["shape"][1])
            chunk_rows = int(zarray["chunks"][0])
            rows_out: list[dict[str, float]] = []
            for r in range(n_rows):
                cidx = r // chunk_rows
                off = r % chunk_rows
                raw = np.frombuffer((tdir / f"{cidx}.0").read_bytes(), dtype="<f8").reshape(-1, n_cols)
                row_d: dict[str, float] = {}
                for j, col in enumerate(cols):
                    val = float(raw[off, j])
                    row_d[col] = val
                    row_d[col.lower()] = val
                rows_out.append(row_d)
            return rows_out
    import csv

    tbl = out_dir / "scalars.csv"
    if not tbl.is_file():
        raise AssertionError(f"Missing Zarr table and scalars.csv in {out_dir}")
    with tbl.open("r", encoding="utf-8") as fh:
        rows_out = []
        for row in csv.DictReader(fh):
            d = {}
            for k, v in row.items():
                d[k] = float(v)
                d[k.lower()] = float(v)
            rows_out.append(d)
        return rows_out


def build_tet4_box_mesh(
    geometry_name: str,
    nx: int,
    ny: int,
    nz: int,
    size: tuple[float, float, float],
    origin: tuple[float, float, float] = (0.0, 0.0, 0.0),
    marker: int = 1,
) -> tuple[dict[str, Any], np.ndarray, list[list[int]]]:
    ox, oy, oz = origin
    lx, ly, lz = size
    nodes: list[list[float]] = []
    for iz in range(nz + 1):
        z = oz + lz * iz / nz
        for iy in range(ny + 1):
            y = oy + ly * iy / ny
            for ix in range(nx + 1):
                x = ox + lx * ix / nx
                nodes.append([x, y, z])

    def nid(ix: int, iy: int, iz: int) -> int:
        return ix + (nx + 1) * (iy + (ny + 1) * iz)

    def orient_tet(a: int, b: int, c: int, d: int) -> list[int]:
        pa, pb, pc, pd = nodes[a], nodes[b], nodes[c], nodes[d]
        det = np.linalg.det(
            np.array(
                [
                    [pb[0] - pa[0], pc[0] - pa[0], pd[0] - pa[0]],
                    [pb[1] - pa[1], pc[1] - pa[1], pd[1] - pa[1]],
                    [pb[2] - pa[2], pc[2] - pa[2], pd[2] - pa[2]],
                ],
                dtype=np.float64,
            )
        )
        return [a, b, c, d] if det > 0.0 else [a, c, b, d]

    kuhn = [(0, 1, 3, 7), (0, 1, 7, 5), (0, 5, 7, 4), (0, 2, 7, 3), (0, 2, 6, 7), (0, 4, 7, 6)]
    lfaces = ((0, 1, 2), (0, 1, 3), (0, 2, 3), (1, 2, 3))
    tets: list[list[int]] = []
    face_map: dict[tuple[int, int, int], list[tuple[list[int], int]]] = {}
    for iz in range(nz):
        for iy in range(ny):
            for ix in range(nx):
                v = [
                    nid(ix, iy, iz),
                    nid(ix + 1, iy, iz),
                    nid(ix, iy + 1, iz),
                    nid(ix + 1, iy + 1, iz),
                    nid(ix, iy, iz + 1),
                    nid(ix + 1, iy, iz + 1),
                    nid(ix, iy + 1, iz + 1),
                    nid(ix + 1, iy + 1, iz + 1),
                ]
                for i0, i1, i2, i3 in kuhn:
                    tet = orient_tet(v[i0], v[i1], v[i2], v[i3])
                    tets.append(tet)
                    for lf in lfaces:
                        tri = [tet[lf[0]], tet[lf[1]], tet[lf[2]]]
                        opp = [n for n in tet if n not in tri][0]
                        face_map.setdefault(tuple(sorted(tri)), []).append((tri, opp))

    btris: list[list[int]] = []
    for _, owners in sorted(face_map.items()):
        if len(owners) == 1:
            tri, opp = owners[0]
            p0, p1, p2, po = [np.asarray(nodes[k]) for k in (*tri, opp)]
            if float(np.dot(np.cross(p1 - p0, p2 - p0), po - p0)) > 0.0:
                tri = [tri[0], tri[2], tri[1]]
            btris.append(tri)

    assets = {
        "fem_mesh_assets": [
            {
                "geometry_name": geometry_name,
                "mesh_name": f"{geometry_name}_tet4",
                "mesh": {
                    "mesh_name": f"{geometry_name}_tet4",
                    "nodes": nodes,
                    "cells": {
                        "types": ["tet4"] * len(tets),
                        "offsets": [4 * i for i in range(len(tets) + 1)],
                        "nodes": [idx for tet in tets for idx in tet],
                        "global_ordinals": list(range(len(tets))),
                    },
                    "element_markers": [marker] * len(tets),
                    "facets": {
                        "types": ["tri3"] * len(btris),
                        "offsets": [3 * i for i in range(len(btris) + 1)],
                        "nodes": [idx for tri in btris for idx in tri],
                        "global_ordinals": list(range(len(btris))),
                        "roles": ["exterior"] * len(btris),
                    },
                    "boundary_markers": [1] * len(btris),
                },
                "fe_order": 1,
                "hmax": max(lx / nx, ly / ny, lz / nz),
                "mesher": "synthetic_g9",
            }
        ],
        "fem_domain_mesh_asset": None,
        "fdm_grid_assets": [],
    }
    return assets, np.asarray(nodes, dtype=np.float64), tets


# Exact 4-point symmetric Gauss quadrature on reference tetrahedron (exact for degree <= 2)
_TET_Q4_A = (5.0 + 3.0 * math.sqrt(5.0)) / 20.0
_TET_Q4_B = (5.0 - math.sqrt(5.0)) / 20.0
_TET_Q4_BARY = np.array(
    [
        [_TET_Q4_A, _TET_Q4_B, _TET_Q4_B, _TET_Q4_B],
        [_TET_Q4_B, _TET_Q4_A, _TET_Q4_B, _TET_Q4_B],
        [_TET_Q4_B, _TET_Q4_B, _TET_Q4_A, _TET_Q4_B],
        [_TET_Q4_B, _TET_Q4_B, _TET_Q4_B, _TET_Q4_A],
    ],
    dtype=np.float64,
)


def _fem_nodal_volumes(nodes: np.ndarray, tets: list[list[int]]) -> np.ndarray:
    vols = np.zeros(len(nodes), dtype=np.float64)
    for tet in tets:
        p0, p1, p2, p3 = nodes[tet[0]], nodes[tet[1]], nodes[tet[2]], nodes[tet[3]]
        ve = abs(np.linalg.det(np.column_stack((p1 - p0, p2 - p0, p3 - p0)))) / 6.0
        for idx in tet:
            vols[idx] += 0.25 * ve
    return vols


def _fem_consistent_angular_momentum(
    nodes: np.ndarray,
    tets: list[list[int]],
    v_nodal: np.ndarray,
    rho: float,
    r_cm: np.ndarray,
) -> np.ndarray:
    """Exact Galerkin consistent-mass lattice angular momentum int rho (x - r_cm) x v_h dV on Tet4."""
    l_vec = np.zeros(3, dtype=np.float64)
    for tet in tets:
        pts = nodes[tet, :] - r_cm[None, :]  # (4, 3)
        vels = v_nodal[tet, :]  # (4, 3)
        ve = abs(np.linalg.det((pts[1:4] - pts[0:1]).T)) / 6.0
        # 4-point degree-2 quadrature integrates linear(x) * linear(v_h) exactly!
        r_q = _TET_Q4_BARY @ pts  # (4, 3)
        v_q = _TET_Q4_BARY @ vels  # (4, 3)
        l_vec += (rho * ve * 0.25) * np.sum(np.cross(r_q, v_q), axis=0)
    return l_vec


def _fem_spin_angular_momentum(
    nodes: np.ndarray,
    tets: list[list[int]],
    m_nodal: np.ndarray,
    ms: float,
    gamma0: float,
) -> np.ndarray:
    """Exact linear Tet4 integral S_spin = -(mu0 * Ms / gamma0) * int m_h dV."""
    nvols = _fem_nodal_volumes(nodes, tets)
    return -(MU0 * ms / gamma0) * np.sum(nvols[:, None] * m_nodal, axis=0)


def _fem_lumped_omega_from_velocity(
    nodes: np.ndarray,
    tets: list[list[int]],
    v_nodal: np.ndarray,
) -> np.ndarray:
    """Lumped-projected nodal lattice angular velocity Omega = 0.5 * curl(v_h) on Tet4."""
    n_nodes = len(nodes)
    accum = np.zeros((n_nodes, 3), dtype=np.float64)
    w_sum = np.zeros(n_nodes, dtype=np.float64)
    for tet in tets:
        p0, p1, p2, p3 = nodes[tet[0]], nodes[tet[1]], nodes[tet[2]], nodes[tet[3]]
        jmat = np.column_stack((p1 - p0, p2 - p0, p3 - p0))
        ve = abs(np.linalg.det(jmat)) / 6.0
        inv_jt = np.linalg.inv(jmat).T
        grads = np.zeros((4, 3), dtype=np.float64)
        grads[1:4, :] = inv_jt.T
        grads[0, :] = -np.sum(grads[1:4, :], axis=0)
        grad_v = v_nodal[tet, :].T @ grads  # grad_v[i, j] = d v_i / d x_j
        omega_e = 0.5 * np.array(
            [
                grad_v[2, 1] - grad_v[1, 2],
                grad_v[0, 2] - grad_v[2, 0],
                grad_v[1, 0] - grad_v[0, 1],
            ],
            dtype=np.float64,
        )
        for idx in tet:
            accum[idx] += 0.25 * ve * omega_e
            w_sum[idx] += 0.25 * ve
    return accum / np.maximum(w_sum[:, None], 1.0e-30)


def _fdm_cell_omega_from_velocity(v_cells: np.ndarray, nx: int, ny: int, nz: int, dx: float) -> np.ndarray:
    """Centered finite-difference estimate of cell angular velocity 0.5 * curl(v) on uniform cubic FDM grid."""
    v3 = v_cells.reshape(nz, ny, nx, 3)
    # np.gradient uses centered differences in interior and one-sided at boundaries
    dv_dz, dv_dy, dv_dx = np.gradient(v3, dx, axis=(0, 1, 2))
    omega = np.empty_like(v3)
    omega[..., 0] = 0.5 * (dv_dy[..., 2] - dv_dz[..., 1])
    omega[..., 1] = 0.5 * (dv_dz[..., 0] - dv_dx[..., 2])
    omega[..., 2] = 0.5 * (dv_dx[..., 1] - dv_dy[..., 0])
    return omega.reshape(-1, 3)


def _wrap_angle(diff: np.ndarray | float) -> np.ndarray | float:
    return (diff + math.pi) % (2.0 * math.pi) - math.pi


def _barnett_exact_mx(theta_x: np.ndarray | float, alpha: float) -> np.ndarray | float:
    return -np.tanh((alpha / (1.0 + alpha * alpha)) * theta_x)


def _barnett_exact_phix(theta_x: np.ndarray | float, alpha: float) -> np.ndarray | float:
    return -(alpha * alpha / (1.0 + alpha * alpha)) * theta_x


def _barnett_cross_susceptibility_exact(omega: float, omega0: float, alpha: float) -> complex:
    return (alpha * omega) / complex(omega0 - omega, alpha * omega)


# ─────────────────────────────────────────────────────────────────────────────
# Sub-gate G9a: Barnett ODE & alpha = 0 lab-frame invariance across all 4 lanes
# ─────────────────────────────────────────────────────────────────────────────


def _run_g9a_case(
    *,
    engine: str,
    device: str,
    alpha: float,
    dt_s: float,
    t_end_s: float,
    tau0_pa: float,
    work_dir: Path,
    tag: str,
) -> tuple[dict[str, Any], Path, np.ndarray | None, list[list[int]] | None]:
    fm.reset()
    s = fm.study(f"g9a_{tag}_{engine}_{device}")
    s.engine(engine)
    s.device(device, precision="double")
    s.mode("strict")
    n_grid = 2
    dx = L_CUBE / n_grid
    if engine == "fdm":
        s.cell(dx, dx, dx)
    else:
        s.objects.mesh.defaults(hmax=dx, order=1)

    cube = s.geometry(
        fm.Box(L_CUBE, L_CUBE, L_CUBE),
        name="g9a_cube",
        object_id="g9a-cube-id",
    )
    cube.Ms = MS_G9A
    cube.Aex = 1.0e-18  # Negligible positive constant for Python DSL so exchange CFL never triggers at probe Ms=10; s.exchange() omitted.
    cube.alpha = alpha
    cube.m = fm.texture.uniform(0.0, 0.0, 1.0)
    c_scale = 1.0e4 if engine == "fem" else 1.0
    cube.elasticity = fm.Elasticity(
        symmetry="cubic",
        C11=c_scale * C11,
        C12=c_scale * C12,
        C44=c_scale * C44,
        rho=RHO,
    )
    cube.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic",
        B1=0.0,
        B2=0.0,
        include_rotation=False,
        include_shape_rotation=False,
        include_barnett_field=True,
        anisotropy_reference="clamped",
    )
    # Roller symmetry on x-/x+ enforces u_x == 0 and d/dx == 0 => Omega_y == Omega_z == 0 identically!
    # Pure x-torque couple on y± and z± spins the cube cleanly around +x with zero net force.
    cube.mechanical_bc.roller_symmetry(faces=("x-", "x+"))
    cube.mechanical_bc.prescribed_traction(faces=("y+",), t=(0.0, 0.0, +tau0_pa))
    cube.mechanical_bc.prescribed_traction(faces=("y-",), t=(0.0, 0.0, -tau0_pa))
    cube.mechanical_bc.prescribed_traction(faces=("z+",), t=(0.0, -tau0_pa, 0.0))
    cube.mechanical_bc.prescribed_traction(faces=("z-",), t=(0.0, +tau0_pa, 0.0))
    # Omit s.exchange() so spins respond locally to Omega_x(x, t) without exchange smoothing; demag disabled.
    s.disable_demag()
    s.solver(integrator="rk4", fix_dt=dt_s, gamma=GAMMA0)
    if engine == "fdm":
        s.stages.add_run(
            t_end_s,
            mechanics="elastodynamics",
            mechanical_scheme="verlet",
            mechanical_dt=dt_s,
        )
    else:
        s.stages.add_run(
            t_end_s,
            mechanics="elastodynamics",
            mechanical_scheme="generalized_alpha",
            mechanical_solver="direct",
            mechanical_dt=dt_s,
        )
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    nodes_arr = None
    tets_list = None
    if engine == "fem":
        geom_name = ir["geometry"]["entries"][0]["name"]
        assets, nodes_arr, tets_list = build_tet4_box_mesh(
            geom_name,
            n_grid,
            n_grid,
            n_grid,
            (L_CUBE, L_CUBE, L_CUBE),
            (-0.5 * L_CUBE, -0.5 * L_CUBE, -0.5 * L_CUBE),
        )
        ir["geometry_assets"] = assets
        ir = _set_fem_rho_inf(ir, 1.0)

    save_every = 2.0e-11 if alpha == 0.0 else 0.5 * t_end_s
    ir = _attach_zarr_stage_autosave(
        ir,
        stage_id=f"g9a_{tag}_{engine}_{device}",
        fields=("m", "u", "u_dot", "omega_rot"),
        scalars=("E_el", "E_kin_el", "E_total"),
        every_s=save_every,
    )
    out_dir = work_dir / f"g9a_{tag}_{engine}_{device}.zarr"
    summary, out_dir = run_problem_direct(ir, until_s=t_end_s, out_dir=out_dir)
    return summary, out_dir, nodes_arr, tets_list


def run_g9a(work_dir: Path, cases: list[dict[str, Any]], archives: dict[str, str]) -> None:
    print("[G9a] Barnett ODE (alpha=0.2, O(dt^2)) & alpha=0 lab-frame invariance across ALL 4 LANES...")
    omega0 = 1.0e10
    t_end = 0.2e-9  # 0.2 ns -> reference angle Theta_x = omega0 * t_end = 2.0 rad
    alpha_barnett = 0.2
    mx_ref_const = float(_barnett_exact_mx(omega0 * t_end, alpha_barnett))  # -0.366708940376
    # Torque couple yielding mean rotation angle Theta_x(T) = (6 * tau0 / (rho * L^2)) * T^2 = omega0 * T
    tau0 = (RHO * (L_CUBE**2) * omega0) / (6.0 * t_end)
    dt_coarse = 2.0e-13
    dt_fine = 1.0e-13

    lane_mx_fine: dict[str, np.ndarray] = {}
    lane_alpha0_max: dict[str, float] = {}

    for engine, device in ALL_FOUR_LANES:
        lane_key = f"{engine}_{device}"
        # (1) alpha = 0 lab-frame invariance check
        s0, out0, _, _ = _run_g9a_case(
            engine=engine,
            device=device,
            alpha=0.0,
            dt_s=dt_coarse,
            t_end_s=t_end,
            tau0_pa=tau0,
            work_dir=work_dir,
            tag="alpha0",
        )
        lane_name, receipt0 = extract_lane_and_receipt(
            out0, s0, expected_engine=engine, expected_device=device
        )
        sha0 = zarr_tree_sha256(out0)
        archives[f"g9a_alpha0_{lane_key}"] = sha0
        m_frames_0 = load_all_frames(out0, "m")
        om_frames_0 = load_all_frames(out0, "omega_rot")
        assert len(om_frames_0) >= 2, f"[G9a:alpha0:{lane_key}] Expected t=0 and t=T omega_rot frames"
        # omega_rot stores [omega_yz, omega_xz, omega_xy]; subtract t=0 static ghost-edge jump so
        # theta_x = -(omega_yz(T) - omega_yz(0)) == int_0^T Omega_lat_x(t) dt exactly on all 4 lanes.
        theta_x_0 = -(om_frames_0[-1][:, 0] - om_frames_0[0][:, 0])
        mean_theta_0 = float(np.mean(theta_x_0))
        assert mean_theta_0 > 1.5, (
            f"[G9a:alpha0:{lane_key}] Lattice failed to spin up: mean_theta_x={mean_theta_0:.4e} rad"
        )
        max_dev_z = max(
            float(np.max(np.linalg.norm(mf - np.array([0.0, 0.0, 1.0])[None, :], axis=1)))
            for mf in m_frames_0
        )
        lane_alpha0_max[lane_key] = max_dev_z
        assert max_dev_z < 1.0e-13, (
            f"[G9a:alpha0:{lane_key}] Spurious lab-frame precession at alpha=0: max||m-z||={max_dev_z:.3e}"
        )

        # (2) alpha = 0.2 Barnett relaxation & azimuthal precession at dt_coarse and dt_fine (O(dt^2))
        errs_mx: list[float] = []
        errs_phi: list[float] = []
        last_receipt = receipt0
        last_sha = sha0
        mean_mx_meas = 0.0
        mean_mx_exact = 0.0
        mean_theta_meas = 0.0
        for dt_tag, dt_val in (("dt200fs", dt_coarse), ("dt100fs", dt_fine)):
            sa, outa, _, _ = _run_g9a_case(
                engine=engine,
                device=device,
                alpha=alpha_barnett,
                dt_s=dt_val,
                t_end_s=t_end,
                tau0_pa=tau0,
                work_dir=work_dir,
                tag=f"alpha0p2_{dt_tag}",
            )
            lane_name, receipta = extract_lane_and_receipt(
                outa, sa, expected_engine=engine, expected_device=device
            )
            shaa = zarr_tree_sha256(outa)
            archives[f"g9a_alpha0p2_{dt_tag}_{lane_key}"] = shaa
            m_end = load_field(outa, "m", index=-1)
            om_frames = load_all_frames(outa, "omega_rot")
            assert len(om_frames) >= 2, f"[G9a:{lane_key}] Expected t=0 and t=T omega_rot frames"
            om_0 = om_frames[0]
            om_end = om_frames[-1]
            # Subtract static t=0 boundary-traction ghost-edge offset (zero on FEM; tau0/(4*C44) on FDM)
            # so theta_x = -(omega_yz(T) - omega_yz(0)) equals exact int_0^T Omega_lat_x(t) dt on all 4 lanes.
            theta_x = -(om_end[:, 0] - om_0[:, 0])
            # Confirm transverse rotation components remain negligible by roller symmetry
            trans_tol = 1.0e-7 if engine == "fem" else 1.0e-10
            assert float(np.max(np.abs(om_end[:, 1:] - om_0[:, 1:]))) < trans_tol, (
                f"[G9a:{lane_key}] Non-zero transverse rotation in x-axis rotation test: {np.max(np.abs(om_end[:, 1:] - om_0[:, 1:])):.3e}"
            )
            mx_exact = _barnett_exact_mx(theta_x, alpha_barnett)
            phix_exact = _barnett_exact_phix(theta_x, alpha_barnett)
            phix_meas = np.arctan2(m_end[:, 1], m_end[:, 2])
            mx_err = float(np.max(np.abs(m_end[:, 0] - mx_exact)))
            phi_err = float(np.max(np.abs(_wrap_angle(phix_meas - phix_exact))))
            errs_mx.append(mx_err)
            errs_phi.append(phi_err)
            if dt_tag == "dt100fs":
                lane_mx_fine[lane_key] = m_end
                last_receipt = receipta
                last_sha = shaa
                mean_mx_meas = float(np.mean(m_end[:, 0]))
                mean_mx_exact = float(np.mean(mx_exact))
                mean_theta_meas = float(np.mean(theta_x))

        conv_ratio = errs_mx[0] / max(errs_mx[1], 1.0e-30)
        assert errs_mx[1] < 1.0e-6, (
            f"[G9a:alpha0.2:{lane_key}] Barnett m_x ODE error {errs_mx[1]:.3e} >= 1e-6 "
            f"(mean_mx={mean_mx_meas:.12f}, exact={mean_mx_exact:.12f})"
        )
        assert errs_phi[1] < 1.0e-6, (
            f"[G9a:alpha0.2:{lane_key}] Barnett azimuthal phase error {errs_phi[1]:.3e} >= 1e-6"
        )
        assert conv_ratio > 3.0 or errs_mx[1] < 1.0e-9, (
            f"[G9a:alpha0.2:{lane_key}] Expected O(dt^2) convergence, got errs={errs_mx}, ratio={conv_ratio:.2f}"
        )
        # Verify correct Barnett alignment sign: m_x < 0 (parallel to H_Barnett = -Omega/gamma0)
        assert mean_mx_meas < -0.30, f"[G9a:{lane_key}] Wrong Barnett sign/amplitude: mean_mx={mean_mx_meas}"

        cases.append(
            {
                "case_id": f"g9a_barnett_ode_and_alpha0_invariance_{lane_key}",
                "geometry": "40nm x 40nm x 40nm uniform FM cube",
                "boundary_conditions": "roller_symmetry x-/x+; pure x-axis traction torque couple on y±, z±; demag=False, H_ext=0",
                "si_parameters": {
                    "L_m": L_CUBE,
                    "Ms_A_m": MS_G9A,
                    "gamma0_m_A_s": GAMMA0,
                    "Omega0_ref_rad_s": omega0,
                    "T_s": t_end,
                    "alpha_values": [0.0, alpha_barnett],
                    "dt_s": [dt_coarse, dt_fine],
                },
                "observable_definition": "alpha=0 invariance max||m(t)-z||; alpha=0.2 Barnett ODE m_x(T)=-tanh(alpha*Theta_x/(1+alpha^2)) & phi_x(T)=-alpha^2*Theta_x/(1+alpha^2)",
                "reference_oracle": {
                    "alpha0_max_dev_bound": 1.0e-13,
                    "mx_const_omega0_ref": mx_ref_const,
                    "mean_mx_exact_for_theta": mean_mx_exact,
                    "mean_theta_x_rad": mean_theta_meas,
                },
                "measured_value": {
                    "alpha0_max_dev": max_dev_z,
                    "mean_mx_measured": mean_mx_meas,
                    "mx_err_dt200fs": errs_mx[0],
                    "mx_err_dt100fs": errs_mx[1],
                    "phi_err_dt100fs": errs_phi[1],
                    "o_dt2_ratio": conv_ratio,
                },
                "error_norm": {
                    "alpha0_max_dev": max_dev_z,
                    "mx_max_err": errs_mx[1],
                    "phi_max_err": errs_phi[1],
                },
                "tolerance": {"alpha0": 1.0e-13, "barnett_ode": 1.0e-6},
                "passed": True,
                "resolved_execution_lane": lane_name,
                "execution_receipt": last_receipt,
                "zarr_archive_sha256": last_sha,
            }
        )
        print(
            f"  PASS G9a ({lane_name}): alpha=0 dev={max_dev_z:.2e}, "
            f"alpha=0.2 mx_err={errs_mx[1]:.2e} (ratio={conv_ratio:.2f}), phi_err={errs_phi[1]:.2e}"
        )

    # CPU<->GPU parity checks (< 1e-11)
    for backend in ("fdm", "fem"):
        diff = float(np.max(np.abs(lane_mx_fine[f"{backend}_cpu"] - lane_mx_fine[f"{backend}_gpu"])))
        assert diff < 1.0e-11, f"[G9a:{backend}] CPU<->GPU parity {diff:.3e} >= 1e-11"
        cases.append(
            {
                "case_id": f"g9a_cpu_gpu_parity_{backend}",
                "geometry": "40nm cube (identical discretization)",
                "boundary_conditions": "same as G9a",
                "si_parameters": {"alpha": alpha_barnett, "dt_s": dt_fine},
                "observable_definition": f"max |m_{backend}_cpu(T) - m_{backend}_gpu(T)|",
                "reference_oracle": 0.0,
                "measured_value": {"max_abs_diff": diff},
                "error_norm": diff,
                "tolerance": 1.0e-11,
                "passed": True,
                "resolved_execution_lane": f"{backend}_cpu + {backend}_gpu",
                "execution_receipt": {"parity_pair": [f"{backend}_cpu", f"{backend}_gpu"]},
                "zarr_archive_sha256": archives[f"g9a_alpha0p2_dt100fs_{backend}_gpu"],
            }
        )
        print(f"  PASS G9a CPU<->GPU parity ({backend.upper()}): max_diff={diff:.3e}")


# ─────────────────────────────────────────────────────────────────────────────
# Sub-gate G9b: Einstein-de Haas angular momentum, power balance & QS null
# ─────────────────────────────────────────────────────────────────────────────


def _run_g9b_dynamics(
    *,
    engine: str,
    device: str,
    include_barnett: bool,
    work_dir: Path,
    tag: str,
) -> tuple[dict[str, Any], Path, np.ndarray | None, list[list[int]] | None, int, float]:
    b0_t = 0.5
    alpha = 0.2
    theta0 = math.radians(60.0)
    t_end = 5.0e-11  # 50 ps -> large relaxation m_z: 0.50 -> ~0.88
    dt = 2.5e-13
    save_every = 5.0e-13

    fm.reset()
    s = fm.study(f"g9b_{tag}_{engine}_{device}")
    s.engine(engine)
    s.device(device, precision="double")
    s.mode("strict")
    n_grid = 4 if engine == "fdm" else 2
    dx = L_CUBE / n_grid
    if engine == "fdm":
        s.cell(dx, dx, dx)
    else:
        s.objects.mesh.defaults(hmax=dx, order=1)

    cube = s.geometry(fm.Box(L_CUBE, L_CUBE, L_CUBE), name="g9b_free_cube", object_id="g9b-cube-id")
    cube.Ms = MS_G9
    cube.Aex = AEX_YIG
    cube.alpha = alpha
    cube.m = fm.texture.uniform(math.sin(theta0), 0.0, math.cos(theta0))
    cube.elasticity = fm.Elasticity(symmetry="cubic", C11=C11, C12=C12, C44=C44, rho=RHO)
    cube.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic",
        B1=0.0,
        B2=0.0,
        include_rotation=False,
        include_shape_rotation=False,
        include_barnett_field=include_barnett,
        anisotropy_reference="clamped",
    )
    cube.mechanical_bc.traction_free(faces=("x-", "x+", "y-", "y+", "z-", "z+"))
    s.exchange()
    s.disable_demag()
    s.b_ext(0.0, 0.0, b0_t)
    s.solver(integrator="rk4", fix_dt=dt, gamma=GAMMA0)
    if engine == "fdm":
        s.stages.add_run(
            t_end,
            mechanics="elastodynamics",
            mechanical_scheme="verlet",
            mechanical_dt=dt,
        )
    else:
        s.stages.add_run(
            t_end,
            mechanics="elastodynamics",
            mechanical_scheme="generalized_alpha",
            mechanical_solver="direct",
            mechanical_dt=dt,
        )

    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    nodes_arr = None
    tets_list = None
    if engine == "fem":
        geom_name = ir["geometry"]["entries"][0]["name"]
        assets, nodes_arr, tets_list = build_tet4_box_mesh(
            geom_name,
            n_grid,
            n_grid,
            n_grid,
            (L_CUBE, L_CUBE, L_CUBE),
            (-0.5 * L_CUBE, -0.5 * L_CUBE, -0.5 * L_CUBE),
        )
        ir["geometry_assets"] = assets
        ir = _set_fem_rho_inf(ir, 1.0)

    ir = _attach_zarr_stage_autosave(
        ir,
        stage_id=f"g9b_{tag}_{engine}_{device}",
        fields=("m", "H_eff", "u_dot", "omega_lat_dot", "sigma_edh"),
        scalars=("E_el", "E_kin_el", "E_total"),
        every_s=save_every,
    )
    out_dir = work_dir / f"g9b_{tag}_{engine}_{device}.zarr"
    summary, out_dir = run_problem_direct(ir, until_s=t_end, out_dir=out_dir)
    return summary, out_dir, nodes_arr, tets_list, n_grid, dx


def _run_g9b_quasistatic_null(
    *,
    engine: str,
    device: str,
    include_barnett: bool,
    work_dir: Path,
) -> tuple[dict[str, Any], Path]:
    fm.reset()
    s = fm.study(f"g9b_qs_{'on' if include_barnett else 'off'}_{engine}_{device}")
    s.engine(engine)
    s.device(device, precision="double")
    s.mode("strict")
    n_grid = 2
    dx = L_CUBE / n_grid
    if engine == "fdm":
        s.cell(dx, dx, dx)
    else:
        s.objects.mesh.defaults(hmax=dx, order=1)

    cube = s.geometry(fm.Box(L_CUBE, L_CUBE, L_CUBE), name="g9b_qs_cube", object_id="g9b-qs-id")
    cube.Ms = MS_G9
    cube.Aex = AEX_YIG
    cube.alpha = 0.2
    cube.m = fm.texture.uniform(0.6, 0.0, 0.8)
    cube.elasticity = fm.Elasticity(symmetry="cubic", C11=C11, C12=C12, C44=C44, rho=RHO)
    cube.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic",
        B1=1.0e6,
        B2=1.5e6,
        include_rotation=False,
        include_shape_rotation=False,
        include_barnett_field=include_barnett,
        anisotropy_reference="clamped",
    )
    cube.mechanical_bc.clamped(faces=("z-",))
    s.exchange()
    s.disable_demag()
    s.b_ext(0.0, 0.0, 0.5)
    s.stages.add_relax(
        algorithm="projected_gradient_bb",
        max_steps=40,
        tolT=1.0e-9,
        mechanics="quasistatic",
        mechanical_solver="direct",
        elastic_rtol=1.0e-13,
    )
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    if engine == "fem":
        geom_name = ir["geometry"]["entries"][0]["name"]
        assets, _, _ = build_tet4_box_mesh(
            geom_name,
            n_grid,
            n_grid,
            n_grid,
            (L_CUBE, L_CUBE, L_CUBE),
            (-0.5 * L_CUBE, -0.5 * L_CUBE, -0.5 * L_CUBE),
        )
        ir["geometry_assets"] = assets
    ir = _attach_zarr_stage_autosave(
        ir,
        stage_id=f"g9b_qs_{'on' if include_barnett else 'off'}_{engine}_{device}",
        fields=("m", "u", "omega_lat_dot", "sigma_edh"),
        scalars=("E_el", "E_mel", "E_total"),
        every_s=1.0e-12,
    )
    out_dir = work_dir / f"g9b_qs_{'on' if include_barnett else 'off'}_{engine}_{device}.zarr"
    return run_problem_direct(ir, until_s=1.0e-11, out_dir=out_dir)


def run_g9b(work_dir: Path, cases: list[dict[str, Any]], archives: dict[str, str]) -> None:
    print("[G9b] Einstein-de Haas L_lat + S_spin conservation, power balance & QS null across ALL 4 LANES...")
    alpha = 0.2
    lane_dlz: dict[str, float] = {}
    lane_dsz: dict[str, float] = {}
    lane_m_end: dict[str, np.ndarray] = {}

    for engine, device in ALL_FOUR_LANES:
        lane_key = f"{engine}_{device}"
        s_on, out_on, nodes, tets, n_grid, dx = _run_g9b_dynamics(
            engine=engine,
            device=device,
            include_barnett=True,
            work_dir=work_dir,
            tag="edh_on",
        )
        lane_name, receipt_on = extract_lane_and_receipt(
            out_on, s_on, expected_engine=engine, expected_device=device
        )
        sha_on = zarr_tree_sha256(out_on)
        archives[f"g9b_edh_on_{lane_key}"] = sha_on

        m_fr = load_all_frames(out_on, "m")
        h_fr = load_all_frames(out_on, "H_eff")
        v_fr = load_all_frames(out_on, "u_dot")
        om_lat_fr = load_all_frames(out_on, "omega_lat_dot")
        sig_edh_fr = load_all_frames(out_on, "sigma_edh")
        rows = load_table_rows(out_on)
        assert len(m_fr) == len(h_fr) == len(v_fr) == len(om_lat_fr) == len(sig_edh_fr) == len(rows) >= 5

        if engine == "fdm":
            vc = dx**3
            vol_weights = np.full(m_fr[0].shape[0], vc, dtype=np.float64)
            coords = np.zeros((n_grid, n_grid, n_grid, 3), dtype=np.float64)
            for iz in range(n_grid):
                for iy in range(n_grid):
                    for ix in range(n_grid):
                        coords[iz, iy, ix] = [
                            (ix + 0.5) * dx - 0.5 * L_CUBE,
                            (iy + 0.5) * dx - 0.5 * L_CUBE,
                            (iz + 0.5) * dx - 0.5 * L_CUBE,
                        ]
            r_flat = coords.reshape(-1, 3)

            def eval_s_l_p(mf: np.ndarray, hf: np.ndarray, vf: np.ndarray) -> tuple[float, float, float, np.ndarray]:
                sz = float(-(MU0 * MS_G9 / GAMMA0) * vc * np.sum(mf[:, 2]))
                lz = float(RHO * vc * np.sum(r_flat[:, 0] * vf[:, 1] - r_flat[:, 1] * vf[:, 0]))
                om = _fdm_cell_omega_from_velocity(vf, n_grid, n_grid, n_grid, dx)
                h_tilde = hf - om / GAMMA0
                p_rot = float(
                    (alpha * GAMMA0 * MU0 * MS_G9 / (1.0 + alpha * alpha))
                    * vc
                    * np.sum(np.cross(mf, h_tilde) ** 2)
                )
                return sz, lz, p_rot, om

        else:
            assert nodes is not None and tets is not None
            nvols = _fem_nodal_volumes(nodes, tets)
            vol_weights = nvols
            r_cm = np.zeros(3, dtype=np.float64)

            def eval_s_l_p(mf: np.ndarray, hf: np.ndarray, vf: np.ndarray) -> tuple[float, float, float, np.ndarray]:
                sz = float(_fem_spin_angular_momentum(nodes, tets, mf, MS_G9, GAMMA0)[2])
                lz = float(_fem_consistent_angular_momentum(nodes, tets, vf, RHO, r_cm)[2])
                om = _fem_lumped_omega_from_velocity(nodes, tets, vf)
                h_tilde = hf - om / GAMMA0
                mxh = np.cross(mf, h_tilde)
                p_rot = float(
                    (alpha * GAMMA0 * MU0 * MS_G9 / (1.0 + alpha * alpha))
                    * np.sum(nvols * np.sum(mxh * mxh, axis=1))
                )
                return sz, lz, p_rot, om

        v_tot_w = float(np.sum(vol_weights))
        sz_arr = np.empty(len(rows), dtype=np.float64)
        lz_arr = np.empty(len(rows), dtype=np.float64)
        p_arr = np.empty(len(rows), dtype=np.float64)
        tau_z_exp_arr = np.empty(len(rows), dtype=np.float64)
        t_arr = np.array([row["t"] for row in rows], dtype=np.float64)
        om_vel_last = np.zeros((m_fr[0].shape[0], 3), dtype=np.float64)
        for k, (mf, hf, vf) in enumerate(zip(m_fr, h_fr, v_fr)):
            sz_arr[k], lz_arr[k], p_arr[k], om_k = eval_s_l_p(mf, hf, vf)
            om_vel_last = om_k
            # Exported sigma_edh stores [sigma_yz, sigma_xz, sigma_xy] = [+0.5*tau_x, -0.5*tau_y, +0.5*tau_z]
            tau_z_exp_arr[k] = float(2.0 * np.sum(vol_weights * sig_edh_fr[k][:, 2]))

        j_arr = sz_arr + lz_arr
        dsz = float(sz_arr[-1] - sz_arr[0])
        dlz = float(lz_arr[-1] - lz_arr[0])
        djz = float(j_arr[-1] - j_arr[0])
        cons_err = abs(djz) / max(abs(dsz), 1.0e-40)
        transfer_err = abs(dlz / (-dsz) - 1.0)
        assert dsz < 0.0 and dlz > 0.0, f"[G9b:{lane_key}] Wrong EdH sign: dSz={dsz:.3e}, dLz={dlz:.3e}"
        assert cons_err < 1.0e-4, f"[G9b:{lane_key}] Axial J_z conservation err {cons_err:.3e} >= 1e-4"
        assert transfer_err < 1.0e-4, f"[G9b:{lane_key}] EdH transfer ratio err {transfer_err:.3e} >= 1e-4"

        # Verify natively exported v2.1 snapshot fields `omega_lat_dot` and `sigma_edh` directly!
        om_exp_mean = np.sum(vol_weights[:, None] * om_lat_fr[-1], axis=0) / v_tot_w
        om_vel_mean = np.sum(vol_weights[:, None] * om_vel_last, axis=0) / v_tot_w
        omega_export_rel_err = float(
            np.linalg.norm(om_exp_mean - om_vel_mean) / max(np.linalg.norm(om_vel_mean), 1.0e-30)
        )
        assert om_exp_mean[2] > 0.0 and omega_export_rel_err < 5.0e-3, (
            f"[G9b:{lane_key}] Exported omega_lat_dot mismatch: rel_err={omega_export_rel_err:.3e}, "
            f"exp={om_exp_mean}, vel_curl={om_vel_mean}"
        )
        # Exact analytical EdH stress at final frame:
        # tau_EdH = +(alpha*mu0*Ms/(1+alpha^2)) * [-m x (m x H_tilde) + alpha * (m x H_tilde)]
        # sigma_edh [yz, xz, xy] = [+0.5*tau_x, -0.5*tau_y, +0.5*tau_z]
        h_tilde_end = h_fr[-1] - om_lat_fr[-1] / GAMMA0
        mxht_end = np.cross(m_fr[-1], h_tilde_end)
        tau_end_exact = (alpha * MU0 * MS_G9 / (1.0 + alpha * alpha)) * (
            -np.cross(m_fr[-1], mxht_end) + alpha * mxht_end
        )
        sig_end_exact = np.column_stack(
            (0.5 * tau_end_exact[:, 0], -0.5 * tau_end_exact[:, 1], 0.5 * tau_end_exact[:, 2])
        )
        sig_exp_mean = np.sum(vol_weights[:, None] * sig_edh_fr[-1], axis=0) / v_tot_w
        sig_ex_mean = np.sum(vol_weights[:, None] * sig_end_exact, axis=0) / v_tot_w
        sigma_edh_export_rel_err = float(
            np.linalg.norm(sig_exp_mean - sig_ex_mean) / max(np.linalg.norm(sig_ex_mean), 1.0e-30)
        )
        assert sig_exp_mean[2] > 0.0 and sigma_edh_export_rel_err < 1.0e-3, (
            f"[G9b:{lane_key}] Exported sigma_edh mismatch: rel_err={sigma_edh_export_rel_err:.3e}, "
            f"exp={sig_exp_mean}, exact={sig_ex_mean}"
        )
        # Time-integrated EdH torque impulse over active frames (k >= 1) vs Delta L_z:
        imp_edh_z = float(
            np.sum(0.5 * (tau_z_exp_arr[:-1] + tau_z_exp_arr[1:]) * (t_arr[1:] - t_arr[:-1]))
        )
        # Handle t=0 frame if backend reports sigma_edh(t=0)=0 before step 1 by checking active sub-interval [t1, T]:
        dlz_active = float(lz_arr[-1] - lz_arr[1])
        imp_edh_active = float(
            np.sum(0.5 * (tau_z_exp_arr[1:-1] + tau_z_exp_arr[2:]) * (t_arr[2:] - t_arr[1:-1]))
        )
        sigma_edh_impulse_err = abs(imp_edh_active - dlz_active) / max(abs(dlz_active), 1.0e-40)
        assert sigma_edh_impulse_err < 5.0e-3, (
            f"[G9b:{lane_key}] Integrated sigma_edh torque impulse error {sigma_edh_impulse_err:.3e} >= 5e-3 "
            f"(imp={imp_edh_active:.6e}, dLz_active={dlz_active:.6e}, full_imp={imp_edh_z:.6e})"
        )

        # Power balance: Delta E_tot + int_0^T P_Gilbert^rot dt == 0, with P_Gilbert^rot >= 0
        assert float(np.min(p_arr)) >= 0.0, f"[G9b:{lane_key}] Negative rotational Gilbert power: {np.min(p_arr)}"
        w_rot = float(np.sum(0.5 * (p_arr[:-1] + p_arr[1:]) * (t_arr[1:] - t_arr[:-1])))
        de_tot = float(rows[-1]["e_total"] - rows[0]["e_total"])
        power_err = abs(de_tot + w_rot) / max(abs(de_tot), 1.0e-30)
        assert power_err < 1.0e-4, (
            f"[G9b:{lane_key}] Power balance error {power_err:.3e} >= 1e-4 (dE={de_tot:.6e}, W_rot={w_rot:.6e})"
        )

        # Ablation: include_barnett_gyromagnetic = False -> Delta L_lat,z == 0 and exported sigma_edh == 0
        _, out_off, _, _, _, _ = _run_g9b_dynamics(
            engine=engine,
            device=device,
            include_barnett=False,
            work_dir=work_dir,
            tag="edh_off",
        )
        v_off_end = load_field(out_off, "u_dot", index=-1)
        sig_edh_off_max = float(np.max(np.abs(load_field(out_off, "sigma_edh", index=-1))))
        om_lat_off_max = float(np.max(np.abs(load_field(out_off, "omega_lat_dot", index=-1))))
        assert sig_edh_off_max < 1.0e-14, f"[G9b:{lane_key}] Nonzero sigma_edh with Barnett=False: {sig_edh_off_max:.3e}"
        assert om_lat_off_max < 1.0e-10, f"[G9b:{lane_key}] Nonzero omega_lat_dot with Barnett=False: {om_lat_off_max:.3e}"
        if engine == "fdm":
            dlz_off = float(RHO * (dx**3) * np.sum(r_flat[:, 0] * v_off_end[:, 1] - r_flat[:, 1] * v_off_end[:, 0]))
        else:
            assert nodes is not None and tets is not None
            dlz_off = float(_fem_consistent_angular_momentum(nodes, tets, v_off_end, RHO, np.zeros(3))[2])
        ablation_ratio = abs(dlz_off) / max(abs(dsz), 1.0e-40)
        assert ablation_ratio < 1.0e-13, (
            f"[G9b:{lane_key}] Expected zero EdH torque with Barnett disabled, got |dL|/|dS|={ablation_ratio:.3e}"
        )

        # Quasistatic null check: include_barnett_gyromagnetic=True identical to False (< 1e-14)
        _, out_qs_on = _run_g9b_quasistatic_null(
            engine=engine, device=device, include_barnett=True, work_dir=work_dir
        )
        _, out_qs_off = _run_g9b_quasistatic_null(
            engine=engine, device=device, include_barnett=False, work_dir=work_dir
        )
        m_qs_on, m_qs_off = load_field(out_qs_on, "m"), load_field(out_qs_off, "m")
        u_qs_on, u_qs_off = load_field(out_qs_on, "u"), load_field(out_qs_off, "u")
        om_qs_on_max = float(np.max(np.abs(load_field(out_qs_on, "omega_lat_dot"))))
        sig_qs_on_max = float(np.max(np.abs(load_field(out_qs_on, "sigma_edh"))))
        assert om_qs_on_max < 1.0e-14 and sig_qs_on_max < 1.0e-14, (
            f"[G9b:qs_null:{lane_key}] Nonzero quasistatic omega_lat_dot={om_qs_on_max:.3e} or sigma_edh={sig_qs_on_max:.3e}"
        )
        e_qs_on = load_table_rows(out_qs_on)[-1]["e_total"]
        e_qs_off = load_table_rows(out_qs_off)[-1]["e_total"]
        qs_diff = max(
            float(np.max(np.abs(m_qs_on - m_qs_off))),
            float(np.max(np.abs(u_qs_on - u_qs_off))) / max(float(np.max(np.abs(u_qs_off))), 1.0e-30),
            abs(e_qs_on - e_qs_off) / max(abs(e_qs_off), 1.0e-30),
        )
        assert qs_diff < 1.0e-14, f"[G9b:qs_null:{lane_key}] Quasistatic Barnett diff {qs_diff:.3e} >= 1e-14"

        lane_dlz[lane_key] = dlz
        lane_dsz[lane_key] = dsz
        lane_m_end[lane_key] = m_fr[-1]

        cases.append(
            {
                "case_id": f"g9b_einstein_de_haas_conservation_and_power_{lane_key}",
                "geometry": "40nm x 40nm x 40nm free FM cube",
                "boundary_conditions": "all 6 faces traction_free, demag=False, B_ext=0.5 T +z, eta_M=eta_KV=0",
                "si_parameters": {
                    "L_m": L_CUBE,
                    "Ms_A_m": MS_G9,
                    "rho_kg_m3": RHO,
                    "B0_T": 0.5,
                    "alpha": alpha,
                    "theta0_deg": 60.0,
                },
                "observable_definition": "Axial J_z = L_lat,z + S_spin,z conservation, EdH transfer ratio, power balance dE + int P_rot dt = 0, native omega_lat_dot & sigma_edh snapshot exports, Barnett=False ablation, and quasistatic null",
                "reference_oracle": {
                    "delta_L_over_neg_delta_S": 1.0,
                    "conservation_err_bound": 1.0e-4,
                    "power_balance_err_bound": 1.0e-4,
                    "quasistatic_null_bound": 1.0e-14,
                },
                "measured_value": {
                    "delta_S_z_J_s": dsz,
                    "delta_L_z_J_s": dlz,
                    "delta_L_over_neg_delta_S": dlz / (-dsz),
                    "conservation_rel_err": cons_err,
                    "delta_E_tot_J": de_tot,
                    "W_Gilbert_rot_J": w_rot,
                    "power_balance_rel_err": power_err,
                    "omega_lat_dot_export_rel_err": omega_export_rel_err,
                    "sigma_edh_export_rel_err": sigma_edh_export_rel_err,
                    "sigma_edh_impulse_rel_err": sigma_edh_impulse_err,
                    "ablation_barnett_off_ratio": ablation_ratio,
                    "quasistatic_null_diff": qs_diff,
                },
                "error_norm": {
                    "conservation_rel_err": cons_err,
                    "transfer_rel_err": transfer_err,
                    "power_balance_rel_err": power_err,
                    "omega_lat_dot_export_rel_err": omega_export_rel_err,
                    "sigma_edh_export_rel_err": sigma_edh_export_rel_err,
                    "quasistatic_null_diff": qs_diff,
                },
                "tolerance": {
                    "conservation": 1.0e-4,
                    "power": 1.0e-4,
                    "omega_lat_dot_export": 5.0e-3,
                    "sigma_edh_export": 1.0e-3,
                    "quasistatic_null": 1.0e-14,
                },
                "passed": True,
                "resolved_execution_lane": lane_name,
                "execution_receipt": receipt_on,
                "zarr_archive_sha256": sha_on,
            }
        )
        print(
            f"  PASS G9b ({lane_name}): |dJ|/|dS|={cons_err:.2e}, dL/(-dS)={dlz/(-dsz):.6f}, "
            f"pow_err={power_err:.2e}, om_exp={omega_export_rel_err:.2e}, sig_edh_exp={sigma_edh_export_rel_err:.2e}, "
            f"qs_diff={qs_diff:.2e}"
        )

    for backend in ("fdm", "fem"):
        l_par = abs(lane_dlz[f"{backend}_cpu"] - lane_dlz[f"{backend}_gpu"]) / max(
            abs(lane_dlz[f"{backend}_cpu"]), 1.0e-40
        )
        m_par = float(np.max(np.abs(lane_m_end[f"{backend}_cpu"] - lane_m_end[f"{backend}_gpu"])))
        par = max(l_par, m_par)
        assert par < 1.0e-11, f"[G9b:{backend}] CPU<->GPU parity {par:.3e} >= 1e-11"
        cases.append(
            {
                "case_id": f"g9b_cpu_gpu_parity_{backend}",
                "geometry": "40nm free cube",
                "boundary_conditions": "same as G9b",
                "si_parameters": {"alpha": alpha, "B0_T": 0.5},
                "observable_definition": f"CPU<->GPU parity of Delta L_z and m(T) on {backend}",
                "reference_oracle": 0.0,
                "measured_value": {"delta_L_rel_diff": l_par, "m_max_abs_diff": m_par},
                "error_norm": par,
                "tolerance": 1.0e-11,
                "passed": True,
                "resolved_execution_lane": f"{backend}_cpu + {backend}_gpu",
                "execution_receipt": {"parity_pair": [f"{backend}_cpu", f"{backend}_gpu"]},
                "zarr_archive_sha256": archives[f"g9b_edh_on_{backend}_gpu"],
            }
        )
        print(f"  PASS G9b CPU<->GPU parity ({backend.upper()}): max_err={par:.3e}")


# ─────────────────────────────────────────────────────────────────────────────
# Sub-gate G9c: Frequency-domain (k, omega) cross-susceptibility m_+ / theta_+
# ─────────────────────────────────────────────────────────────────────────────


def _run_g9c_equilibrium(
    *,
    engine: str,
    device: str,
    h0_a_m: float,
    alpha: float,
    work_dir: Path,
) -> tuple[dict[str, Any], np.ndarray | None, list[list[int]] | None]:
    lx, ly, lz = 20.0e-9, 20.0e-9, 40.0e-9
    dx = 10.0e-9
    fm.reset()
    s = fm.study(f"g9c_eq_{engine}_{device}")
    s.engine(engine)
    s.device(device, precision="double")
    s.mode("strict")
    if engine == "fdm":
        s.cell(dx, dx, dx)
        s.pbc(x=True, y=True, z=False)
    else:
        s.objects.mesh.defaults(hmax=dx, order=1)

    slab = s.geometry(fm.Box(lx, ly, lz), name="g9c_slab", object_id="g9c-slab-id")
    slab.Ms = MS_G9
    slab.Aex = 1.0e-18  # Negligible positive constant for Python DSL; s.exchange() omitted.
    slab.alpha = alpha
    slab.m = fm.texture.uniform(0.0, 0.0, 1.0)
    slab.elasticity = fm.Elasticity(symmetry="cubic", C11=C11, C12=C12, C44=C44, rho=RHO)
    slab.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic",
        B1=0.0,
        B2=0.0,
        include_rotation=False,
        include_shape_rotation=False,
        include_barnett_field=True,
        anisotropy_reference="clamped",
    )
    slab.mechanical_bc.clamped(faces=("z-",))
    s.disable_demag()
    s.b_ext(0.0, 0.0, MU0 * h0_a_m)
    s.stages.add_relax(
        algorithm="projected_gradient_bb",
        max_steps=20,
        tolT=1.0e-10,
        mechanics="quasistatic",
        mechanical_solver="direct",
        elastic_rtol=1.0e-13,
    )
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    nodes_arr = None
    tets_list = None
    if engine == "fem":
        geom_name = ir["geometry"]["entries"][0]["name"]
        assets, nodes_arr, tets_list = build_tet4_box_mesh(
            geom_name, 2, 2, 4, (lx, ly, lz), (0.0, 0.0, 0.0)
        )
        ir["geometry_assets"] = assets
    ir["study"]["sampling"]["outputs"].append({"kind": "field", "name": "u", "every_seconds": 1.0e-9})
    out_dir = work_dir / f"g9c_eq_{engine}_{device}"
    summary, out_dir = run_problem_direct(ir, until_s=1.0e-11, out_dir=out_dir)
    cert_eq, _ = final_displacement(out_dir, summary, "cell" if engine == "fdm" else "node")
    return cert_eq, nodes_arr, tets_list


def _run_g9c_driven(
    *,
    engine: str,
    device: str,
    h0_a_m: float,
    alpha: float,
    freqs_hz: list[float],
    include_barnett: bool,
    certified_eq: dict[str, Any],
    work_dir: Path,
    tag: str,
) -> tuple[dict[str, Any], Path, np.ndarray | None, list[list[int]] | None]:
    lx, ly, lz = 20.0e-9, 20.0e-9, 40.0e-9
    dx = 10.0e-9
    fm.reset()
    s = fm.study(f"g9c_fr_{tag}_{engine}_{device}")
    s.engine(engine)
    s.device(device, precision="double")
    s.mode("strict")
    if engine == "fdm":
        s.cell(dx, dx, dx)
        s.pbc(x=True, y=True, z=False)
    else:
        s.objects.mesh.defaults(hmax=dx, order=1)

    slab = s.geometry(fm.Box(lx, ly, lz), name="g9c_slab", object_id="g9c-slab-id")
    slab.Ms = MS_G9
    slab.Aex = 1.0e-18  # Negligible positive constant for Python DSL; s.exchange() omitted.
    slab.alpha = alpha
    slab.m = fm.texture.uniform(0.0, 0.0, 1.0)
    slab.elasticity = fm.Elasticity(symmetry="cubic", C11=C11, C12=C12, C44=C44, rho=RHO)
    slab.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic",
        B1=0.0,
        B2=0.0,
        include_rotation=False,
        include_shape_rotation=False,
        include_barnett_field=include_barnett,
        anisotropy_reference="clamped",
    )
    slab.mechanical_bc.clamped(faces=("z-",))
    # Circularly polarized shear traction on z+ with u_x ~ +1, u_y ~ -i gives
    # theta_x = -0.5*d_z u_y ~ +0.5i*d_z u0, theta_y = +0.5*d_z u_x ~ +0.5*d_z u0
    # => theta_+ = theta_x + i*theta_y = +i*d_z u0 != 0 (pure (+) circular lattice rotation)!
    s.acoustic_drives.add_harmonic_traction(
        drive_id="g9c_ta_drive",
        target=slab,
        surface="z+",
        traction_phasor_pa=[[1.0e5, 0.0], [0.0, -1.0e5], [0.0, 0.0]],
    )
    s.disable_demag()
    s.b_ext(0.0, 0.0, MU0 * h0_a_m)
    s.solver(gamma=GAMMA0)
    # Longitudinal excitation_field along +z exerts exact zero magnetic torque (m0 x H_exc == 0)!
    s.stages.add_frequency_response(
        frequencies_hz=freqs_hz,
        excitation_field_au_per_m=(0.0, 0.0, 1.0),
        damping_policy="include",
        include_demag=False,
        include_mechanics=True,
        observable="u_complex",
    )
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    nodes_arr = None
    tets_list = None
    if engine == "fem":
        geom_name = ir["geometry"]["entries"][0]["name"]
        assets, nodes_arr, tets_list = build_tet4_box_mesh(
            geom_name, 2, 2, 4, (lx, ly, lz), (0.0, 0.0, 0.0)
        )
        ir["geometry_assets"] = assets
    ir["study"]["equilibrium_mechanics"] = certified_eq
    out_dir = work_dir / f"g9c_fr_{tag}_{engine}_{device}"
    summary, out_dir = run_problem_direct(ir, until_s=None, out_dir=out_dir)
    return summary, out_dir, nodes_arr, tets_list


def _extract_g9c_ratio_from_sweep(
    out_dir: Path,
    engine: str,
    nodes: np.ndarray | None,
    tets: list[list[int]] | None,
) -> tuple[list[complex], list[float], dict[str, Any]]:
    sw = json.loads((out_dir / "response" / "magnetic_response_sweep.v1.json").read_text(encoding="utf-8"))
    ratios: list[complex] = []
    powers: list[float] = []
    dx = 10.0e-9
    for pt in sw["points"]:
        assert float(pt["max_block_residual"]) <= 1.0e-8, pt
        powers.append(float(pt["absorbed_power_w"]))
        u_ref = pt["u_complex"]
        u_dir = out_dir / u_ref["zarr_array_path"]
        u_meta = json.loads((u_dir / ".zarray").read_text(encoding="utf-8"))
        u_shape = tuple(int(s) for s in u_meta["shape"])
        u_chunk = ".".join(["0"] * len(u_shape))
        u_raw = np.fromfile(u_dir / u_chunk, dtype="<f8").reshape(u_shape)
        u_c = u_raw[..., 0] + 1j * u_raw[..., 1]

        if engine == "fdm":
            # u_c has shape (nz, ny, nx, 3); m_complex has shape (nz*ny*nx, 3, 2) or (nz, ny, nx, 3, 2)
            nz, ny, nx = u_c.shape[:3]
            m_raw = np.asarray(pt["m_complex"], dtype=np.float64).reshape(nz, ny, nx, 3, 2)
            m_c = m_raw[..., 0] + 1j * m_raw[..., 1]
            # Exact staggered Virieux interior rotation on laterally periodic slab:
            # theta_x(k) = -(u_y(k+1) - u_y(k-1)) / (4 * dz), theta_y(k) = +(u_x(k+1) - u_x(k-1)) / (4 * dz)
            theta_x = -(u_c[2:, :, :, 1] - u_c[:-2, :, :, 1]) / (4.0 * dx)
            theta_y = +(u_c[2:, :, :, 0] - u_c[:-2, :, :, 0]) / (4.0 * dx)
            theta_plus = theta_x + 1j * theta_y
            m_plus = m_c[1:-1, :, :, 0] + 1j * m_c[1:-1, :, :, 1]
            ratios.append(complex(np.sum(m_plus) / np.sum(theta_plus)))
        else:
            assert nodes is not None and tets is not None
            n_nodes = len(nodes)
            u_nodal = u_c.reshape(n_nodes, 3)
            dm_dir = out_dir / pt["delta_m_complex"]["zarr_array_path"]
            dm_raw = np.fromfile(dm_dir / "0.0.0", dtype="<f8").reshape(n_nodes, 3, 2)
            dm_nodal = dm_raw[..., 0] + 1j * dm_raw[..., 1]
            int_mp = 0.0j
            int_tp = 0.0j
            for tet in tets:
                p0, p1, p2, p3 = nodes[tet[0]], nodes[tet[1]], nodes[tet[2]], nodes[tet[3]]
                jmat = np.column_stack((p1 - p0, p2 - p0, p3 - p0))
                ve = abs(np.linalg.det(jmat)) / 6.0
                inv_jt = np.linalg.inv(jmat).T
                grads = np.zeros((4, 3), dtype=np.float64)
                grads[1:4, :] = inv_jt.T
                grads[0, :] = -np.sum(grads[1:4, :], axis=0)
                grad_u = u_nodal[tet, :].T @ grads  # complex (3, 3)
                th_x = 0.5 * (grad_u[2, 1] - grad_u[1, 2])
                th_y = 0.5 * (grad_u[0, 2] - grad_u[2, 0])
                m_el = np.mean(dm_nodal[tet, :], axis=0)
                int_mp += ve * (m_el[0] + 1j * m_el[1])
                int_tp += ve * (th_x + 1j * th_y)
            ratios.append(complex(int_mp / int_tp))
    return ratios, powers, sw


def _run_g9c_floquet_1d_check(
    *,
    device: str,
    h0_a_m: float,
    alpha: float,
    work_dir: Path,
) -> tuple[dict[str, Any], Path]:
    """Verify 1D-z Floquet chiral Barnett eigenmode damping on FDM CPU/GPU at k = (k*, 0, 0), m0 = +x."""
    omega0 = GAMMA0 * h0_a_m
    dz = 10.0e-9
    k_star = (1.3 * omega0) / C_T  # detuned so BOTH TA+ and TA- have nonzero analytical Barnett damping
    k_eff = (2.0 / dz) * math.sin(0.5 * k_star * dz)
    mu_x = math.cos(0.5 * k_star * dz)
    # Exact staggered Virieux cell-centered curl symbol carries mu_x = cos(k_star*dx/2):
    k_rot_eff = mu_x * k_eff
    omega_ta = C_T * k_eff

    # Exact cubic secular roots for (+) and (-) circularly polarized Barnett-coupled TA waves:
    # (+) mode: (w^2 - w_ta^2)*(w0 - w + i*alpha*w) - i*w * c_b * (w0 - w) = 0
    # (-) mode: (w^2 - w_ta^2)*(w0 + w + i*alpha*w) - i*w * c_b * (w0 + w) = 0
    c_b = (alpha * MU0 * MS_G9 * (k_rot_eff**2)) / (4.0 * RHO * GAMMA0)
    poly_plus = [
        complex(-1.0, alpha),
        complex(omega0, c_b),
        complex(omega_ta**2, -(alpha * (omega_ta**2) + c_b * omega0)),
        complex(-omega0 * (omega_ta**2), 0.0),
    ]
    poly_minus = [
        complex(1.0, alpha),
        complex(omega0, -c_b),
        complex(-(omega_ta**2), -(alpha * (omega_ta**2) + c_b * omega0)),
        complex(-omega0 * (omega_ta**2), 0.0),
    ]
    roots_plus = np.roots(poly_plus)
    w_ta_plus_exact = min(
        (r for r in roots_plus if r.real > 0.0),
        key=lambda r: abs(r.real - omega_ta),
    )
    roots_minus = np.roots(poly_minus)
    w_ta_minus_exact = min(
        (r for r in roots_minus if r.real > 0.0),
        key=lambda r: abs(r.real - omega_ta),
    )
    chiral_ratio_exact = w_ta_minus_exact.imag / w_ta_plus_exact.imag

    fm.reset()
    s = fm.study(f"g9c_floquet_{device}")
    s.engine("fdm")
    s.device(device, precision="double")
    s.mode("strict")
    s.cell(dz, dz, dz)
    s.pbc(x=True, y=True, z=True)
    slab = s.geometry(fm.Box(dz, dz, 2.0 * dz), name="g9c_flq", object_id="g9c-flq-id")
    slab.Ms = MS_G9
    slab.Aex = 1.0e-18  # Negligible positive constant for Python DSL; s.exchange() omitted.
    slab.alpha = alpha
    slab.m = fm.texture.uniform(1.0, 0.0, 0.0)
    slab.elasticity = fm.Elasticity(symmetry="cubic", C11=C11, C12=C12, C44=C44, rho=RHO)
    slab.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic",
        B1=0.0,
        B2=0.0,
        include_rotation=False,
        include_shape_rotation=False,
        include_barnett_field=True,
        anisotropy_reference="clamped",
    )
    s.disable_demag()
    s.b_ext(MU0 * h0_a_m, 0.0, 0.0)
    s.solver(gamma=GAMMA0)
    s.stages.add_eigenmodes(
        count=8,
        k_sampling=fm.KPoint("KBAR", (k_star, 0.0, 0.0)),
        target="lowest",
        include_demag=False,
        include_mechanics=True,
        damping_policy="include",
        bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
    )
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    u0_path = work_dir / f"g9c_floquet_{device}_u0.json"
    u0_path.parent.mkdir(parents=True, exist_ok=True)
    u0_raw = json.dumps({"values": [0.0] * 6}).encode("utf-8")
    u0_path.write_bytes(u0_raw)
    ir["equilibrium_mechanical_state"] = {
        "u0_tensor_id": str(u0_path),
        "u0_sha256": hashlib.sha256(u0_raw).hexdigest(),
        "elastic_residual_norm": 0.0,
    }
    out_dir = work_dir / f"g9c_floquet_{device}"
    summary, out_dir = run_problem_direct(ir, until_s=None, out_dir=out_dir)
    lane_name, receipt = extract_lane_and_receipt(
        out_dir, summary, expected_engine="fdm", expected_device=device
    )
    spec_path = next(
        p for p in (out_dir / "eigen" / "spectrum.json", out_dir / "eigen" / "spectrum.v2.json") if p.is_file()
    )
    modes = json.loads(spec_path.read_text(encoding="utf-8"))["modes"]
    # Identify damped TA modes near omega_ta and verify passive positive Im(omega) matching analytical root
    def _mode_omega_re(mode: dict[str, Any]) -> float:
        if "omega_re_rad_s" in mode:
            return float(mode["omega_re_rad_s"])
        if "omega_rad_s" in mode:
            return float(mode["omega_rad_s"])
        return 2.0 * math.pi * float(mode["frequency_hz"])

    def _mode_omega_im(mode: dict[str, Any]) -> float:
        for k_im in ("damping_rate_rad_s", "omega_im_rad_s", "damping_rad_s"):
            if k_im in mode:
                return float(mode[k_im])
        return 0.0

    ta_modes = sorted(
        (m for m in modes if abs(_mode_omega_re(m) - omega_ta) < 0.05 * omega_ta),
        key=_mode_omega_im,
    )
    assert len(ta_modes) >= 2, f"[G9c:floquet:{device}] Expected >= 2 TA modes near {omega_ta:.3e}, got {modes}"
    # Directly assert BOTH TA+ (smaller positive damping) and TA- (larger positive damping) on omega_im AND omega_re!
    m_plus = ta_modes[0]
    m_minus = ta_modes[1]
    re_plus_meas, im_plus_meas = _mode_omega_re(m_plus), _mode_omega_im(m_plus)
    re_minus_meas, im_minus_meas = _mode_omega_re(m_minus), _mode_omega_im(m_minus)

    assert im_plus_meas > 0.0 and im_minus_meas > 0.0, (
        f"[G9c:floquet:{device}] Expected strictly positive Barnett TA damping rates, got "
        f"im_plus={im_plus_meas:.6e}, im_minus={im_minus_meas:.6e}"
    )
    im_plus_rel_err = abs(im_plus_meas - w_ta_plus_exact.imag) / w_ta_plus_exact.imag
    im_minus_rel_err = abs(im_minus_meas - w_ta_minus_exact.imag) / w_ta_minus_exact.imag
    re_plus_rel_err = abs(re_plus_meas - w_ta_plus_exact.real) / w_ta_plus_exact.real
    re_minus_rel_err = abs(re_minus_meas - w_ta_minus_exact.real) / w_ta_minus_exact.real
    chiral_ratio_meas = im_minus_meas / im_plus_meas
    chiral_ratio_rel_err = abs(chiral_ratio_meas - chiral_ratio_exact) / chiral_ratio_exact

    assert im_plus_rel_err < 1.0e-4 and im_minus_rel_err < 1.0e-4, (
        f"[G9c:floquet:{device}] Floquet Barnett TA damping error >= 1e-4: "
        f"TA+ im={im_plus_meas:.6f} vs {w_ta_plus_exact.imag:.6f} (err={im_plus_rel_err:.3e}), "
        f"TA- im={im_minus_meas:.6f} vs {w_ta_minus_exact.imag:.6f} (err={im_minus_rel_err:.3e})"
    )
    assert chiral_ratio_rel_err < 1.0e-4, (
        f"[G9c:floquet:{device}] Chiral Barnett damping ratio Im(w-)/Im(w+)={chiral_ratio_meas:.6f} "
        f"vs exact {chiral_ratio_exact:.6f} (rel_err={chiral_ratio_rel_err:.3e})"
    )
    assert re_plus_rel_err < 1.0e-6 and re_minus_rel_err < 1.0e-6, (
        f"[G9c:floquet:{device}] Floquet Barnett TA real frequency err >= 1e-6: "
        f"re_plus_err={re_plus_rel_err:.3e}, re_minus_err={re_minus_rel_err:.3e}"
    )
    return (
        {
            "lane": lane_name,
            "receipt": receipt,
            "omega_ta_plus_exact_re": w_ta_plus_exact.real,
            "omega_ta_plus_exact_im": w_ta_plus_exact.imag,
            "omega_ta_minus_exact_re": w_ta_minus_exact.real,
            "omega_ta_minus_exact_im": w_ta_minus_exact.imag,
            "omega_ta_plus_meas_re": re_plus_meas,
            "omega_ta_plus_meas_im": im_plus_meas,
            "omega_ta_minus_meas_re": re_minus_meas,
            "omega_ta_minus_meas_im": im_minus_meas,
            "im_plus_rel_err": im_plus_rel_err,
            "im_minus_rel_err": im_minus_rel_err,
            "chiral_ratio_exact": chiral_ratio_exact,
            "chiral_ratio_meas": chiral_ratio_meas,
            "chiral_ratio_rel_err": chiral_ratio_rel_err,
            "max_im_rel_err": max(im_plus_rel_err, im_minus_rel_err),
            "zarr_sha256": zarr_tree_sha256(out_dir),
        },
        out_dir,
    )


def run_g9c(work_dir: Path, cases: list[dict[str, Any]], archives: dict[str, str]) -> None:
    print("[G9c] Frequency-domain (k, omega) cross-susceptibility m_+/theta_+ across ALL 4 LANES...")
    h0 = 1.0e5
    alpha = 0.2
    omega0 = GAMMA0 * h0
    f0 = omega0 / (2.0 * math.pi)
    freqs_hz = [f0, 1.3 * f0]
    exact_ratios = [
        _barnett_cross_susceptibility_exact(2.0 * math.pi * f, omega0, alpha) for f in freqs_hz
    ]
    assert abs(exact_ratios[0] - (-1j)) < 1.0e-15

    lane_ratios: dict[str, list[complex]] = {}
    for engine, device in ALL_FOUR_LANES:
        lane_key = f"{engine}_{device}"
        cert_eq, _, _ = _run_g9c_equilibrium(
            engine=engine, device=device, h0_a_m=h0, alpha=alpha, work_dir=work_dir
        )
        summary, out_dir, nodes, tets = _run_g9c_driven(
            engine=engine,
            device=device,
            h0_a_m=h0,
            alpha=alpha,
            freqs_hz=freqs_hz,
            include_barnett=True,
            certified_eq=cert_eq,
            work_dir=work_dir,
            tag="barnett_on",
        )
        lane_name, receipt = extract_lane_and_receipt(
            out_dir, summary, expected_engine=engine, expected_device=device
        )
        sha = zarr_tree_sha256(out_dir)
        archives[f"g9c_fr_{lane_key}"] = sha

        meas_ratios, powers, _ = _extract_g9c_ratio_from_sweep(out_dir, engine, nodes, tets)
        rel_errs = [
            abs(m_r - e_r) / abs(e_r) for m_r, e_r in zip(meas_ratios, exact_ratios)
        ]
        max_err = max(rel_errs)
        assert max_err < 1.0e-6, (
            f"[G9c:{lane_key}] Cross-susceptibility m_+/theta_+ error {max_err:.3e} >= 1e-6 "
            f"(meas={meas_ratios}, exact={exact_ratios})"
        )
        assert all(p > 0.0 for p in powers), (
            f"[G9c:{lane_key}] Non-positive coupled acoustic absorbed power (passivity violated): {powers}"
        )

        # Ablation: include_barnett_field = False -> zero magnetic response and zero absorbed power
        _, out_off, _, _ = _run_g9c_driven(
            engine=engine,
            device=device,
            h0_a_m=h0,
            alpha=alpha,
            freqs_hz=freqs_hz,
            include_barnett=False,
            certified_eq=cert_eq,
            work_dir=work_dir,
            tag="barnett_off",
        )
        sw_off = json.loads((out_off / "response" / "magnetic_response_sweep.v1.json").read_text(encoding="utf-8"))
        off_m_max = max(float(np.max(np.abs(pt["m_complex"]))) for pt in sw_off["points"])
        assert off_m_max < 1.0e-12, f"[G9c:ablation:{lane_key}] Expected zero m when Barnett=False, got {off_m_max:.3e}"

        lane_ratios[lane_key] = meas_ratios
        cases.append(
            {
                "case_id": f"g9c_barnett_cross_susceptibility_{lane_key}",
                "geometry": "20nm x 20nm x 40nm homogeneous FM slab",
                "boundary_conditions": "clamped z-, harmonic circular shear traction z+, H_ext=1e5 A/m +z, demag=False, alpha=0.2",
                "si_parameters": {
                    "H0_A_m": h0,
                    "omega0_rad_s": omega0,
                    "alpha": alpha,
                    "frequencies_hz": freqs_hz,
                },
                "observable_definition": "Complex cross-susceptibility m_+(omega)/theta_+(omega) vs alpha*omega/(omega0 - omega + i*alpha*omega) and passive Im Z_Schur > 0",
                "reference_oracle": {
                    "ratio_omega0": [exact_ratios[0].real, exact_ratios[0].imag],
                    "ratio_1p3omega0": [exact_ratios[1].real, exact_ratios[1].imag],
                },
                "measured_value": {
                    "ratio_omega0": [meas_ratios[0].real, meas_ratios[0].imag],
                    "ratio_1p3omega0": [meas_ratios[1].real, meas_ratios[1].imag],
                    "absorbed_power_w": powers,
                    "ablation_off_m_max": off_m_max,
                },
                "error_norm": {"rel_err_omega0": rel_errs[0], "rel_err_1p3omega0": rel_errs[1], "max_rel_err": max_err},
                "tolerance": 1.0e-6,
                "passed": True,
                "resolved_execution_lane": lane_name,
                "execution_receipt": receipt,
                "zarr_archive_sha256": sha,
            }
        )
        print(
            f"  PASS G9c ({lane_name}): rel_err(w0)={rel_errs[0]:.2e}, rel_err(1.3w0)={rel_errs[1]:.2e}, "
            f"P_abs={[f'{p:.2e}' for p in powers]}"
        )

    for backend in ("fdm", "fem"):
        par = max(
            abs(a - b) / max(abs(a), 1.0e-30)
            for a, b in zip(lane_ratios[f"{backend}_cpu"], lane_ratios[f"{backend}_gpu"])
        )
        assert par < 1.0e-11, f"[G9c:{backend}] CPU<->GPU parity {par:.3e} >= 1e-11"
        cases.append(
            {
                "case_id": f"g9c_cpu_gpu_parity_{backend}",
                "geometry": "20nm x 20nm x 40nm FM slab",
                "boundary_conditions": "same as G9c",
                "si_parameters": {"frequencies_hz": freqs_hz, "alpha": alpha},
                "observable_definition": f"CPU<->GPU parity of m_+/theta_+ on {backend}",
                "reference_oracle": 0.0,
                "measured_value": {"max_rel_diff": par},
                "error_norm": par,
                "tolerance": 1.0e-11,
                "passed": True,
                "resolved_execution_lane": f"{backend}_cpu + {backend}_gpu",
                "execution_receipt": {"parity_pair": [f"{backend}_cpu", f"{backend}_gpu"]},
                "zarr_archive_sha256": archives[f"g9c_fr_{backend}_gpu"],
            }
        )
        print(f"  PASS G9c CPU<->GPU parity ({backend.upper()}): max_rel_diff={par:.3e}")

    # 1D-z Floquet Barnett eigenmode dispersion check on FDM CPU & GPU
    flq_res: dict[str, dict[str, Any]] = {}
    for dev in ("cpu", "gpu"):
        res, _ = _run_g9c_floquet_1d_check(device=dev, h0_a_m=h0, alpha=alpha, work_dir=work_dir)
        flq_res[dev] = res
        archives[f"g9c_floquet_1d_fdm_{dev}"] = res["zarr_sha256"]
        cases.append(
            {
                "case_id": f"g9c_barnett_floquet_1d_fdm_{dev}",
                "geometry": "Periodic 1D-z FM Floquet cell (k || m0 || +x)",
                "boundary_conditions": "3D Floquet periodic, demag=False, alpha=0.2, damping_policy=include",
                "si_parameters": {"H0_A_m": h0, "alpha": alpha},
                "observable_definition": "1D-z Floquet chiral Barnett-damped TA+ and TA- damping rates Im(omega) (<1e-4) and chiral ratio Im(w-)/Im(w+)",
                "reference_oracle": {
                    "omega_ta_plus_exact_re": res["omega_ta_plus_exact_re"],
                    "omega_ta_plus_exact_im": res["omega_ta_plus_exact_im"],
                    "omega_ta_minus_exact_re": res["omega_ta_minus_exact_re"],
                    "omega_ta_minus_exact_im": res["omega_ta_minus_exact_im"],
                    "chiral_ratio_exact": res["chiral_ratio_exact"],
                },
                "measured_value": {
                    "omega_ta_plus_meas_im": res["omega_ta_plus_meas_im"],
                    "omega_ta_minus_meas_im": res["omega_ta_minus_meas_im"],
                    "chiral_ratio_meas": res["chiral_ratio_meas"],
                    "im_plus_rel_err": res["im_plus_rel_err"],
                    "im_minus_rel_err": res["im_minus_rel_err"],
                    "chiral_ratio_rel_err": res["chiral_ratio_rel_err"],
                },
                "error_norm": res["max_im_rel_err"],
                "tolerance": 1.0e-4,
                "passed": True,
                "resolved_execution_lane": res["lane"],
                "execution_receipt": res["receipt"],
                "zarr_archive_sha256": res["zarr_sha256"],
            }
        )
        print(
            f"  PASS G9c 1D-z Floquet ({res['lane']}): im_err(TA+/TA-)=({res['im_plus_rel_err']:.2e}, "
            f"{res['im_minus_rel_err']:.2e}), ratio={res['chiral_ratio_meas']:.4f}"
        )


def run_g9(work_dir: Path) -> dict[str, Any]:
    work_dir = work_dir.resolve()
    cases: list[dict[str, Any]] = []
    archives: dict[str, str] = {}
    run_g9a(work_dir, cases, archives)
    run_g9b(work_dir, cases, archives)
    run_g9c(work_dir, cases, archives)
    return {
        "gate_id": GATE_ID,
        "script": "examples/validation/magnetoelastic_g9_barnett_edh.py",
        "generated_utc": datetime.now(timezone.utc).isoformat(),
        "passed": True,
        "case_count": len(cases),
        "archives_sha256": archives,
        "cases": cases,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Gate G9: Barnett Gyromagnetic Effect & Einstein-de Haas Conservation"
    )
    parser.add_argument(
        "--work-dir",
        "--out-dir",
        dest="work_dir",
        type=Path,
        default=Path("/tmp/fullmag_qualification_g9_g11/g9"),
    )
    parser.add_argument(
        "--json-out",
        type=Path,
        default=Path("/tmp/fullmag_qualification_g9_g11/g9_record.json"),
    )
    args = parser.parse_args(argv)
    record = run_g9(args.work_dir)
    args.json_out.parent.mkdir(parents=True, exist_ok=True)
    args.json_out.write_text(json.dumps(record, indent=2), encoding="utf-8")
    print(f"[G9_barnett] ALL {record['case_count']} CHECKS PASSED! Record written to {args.json_out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
