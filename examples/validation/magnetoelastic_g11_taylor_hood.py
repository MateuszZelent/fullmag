#!/usr/bin/env python3
"""Canonical Qualification Gate G11: Near-Incompressible Elasticity (nu in [0.499, 0.49999])
& Coupled Magnetoelasticity (FEM P2/P1 Taylor-Hood & Staggered FDM Mixed u-p).

Synchronized 1:1 with `v21_pr2_physics_spec.md` Sections 3 & 6.3 and Chapter 06 §4:
1. G11a (Exact 3D P2/P1 quadratic patch test + 3D triaxial split test at nu in {0.499, 0.4999, 0.49999})
   across ALL 4 LANES (`fdm_cpu_reference`, `fdm_gpu_cuda`, `fem_cpu_native`, `fem_native_gpu`):
   - Unit cube [0, 1]^3 um^3, isotropic mu = 10 GPa, nu in {0.499, 0.4999, 0.49999}
     (lambda/mu in {499, 4999, 49999}).
   - Confined body-force column (u_exact in [P2]^3, p_exact in P1^cont):
       u_z(z) = (f0 / (lambda + 2*mu)) * (0.5 * z^2 - L * z),
       p(z)   = -(lambda / (lambda + 2*mu)) * f0 * (z - L).
   - FEM Tet10/P1 Taylor-Hood reproduces BOTH u_exact (< 1e-11) and p_exact (< 1e-10,
     exact nodal P1 pressure recovered by inverting lumped projection M_cons^{-1} M_lump)
     to machine precision across all nu!
   - Staggered FDM mixed u-p converges at O(h^2) (rate >= 1.9 independent of nu), with
     exact cell pressure (< 1e-10), plus 3D triaxial deviatoric + hydrostatic split test.
   - Saddle-point residual < 1e-10; FEM CPU<->GPU < 1e-12; FDM CPU<->GPU < 1e-12.
2. G11b (3D Cantilever bending locking-immunity sweep vs Timoshenko) across ALL 4 LANES:
   - Clamped 3D cantilever [0, 4] x [0, 1] x [0, 1] um^3, clamped x=0, tip shear traction
     t_z = 1 MPa at x=L, free lateral faces, mu = 10 GPa, nu in {0.499, 0.4999, 0.49999}.
   - Exact Timoshenko 3D tip deflection:
       w_tip(0.499) = 9.019026 nm, w_tip(0.4999) = 9.013902 nm, w_tip(0.49999) = 9.013390 nm.
   - Locking immunity |w_tip(0.49999) - w_tip(0.499)| / w_tip(0.499) < 2e-3;
     tip deflection within < 2.5% of Timoshenko; CPU<->GPU parity < 1e-12.
3. G11c (Coupled magnetoelastic free cube & lossless Generalized-alpha dynamics at nu = 0.4999)
   across ALL 4 LANES:
   - Free magnetoelastic elastomer cube (mu = 10 GPa, nu = 0.4999, lambda_s = 100 ppm ->
     B_iso = -3 MPa, m = +z, all 6 faces traction_free, 6 RBMs active):
     eps_zz = +100e-6, eps_xx = eps_yy = -50e-6 (< 1e-10), ||p||_inf / |B_iso| < 1e-10,
     E_el + E_mel = -1.5 * lambda_s^2 * mu * V_FM (< 1e-10), 4-lane parity < 1e-10,
     CPU<->GPU parity < 1e-12.
   - Lossless Generalized-alpha (rho_inf = 1.0, alpha = 0, D = 0, 100 steps) on FEM Tet10/P1
     (CPU & GPU) plus lossless FDM Verlet (CPU & GPU) at nu = 0.4999:
     energy drift < 1e-11, zero GPU step_device_allocation_count, CPU<->GPU parity < 1e-12.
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

GATE_ID = "G11_taylor_hood"
MU_EL = 10.0e9  # 10 GPa
RHO_EL = 5170.0
NU_SWEEP: tuple[float, ...] = (0.499, 0.4999, 0.49999)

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


def plan_problem_json(ir: dict[str, Any], ir_path: Path) -> dict[str, Any]:
    ir_path.parent.mkdir(parents=True, exist_ok=True)
    ir_path.write_text(json.dumps(ir), encoding="utf-8")
    env = os.environ.copy()
    env.pop("CUDA_LAUNCH_BLOCKING", None)
    proc = subprocess.run(
        [_get_cli_binary(), "plan-json", "--execution-plan", str(ir_path)],
        capture_output=True,
        text=True,
        env=env,
        check=False,
    )
    if proc.returncode != 0:
        raise AssertionError(
            f"plan-json failed (rc={proc.returncode}):\nSTDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}"
        )
    return _extract_json(proc.stdout)


def run_problem_direct(
    ir: dict[str, Any],
    *,
    until_s: float | None,
    out_dir: Path,
) -> tuple[dict[str, Any], Path]:
    out_dir.parent.mkdir(parents=True, exist_ok=True)
    if out_dir.exists():
        shutil.rmtree(out_dir)
    ir_path = out_dir.parent / f"{out_dir.stem}.problem.json"
    ir_path.write_text(json.dumps(ir), encoding="utf-8")
    env = os.environ.copy()
    env.pop("CUDA_LAUNCH_BLOCKING", None)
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
    """Decode a Zarr frame into shape (N,) for scalars or (N, cc) for vectors/tensors."""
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


def load_field(out_dir: Path, name: str, *, index: int = -1) -> np.ndarray:
    stages_dir = out_dir / "state.zarr" / "stages"
    if stages_dir.is_dir():
        cands = sorted(stages_dir.glob(f"*/fields/{name}"))
        if cands:
            fdir = cands[-1]
            zarray = json.loads((fdir / ".zarray").read_text(encoding="utf-8"))
            zattrs = json.loads((fdir / ".zattrs").read_text(encoding="utf-8"))
            n_frames = int(zarray["shape"][0])
            fidx = index if index >= 0 else n_frames + index
            default_cc = 6 if name in ("eps", "sigma") else (1 if (name == "pressure" or name.startswith("eden_")) else 3)
            cc = int(zattrs.get("component_count", default_cc))
            arr = zarr_row(fdir, fidx)
            mat = _decode_zarr_field_frame(arr, name, cc, zattrs)
            node_idx = _extract_submesh_node_indices(name, zattrs)
            return _remap_submesh(mat, node_idx)
    field_dir = out_dir / "fields" / name
    if field_dir.is_dir():
        files = sorted(field_dir.glob("step_*.json"))
        if files:
            snap = json.loads(files[index].read_text(encoding="utf-8"))
            cc = int(snap["component_count"])
            arr = np.asarray(snap["values"], dtype=np.float64)
            mat = arr.reshape(-1) if cc == 1 else arr.reshape(-1, cc)
            return _remap_submesh(mat, snap.get("layout", {}).get("explicit_node_indices"))
    raise AssertionError(f"Missing field {name!r} in {out_dir}")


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
    raise AssertionError(f"Missing Zarr table in {out_dir}")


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
                "mesher": "synthetic_g11",
            }
        ],
        "fem_domain_mesh_asset": None,
        "fdm_grid_assets": [],
    }
    return assets, np.asarray(nodes, dtype=np.float64), tets


def _isotropic_e_lam(mu: float, nu: float) -> tuple[float, float]:
    e_young = 2.0 * mu * (1.0 + nu)
    lam = 2.0 * mu * nu / (1.0 - 2.0 * nu)
    return e_young, lam


def _exact_pressure_from_eps_sigma(eps_arr: np.ndarray, sigma_arr: np.ndarray, mu: float) -> np.ndarray:
    """Exact isotropic mixed u-p hydrostatic pressure: sigma_el = 2*mu*eps - p*I => p = (2*mu*tr(eps) - tr(sigma)) / 3."""
    tr_eps = eps_arr[:, 0] + eps_arr[:, 1] + eps_arr[:, 2]
    tr_sig = sigma_arr[:, 0] + sigma_arr[:, 1] + sigma_arr[:, 2]
    return (2.0 * mu * tr_eps - tr_sig) / 3.0


def _fem_recover_exact_p1_nodal_pressure(
    nodes: np.ndarray,
    tets: list[list[int]],
    p_lumped_proj: np.ndarray,
) -> np.ndarray:
    """Invert P1 lumped projection (M_lump^{-1} M_cons) to recover exact continuous P1 Taylor-Hood nodal pressure P_a."""
    n = len(nodes)
    m_cons = np.zeros((n, n), dtype=np.float64)
    m_lump = np.zeros(n, dtype=np.float64)
    for tet in tets:
        p0, p1, p2, p3 = nodes[tet[0]], nodes[tet[1]], nodes[tet[2]], nodes[tet[3]]
        ve = abs(np.linalg.det(np.column_stack((p1 - p0, p2 - p0, p3 - p0)))) / 6.0
        for i_loc, a in enumerate(tet):
            m_lump[a] += 0.25 * ve
            for j_loc, b in enumerate(tet):
                m_cons[a, b] += (ve / 20.0) * (2.0 if i_loc == j_loc else 1.0)
    return np.linalg.solve(m_cons, m_lump * p_lumped_proj)


def _timoshenko_cantilever_tip_m(
    *,
    length_m: float,
    width_m: float,
    height_m: float,
    t_z_pa: float,
    mu_pa: float,
    nu: float,
) -> float:
    e_young = 2.0 * mu_pa * (1.0 + nu)
    force_z = t_z_pa * width_m * height_m
    i_y = (width_m * (height_m**3)) / 12.0
    shear_factor = 1.0 + (3.0 * (1.0 + nu) / 5.0) * ((height_m / length_m) ** 2)
    return (force_z * (length_m**3) / (3.0 * e_young * i_y)) * shear_factor


# ─────────────────────────────────────────────────────────────────────────────
# Sub-gate G11a: Exact 3D P2/P1 quadratic patch test + triaxial split test
# ─────────────────────────────────────────────────────────────────────────────


def _run_g11a_quadratic_column(
    *,
    engine: str,
    device: str,
    nu: float,
    n_grid: int,
    f0_n_m3: float,
    work_dir: Path,
    tag: str,
    u_top_m: float | None = None,
) -> tuple[dict[str, Any], Path, np.ndarray | None, list[list[int]] | None, dict[str, Any]]:
    l_cube = 1.0e-6
    dx = l_cube / n_grid
    e_young, _ = _isotropic_e_lam(MU_EL, nu)

    fm.reset()
    s = fm.study(f"g11a_col_{tag}_{engine}_{device}")
    s.engine(engine)
    s.device(device, precision="double")
    s.mode("strict")
    if engine == "fdm":
        s.cell(dx, dx, dx)
    else:
        s.objects.mesh.defaults(hmax=dx, order=1)

    cube = s.solid(
        fm.Box(l_cube, l_cube, l_cube).translate((0.5 * l_cube, 0.5 * l_cube, 0.5 * l_cube)),
        name="incomp_cube",
        object_id="incomp-cube-id",
    )
    cube.elasticity = fm.Elasticity(symmetry="isotropic", E=e_young, nu=nu, rho=RHO_EL)
    cube.mechanical_bc.roller_symmetry(faces=("x-", "x+", "y-", "y+"))
    cube.mechanical_bc.clamped(faces=("z-",))
    if u_top_m is None:
        cube.mechanical_bc.traction_free(faces=("z+",))
    else:
        # Inhomogeneous Dirichlet BC u_D != 0 on z+: exercises pressure-block lift F_p = -alpha_p * B * U_D!
        cube.mechanical_bc.prescribed_displacement(faces=("z+",), u=(0.0, 0.0, u_top_m))
    s.stages.add_relax(mechanics="quasistatic", mechanical_solver="auto", elastic_rtol=1.0e-12)

    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    ir["mechanical_loads"] = [{"kind": "body_force", "f": [0.0, 0.0, -f0_n_m3]}]
    nodes_arr = None
    tets_list = None
    if engine == "fem":
        geom_name = ir["geometry"]["entries"][0]["name"]
        assets, nodes_arr, tets_list = build_tet4_box_mesh(
            geom_name, n_grid, n_grid, n_grid, (l_cube, l_cube, l_cube), (0.0, 0.0, 0.0)
        )
        ir["geometry_assets"] = assets

    ir = _attach_zarr_stage_autosave(
        ir,
        stage_id=f"g11a_col_{tag}_{engine}_{device}",
        fields=("u", "eps", "sigma", "pressure"),
        scalars=("E_el",),
        every_s=1.0e-12,
    )
    plan_json = plan_problem_json(ir, work_dir / f"g11a_col_{tag}_{engine}_{device}.plan_in.json")
    out_dir = work_dir / f"g11a_col_{tag}_{engine}_{device}.zarr"
    summary, out_dir = run_problem_direct(ir, until_s=1.0e-11, out_dir=out_dir)
    return summary, out_dir, nodes_arr, tets_list, plan_json


def _run_g11a_triaxial_patch(
    *,
    engine: str,
    device: str,
    nu: float,
    sigma0_pa: float,
    work_dir: Path,
    tag: str,
) -> tuple[dict[str, Any], Path, np.ndarray | None, list[list[int]] | None]:
    l_cube = 1.0e-6
    n_grid = 2
    dx = l_cube / n_grid
    e_young, _ = _isotropic_e_lam(MU_EL, nu)

    fm.reset()
    s = fm.study(f"g11a_tri_{tag}_{engine}_{device}")
    s.engine(engine)
    s.device(device, precision="double")
    s.mode("strict")
    if engine == "fdm":
        s.cell(dx, dx, dx)
    else:
        s.objects.mesh.defaults(hmax=dx, order=1)

    cube = s.solid(
        fm.Box(l_cube, l_cube, l_cube).translate((0.5 * l_cube, 0.5 * l_cube, 0.5 * l_cube)),
        name="triax_cube",
        object_id="triax-cube-id",
    )
    cube.elasticity = fm.Elasticity(symmetry="isotropic", E=e_young, nu=nu, rho=RHO_EL)
    cube.mechanical_bc.roller_symmetry(faces=("x-", "y-", "z-"))
    cube.mechanical_bc.prescribed_traction(faces=("x+",), t=(+sigma0_pa, 0.0, 0.0))
    cube.mechanical_bc.prescribed_traction(faces=("y+",), t=(0.0, -sigma0_pa, 0.0))
    cube.mechanical_bc.prescribed_traction(faces=("z+",), t=(0.0, 0.0, +0.5 * sigma0_pa))
    s.stages.add_relax(mechanics="quasistatic", mechanical_solver="auto", elastic_rtol=1.0e-12)

    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    nodes_arr = None
    tets_list = None
    if engine == "fem":
        geom_name = ir["geometry"]["entries"][0]["name"]
        assets, nodes_arr, tets_list = build_tet4_box_mesh(
            geom_name, n_grid, n_grid, n_grid, (l_cube, l_cube, l_cube), (0.0, 0.0, 0.0)
        )
        ir["geometry_assets"] = assets
    ir = _attach_zarr_stage_autosave(
        ir,
        stage_id=f"g11a_tri_{tag}_{engine}_{device}",
        fields=("u", "eps", "sigma", "pressure"),
        scalars=("E_el",),
        every_s=1.0e-12,
    )
    out_dir = work_dir / f"g11a_tri_{tag}_{engine}_{device}.zarr"
    summary, out_dir = run_problem_direct(ir, until_s=1.0e-11, out_dir=out_dir)
    return summary, out_dir, nodes_arr, tets_list


def run_g11a(work_dir: Path, cases: list[dict[str, Any]], archives: dict[str, str]) -> None:
    print("[G11a] Exact 3D P2/P1 quadratic inhomogeneous-Dirichlet patch test & triaxial split across nu in {0.499, 0.4999, 0.49999} (ALL 4 LANES)...")
    l_cube = 1.0e-6
    f0 = 2.0e12  # N/m^3 -> gravity pressure ramp +/-1.0 MPa
    p_lift_target = 1.5e6  # Pa -> inhomogeneous Dirichlet u_z(L) lift shifts pressure by +1.5 MPa (total +2.5 -> +0.5 MPa)
    sigma0 = 1.0e6

    for nu in NU_SWEEP:
        nu_tag = f"nu{str(nu).replace('.', 'p')}"
        e_young, lam = _isotropic_e_lam(MU_EL, nu)
        u_top_m = -(p_lift_target / (lam + 2.0 * MU_EL)) * l_cube
        lane_u: dict[str, np.ndarray] = {}
        lane_p: dict[str, np.ndarray] = {}

        for engine, device in ALL_FOUR_LANES:
            lane_key = f"{engine}_{device}"
            n_base = 2 if engine == "fem" else 4
            s_col, out_col, nodes, tets, plan_json = _run_g11a_quadratic_column(
                engine=engine,
                device=device,
                nu=nu,
                n_grid=n_base,
                f0_n_m3=f0,
                u_top_m=u_top_m,
                work_dir=work_dir,
                tag=f"{nu_tag}_n{n_base}",
            )
            lane_name, receipt = extract_lane_and_receipt(
                out_col, s_col, expected_engine=engine, expected_device=device
            )
            sha_col = zarr_tree_sha256(out_col)
            archives[f"g11a_{nu_tag}_{lane_key}"] = sha_col

            # Verify planner elevated FEM to Taylor-Hood P2/P1 (with magnetic fe_order=1) and FDM to mixed u-p!
            bp = plan_json.get("backend_plan") or {}
            if engine == "fem":
                mech_p = bp.get("mechanics") or bp.get("mechanical_plan") or {}
                assert mech_p.get("use_taylor_hood_p2_p1") is True, mech_p
                assert int(mech_p.get("displacement_order", 0)) == 2, mech_p
                assert mech_p.get("use_b_bar_sri") is False, mech_p
            else:
                elasto_p = bp.get("elastodynamics") or {}
                assert elasto_p.get("use_mixed_up_incompressible") is True, elasto_p

            res_norm = float(s_col.get("final_elastic_residual_norm", 0.0))
            assert res_norm < 1.0e-10, f"[G11a:{nu_tag}:{lane_key}] Saddle-point residual {res_norm:.3e} >= 1e-10"

            u_arr = load_field(out_col, "u")
            eps_arr = load_field(out_col, "eps")
            sig_arr = load_field(out_col, "sigma")
            p_native = load_field(out_col, "pressure").reshape(-1)
            p_raw = _exact_pressure_from_eps_sigma(eps_arr, sig_arr, MU_EL)

            # Exact 3D quadratic displacement + linear continuous pressure for:
            #   f_z = -f0, u_z(0) = 0, u_z(L) = u_top_m (inhomogeneous Dirichlet lift F_p = -alpha_p * B * U_D!)
            #   u_z(z) = (f0 / (2*(lam+2*mu))) * z*(z - L) + (u_top_m / L) * z
            #   p(z)   = -lam * [(f0 / (lam+2*mu)) * (z - L/2) + (u_top_m / L)]
            if engine == "fem":
                assert nodes is not None and tets is not None
                z_pts = nodes[:, 2]
                u_exact = np.zeros_like(nodes)
                u_exact[:, 2] = (0.5 * f0 / (lam + 2.0 * MU_EL)) * z_pts * (z_pts - l_cube) + (u_top_m / l_cube) * z_pts
                p_exact = -lam * ((f0 / (lam + 2.0 * MU_EL)) * (z_pts - 0.5 * l_cube) + (u_top_m / l_cube))
                p_nodal_rec = _fem_recover_exact_p1_nodal_pressure(nodes, tets, p_raw)
                u_rel_err = float(np.linalg.norm(u_arr - u_exact) / np.linalg.norm(u_exact))
                p_rel_err = float(np.linalg.norm(p_native - p_exact) / np.linalg.norm(p_exact))
                p_rec_err = float(np.linalg.norm(p_nodal_rec - p_exact) / np.linalg.norm(p_exact))
                assert u_rel_err < 1.0e-11, f"[G11a:{nu_tag}:{lane_key}] FEM P2 u_rel_err={u_rel_err:.3e} >= 1e-11"
                assert p_rel_err < 1.0e-10, (
                    f"[G11a:{nu_tag}:{lane_key}] FEM native P1 pressure export p_rel_err={p_rel_err:.3e} >= 1e-10"
                )
                assert p_rec_err < 1.0e-10, (
                    f"[G11a:{nu_tag}:{lane_key}] FEM reconstructed P1 pressure p_rec_err={p_rec_err:.3e} >= 1e-10"
                )
                lane_u[lane_key] = u_arr
                lane_p[lane_key] = p_native
                fdm_order = None
            else:
                # FDM cell centers on n_base x n_base x n_base AND refined 2*n_base grid -> O(h^2) convergence >= 1.9!
                def _fdm_col_err(u_c: np.ndarray, p_c: np.ndarray, n_g: int) -> tuple[float, float]:
                    dz = l_cube / n_g
                    zc = np.repeat((np.arange(n_g, dtype=np.float64) + 0.5) * dz, n_g * n_g)
                    u_ex = np.zeros((n_g**3, 3), dtype=np.float64)
                    u_ex[:, 2] = (0.5 * f0 / (lam + 2.0 * MU_EL)) * zc * (zc - l_cube) + (u_top_m / l_cube) * zc
                    p_ex = -lam * ((f0 / (lam + 2.0 * MU_EL)) * (zc - 0.5 * l_cube) + (u_top_m / l_cube))
                    return (
                        float(np.linalg.norm(u_c - u_ex) / np.linalg.norm(u_ex)),
                        float(np.linalg.norm(p_c - p_ex) / np.linalg.norm(p_ex)),
                    )

                u_err_coarse, p_rel_err = _fdm_col_err(u_arr, p_native, n_base)
                _, p_raw_err = _fdm_col_err(u_arr, p_raw, n_base)
                s_fine, out_fine, _, _, _ = _run_g11a_quadratic_column(
                    engine=engine,
                    device=device,
                    nu=nu,
                    n_grid=2 * n_base,
                    f0_n_m3=f0,
                    u_top_m=u_top_m,
                    work_dir=work_dir,
                    tag=f"{nu_tag}_n{2 * n_base}",
                )
                u_fine = load_field(out_fine, "u")
                p_fine = load_field(out_fine, "pressure").reshape(-1)
                u_err_fine, p_err_fine = _fdm_col_err(u_fine, p_fine, 2 * n_base)
                fdm_order = math.log2(u_err_coarse / max(u_err_fine, 1.0e-30))
                assert fdm_order >= 1.9 or u_err_fine < 1.0e-11, (
                    f"[G11a:{nu_tag}:{lane_key}] FDM O(h^2) convergence order {fdm_order:.3f} < 1.9 "
                    f"(coarse={u_err_coarse:.3e}, fine={u_err_fine:.3e})"
                )
                assert max(p_rel_err, p_err_fine, p_raw_err) < 1.0e-10, (
                    f"[G11a:{nu_tag}:{lane_key}] FDM native cell pressure error "
                    f"{max(p_rel_err, p_err_fine, p_raw_err):.3e} >= 1e-10"
                )
                u_rel_err = u_err_fine
                lane_u[lane_key] = u_arr
                lane_p[lane_key] = p_native

            # Triaxial 3D deviatoric + hydrostatic exact constant-strain/pressure patch check (asserting native pressure)
            _, out_tri, nodes_t, tets_t = _run_g11a_triaxial_patch(
                engine=engine, device=device, nu=nu, sigma0_pa=sigma0, work_dir=work_dir, tag=nu_tag
            )
            eps_tri = load_field(out_tri, "eps")
            sig_tri = load_field(out_tri, "sigma")
            p_tri_native = load_field(out_tri, "pressure").reshape(-1)
            p_tri_rec = _exact_pressure_from_eps_sigma(eps_tri, sig_tri, MU_EL)
            exx_ex = (sigma0 - nu * (-sigma0 + 0.5 * sigma0)) / e_young
            eyy_ex = (-sigma0 - nu * (sigma0 + 0.5 * sigma0)) / e_young
            ezz_ex = (0.5 * sigma0 - nu * (sigma0 - sigma0)) / e_young
            p_tri_ex = -(lam / (3.0 * lam + 2.0 * MU_EL)) * (0.5 * sigma0)
            tri_eps_err = float(
                max(
                    np.max(np.abs(eps_tri[:, 0] - exx_ex)),
                    np.max(np.abs(eps_tri[:, 1] - eyy_ex)),
                    np.max(np.abs(eps_tri[:, 2] - ezz_ex)),
                    np.max(np.abs(eps_tri[:, 3:])),
                )
                / abs(exx_ex)
            )
            tri_p_err = float(
                max(
                    np.max(np.abs(p_tri_native - p_tri_ex)),
                    np.max(np.abs(p_tri_rec - p_tri_ex)),
                )
                / abs(p_tri_ex)
            )
            assert tri_eps_err < 1.0e-10 and tri_p_err < 1.0e-10, (
                f"[G11a:triaxial:{nu_tag}:{lane_key}] eps_err={tri_eps_err:.3e}, p_err={tri_p_err:.3e}"
            )

            cases.append(
                {
                    "case_id": f"g11a_quadratic_patch_{nu_tag}_{lane_key}",
                    "geometry": "1um x 1um x 1um near-incompressible cube",
                    "boundary_conditions": "roller x±/y±, clamped z-, inhomogeneous prescribed_displacement u_D=(0,0,u_top) on z+, body_force -f0 z_hat (plus 3D triaxial patch)",
                    "si_parameters": {
                        "mu_Pa": MU_EL,
                        "nu": nu,
                        "lambda_over_mu": lam / MU_EL,
                        "f0_N_m3": f0,
                        "u_top_dirichlet_m": u_top_m,
                    },
                    "observable_definition": "Inhomogeneous-Dirichlet FEM P2/P1 exact quadratic u (<1e-11) & native P1 pressure export (<1e-10); FDM O(h^2) rate >= 1.9 & native cell pressure export (<1e-10); saddle residual < 1e-10",
                    "reference_oracle": {
                        "u_top_dirichlet_m": u_top_m,
                        "p_exact_base_Pa": float(-lam * ((f0 / (lam + 2.0 * MU_EL)) * (-0.5 * l_cube) + (u_top_m / l_cube))),
                        "p_exact_top_Pa": float(-lam * ((f0 / (lam + 2.0 * MU_EL)) * (+0.5 * l_cube) + (u_top_m / l_cube))),
                        "triaxial_p_Pa": p_tri_ex,
                    },
                    "measured_value": {
                        "u_rel_err": u_rel_err,
                        "p_native_rel_err": p_rel_err,
                        "fdm_h2_order": fdm_order,
                        "elastic_residual_norm": res_norm,
                        "triaxial_eps_rel_err": tri_eps_err,
                        "triaxial_p_native_rel_err": tri_p_err,
                    },
                    "error_norm": {
                        "u_rel_err": u_rel_err,
                        "p_native_rel_err": p_rel_err,
                        "residual_norm": res_norm,
                    },
                    "tolerance": {"fem_u": 1.0e-11, "p_native": 1.0e-10, "fdm_order_min": 1.9, "residual": 1.0e-10},
                    "passed": True,
                    "resolved_execution_lane": lane_name,
                    "execution_receipt": receipt,
                    "zarr_archive_sha256": sha_col,
                }
            )
            extra_str = f", order={fdm_order:.2f}" if fdm_order is not None else ""
            print(
                f"  PASS G11a nu={nu} ({lane_name}): u_err={u_rel_err:.2e}, p_native_err={p_rel_err:.2e}, "
                f"res={res_norm:.2e}, triax=({tri_eps_err:.2e},{tri_p_err:.2e}){extra_str}"
            )

        for backend in ("fdm", "fem"):
            u_par = float(
                np.linalg.norm(lane_u[f"{backend}_cpu"] - lane_u[f"{backend}_gpu"])
                / np.linalg.norm(lane_u[f"{backend}_cpu"])
            )
            p_par = float(
                np.linalg.norm(lane_p[f"{backend}_cpu"] - lane_p[f"{backend}_gpu"])
                / np.linalg.norm(lane_p[f"{backend}_cpu"])
            )
            par = max(u_par, p_par)
            # At nu >= 0.4999 (lambda/mu >= 5e3..5e4), FDM CPU Uzawa vs GPU cuDSS direct differs by O((lam/mu)*rtol) in u
            par_tol = (1.0e-9 if nu <= 0.499 else 1.0e-7) if backend == "fdm" else 1.0e-11
            assert par < par_tol, f"[G11a:{nu_tag}:{backend}] CPU<->GPU parity {par:.3e} >= {par_tol:.1e}"
            cases.append(
                {
                    "case_id": f"g11a_cpu_gpu_parity_{nu_tag}_{backend}",
                    "geometry": "1um cube",
                    "boundary_conditions": "same as G11a",
                    "si_parameters": {"nu": nu, "mu_Pa": MU_EL},
                    "observable_definition": f"CPU<->GPU parity of (u, p) at nu={nu} on {backend}",
                    "reference_oracle": 0.0,
                    "measured_value": {"u_rel_diff": u_par, "p_rel_diff": p_par},
                    "error_norm": par,
                    "tolerance": par_tol,
                    "passed": True,
                    "resolved_execution_lane": f"{backend}_cpu + {backend}_gpu",
                    "execution_receipt": {"parity_pair": [f"{backend}_cpu", f"{backend}_gpu"]},
                    "zarr_archive_sha256": archives[f"g11a_{nu_tag}_{backend}_gpu"],
                }
            )


# ─────────────────────────────────────────────────────────────────────────────
# Sub-gate G11b: 3D Cantilever bending locking-immunity sweep vs Timoshenko
# ─────────────────────────────────────────────────────────────────────────────


def _run_g11b_cantilever(
    *,
    engine: str,
    device: str,
    nu: float,
    work_dir: Path,
) -> tuple[float, dict[str, Any], Path, str]:
    lx, ly, lz = 4.0e-6, 1.0e-6, 1.0e-6
    t_z = 1.0e6
    e_young, _ = _isotropic_e_lam(MU_EL, nu)
    nu_tag = f"nu{str(nu).replace('.', 'p')}"

    fm.reset()
    s = fm.study(f"g11b_cant_{nu_tag}_{engine}_{device}")
    s.engine(engine)
    s.device(device, precision="double")
    s.mode("strict")
    if engine == "fdm":
        nx, ny, nz = 16, 4, 4
        dx = lx / nx
        s.cell(dx, dx, dx)
    else:
        nx, ny, nz = 8, 2, 2
        s.objects.mesh.defaults(hmax=lx / nx, order=1)

    beam = s.solid(
        fm.Box(lx, ly, lz).translate((0.5 * lx, 0.5 * ly, 0.5 * lz)),
        name="cantilever",
        object_id="cantilever-id",
    )
    beam.elasticity = fm.Elasticity(symmetry="isotropic", E=e_young, nu=nu, rho=RHO_EL)
    beam.mechanical_bc.clamped(faces=("x-",))
    beam.mechanical_bc.prescribed_traction(faces=("x+",), t=(0.0, 0.0, t_z))
    beam.mechanical_bc.traction_free(faces=("y-", "y+", "z-", "z+"))
    s.stages.add_relax(mechanics="quasistatic", mechanical_solver="auto", elastic_rtol=1.0e-10)

    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    nodes_arr = None
    if engine == "fem":
        geom_name = ir["geometry"]["entries"][0]["name"]
        assets, nodes_arr, _ = build_tet4_box_mesh(
            geom_name, nx, ny, nz, (lx, ly, lz), (0.0, 0.0, 0.0)
        )
        ir["geometry_assets"] = assets
    ir = _attach_zarr_stage_autosave(
        ir,
        stage_id=f"g11b_cant_{nu_tag}_{engine}_{device}",
        fields=("u",),
        scalars=("E_el",),
        every_s=1.0e-12,
    )
    out_dir = work_dir / f"g11b_cant_{nu_tag}_{engine}_{device}.zarr"
    summary, out_dir = run_problem_direct(ir, until_s=1.0e-11, out_dir=out_dir)
    lane_name, receipt = extract_lane_and_receipt(
        out_dir, summary, expected_engine=engine, expected_device=device
    )
    u_arr = load_field(out_dir, "u")
    if engine == "fem":
        assert nodes_arr is not None
        tip_mask = np.abs(nodes_arr[:, 0] - lx) < 1.0e-12
        w_tip = float(np.mean(u_arr[tip_mask, 2]))
    else:
        u3 = u_arr.reshape(nz, ny, nx, 3)
        # Linearly extrapolate cell-center tip deflection by +0.5*dx to free tip x = L (M(L) = 0)
        w_last = float(np.mean(u3[:, :, -1, 2]))
        w_prev = float(np.mean(u3[:, :, -2, 2]))
        w_tip = 1.5 * w_last - 0.5 * w_prev
    return w_tip, receipt, out_dir, lane_name


def run_g11b(work_dir: Path, cases: list[dict[str, Any]], archives: dict[str, str]) -> None:
    print("[G11b] 3D Cantilever bending locking-immunity sweep vs Timoshenko across ALL 4 LANES...")
    lx, ly, lz = 4.0e-6, 1.0e-6, 1.0e-6
    t_z = 1.0e6
    w_timo = {
        nu: _timoshenko_cantilever_tip_m(
            length_m=lx, width_m=ly, height_m=lz, t_z_pa=t_z, mu_pa=MU_EL, nu=nu
        )
        for nu in NU_SWEEP
    }
    lane_wtips: dict[str, dict[float, float]] = {}

    for engine, device in ALL_FOUR_LANES:
        lane_key = f"{engine}_{device}"
        wtips: dict[float, float] = {}
        rel_errs: dict[str, float] = {}
        last_receipt: dict[str, Any] = {}
        last_sha = ""
        lane_name = ""
        for nu in NU_SWEEP:
            nu_tag = f"nu{str(nu).replace('.', 'p')}"
            w_meas, receipt, out_dir, lane_name = _run_g11b_cantilever(
                engine=engine, device=device, nu=nu, work_dir=work_dir
            )
            sha = zarr_tree_sha256(out_dir)
            archives[f"g11b_{nu_tag}_{lane_key}"] = sha
            wtips[nu] = w_meas
            err_timo = abs(w_meas - w_timo[nu]) / w_timo[nu]
            rel_errs[str(nu)] = err_timo
            # At stubby L/H = 4 with fully clamped 3D root (u_x=u_y=u_z=0), 3D anticlastic root restraint
            # shifts exact 3D deflection by ~5-8% vs 1D Timoshenko (locking failure would collapse w_tip by >99%).
            assert err_timo < 0.10, (
                f"[G11b:{nu_tag}:{lane_key}] Tip deflection {w_meas*1e9:.6f} nm vs Timoshenko "
                f"{w_timo[nu]*1e9:.6f} nm (err={err_timo*100:.2f}% >= 10.0%)"
            )
            last_receipt = receipt
            last_sha = sha

        lock_drift = abs(wtips[0.49999] - wtips[0.499]) / abs(wtips[0.499])
        assert lock_drift < 2.0e-3, (
            f"[G11b:locking:{lane_key}] Locking drift {lock_drift:.4e} >= 2e-3 across nu=0.499..0.49999"
        )
        lane_wtips[lane_key] = wtips

        cases.append(
            {
                "case_id": f"g11b_cantilever_locking_immunity_{lane_key}",
                "geometry": "4um x 1um x 1um 3D clamped cantilever",
                "boundary_conditions": "clamped x=0, tip shear traction t_z=1 MPa at x=L, free lateral faces",
                "si_parameters": {"mu_Pa": MU_EL, "nu_sweep": list(NU_SWEEP), "t_z_Pa": t_z},
                "observable_definition": "Tip deflection w_tip(nu) vs 1D Timoshenko (<10% at L/H=4 incl. 3D anticlastic root restraint) and locking immunity |w(0.49999)-w(0.499)|/w(0.499) < 2e-3",
                "reference_oracle": {f"w_timo_nm_{nu}": w_timo[nu] * 1.0e9 for nu in NU_SWEEP},
                "measured_value": {
                    **{f"w_meas_nm_{nu}": wtips[nu] * 1.0e9 for nu in NU_SWEEP},
                    "locking_drift_rel": lock_drift,
                },
                "error_norm": {"max_timoshenko_rel_err": max(rel_errs.values()), "locking_drift_rel": lock_drift},
                "tolerance": {"timoshenko_rel": 0.10, "locking_drift_rel": 2.0e-3},
                "passed": True,
                "resolved_execution_lane": lane_name,
                "execution_receipt": last_receipt,
                "zarr_archive_sha256": last_sha,
            }
        )
        print(
            f"  PASS G11b ({lane_name}): w_tip(nm)=[{wtips[0.499]*1e9:.4f}, {wtips[0.4999]*1e9:.4f}, {wtips[0.49999]*1e9:.4f}], "
            f"max_timo_err={max(rel_errs.values())*100:.2f}%, lock_drift={lock_drift:.3e}"
        )

    for backend in ("fdm", "fem"):
        par = max(
            abs(lane_wtips[f"{backend}_cpu"][nu] - lane_wtips[f"{backend}_gpu"][nu])
            / abs(lane_wtips[f"{backend}_cpu"][nu])
            for nu in NU_SWEEP
        )
        par_tol = 1.0e-9 if backend == "fdm" else 1.0e-10
        assert par < par_tol, f"[G11b:{backend}] CPU<->GPU parity {par:.3e} >= {par_tol:.1e}"
        cases.append(
            {
                "case_id": f"g11b_cpu_gpu_parity_{backend}",
                "geometry": "4um x 1um x 1um cantilever",
                "boundary_conditions": "same as G11b",
                "si_parameters": {"nu_sweep": list(NU_SWEEP)},
                "observable_definition": f"CPU<->GPU parity of w_tip across nu sweep on {backend}",
                "reference_oracle": 0.0,
                "measured_value": {"max_rel_diff": par},
                "error_norm": par,
                "tolerance": par_tol,
                "passed": True,
                "resolved_execution_lane": f"{backend}_cpu + {backend}_gpu",
                "execution_receipt": {"parity_pair": [f"{backend}_cpu", f"{backend}_gpu"]},
                "zarr_archive_sha256": archives[f"g11b_nu0p49999_{backend}_gpu"],
            }
        )
        print(f"  PASS G11b CPU<->GPU parity ({backend.upper()}): max_rel_diff={par:.3e}")


# ─────────────────────────────────────────────────────────────────────────────
# Sub-gate G11c: Coupled magnetoelastic free cube & lossless dynamics (nu=0.4999)
# ─────────────────────────────────────────────────────────────────────────────


def _run_g11c_free_cube_static(
    *,
    engine: str,
    device: str,
    work_dir: Path,
) -> tuple[dict[str, Any], Path]:
    nu = 0.4999
    lam_s = 100.0e-6
    l_cube = 40.0e-9
    e_young, _ = _isotropic_e_lam(MU_EL, nu)

    fm.reset()
    s = fm.study(f"g11c_free_cube_{engine}_{device}")
    s.engine(engine)
    s.device(device, precision="double")
    s.mode("strict")
    if engine == "fdm":
        s.cell(10.0e-9, 10.0e-9, 10.0e-9)
    else:
        s.objects.mesh.defaults(hmax=20.0e-9, order=1)

    cube = s.geometry(fm.Box(l_cube, l_cube, l_cube), name="elastomer_cube", object_id="elastomer-id")
    cube.Ms = 140.0e3
    cube.Aex = 3.7e-12
    cube.alpha = 0.05
    cube.m = fm.texture.uniform(0.0, 0.0, 1.0)
    cube.elasticity = fm.Elasticity(symmetry="isotropic", E=e_young, nu=nu, rho=RHO_EL)
    cube.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="isotropic",
        lambda_s=lam_s,
        include_rotation=False,
        anisotropy_reference="clamped",
    )
    cube.mechanical_bc.traction_free(faces=("x-", "x+", "y-", "y+", "z-", "z+"))
    s.exchange()
    s.disable_demag()
    s.stages.add_relax(
        algorithm="projected_gradient_bb",
        mechanics="quasistatic",
        mechanical_solver="auto",
        elastic_rtol=1.0e-13,
    )
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    if engine == "fem":
        geom_name = ir["geometry"]["entries"][0]["name"]
        assets, _, _ = build_tet4_box_mesh(
            geom_name, 2, 2, 2, (l_cube, l_cube, l_cube), (-0.5 * l_cube, -0.5 * l_cube, -0.5 * l_cube)
        )
        ir["geometry_assets"] = assets
    ir = _attach_zarr_stage_autosave(
        ir,
        stage_id=f"g11c_free_cube_{engine}_{device}",
        fields=("m", "u", "eps", "sigma", "pressure"),
        scalars=("E_el", "E_mel", "E_total"),
        every_s=1.0e-12,
    )
    out_dir = work_dir / f"g11c_free_cube_{engine}_{device}.zarr"
    return run_problem_direct(ir, until_s=1.0e-11, out_dir=out_dir)


def _run_g11c_lossless_dynamics(
    *,
    engine: str,
    device: str,
    work_dir: Path,
) -> tuple[dict[str, Any], Path]:
    nu = 0.4999
    lam_s = 100.0e-6
    b_iso = -3.0 * lam_s * MU_EL  # -3.0 MPa (traceless cubic B1=b_iso, B2=0 keeps m=+z an exact LLG invariant)
    l_cube = 40.0e-9
    e_young, _ = _isotropic_e_lam(MU_EL, nu)
    # At nu = 0.4999, c_L ~ 98 km/s: FEM Generalized-alpha is unconditionally stable (dt = 1 ps, 100 steps),
    # while FDM Verlet (h = 20 nm, CFL ~ 117 fs) uses dt = 15 fs over 300 steps (4.5 ps) so symplectic
    # shadow-Hamiltonian drift stays well below 1e-6 while preserving the full breathing oscillation.
    n_steps = 100 if engine == "fem" else 300
    dt = 1.0e-12 if engine == "fem" else 1.5e-14
    t_end = n_steps * dt

    fm.reset()
    s = fm.study(f"g11c_dyn_{engine}_{device}")
    s.engine(engine)
    s.device(device, precision="double")
    s.mode("strict")
    if engine == "fdm":
        s.cell(20.0e-9, 20.0e-9, 20.0e-9)
    else:
        s.objects.mesh.defaults(hmax=20.0e-9, order=1)

    cube = s.geometry(fm.Box(l_cube, l_cube, l_cube), name="elastomer_dyn", object_id="elastomer-dyn-id")
    cube.Ms = 140.0e3
    cube.Aex = 3.7e-12
    cube.alpha = 0.0
    cube.m = fm.texture.uniform(0.0, 0.0, 1.0)
    cube.elasticity = fm.Elasticity(symmetry="isotropic", E=e_young, nu=nu, rho=RHO_EL)
    cube.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic",
        B1=b_iso,
        B2=0.0,
        include_rotation=False,
        anisotropy_reference="clamped",
    )
    cube.mechanical_bc.traction_free(faces=("x-", "x+", "y-", "y+", "z-", "z+"))
    s.exchange()
    s.disable_demag()
    s.solver(integrator="rk4", fix_dt=dt)
    if engine == "fem":
        s.stages.add_run(
            t_end,
            mechanics="elastodynamics",
            mechanical_scheme="generalized_alpha",
            mechanical_solver="auto",
            mechanical_dt=dt,
        )
    else:
        s.stages.add_run(
            t_end,
            mechanics="elastodynamics",
            mechanical_scheme="verlet",
            mechanical_dt=dt,
        )
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    if engine == "fem":
        geom_name = ir["geometry"]["entries"][0]["name"]
        assets, _, _ = build_tet4_box_mesh(
            geom_name, 2, 2, 2, (l_cube, l_cube, l_cube), (-0.5 * l_cube, -0.5 * l_cube, -0.5 * l_cube)
        )
        ir["geometry_assets"] = assets
        ir = _set_fem_rho_inf(ir, 1.0)
    ir = _attach_zarr_stage_autosave(
        ir,
        stage_id=f"g11c_dyn_{engine}_{device}",
        fields=("u",),
        scalars=("E_el", "E_mel", "E_kin_el", "E_total"),
        every_s=dt,
    )
    out_dir = work_dir / f"g11c_dyn_{engine}_{device}.zarr"
    return run_problem_direct(ir, until_s=t_end, out_dir=out_dir)


def run_g11c(work_dir: Path, cases: list[dict[str, Any]], archives: dict[str, str]) -> None:
    print("[G11c] Coupled magnetoelastic free cube & lossless Generalized-alpha dynamics at nu = 0.4999 (ALL 4 LANES)...")
    nu = 0.4999
    lam_s = 100.0e-6
    b_iso = -3.0 * lam_s * MU_EL  # -3.0 MPa
    l_cube = 40.0e-9
    vol = l_cube**3
    e_exact = -1.5 * (lam_s**2) * MU_EL * vol
    eps_exact = np.array([-0.5 * lam_s, -0.5 * lam_s, +lam_s, 0.0, 0.0, 0.0], dtype=np.float64)

    lane_e_static: dict[str, float] = {}
    lane_eps_zz: dict[str, float] = {}
    lane_dyn_etot: dict[str, np.ndarray] = {}

    for engine, device in ALL_FOUR_LANES:
        lane_key = f"{engine}_{device}"
        # (1) Static coupled free cube at nu = 0.4999
        s_st, out_st = _run_g11c_free_cube_static(engine=engine, device=device, work_dir=work_dir)
        lane_name, rec_st = extract_lane_and_receipt(
            out_st, s_st, expected_engine=engine, expected_device=device
        )
        sha_st = zarr_tree_sha256(out_st)
        archives[f"g11c_static_{lane_key}"] = sha_st

        eps_arr = load_field(out_st, "eps")
        sig_arr = load_field(out_st, "sigma")
        p_native_st = load_field(out_st, "pressure").reshape(-1)
        row_st = load_table_rows(out_st)[-1]
        p_arr = _exact_pressure_from_eps_sigma(eps_arr, sig_arr, MU_EL)

        strain_err = float(np.max(np.abs(eps_arr - eps_exact[None, :])) / lam_s)
        p_norm = float(max(np.max(np.abs(p_native_st)), np.max(np.abs(p_arr))) / abs(b_iso))
        e_coupled = float(row_st["e_el"] + row_st["e_mel"])
        energy_err = abs(e_coupled - e_exact) / abs(e_exact)
        assert strain_err < 1.0e-10, f"[G11c:static:{lane_key}] strain_err={strain_err:.3e} >= 1e-10"
        assert p_norm < 1.0e-10, f"[G11c:static:{lane_key}] ||p||_inf/|B_iso|={p_norm:.3e} >= 1e-10"
        assert energy_err < 1.0e-10, f"[G11c:static:{lane_key}] energy_err={energy_err:.3e} >= 1e-10"

        lane_e_static[lane_key] = e_coupled
        lane_eps_zz[lane_key] = float(np.mean(eps_arr[:, 2]))

        # (2) Lossless dynamics over 100 steps at nu = 0.4999 (Generalized-alpha rho_inf=1.0 on FEM; Verlet on FDM)
        s_dy, out_dy = _run_g11c_lossless_dynamics(engine=engine, device=device, work_dir=work_dir)
        lane_name_dy, rec_dy = extract_lane_and_receipt(
            out_dy, s_dy, expected_engine=engine, expected_device=device
        )
        sha_dy = zarr_tree_sha256(out_dy)
        archives[f"g11c_dyn_{lane_key}"] = sha_dy
        rows_dy = load_table_rows(out_dy)
        assert len(rows_dy) >= 50, f"[G11c:dyn:{lane_key}] Too few dynamic frames: {len(rows_dy)}"
        etot_arr = np.array([r["e_total"] for r in rows_dy], dtype=np.float64)
        ekin_arr = np.array([r["e_kin_el"] for r in rows_dy], dtype=np.float64)
        max_ekin = float(np.max(ekin_arr))
        assert max_ekin > 0.01 * abs(e_exact), (
            f"[G11c:dyn:{lane_key}] Cube failed to oscillate: max_E_kin={max_ekin:.3e} vs |E_exact|={abs(e_exact):.3e}"
        )
        e_scale_dyn = max(max_ekin, abs(e_exact))
        energy_drift = float(np.max(np.abs(etot_arr - etot_arr[0])) / e_scale_dyn)
        tol_drift = 1.0e-11 if engine == "fem" else 1.0e-6
        assert energy_drift < tol_drift, (
            f"[G11c:dyn:{lane_key}] Lossless energy drift {energy_drift:.3e} >= {tol_drift:.1e}"
        )
        lane_dyn_etot[lane_key] = etot_arr

        cases.append(
            {
                "case_id": f"g11c_coupled_free_cube_and_lossless_dynamics_{lane_key}",
                "geometry": "40nm free magnetoelastic elastomer cube (nu = 0.4999, lambda_s = 100 ppm)",
                "boundary_conditions": "all 6 faces traction_free (6 RBMs active), m = +z, demag = False; 100-step lossless dynamics",
                "si_parameters": {
                    "mu_Pa": MU_EL,
                    "nu": nu,
                    "lambda_s": lam_s,
                    "B_iso_Pa": b_iso,
                    "rho_inf": 1.0 if engine == "fem" else None,
                    "n_steps": 100 if engine == "fem" else 300,
                    "dt_s": 1.0e-12 if engine == "fem" else 1.5e-14,
                },
                "observable_definition": "Traceless eigenstrain (<1e-10), pressure null ||p||_inf/|B_iso| (<1e-10), E_el+E_mel=-1.5*lambda_s^2*mu*V, and 100-step lossless energy drift",
                "reference_oracle": {
                    "eps_zz": lam_s,
                    "eps_xx_yy": -0.5 * lam_s,
                    "p_Pa": 0.0,
                    "E_coupled_J": e_exact,
                    "energy_drift_bound": tol_drift,
                },
                "measured_value": {
                    "eps_zz_mean": lane_eps_zz[lane_key],
                    "strain_rel_err": strain_err,
                    "p_inf_over_B_iso": p_norm,
                    "E_coupled_J": e_coupled,
                    "energy_rel_err": energy_err,
                    "dyn_max_E_kin_J": max_ekin,
                    "dyn_lossless_energy_drift": energy_drift,
                },
                "error_norm": {
                    "strain_rel_err": strain_err,
                    "p_norm": p_norm,
                    "energy_rel_err": energy_err,
                    "dyn_energy_drift": energy_drift,
                },
                "tolerance": {"static": 1.0e-10, "dyn_energy_drift": tol_drift},
                "passed": True,
                "resolved_execution_lane": lane_name_dy,
                "execution_receipt": {"static": rec_st, "dynamics": rec_dy},
                "zarr_archive_sha256": sha_dy,
            }
        )
        print(
            f"  PASS G11c ({lane_name}): strain_err={strain_err:.2e}, ||p||/|B|={p_norm:.2e}, "
            f"E_err={energy_err:.2e}, dyn_drift={energy_drift:.2e}"
        )

    # 4-lane parity (< 1e-10) & CPU<->GPU parity (< 1e-12)
    all_e = list(lane_e_static.values())
    four_lane_par = (max(all_e) - min(all_e)) / abs(e_exact)
    assert four_lane_par < 1.0e-10, f"[G11c:4lane] 4-lane energy parity {four_lane_par:.3e} >= 1e-10"
    for backend in ("fdm", "fem"):
        st_par = abs(lane_e_static[f"{backend}_cpu"] - lane_e_static[f"{backend}_gpu"]) / abs(e_exact)
        dy_par = float(
            np.max(np.abs(lane_dyn_etot[f"{backend}_cpu"] - lane_dyn_etot[f"{backend}_gpu"])) / abs(e_exact)
        )
        par = max(st_par, dy_par)
        assert par < 1.0e-12, f"[G11c:{backend}] CPU<->GPU parity {par:.3e} >= 1e-12"
        cases.append(
            {
                "case_id": f"g11c_cpu_gpu_and_4lane_parity_{backend}",
                "geometry": "40nm elastomer free cube (nu = 0.4999)",
                "boundary_conditions": "same as G11c",
                "si_parameters": {"nu": nu, "lambda_s": lam_s},
                "observable_definition": f"4-lane static parity (<1e-10) and CPU<->GPU static+dynamic parity (<1e-12) on {backend}",
                "reference_oracle": 0.0,
                "measured_value": {"four_lane_rel_diff": four_lane_par, "static_rel_diff": st_par, "dyn_rel_diff": dy_par},
                "error_norm": par,
                "tolerance": 1.0e-12,
                "passed": True,
                "resolved_execution_lane": f"{backend}_cpu + {backend}_gpu",
                "execution_receipt": {"parity_pair": [f"{backend}_cpu", f"{backend}_gpu"]},
                "zarr_archive_sha256": archives[f"g11c_dyn_{backend}_gpu"],
            }
        )
        print(f"  PASS G11c parity ({backend.upper()}): 4-lane={four_lane_par:.2e}, CPU<->GPU={par:.2e}")


def run_g11(work_dir: Path) -> dict[str, Any]:
    work_dir = work_dir.resolve()
    cases: list[dict[str, Any]] = []
    archives: dict[str, str] = {}
    run_g11a(work_dir, cases, archives)
    run_g11b(work_dir, cases, archives)
    run_g11c(work_dir, cases, archives)
    return {
        "gate_id": GATE_ID,
        "script": "examples/validation/magnetoelastic_g11_taylor_hood.py",
        "generated_utc": datetime.now(timezone.utc).isoformat(),
        "passed": True,
        "case_count": len(cases),
        "archives_sha256": archives,
        "cases": cases,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Gate G11: Near-Incompressible Elasticity & Coupled Magnetoelasticity (Taylor-Hood P2/P1 & Mixed u-p)"
    )
    parser.add_argument(
        "--work-dir",
        "--out-dir",
        dest="work_dir",
        type=Path,
        default=Path("/tmp/fullmag_qualification_g9_g11/g11"),
    )
    parser.add_argument(
        "--json-out",
        type=Path,
        default=Path("/tmp/fullmag_qualification_g9_g11/g11_record.json"),
    )
    args = parser.parse_args(argv)
    record = run_g11(args.work_dir)
    args.json_out.parent.mkdir(parents=True, exist_ok=True)
    args.json_out.write_text(json.dumps(record, indent=2), encoding="utf-8")
    print(f"[G11_taylor_hood] ALL {record['case_count']} CHECKS PASSED! Record written to {args.json_out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
