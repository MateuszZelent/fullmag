#!/usr/bin/env python3
"""Canonical Qualification Gate G2:
1. 1D Flauger et al. 250 nm Ni + 100 nm Al bilayer across ALL 4 LANES
   (FDM CPU, FDM GPU, FEM CPU, FEM GPU):
     - eps_yy = eps_zz = 0, u(0) = 0, free end sigma_ix^tot = 0
     - C11 = 254 GPa, C12 = 155 GPa, lambda_100 = -46e-6, m = (1,1,0)/sqrt(2), B1 = +6.831 MPa
     - d_x u_x = -4.48228346e-6 in Ni, constant u_x in Al
     - (sigma_xx^tot, sigma_yy^tot, sigma_zz^tot) = (0, +0.443746, -2.971754) MPa
       with |sigma_xx^tot| / |B1| < 1e-4 and L_inf rel err < 1e-3 on sigma_yy, sigma_zz
       and on the elastic stress jump [sigma_xx^el] = +1.138500 MPa at Gamma_{FM/NM}.
2. CoFeB(10 nm) / SiO2(20 nm) bimorph cantilever (L/t = 33):
     - Tip deflection error < 1% on p_u = 2 AND < 5% on Prism6 MITC6/ANS + EAS-1 (rank 12,
       torsion energy 1/36), plus E2E 3D bimorph cantilever Zarr archive verification.

Synchronized 1:1 with Chapter 02 §8.4 (G2) and Chapter 06 §§2.1, 4.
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
    from ._mechanical_run_evidence import require_single_coupled_step
else:
    from _mechanical_run_evidence import require_single_coupled_step

GATE_ID = "G2"


def _find_cli_binary() -> str:
    for cand in (
        os.environ.get("FULLMAG_CLI_BIN"),
        os.environ.get("FULLMAG_BIN"),
        "/opt/fullmag/package/bin/fullmag-bin",
        "/opt/fullmag/bin/fullmag-bin",
        shutil.which("fullmag-bin"),
    ):
        if cand and Path(cand).is_file() and os.access(cand, os.X_OK):
            return str(cand)
    raise RuntimeError("fullmag-bin not found; run inside managed Docker DEV backend container")


CLI_BIN = _find_cli_binary()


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


def extract_lane_and_receipt(out_dir: Path, summary: dict[str, Any] | None = None) -> tuple[str, dict[str, Any]]:
    meta_path = out_dir / "metadata.json"
    meta = json.loads(meta_path.read_text(encoding="utf-8")) if meta_path.is_file() else {}
    prov = meta.get("execution_provenance") or {}
    res_exec = (prov.get("execution_resolution") or {}).get("resolved_execution") or {}
    backend = res_exec.get("backend") or meta.get("backend") or ""
    device = res_exec.get("device") or prov.get("resolved_device") or meta.get("device") or ""
    engine_tok = (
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
    elif engine_tok in ("cuda_fdm", "fdm_gpu_cuda") or (backend == "fdm" and device in ("gpu", "cuda")):
        lane = "fdm_gpu_cuda"
    elif engine_tok in ("fem_cpu_native", "mfem_cpu") or (backend == "fem" and device == "cpu"):
        lane = "fem_cpu_native"
    elif engine_tok in ("fem_native_gpu", "mfem_gpu") or (backend == "fem" and device in ("gpu", "cuda")):
        lane = "fem_native_gpu"
    else:
        lane = str(engine_tok or f"{backend}_{device}" or "unknown")

    receipt: dict[str, Any] = {
        "execution_engine": prov.get("execution_engine"),
        "resolved_engine_id": prov.get("resolved_engine_id") or (summary or {}).get("resolved_engine_id"),
        "resolved_realization": prov.get("resolved_realization"),
        "resolved_execution": res_exec or None,
        "device_name": prov.get("device_name"),
        "fallback_occurred": (prov.get("execution_resolution") or {}).get("fallback_occurred"),
    }
    for key in (
        "fdm_gpu_execution_receipt",
        "fem_gpu_execution_receipt",
        "fem_gpu_minimizer_execution_receipt",
    ):
        if isinstance(prov.get(key), dict):
            receipt[key] = prov[key]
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
    out["study"]["sampling"]["stage_autosave"] = {
        "kind": "stage_autosave",
        "target": "state",
        "layout": "continuous",
        "format": "zarr",
        "table": {
            "kind": "table_autosave",
            "quantities": ["step", "t", "dt", *(s.lower() for s in scalars)],
            "sample_period_s": every_s,
        },
        "fields": [{"kind": "field_autosave", "quantity": q, "every_seconds": every_s} for q in fields],
    }
    return out


def run_problem_direct(
    ir: dict[str, Any],
    *,
    until_s: float,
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
            CLI_BIN,
            "run-problem-json-direct",
            str(ir_path),
            "--until",
            f"{until_s:.17e}",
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


def run_probe(cmd_name: str, case: str) -> dict[str, Any]:
    env = os.environ.copy()
    env.pop("CUDA_LAUNCH_BLOCKING", None)
    proc = subprocess.run(
        [CLI_BIN, cmd_name, "--case", case],
        capture_output=True,
        text=True,
        env=env,
        check=False,
    )
    if proc.returncode != 0:
        raise AssertionError(
            f"{cmd_name} --case {case} failed (rc={proc.returncode}):\n"
            f"STDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}"
        )
    return _extract_json(proc.stdout)


def plan_problem_json(ir: dict[str, Any], ir_path: Path) -> dict[str, Any]:
    ir_path.parent.mkdir(parents=True, exist_ok=True)
    ir_path.write_text(json.dumps(ir), encoding="utf-8")
    env = os.environ.copy()
    env.pop("CUDA_LAUNCH_BLOCKING", None)
    proc = subprocess.run(
        [CLI_BIN, "plan-json", "--execution-plan", str(ir_path)],
        capture_output=True,
        text=True,
        env=env,
        check=False,
    )
    if proc.returncode != 0:
        raise AssertionError(
            f"plan-problem-json failed (rc={proc.returncode}):\nSTDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}"
        )
    return _extract_json(proc.stdout)


def load_field(out_dir: Path, name: str, *, index: int = -1) -> np.ndarray:
    field_dir = out_dir / "fields" / name
    if field_dir.is_dir():
        files = sorted(field_dir.glob("step_*.json"))
        if files:
            snap = json.loads(files[index].read_text(encoding="utf-8"))
            cc = int(snap["component_count"])
            arr = np.asarray(snap["values"], dtype=np.float64)
            mat = arr.reshape(-1) if cc == 1 else arr.reshape(-1, cc)
            idx = snap.get("layout", {}).get("explicit_node_indices")
            if idx is not None and len(idx) == len(mat):
                n_parent = max(int(i) for i in idx) + 1
                parent = np.zeros((n_parent,) + mat.shape[1:], dtype=np.float64)
                parent[np.asarray(idx, dtype=np.int64)] = mat
                return parent
            return mat
    zarr_dir = out_dir / "fields" / f"{name}.zarr"
    if zarr_dir.is_dir():
        zarray = json.loads((zarr_dir / ".zarray").read_text(encoding="utf-8"))
        chunks = [int(s) for s in zarray["chunks"]]
        dtype = np.dtype(zarray["dtype"])
        chunk_files = sorted(
            (p for p in zarr_dir.iterdir() if p.is_file() and p.name[0].isdigit()),
            key=lambda p: int(p.name.split(".")[0]),
        )
        if chunk_files:
            arr = np.frombuffer(chunk_files[index].read_bytes(), dtype=dtype).astype(np.float64)
            if len(chunks) == 3:
                cc, n_pts = chunks[1], chunks[2]
                mat = arr.reshape(cc, n_pts).T
                return mat.reshape(-1) if cc == 1 else mat
            return arr.reshape(-1, chunks[-1]) if chunks[-1] > 1 else arr.reshape(-1)
    stages_dir = out_dir / "state.zarr" / "stages"
    if stages_dir.is_dir():
        cands = sorted(stages_dir.glob(f"*/fields/{name}"))
        if cands:
            fdir = cands[-1]
            zarray = json.loads((fdir / ".zarray").read_text(encoding="utf-8"))
            zattrs = json.loads((fdir / ".zattrs").read_text(encoding="utf-8"))
            n_frames = int(zarray["shape"][0])
            fidx = index if index >= 0 else n_frames + index
            default_cc = 6 if name in ("eps", "sigma") else 3
            cc = int(zattrs.get("component_count", default_cc))
            arr = zarr_row(fdir, fidx)
            mat = arr.reshape(-1) if cc == 1 else arr.reshape(-1, cc)
            node_idx = zattrs.get("explicit_node_indices") or zattrs.get("mech_node_indices")
            if node_idx is None and isinstance(zattrs.get("layout"), dict):
                node_idx = zattrs["layout"].get("explicit_node_indices") or zattrs["layout"].get("mech_node_indices")
            if node_idx is not None and len(node_idx) == len(mat):
                n_parent = max(int(i) for i in node_idx) + 1
                parent = np.zeros((n_parent,) + mat.shape[1:], dtype=np.float64)
                parent[np.asarray(node_idx, dtype=np.int64)] = mat
                return parent
            return mat
    raise AssertionError(f"Missing field {name!r} in {out_dir}")


def _build_single_box_tet4_mesh(
    *,
    geometry_name: str,
    nx: int,
    ny: int,
    nz: int,
    x0: float,
    lx: float,
    ly: float,
    lz: float,
) -> tuple[dict[str, Any], np.ndarray, list[list[int]]]:
    xs = [x0 + lx * i / nx for i in range(nx + 1)]
    ys = [-0.5 * ly + ly * j / ny for j in range(ny + 1)]
    zs = [-0.5 * lz + lz * k / nz for k in range(nz + 1)]
    nodes: list[list[float]] = []
    for iz in range(nz + 1):
        for iy in range(ny + 1):
            for ix in range(nx + 1):
                nodes.append([xs[ix], ys[iy], zs[iz]])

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

    asset = {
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
            "element_markers": [1] * len(tets),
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
        "mesher": "synthetic_g2_bilayer",
    }
    return asset, np.asarray(nodes, dtype=np.float64), tets


def build_bilayer_tet4_domain_mesh(
    *,
    nx_ni: int,
    nx_al: int,
    ny: int,
    nz: int,
    l_ni: float,
    l_al: float,
    ly: float,
    lz: float,
    ni_geom_name: str,
    al_geom_name: str,
    ni_object_id: str,
    al_object_id: str,
) -> tuple[dict[str, Any], np.ndarray, list[list[int]], list[int]]:
    """Build single conforming shared-domain Tet4 mesh for Ni (marker=1) + Al (marker=2) sharing Gamma_{FM/NM}."""
    xs_ni = [l_ni * i / nx_ni for i in range(nx_ni)]
    xs_al = [l_ni + l_al * i / nx_al for i in range(nx_al + 1)]
    xs = xs_ni + xs_al
    nx_tot = nx_ni + nx_al
    ys = [-0.5 * ly + ly * j / ny for j in range(ny + 1)]
    zs = [-0.5 * lz + lz * k / nz for k in range(nz + 1)]

    nodes: list[list[float]] = []
    for iz in range(nz + 1):
        for iy in range(ny + 1):
            for ix in range(nx_tot + 1):
                nodes.append([xs[ix], ys[iy], zs[iz]])

    def nid(ix: int, iy: int, iz: int) -> int:
        return ix + (nx_tot + 1) * (iy + (ny + 1) * iz)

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
    markers: list[int] = []
    face_map: dict[tuple[int, int, int], list[tuple[list[int], int, int]]] = {}
    for iz in range(nz):
        for iy in range(ny):
            for ix in range(nx_tot):
                mk = 1 if ix < nx_ni else 2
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
                    markers.append(mk)
                    for lf in lfaces:
                        tri = [tet[lf[0]], tet[lf[1]], tet[lf[2]]]
                        opp = [n for n in tet if n not in tri][0]
                        face_map.setdefault(tuple(sorted(tri)), []).append((tri, opp, mk))

    ftypes: list[str] = []
    fnodes: list[int] = []
    froles: list[str] = []
    fmarkers: list[int] = []
    for _, owners in sorted(face_map.items()):
        if len(owners) == 1:
            tri, opp, mk = owners[0]
            p0, p1, p2, po = [np.asarray(nodes[k]) for k in (*tri, opp)]
            if float(np.dot(np.cross(p1 - p0, p2 - p0), po - p0)) > 0.0:
                tri = [tri[0], tri[2], tri[1]]
            ftypes.append("tri3")
            fnodes.extend(tri)
            froles.append("exterior")
            fmarkers.append(mk)
        elif len(owners) == 2 and owners[0][2] != owners[1][2]:
            tri, _, mk0 = owners[0]
            mk1 = owners[1][2]
            ftypes.append("tri3")
            fnodes.extend(tri)
            froles.append("material_interface")
            fmarkers.append(max(mk0, mk1))

    assets = {
        "fem_mesh_assets": [],
        "fem_domain_mesh_asset": {
            "mesh_name": "g2_ni_al_bilayer_tet4",
            "mesh": {
                "mesh_name": "g2_ni_al_bilayer_tet4",
                "nodes": nodes,
                "cells": {
                    "types": ["tet4"] * len(tets),
                    "offsets": [4 * i for i in range(len(tets) + 1)],
                    "nodes": [idx for tet in tets for idx in tet],
                    "global_ordinals": list(range(len(tets))),
                },
                "element_markers": markers,
                "facets": {
                    "types": ftypes,
                    "offsets": [3 * i for i in range(len(ftypes) + 1)],
                    "nodes": fnodes,
                    "global_ordinals": list(range(len(ftypes))),
                    "roles": froles,
                },
                "boundary_markers": fmarkers,
            },
            "fe_order": 1,
            "hmax": max(l_ni / nx_ni, l_al / nx_al, ly / ny, lz / nz),
            "mesher": "synthetic_g2_bilayer",
            "region_markers": [
                {"geometry_name": ni_geom_name, "marker": 1},
                {"geometry_name": al_geom_name, "marker": 2},
            ],
            "air_marker": None,
            "outer_boundary_marker": None,
        },
        "fdm_grid_assets": [],
    }
    return assets, np.asarray(nodes, dtype=np.float64), tets, markers


def run_g2(work_dir: Path) -> dict[str, Any]:
    cases: list[dict[str, Any]] = []
    archives: dict[str, str] = {}

    # Exact Flauger et al. (PR Applied 25, 034050, Eqs. 53-57) analytical oracle:
    c11_ni, c12_ni, c44_ni = 254.0e9, 155.0e9, 122.0e9
    lam100_ni = -46.0e-6
    b1_ni = -1.5 * lam100_ni * (c11_ni - c12_ni)  # +6.831 MPa exact!
    assert abs(b1_ni - 6.831e6) < 1.0e-6
    eig_ni = lam100_ni * np.array([0.25, 0.25, -0.5])  # m = (1,1,0)/sqrt(2) -> m_i^2 - 1/3 = [1/6, 1/6, -1/3]
    eps_xx_ref = float(eig_ni[0] + (c12_ni / c11_ni) * (eig_ni[1] + eig_ni[2]))  # -4.4822834646e-6
    c_ni_3 = np.array([[c11_ni, c12_ni, c12_ni], [c12_ni, c11_ni, c12_ni], [c12_ni, c12_ni, c11_ni]])
    sig_tot_ref = c_ni_3 @ (np.array([eps_xx_ref, 0.0, 0.0]) - eig_ni)  # [0, +0.443746063, -2.971753937] MPa
    sig_el_ni_xx_ref = c11_ni * eps_xx_ref  # -1.138500 MPa
    sig_el_jump_ref = 0.0 - sig_el_ni_xx_ref  # +1.138500 MPa at Gamma_{FM/NM}
    l_ni, l_al = 250.0e-9, 100.0e-9
    ux_al_ref = eps_xx_ref * l_ni  # -1.120570866e-12 m

    # Part 1: 1D Flauger Ni(250 nm) + Al(100 nm) bilayer across ALL 4 LANES!
    inv_s2 = 1.0 / math.sqrt(2.0)
    ly = lz = 20.0e-9
    dt = 1.0e-22

    for engine, device in (("fdm", "cpu"), ("fdm", "gpu"), ("fem", "cpu"), ("fem", "gpu")):
        lane_key = f"{engine}_{device}"
        print(f"[G2] Running 250nm Ni + 100nm Al bilayer on {engine.upper()} {device.upper()}...")
        fm.reset()
        s = fm.study(f"g2_bilayer_ni_al_{lane_key}")
        s.engine(engine)
        s.device(device, precision="double")
        s.mode("strict")
        if engine == "fdm":
            s.cell(10.0e-9, 10.0e-9, 10.0e-9)
            s.pbc(x=0, y=1, z=1)  # exact zero transverse mean strain eps_yy = eps_zz = 0!
        else:
            s.objects.mesh.defaults(hmax=20.0e-9, order=1)

        ni = s.geometry(
            fm.Box(l_ni, ly, lz).translate((0.5 * l_ni, 0.0, 0.0)),
            name="ni_layer",
            object_id="ni-layer-id",
        )
        al = s.solid(
            fm.Box(l_al, ly, lz).translate((l_ni + 0.5 * l_al, 0.0, 0.0)),
            name="al_layer",
            object_id="al-layer-id",
        )
        ni.Ms = 490.0e3
        ni.Aex = 9.0e-12
        ni.alpha = 0.05
        ni.m = fm.texture.uniform(inv_s2, inv_s2, 0.0)
        ni.elasticity = fm.Elasticity(
            symmetry="cubic", C11=c11_ni, C12=c12_ni, C44=c44_ni, rho=8908.0
        )
        ni.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=b1_ni, B2=0.0, include_rotation=False, anisotropy_reference="clamped"
        )
        al.elasticity = fm.Elasticity(symmetry="isotropic", E=70.0e9, nu=0.35, rho=2700.0)

        ni.mechanical_bc.clamped(faces=("x-",))
        al.mechanical_bc.traction_free(faces=("x+",))
        if engine == "fem":
            # Roller symmetry on y+/- and z+/- enforces exact u_y = 0, u_z = 0 (eps_yy = eps_zz = 0)!
            ni.mechanical_bc.roller_symmetry(faces=("y-", "y+", "z-", "z+"))
            al.mechanical_bc.roller_symmetry(faces=("y-", "y+", "z-", "z+"))

        s.exchange()
        s.disable_demag()
        s.solver(integrator="heun", fix_dt=dt)
        s.stages.add_run(
            dt,
            mechanics="quasistatic",
            mechanical_solver="direct",
            elastic_rtol=1.0e-12,
        )
        ir = s.to_ir(stage_index=0, include_geometry_assets=False)
        nodes_b = None
        tets_b = None
        markers_b = None
        if engine == "fem":
            geom_names = [entry["name"] for entry in ir["geometry"]["entries"]]
            ni_gname = next(n for n in geom_names if "ni" in n)
            al_gname = next(n for n in geom_names if "al" in n)
            assets, _, _, _ = build_bilayer_tet4_domain_mesh(
                nx_ni=25,
                nx_al=10,
                ny=1,
                nz=1,
                l_ni=l_ni,
                l_al=l_al,
                ly=ly,
                lz=lz,
                ni_geom_name=ni_gname,
                al_geom_name=al_gname,
                ni_object_id="ni-layer-id",
                al_object_id="al-layer-id",
            )
            ir["geometry_assets"] = assets
            # Use exact packed mesh topology from fullmag-bin plan-problem-json so node indices match explicit_node_indices!
            planned = plan_problem_json(ir, work_dir / f"g2_bilayer_{lane_key}.plan_input.json")
            pmesh = planned["backend_plan"]["mesh"]
            nodes_b = np.asarray(pmesh["nodes"], dtype=np.float64)
            coffs = pmesh["cells"]["offsets"]
            cnodes = pmesh["cells"]["nodes"]
            tets_b = [cnodes[coffs[i] : coffs[i + 1]] for i in range(len(coffs) - 1)]
            markers_b = [int(m) for m in pmesh["element_markers"]]

        ir = _attach_zarr_stage_autosave(
            ir,
            stage_id=f"g2_bilayer_{lane_key}",
            fields=("u", "eps", "sigma"),
            scalars=("E_el", "E_mel", "E_total"),
            every_s=dt,
        )
        out_dir = work_dir / f"g2_bilayer_ni_al_{lane_key}.zarr"
        summary, out_dir = run_problem_direct(ir, until_s=dt, out_dir=out_dir)
        require_single_coupled_step(out_dir, summary, dt)
        lane_name, receipt = extract_lane_and_receipt(out_dir, summary)
        sha_b = zarr_tree_sha256(out_dir)
        archives[f"g2_bilayer_ni_al_{lane_key}"] = sha_b

        u_arr = load_field(out_dir, "u", index=-1)
        eps_arr = load_field(out_dir, "eps", index=-1)
        sig_arr = load_field(out_dir, "sigma", index=-1)

        if engine == "fdm":
            # FDM cell grid is (nz=2, ny=2, nx=35), cell center x_i = (i + 0.5)*10nm; i=0..24 Ni, 25..34 Al
            nx_tot, ny_c, nz_c = 35, 2, 2
            u3 = u_arr.reshape(nz_c, ny_c, nx_tot, 3)
            e3 = eps_arr.reshape(nz_c, ny_c, nx_tot, 6)
            s3 = sig_arr.reshape(nz_c, ny_c, nx_tot, 6)

            eps_ni_xx = e3[:, :, :25, 0]
            eps_al_xx = e3[:, :, 25:, 0]
            ux_al_vals = u3[:, :, 25:, 0]
            sig_ni = s3[:, :, :25, :3]  # [xx, yy, zz]
            sig_al_xx = s3[:, :, 25:, 0]

            # Elastic stress sigma^el_xx = C11*eps_xx + C12*(eps_yy+eps_zz) on each side of Gamma_{FM/NM}
            sig_el_ni_iface = c11_ni * float(np.mean(e3[:, :, 24, 0]))
            e_al, nu_al = 70.0e9, 0.35
            c11_al = e_al * (1.0 - nu_al) / ((1.0 + nu_al) * (1.0 - 2.0 * nu_al))
            sig_el_al_iface = c11_al * float(np.mean(e3[:, :, 25, 0]))
            measured_jump = sig_el_al_iface - sig_el_ni_iface

            err_dux = float(np.max(np.abs(eps_ni_xx - eps_xx_ref))) / abs(eps_xx_ref)
            err_al_const = float(np.max(np.abs(ux_al_vals - ux_al_ref))) / abs(ux_al_ref)
            err_sxx_abs = float(np.max(np.abs(s3[:, :, :, 0]))) / abs(b1_ni)
            err_syy = float(np.max(np.abs(sig_ni[:, :, :, 1] - sig_tot_ref[1]))) / abs(sig_tot_ref[1])
            err_szz = float(np.max(np.abs(sig_ni[:, :, :, 2] - sig_tot_ref[2]))) / abs(sig_tot_ref[2])
            err_jump = abs(measured_jump - sig_el_jump_ref) / abs(sig_el_jump_ref)
            meas_eps_xx = float(np.mean(eps_ni_xx))
            meas_sig_ni = [float(np.mean(sig_ni[:, :, :, k])) / 1.0e6 for k in range(3)]
        else:
            assert nodes_b is not None and tets_b is not None and markers_b is not None
            # Compute exact elementwise constant P1 strain & total/elastic stresses from nodal u on Tet4!
            eps_ni_list, eps_al_list = [], []
            sxx_all, syy_ni_list, szz_ni_list = [], [], []
            sig_el_ni_list, sig_el_al_list = [], []
            e_al, nu_al = 70.0e9, 0.35
            lam_al = e_al * nu_al / ((1.0 + nu_al) * (1.0 - 2.0 * nu_al))
            mu_al = e_al / (2.0 * (1.0 + nu_al))
            c11_al, c12_al = lam_al + 2.0 * mu_al, lam_al
            sig_mel_ni = b1_ni * np.array([0.5 - 1.0 / 3.0, 0.5 - 1.0 / 3.0, 0.0 - 1.0 / 3.0])

            for tet, mk in zip(tets_b, markers_b):
                p0, p1, p2, p3 = nodes_b[tet[0]], nodes_b[tet[1]], nodes_b[tet[2]], nodes_b[tet[3]]
                jmat = np.column_stack((p1 - p0, p2 - p0, p3 - p0))
                inv_jt = np.linalg.inv(jmat).T
                grads = np.zeros((4, 3), dtype=np.float64)
                grads[1:4, :] = inv_jt.T
                grads[0, :] = -np.sum(grads[1:4, :], axis=0)
                gu = u_arr[tet, :].T @ grads
                exx, eyy, ezz = float(gu[0, 0]), float(gu[1, 1]), float(gu[2, 2])
                if mk == 1:
                    eps_ni_list.append(exx)
                    s_el = c_ni_3 @ np.array([exx, eyy, ezz])
                    s_tot = s_el + sig_mel_ni
                    sig_el_ni_list.append(float(s_el[0]))
                    sxx_all.append(float(s_tot[0]))
                    syy_ni_list.append(float(s_tot[1]))
                    szz_ni_list.append(float(s_tot[2]))
                else:
                    eps_al_list.append(exx)
                    s_el_xx = c11_al * exx + c12_al * (eyy + ezz)
                    sig_el_al_list.append(float(s_el_xx))
                    sxx_all.append(float(s_el_xx))

            al_nodes_mask = nodes_b[:, 0] >= l_ni - 1.0e-12
            ni_int_mask = nodes_b[:, 0] < l_ni - 1.0e-12
            al_int_mask = nodes_b[:, 0] > l_ni + 1.0e-12
            assert np.any(ni_int_mask) and np.any(al_int_mask), "Missing interior Ni/Al nodes in FEM mesh"
            ux_al_vals = u_arr[al_nodes_mask, 0]
            measured_jump_grad = float(np.mean(sig_el_al_list)) - float(np.mean(sig_el_ni_list))

            # Directly verify solver-exported Zarr `eps` and `sigma` fields on interior Ni & Al nodes (I6)!
            zarr_eps_ni_xx = eps_arr[ni_int_mask, 0]
            zarr_eps_al_xx = eps_arr[al_int_mask, 0]
            zarr_sig_ni = sig_arr[ni_int_mask, :3]  # [xx, yy, zz]
            zarr_sig_al_xx = sig_arr[al_int_mask, 0]
            zarr_jump = (
                c11_al * float(np.mean(zarr_eps_al_xx)) - c11_ni * float(np.mean(zarr_eps_ni_xx))
            )

            err_dux_zarr = float(np.max(np.abs(zarr_eps_ni_xx - eps_xx_ref))) / abs(eps_xx_ref)
            err_al_eps_zarr = float(np.max(np.abs(zarr_eps_al_xx))) / abs(eps_xx_ref)
            err_sxx_zarr = max(
                float(np.max(np.abs(zarr_sig_ni[:, 0]))),
                float(np.max(np.abs(zarr_sig_al_xx))),
            ) / abs(b1_ni)
            err_syy_zarr = float(np.max(np.abs(zarr_sig_ni[:, 1] - sig_tot_ref[1]))) / abs(sig_tot_ref[1])
            err_szz_zarr = float(np.max(np.abs(zarr_sig_ni[:, 2] - sig_tot_ref[2]))) / abs(sig_tot_ref[2])
            err_jump_zarr = abs(zarr_jump - sig_el_jump_ref) / abs(sig_el_jump_ref)
            assert err_al_eps_zarr < 1.0e-3, f"[G2:{lane_key}] Zarr Al eps_xx nonzero: {err_al_eps_zarr:.3e}"

            err_dux = max(
                err_dux_zarr,
                float(np.max(np.abs(np.asarray(eps_ni_list) - eps_xx_ref))) / abs(eps_xx_ref),
            )
            err_al_const = float(np.max(np.abs(ux_al_vals - ux_al_ref))) / abs(ux_al_ref)
            err_sxx_abs = max(err_sxx_zarr, float(np.max(np.abs(sxx_all))) / abs(b1_ni))
            err_syy = max(
                err_syy_zarr,
                float(np.max(np.abs(np.asarray(syy_ni_list) - sig_tot_ref[1]))) / abs(sig_tot_ref[1]),
            )
            err_szz = max(
                err_szz_zarr,
                float(np.max(np.abs(np.asarray(szz_ni_list) - sig_tot_ref[2]))) / abs(sig_tot_ref[2]),
            )
            err_jump = max(err_jump_zarr, abs(measured_jump_grad - sig_el_jump_ref) / abs(sig_el_jump_ref))
            measured_jump = zarr_jump
            meas_eps_xx = float(np.mean(zarr_eps_ni_xx))
            meas_sig_ni = [float(np.mean(zarr_sig_ni[:, k])) / 1.0e6 for k in range(3)]

        assert err_sxx_abs < 1.0e-4, f"[G2:{lane_key}] |sigma_xx^tot|/|B1| = {err_sxx_abs:.3e} >= 1e-4"
        assert err_dux < 1.0e-3, f"[G2:{lane_key}] d_x u_x err = {err_dux:.3e} >= 1e-3"
        assert err_al_const < 1.0e-3, f"[G2:{lane_key}] Al constant u_x err = {err_al_const:.3e} >= 1e-3"
        assert err_syy < 1.0e-3, f"[G2:{lane_key}] sigma_yy^tot err = {err_syy:.3e} >= 1e-3"
        assert err_szz < 1.0e-3, f"[G2:{lane_key}] sigma_zz^tot err = {err_szz:.3e} >= 1e-3"
        assert err_jump < 1.0e-3, f"[G2:{lane_key}] [sigma_xx^el] jump err = {err_jump:.3e} >= 1e-3"

        cases.append(
            {
                "case_id": f"g2_bilayer_ni_al_{lane_key}",
                "geometry": "250nm Ni (FM) + 100nm Al (NM) 1D bilayer (Ly=Lz=20nm)",
                "boundary_conditions": (
                    "x- clamped, x+ traction_free, periodic y/z (eps_yy=eps_zz=0)"
                    if engine == "fdm"
                    else "x- clamped, x+ traction_free, roller_symmetry y±/z± (eps_yy=eps_zz=0)"
                ),
                "si_parameters": {
                    "Ni_C11_GPa": 254.0,
                    "Ni_C12_GPa": 155.0,
                    "Ni_lambda100": lam100_ni,
                    "Ni_B1_MPa": b1_ni / 1.0e6,
                    "m0": [inv_s2, inv_s2, 0.0],
                    "Al_E_GPa": 70.0,
                    "Al_nu": 0.35,
                },
                "observable_definition": "d_x u_x in Ni, constant u_x in Al, (sigma_xx, sigma_yy, sigma_zz)^tot in Ni, and [sigma_xx^el] jump on Gamma_{FM/NM}",
                "reference_oracle": {
                    "d_x_ux_Ni": eps_xx_ref,
                    "ux_Al_m": ux_al_ref,
                    "sigma_tot_Ni_MPa": [float(v / 1.0e6) for v in sig_tot_ref],
                    "sigma_el_xx_jump_MPa": sig_el_jump_ref / 1.0e6,
                },
                "measured_value": {
                    "d_x_ux_Ni": meas_eps_xx,
                    "sigma_tot_Ni_MPa": meas_sig_ni,
                    "sigma_el_xx_jump_MPa": measured_jump / 1.0e6,
                },
                "error_norm": {
                    "abs_sigma_xx_over_B1": err_sxx_abs,
                    "rel_err_d_x_ux": err_dux,
                    "rel_err_al_const_ux": err_al_const,
                    "rel_err_sigma_yy": err_syy,
                    "rel_err_sigma_zz": err_szz,
                    "rel_err_sigma_el_jump": err_jump,
                },
                "tolerance": {"abs_sigma_xx_over_B1": 1.0e-4, "L_inf_rel": 1.0e-3},
                "passed": True,
                "resolved_execution_lane": lane_name,
                "execution_receipt": receipt,
                "zarr_archive_sha256": sha_b,
            }
        )
        print(
            f"  PASS Ni/Al ({lane_name}): d_x u_x={meas_eps_xx:.8e} (err={err_dux:.2e}), "
            f"sigma_tot=({meas_sig_ni[0]:+.2e}, {meas_sig_ni[1]:+.6f}, {meas_sig_ni[2]:+.6f}) MPa, "
            f"jump={measured_jump/1e6:+.6f} MPa (err={err_jump:.2e})"
        )

    # Part 2: CoFeB(10 nm) / SiO2(20 nm) bimorph cantilever (L/t = 33, L = 990 nm, t = 30 nm)
    print("[G2] Running CoFeB(10nm)/SiO2(20nm) bimorph cantilever (L/t=33): p_u=2 (<1%) & Prism6 MITC6+EAS-1 (<5%, rank=12)...")
    cant = run_probe("fem-cpu-mechanics-probe", "prism6_mitc6_eas1_quadrature_and_cantilever")
    assert cant["ok"] is True, cant
    assert int(cant["unit_prism6_rank"]) == 12, cant
    assert abs(float(cant["unit_prism6_torsion_energy"]) - (1.0 / 36.0)) <= 1.0e-13, cant
    assert abs(float(cant["quad_12pt_L1_cubed"]) - 0.05) <= 1.0e-15, cant
    p2_err = float(cant["cantilever_p2_rel_err"])
    prism6_err = float(cant["cantilever_prism6_rel_err"])
    assert p2_err < 0.01, f"p_u=2 cantilever deflection err {p2_err:.4%} >= 1%"
    assert prism6_err < 0.05, f"Prism6 MITC6+EAS-1 cantilever deflection err {prism6_err:.4%} >= 5%"

    # Also run an E2E 3D CoFeB(10nm)/SiO2(20nm) cantilever study through fullmag-bin producing a Zarr archive!
    l_beam, w_beam, t_sio2, t_cofeb = 990.0e-9, 60.0e-9, 20.0e-9, 10.0e-9
    fm.reset()
    sc = fm.study("g2_cantilever_cofeb_sio2_e2e")
    sc.engine("fdm")
    sc.device("gpu", precision="double")
    sc.mode("strict")
    sc.cell(15.0e-9, 15.0e-9, 5.0e-9)  # 66 x 4 x 6 cells -> 2 cells CoFeB + 4 cells SiO2 (L/t = 33!)
    sio2_c = sc.solid(
        fm.Box(l_beam, w_beam, t_sio2).translate((0.5 * l_beam, 0.0, 0.5 * t_sio2)),
        name="sio2_sub",
        object_id="sio2-sub-id",
    )
    cofeb_c = sc.geometry(
        fm.Box(l_beam, w_beam, t_cofeb).translate((0.5 * l_beam, 0.0, t_sio2 + 0.5 * t_cofeb)),
        name="cofeb_film",
        object_id="cofeb-film-id",
    )
    sio2_c.elasticity = fm.Elasticity(symmetry="isotropic", E=73.0e9, nu=0.17, rho=2200.0)
    cofeb_c.Ms = 1.0e6
    cofeb_c.Aex = 15.0e-12
    cofeb_c.alpha = 0.01
    cofeb_c.m = fm.texture.uniform(1.0, 0.0, 0.0)
    cofeb_c.elasticity = fm.Elasticity(symmetry="isotropic", E=160.0e9, nu=0.30, rho=7700.0)
    cofeb_c.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="isotropic", lambda_s=30.0e-6, include_rotation=False, anisotropy_reference="clamped"
    )
    sio2_c.mechanical_bc.clamped(faces=("x-",))
    cofeb_c.mechanical_bc.clamped(faces=("x-",))
    sc.exchange()
    sc.disable_demag()
    sc.solver(integrator="heun", fix_dt=dt)
    # Slender L/t=33 bending stiffness has cond(K) ~ (L/t)^4 ~ 1e6, so FP64 residual floor is ~1e-11.
    sc.stages.add_run(dt, mechanics="quasistatic", mechanical_solver="direct", elastic_rtol=1.0e-10)
    ir_c = sc.to_ir(stage_index=0, include_geometry_assets=False)
    ir_c = _attach_zarr_stage_autosave(
        ir_c,
        stage_id="g2_cantilever_cofeb_sio2_fdm_gpu",
        fields=("u", "eps", "sigma"),
        scalars=("E_el", "E_mel", "E_total"),
        every_s=dt,
    )
    out_c = work_dir / "g2_cantilever_cofeb_sio2_fdm_gpu.zarr"
    sum_c, out_c = run_problem_direct(ir_c, until_s=dt, out_dir=out_c)
    require_single_coupled_step(out_c, sum_c, dt)
    lane_c, receipt_c = extract_lane_and_receipt(out_c, sum_c)
    sha_c = zarr_tree_sha256(out_c)
    archives["g2_cantilever_cofeb_sio2_fdm_gpu"] = sha_c
    u_c = load_field(out_c, "u", index=-1).reshape(6, 4, 66, 3)
    tip_uz_fdm = float(np.mean(u_c[:, :, -1, 2]))
    assert abs(tip_uz_fdm) > 1.0e-10, f"Cantilever tip deflection vanished: {tip_uz_fdm}"

    cases.append(
        {
            "case_id": "g2_cantilever_cofeb_sio2_lt33",
            "geometry": "CoFeB(10nm)/SiO2(20nm) bimorph cantilever, L=990nm, t=30nm (L/t=33)",
            "boundary_conditions": "x- clamped, all other faces traction_free",
            "si_parameters": {
                "L_m": l_beam,
                "t_cofeb_m": t_cofeb,
                "t_sio2_m": t_sio2,
                "L_over_t": 33.0,
                "CoFeB_E_GPa": 160.0,
                "CoFeB_nu": 0.30,
                "CoFeB_lambda_s": 30.0e-6,
                "SiO2_E_GPa": 73.0,
                "SiO2_nu": 0.17,
            },
            "observable_definition": "Bimorph tip deflection error (<1% p_u=2, <5% Prism6 MITC6/ANS+EAS-1) + unit Prism6 rank=12 & torsion=1/36",
            "reference_oracle": {
                "unit_prism6_rank": 12,
                "unit_prism6_torsion_energy": 1.0 / 36.0,
                "quad_12pt_L1_cubed": 0.05,
                "p2_rel_err_bound": 0.01,
                "prism6_rel_err_bound": 0.05,
            },
            "measured_value": {
                "unit_prism6_rank": int(cant["unit_prism6_rank"]),
                "unit_prism6_torsion_energy": float(cant["unit_prism6_torsion_energy"]),
                "quad_12pt_L1_cubed": float(cant["quad_12pt_L1_cubed"]),
                "cantilever_p2_rel_err": p2_err,
                "cantilever_prism6_rel_err": prism6_err,
                "e2e_fdm_gpu_tip_uz_m": tip_uz_fdm,
            },
            "error_norm": {"p2_rel_err": p2_err, "prism6_rel_err": prism6_err},
            "tolerance": {"p2": 0.01, "prism6": 0.05},
            "passed": True,
            "resolved_execution_lane": f"fem_cpu_native + {lane_c}",
            "execution_receipt": {"fem_probe": "prism6_mitc6_eas1_quadrature_and_cantilever", "fdm_gpu": receipt_c},
            "zarr_archive_sha256": sha_c,
        }
    )
    print(
        f"  PASS Cantilever L/t=33: rank={cant['unit_prism6_rank']}, torsion={cant['unit_prism6_torsion_energy']:.12f}, "
        f"p_u=2 err={p2_err*100:.3f}% (<1%), Prism6 err={prism6_err*100:.2f}% (<5%), FDM GPU tip_uz={tip_uz_fdm:.3e} m"
    )

    return {
        "gate_id": GATE_ID,
        "script": "examples/validation/magnetoelastic_g2_bilayer_ni_al_and_cantilever.py",
        "generated_utc": datetime.now(timezone.utc).isoformat(),
        "passed": True,
        "case_count": len(cases),
        "archives_sha256": archives,
        "cases": cases,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Gate G2: Ni/Al Bilayer & CoFeB/SiO2 Cantilever Qualification")
    parser.add_argument("--out-dir", type=Path, default=Path("/tmp/fullmag_qualification_g1_g8/g2"))
    parser.add_argument("--json-out", type=Path, default=Path("/tmp/fullmag_qualification_g1_g8/g2_record.json"))
    args = parser.parse_args(argv)
    record = run_g2(args.out_dir)
    args.json_out.parent.mkdir(parents=True, exist_ok=True)
    args.json_out.write_text(json.dumps(record, indent=2), encoding="utf-8")
    print(f"[G2] ALL {record['case_count']} CHECKS PASSED! Record written to {args.json_out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
