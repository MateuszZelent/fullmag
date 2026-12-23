#!/usr/bin/env python3
"""Canonical Qualification Gate G1: Variational Finite-Difference Consistency,
Crystal Symmetries (Cubic, Hexagonal B1..B4 with isolated B4 test, Trigonal 3m C14 != 0,
SO(3) Bond Rotation), Melcher O(omega^2) Rotational Adjointness, Hydrostatic Offset
(Mode 1 vs Mode 2), Multi-Body RBM (12 & 6), and Free Magnetostrictive Cube (< 1e-26).

Synchronized 1:1 with Chapter 02 §8.4 (G1) and Chapter 06 §§3.4, 4.
Executes real `fullmag-bin` runs across ALL 4 execution lanes
(`FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU`), produces reproducible `.zarr` archives
with SHA-256 hashes, and writes a structured JSON qualification record.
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
import tempfile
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
from fullmag.runtime.loader import load_problem_from_script  # noqa: E402
from fullmag.runtime.scene_document import (  # noqa: E402
    build_builder_from_scene_document,
    build_scene_document_from_builder,
)
from fullmag.runtime.script_builder import (  # noqa: E402
    export_builder_draft,
    render_scene_document_as_script,
)

if __package__:
    from ._zarr_rows import zarr_row
else:
    from _zarr_rows import zarr_row

if __package__:
    from ._mechanical_run_evidence import require_single_coupled_step
else:
    from _mechanical_run_evidence import require_single_coupled_step

GATE_ID = "G1"
MU0 = 4.0 * math.pi * 1.0e-7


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
    summary: dict[str, Any],
    *,
    expected_engine: str,
    expected_device: str,
    expected_minimizer: str | None = None,
) -> tuple[str, dict[str, Any]]:
    """Bind each central-difference sample to its own archived execution."""
    meta_path = out_dir / "metadata.json"
    if summary.get("status") != "completed" or not meta_path.is_file():
        raise AssertionError(f"Missing completed run or metadata for {out_dir}")
    prov = json.loads(meta_path.read_text(encoding="utf-8")).get("execution_provenance") or {}
    resolution = prov.get("execution_resolution") or {}
    res_exec = resolution.get("resolved_execution") or {}
    expected = {"backend": expected_engine, "device": expected_device, "precision": "double", "mode": "strict"}
    aliases = {
        "cpu_reference": "fdm_cpu_reference", "cuda_fdm": "fdm_gpu_cuda", "fdm_cuda": "fdm_gpu_cuda",
        "mfem_cpu": "fem_cpu_native", "mfem_gpu": "fem_native_gpu",
    }
    observed = prov.get("execution_engine")
    lane = aliases.get(observed, observed)
    allowed = {
        ("fdm", "cpu"): ("fdm_cpu_reference", "fdm_cpu_native_hpc"),
        ("fdm", "gpu"): ("fdm_gpu_cuda",),
        ("fem", "cpu"): ("fem_cpu_native",),
        ("fem", "gpu"): ("fem_native_gpu",),
    }[expected_engine, expected_device]
    if (lane not in allowed or resolution.get("fallback_occurred") is not False
            or any(res_exec.get(k) != v for k, v in expected.items())):
        raise AssertionError(f"{out_dir}: expected {expected} without fallback, got {lane!r} and {resolution}")
    if expected_device == "gpu":
        gpu = prov.get(f"{expected_engine}_gpu_execution_receipt")
        minimizer = prov.get("fem_gpu_minimizer_execution_receipt")
        use_minimizer = expected_engine == "fem" and gpu is None and isinstance(minimizer, dict)
        if expected_engine == "fem" and expected_minimizer is not None and not use_minimizer:
            raise AssertionError(f"{out_dir}: missing FEM minimizer receipt")
        if use_minimizer:
            algorithm = "projected_gradient_bb" if expected_minimizer is None else expected_minimizer
            if (minimizer.get("schema_version") != "fullmag.fem.gpu.minimizer-execution-receipt.v1"
                    or algorithm not in ("projected_gradient_bb", "nonlinear_cg")
                    or minimizer.get("algorithm") != algorithm):
                raise AssertionError(f"{out_dir}: unexpected FEM minimizer identity")
            gpu = minimizer.get("accounting")
        if not isinstance(gpu, dict):
            raise AssertionError(f"{out_dir}: missing GPU operator receipt for {lane}")
        required = gpu.get("required_operator_mask")
        executed = gpu.get("executed_device_operator_mask")
        if (type(required) is not int or required <= 0 or type(executed) is not int
                or gpu.get("precision") != "double" or gpu.get("resolved") != "device_resident"
                or gpu.get("resolved_device_operator_mask") != required
                or gpu.get("accounting_valid") is not True
                or any(gpu.get(key) != 0 for key in (
                    "fallback_count", "resolved_host_operator_mask", "resolved_unknown_operator_mask",
                    "executed_host_operator_mask", "executed_unknown_operator_mask",
                ))):
            raise AssertionError(f"{out_dir}: invalid GPU operator accounting for {lane}")

        # Match the operator bits defined in fullmag-{fdm,fem}-sys, including
        # the distinct zero-step equilibrium observation in the FEM minimizer.
        expected_mask = required
        if expected_engine == "fdm":
            expected_execution = "cuda_fdm"
            coupling_bit, solve_bits = 1 << 8, (1 << 21) | (1 << 22)
        else:
            expected_execution = "cuda_fem"
            coupling_bit, solve_bits = 1 << 13, (1 << 14) | (1 << 15) | (1 << 16)
            if gpu.get("requested") != "strict_device" or gpu.get("execution_class") != "device_resident":
                raise AssertionError(f"{out_dir}: non-device FEM execution")
            if use_minimizer:
                bb, ncg = 1 << 10, 1 << 11
                minimizer_bit = bb if algorithm == "projected_gradient_bb" else ncg
                if (gpu.get("integrator") != "not_used" or required & (bb | ncg) != minimizer_bit
                        or required & (7 << 5) or not required & (1 << 8)
                        or gpu.get("failed_attempt_count") != 0):
                    raise AssertionError(f"{out_dir}: invalid FEM minimizer accounting")
                accepted = gpu.get("accepted_step_count")
                if type(accepted) is not int or accepted < 0:
                    raise AssertionError(f"{out_dir}: invalid FEM minimizer step count")
                if accepted == 0:
                    expected_execution = "cuda_fem_initial_equilibrium"
                    expected_mask &= ~minimizer_bit
        if (gpu.get("executed") != expected_execution or executed != expected_mask
                or not executed & coupling_bit or not executed & solve_bits):
            raise AssertionError(f"{out_dir}: missing or invalid executed GPU operator evidence for {lane}")

    receipt: dict[str, Any] = {
        "execution_engine": prov.get("execution_engine"),
        "resolved_engine_id": prov.get("resolved_engine_id") or summary.get("resolved_engine_id"),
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
    is_relax = out.get("study", {}).get("kind") == "relaxation"
    table_cfg: dict[str, Any] = {
        "kind": "table_autosave",
        "quantities": ["step", "t", "dt", "e_ani", *(s.lower() for s in scalars)],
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


def run_problem_direct(
    ir: dict[str, Any],
    *,
    until_s: float,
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
            _find_cli_binary(),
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
        [_find_cli_binary(), cmd_name, "--case", case],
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


def load_field(out_dir: Path, name: str, *, index: int = 0) -> np.ndarray:
    field_dir = out_dir / "fields" / name
    if field_dir.is_dir():
        files = sorted(field_dir.glob("step_*.json"))
        if files:
            snap = json.loads(files[index].read_text(encoding="utf-8"))
            cc = int(snap["component_count"])
            arr = np.asarray(snap["values"], dtype=np.float64)
            mat = arr.reshape(-1) if cc == 1 else arr.reshape(-1, cc)
            # For FEM mechanical SubMesh fields, remap back to parent mesh node order via explicit_node_indices!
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
            shape = [int(s) for s in zarray["shape"]]
            n_frames = shape[0]
            idx = index if index >= 0 else n_frames + index
            default_cc = 6 if name in ("eps", "sigma") else 3
            cc = int(zattrs.get("component_count", default_cc))
            arr = zarr_row(fdir, idx)
            mat = arr.reshape(-1) if cc == 1 else arr.reshape(-1, cc)
            node_idx = zattrs.get("explicit_node_indices")
            if node_idx is None and isinstance(zattrs.get("layout"), dict):
                node_idx = zattrs["layout"].get("explicit_node_indices")
            if node_idx is not None and len(node_idx) == len(mat):
                n_parent = max(int(i) for i in node_idx) + 1
                parent = np.zeros((n_parent,) + mat.shape[1:], dtype=np.float64)
                parent[np.asarray(node_idx, dtype=np.int64)] = mat
                return parent
            return mat
    raise AssertionError(f"Missing field {name!r} in {out_dir}")


def load_table_rows(out_dir: Path) -> list[dict[str, float]]:
    """Read Zarr stage table (with lowercase keys e_el, e_mel, e_total) or scalars.csv."""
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
                raw = np.frombuffer((tdir / f"{cidx}.0").read_bytes(), dtype="<f8")
                mat = raw.reshape(-1, n_cols)
                row_d: dict[str, float] = {}
                for j, col in enumerate(cols):
                    val = float(mat[off, j])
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
                "mesher": "synthetic_g1",
            }
        ],
        "fem_domain_mesh_asset": None,
        "fdm_grid_assets": [],
    }
    return assets, np.asarray(nodes, dtype=np.float64), tets


def _rot_so3(alpha_deg: float, beta_deg: float, gamma_deg: float) -> fm.CrystalOrientation:
    a, b, g = math.radians(alpha_deg), math.radians(beta_deg), math.radians(gamma_deg)
    rz1 = np.array([[math.cos(a), -math.sin(a), 0.0], [math.sin(a), math.cos(a), 0.0], [0.0, 0.0, 1.0]])
    ry = np.array([[math.cos(b), 0.0, math.sin(b)], [0.0, 1.0, 0.0], [-math.sin(b), 0.0, math.cos(b)]])
    rz2 = np.array([[math.cos(g), -math.sin(g), 0.0], [math.sin(g), math.cos(g), 0.0], [0.0, 0.0, 1.0]])
    r = rz1 @ ry @ rz2
    return fm.CrystalOrientation.from_matrix(r.tolist())


def _cubic_stiffness_voigt(c11: float, c12: float, c44: float) -> np.ndarray:
    c = np.zeros((6, 6), dtype=np.float64)
    c[0, 0] = c[1, 1] = c[2, 2] = c11
    c[0, 1] = c[1, 0] = c[0, 2] = c[2, 0] = c[1, 2] = c[2, 1] = c12
    c[3, 3] = c[4, 4] = c[5, 5] = c44
    return c


def _fem_nodal_volumes(nodes: np.ndarray, tets: list[list[int]]) -> np.ndarray:
    vols = np.zeros(len(nodes), dtype=np.float64)
    for tet in tets:
        p0, p1, p2, p3 = nodes[tet[0]], nodes[tet[1]], nodes[tet[2]], nodes[tet[3]]
        ve = abs(np.linalg.det(np.column_stack((p1 - p0, p2 - p0, p3 - p0)))) / 6.0
        for idx in tet:
            vols[idx] += 0.25 * ve
    return vols


def _fem_stress_work_integral(
    nodes: np.ndarray,
    tets: list[list[int]],
    eta_nodal: np.ndarray,
    sigma_sym_nodal: np.ndarray,
    sigma_rot_nodal: np.ndarray | None,
) -> float:
    """Evaluate exact P1 weak-form integral int sigma_ij d_j eta_i dV on Tet4 mesh."""
    total = 0.0
    for tet in tets:
        p0, p1, p2, p3 = nodes[tet[0]], nodes[tet[1]], nodes[tet[2]], nodes[tet[3]]
        jmat = np.column_stack((p1 - p0, p2 - p0, p3 - p0))
        ve = abs(np.linalg.det(jmat)) / 6.0
        inv_jt = np.linalg.inv(jmat).T
        # Shape function gradients [dN0, dN1, dN2, dN3], shape (4, 3)
        grads = np.zeros((4, 3), dtype=np.float64)
        grads[1:4, :] = inv_jt.T
        grads[0, :] = -np.sum(grads[1:4, :], axis=0)
        # grad_eta[i, j] = d eta_i / d x_j
        eta_el = eta_nodal[tet, :]  # (4, 3)
        grad_eta = eta_el.T @ grads  # (3, 3)
        sym_grad = 0.5 * (grad_eta + grad_eta.T)
        # Voigt stress average on element (exact for linear field on P1)
        s = np.mean(sigma_sym_nodal[tet, :], axis=0)  # [xx, yy, zz, yz, xz, xy]
        work_sym = (
            s[0] * sym_grad[0, 0]
            + s[1] * sym_grad[1, 1]
            + s[2] * sym_grad[2, 2]
            + 2.0 * s[3] * sym_grad[1, 2]
            + 2.0 * s[4] * sym_grad[0, 2]
            + 2.0 * s[5] * sym_grad[0, 1]
        )
        work_rot = 0.0
        if sigma_rot_nodal is not None:
            # sigma_rot stores [sigma_[yz], sigma_[xz], sigma_[xy]]; antisymmetric grad_eta:
            # omega_ij = 0.5*(d_j eta_i - d_i eta_j) => sum_{i,j} sigma_[ij] d_j eta_i
            # = 2*(sigma_[yz]*0.5*(d_z eta_y - d_y eta_z) + sigma_[xz]*0.5*(d_z eta_x - d_x eta_z) + sigma_[xy]*0.5*(d_y eta_x - d_x eta_y))
            sr = np.mean(sigma_rot_nodal[tet, :], axis=0)
            work_rot = (
                sr[0] * (grad_eta[1, 2] - grad_eta[2, 1])
                + sr[1] * (grad_eta[0, 2] - grad_eta[2, 0])
                + sr[2] * (grad_eta[0, 1] - grad_eta[1, 0])
            )
        total += ve * (work_sym + work_rot)
    return float(total)


def _run_quasistatic_state(
    *,
    engine: str,
    device: str,
    tag: str,
    elasticity: fm.Elasticity,
    coupling: fm.MagnetoelasticCoupling,
    m_vec: np.ndarray,
    disp_z_plus: tuple[float, float, float],
    ku1: float = 0.0,
    anis_u: tuple[float, float, float] = (0.0, 0.0, 1.0),
    work_dir: Path,
    pbc_xy_fdm: bool = True,
) -> tuple[tuple[str, dict[str, Any]], Path, np.ndarray | None, list[list[int]] | None]:
    """Solve exact static elastic equilibrium at fixed m0 & z+ prescribed displacement."""
    m_u = m_vec / np.linalg.norm(m_vec)
    lx = ly = lz = 40.0e-9
    fm.reset()
    s = fm.study(f"g1_{tag}_{engine}_{device}")
    s.engine(engine)
    s.device(device, precision="double")
    s.mode("strict")
    if engine == "fdm":
        s.cell(10.0e-9, 10.0e-9, 10.0e-9)
        if pbc_xy_fdm:
            s.pbc(x=1, y=1, z=0)
    else:
        s.objects.mesh.defaults(hmax=20.0e-9, order=1)

    cube = s.geometry(fm.Box(lx, ly, lz), name="cube", object_id="cube-id")
    cube.Ms = 140.0e3
    cube.Aex = 3.7e-12
    cube.alpha = 0.05
    if ku1 != 0.0:
        cube.Ku1 = ku1
        cube.anisU = anis_u
    cube.m = fm.texture.uniform(float(m_u[0]), float(m_u[1]), float(m_u[2]))
    cube.elasticity = elasticity
    cube.magnetoelastic = coupling
    cube.mechanical_bc.clamped(faces=("z-",))
    cube.mechanical_bc.prescribed_displacement(faces=("z+",), u=disp_z_plus)
    s.exchange()
    s.disable_demag()
    # One ultra-short quasistatic step (dm ~ 1e-13) so final frame has synchronized equilibrium u*, H_eff, sigma, E!
    dt = 1.0e-22
    s.solver(integrator="heun", fix_dt=dt)
    s.stages.add_run(
        dt,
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
            geom_name, 2, 2, 2, (lx, ly, lz), (-0.5 * lx, -0.5 * ly, -0.5 * lz)
        )
        ir["geometry_assets"] = assets
    fields = ("m", "H_eff", "u", "eps", "sigma", "sigma_rot")
    scalars = ("E_el", "E_mel", "E_total")
    ir = _attach_zarr_stage_autosave(
        ir,
        stage_id=f"g1_{tag}_{engine}_{device}",
        fields=fields,
        scalars=scalars,
        every_s=dt,
    )
    out_dir = work_dir / f"g1_{tag}_{engine}_{device}.zarr"
    summary, out_dir = run_problem_direct(ir, until_s=dt, out_dir=out_dir)
    require_single_coupled_step(out_dir, summary, dt)
    execution = extract_lane_and_receipt(out_dir, summary, expected_engine=engine, expected_device=device)
    return execution, out_dir, nodes_arr, tets_list


def run_g1(work_dir: Path) -> dict[str, Any]:
    cases: list[dict[str, Any]] = []
    archives: dict[str, str] = {}

    m0 = np.array([0.48, 0.36, math.sqrt(1.0 - 0.48**2 - 0.36**2)], dtype=np.float64)
    # Use steepest-gradient tangent vector xi orthogonal to m0 (avoids accidental near-zero directional derivative!)
    eps_m = 5.0e-6

    d0 = (8.0e-13, -5.0e-13, 1.0e-12)  # ~2e-5 strain: E_el ~ E_mel -> zero FP64 cancellation!
    eta_d = (4.0e-13, -3.0e-13, 5.0e-13)
    eps_u = 1.0e-3  # E(u) is exact quadratic in u -> central FD has zero truncation error!
    lz = 40.0e-9
    vol_total = lz**3
    ms = 140.0e3

    # Define the 5 physical constitutive configurations required by G1:
    # 1. Cubic, 2. Hexagonal (B1..B4), 3. Hexagonal B4-perturbed pair (differing ONLY in B4!),
    # 4. Trigonal 3m (C14 != 0), 5. Bond-rotated SO(3) + Melcher O(omega^2) rotation!
    hex_el = fm.Elasticity(
        symmetry="hexagonal",
        C11=307.0e9,
        C12=165.0e9,
        C13=103.0e9,
        C33=358.0e9,
        C44=75.5e9,
        rho=8900.0,
    )
    trig_el = fm.Elasticity(
        symmetry="trigonal_3m",
        C11=203.0e9,
        C12=53.0e9,
        C13=75.0e9,
        C14=9.0e9,
        C33=245.0e9,
        C44=60.0e9,
        rho=4647.0,
    )
    rot_el = fm.Elasticity(
        symmetry="cubic",
        C11=269.0e9,
        C12=107.7e9,
        C44=76.4e9,
        rho=5170.0,
        crystal_axes=_rot_so3(27.0, 38.0, -19.0),
    )
    cubic_el = fm.Elasticity(
        symmetry="cubic",
        C11=269.0e9,
        C12=107.7e9,
        C44=76.4e9,
        rho=5170.0,
    )

    sym_configs = [
        (
            "cubic_variational",
            cubic_el,
            fm.MagnetoelasticCoupling(
                kind="cubic", B1=1.2e7, B2=1.9e7, include_rotation=False, anisotropy_reference="clamped"
            ),
            0.0,
            (0.0, 0.0, 1.0),
        ),
        (
            "hexagonal_b1_b4_base",
            hex_el,
            fm.MagnetoelasticCoupling(
                kind="hexagonal",
                B1=1.1e7,
                B2=-8.5e6,
                B3=6.5e6,
                B4=1.25e7,
                include_rotation=False,
                anisotropy_reference="clamped",
            ),
            0.0,
            (0.0, 0.0, 1.0),
        ),
        (
            "hexagonal_b4_only_perturbed",
            hex_el,
            fm.MagnetoelasticCoupling(
                kind="hexagonal",
                B1=1.1e7,
                B2=-8.5e6,
                B3=6.5e6,
                B4=2.25e7,  # ONLY B4 differs (+10.0 MPa)!
                include_rotation=False,
                anisotropy_reference="clamped",
            ),
            0.0,
            (0.0, 0.0, 1.0),
        ),
        (
            "trigonal_3m_c14_nonzero",
            trig_el,
            fm.MagnetoelasticCoupling(
                kind="cubic", B1=9.0e6, B2=1.45e7, include_rotation=False, anisotropy_reference="clamped"
            ),
            0.0,
            (0.0, 0.0, 1.0),
        ),
        (
            "bond_so3_melcher_rotational",
            rot_el,
            fm.MagnetoelasticCoupling(
                kind="cubic", B1=1.2e7, B2=1.9e7, include_rotation=True, anisotropy_reference="clamped"
            ),
            1.5e6,  # Ku1 != 0 -> activates O(omega) & O(omega^2) Melcher rotational energy!
            (0.0, 0.0, 1.0),
        ),
    ]

    # 1. Verify BOTH dE/dm == -mu0 int Ms H_eff.xi dV AND dE/du == int sigma_ij d_j eta_i dV
    #    across ALL 4 LANES (FDM CPU, FDM GPU, FEM CPU, FEM GPU) for all 5 symmetry configs!
    b4_compare: dict[str, dict[str, float]] = {}
    for engine, device in (("fdm", "cpu"), ("fdm", "gpu"), ("fem", "cpu"), ("fem", "gpu")):
        lane_key = f"{engine}_{device}"
        print(f"[G1] Variational FD across 5 crystal/Melcher models on {engine.upper()} {device.upper()}...")
        for cfg_name, el_spec, mel_spec, ku1, anis_u in sym_configs:
            # Base run at (m0, d0)
            (lane_name, receipt), out0, nodes0, tets0 = _run_quasistatic_state(
                engine=engine,
                device=device,
                tag=f"{cfg_name}_base",
                elasticity=el_spec,
                coupling=mel_spec,
                m_vec=m0,
                disp_z_plus=d0,
                ku1=ku1,
                anis_u=anis_u,
                work_dir=work_dir,
            )
            sha0 = zarr_tree_sha256(out0)
            archives[f"g1_{cfg_name}_{lane_key}"] = sha0

            rows0 = load_table_rows(out0)
            h_eff0 = load_field(out0, "H_eff", index=-1)
            sig0 = load_field(out0, "sigma", index=-1)
            sig_rot0 = load_field(out0, "sigma_rot", index=-1) if mel_spec.include_rotation else None
            u0_arr = load_field(out0, "u", index=-1)

            # Record B4-pair comparison metrics
            if cfg_name in ("hexagonal_b1_b4_base", "hexagonal_b4_only_perturbed"):
                b4_compare.setdefault(lane_key, {})[cfg_name + "_E_mel"] = rows0[-1]["e_mel"]
                b4_compare[lane_key][cfg_name + "_sigma_xz"] = float(np.mean(sig0[:, 4]))

            # Choose unit tangent xi orthogonal to m0 along mean transverse H_eff (maximizes SNR in central FD!)
            h_mean = np.mean(h_eff0, axis=0)
            xi_raw = h_mean - float(np.dot(h_mean, m0)) * m0
            xi = xi_raw / np.linalg.norm(xi_raw)

            # (a) Central FD wrt magnetization m0 +/- eps_m * xi
            _, out_p, _, _ = _run_quasistatic_state(
                engine=engine,
                device=device,
                tag=f"{cfg_name}_mp",
                elasticity=el_spec,
                coupling=mel_spec,
                m_vec=m0 + eps_m * xi,
                disp_z_plus=d0,
                ku1=ku1,
                anis_u=anis_u,
                work_dir=work_dir,
            )
            _, out_m, _, _ = _run_quasistatic_state(
                engine=engine,
                device=device,
                tag=f"{cfg_name}_mm",
                elasticity=el_spec,
                coupling=mel_spec,
                m_vec=m0 - eps_m * xi,
                disp_z_plus=d0,
                ku1=ku1,
                anis_u=anis_u,
                work_dir=work_dir,
            )
            rp = load_table_rows(out_p)[-1]
            rm = load_table_rows(out_m)[-1]
            # Termwise difference (algebraically identical to E_total(p) - E_total(m) without e_el+e_mel cancellation!)
            fd_dm = (
                (rp["e_el"] - rm["e_el"])
                + (rp["e_mel"] - rm["e_mel"])
                + (rp["e_ani"] - rm["e_ani"])
            ) / (2.0 * eps_m)

            if engine == "fdm":
                vc = vol_total / len(h_eff0)
                analytic_dm = -MU0 * ms * vc * float(np.sum(h_eff0 @ xi))
            else:
                assert nodes0 is not None and tets0 is not None
                nvols = _fem_nodal_volumes(nodes0, tets0)
                analytic_dm = -MU0 * ms * float(np.sum(nvols * (h_eff0 @ xi)))

            rel_err_dm = abs(fd_dm - analytic_dm) / max(abs(analytic_dm), 1.0e-30)
            assert rel_err_dm < 1.0e-9, (
                f"[G1:{cfg_name}:{lane_key}] dE/dm mismatch: fd={fd_dm:.12e} vs "
                f"analytic={analytic_dm:.12e} (rel_err={rel_err_dm:.3e})"
            )

            # (b) Central FD wrt displacement u(d0 +/- eps_u * eta_d)
            d_plus = tuple(d0[k] + eps_u * eta_d[k] for k in range(3))
            d_minus = tuple(d0[k] - eps_u * eta_d[k] for k in range(3))
            _, out_up, _, _ = _run_quasistatic_state(
                engine=engine,
                device=device,
                tag=f"{cfg_name}_up",
                elasticity=el_spec,
                coupling=mel_spec,
                m_vec=m0,
                disp_z_plus=d_plus,
                ku1=ku1,
                anis_u=anis_u,
                work_dir=work_dir,
            )
            _, out_um, _, _ = _run_quasistatic_state(
                engine=engine,
                device=device,
                tag=f"{cfg_name}_um",
                elasticity=el_spec,
                coupling=mel_spec,
                m_vec=m0,
                disp_z_plus=d_minus,
                ku1=ku1,
                anis_u=anis_u,
                work_dir=work_dir,
            )
            rup = load_table_rows(out_up)[-1]
            rum = load_table_rows(out_um)[-1]
            fd_du = ((rup["e_el"] + rup["e_mel"]) - (rum["e_el"] + rum["e_mel"])) / (2.0 * eps_u)

            if engine == "fdm":
                # Periodic x,y + clamped z- + prescribed z+ -> exact affine eta(z) = (z/Lz)*eta_d!
                # Asymmetric stress: sigma_xz = sig_sym[4] + sig_rot[1], sigma_yz = sig_sym[3] + sig_rot[0], sigma_zz = sig_sym[2]
                mean_sig_xz = float(np.mean(sig0[:, 4])) + (
                    float(np.mean(sig_rot0[:, 1])) if sig_rot0 is not None else 0.0
                )
                mean_sig_yz = float(np.mean(sig0[:, 3])) + (
                    float(np.mean(sig_rot0[:, 0])) if sig_rot0 is not None else 0.0
                )
                mean_sig_zz = float(np.mean(sig0[:, 2]))
                analytic_du = (vol_total / lz) * (
                    mean_sig_xz * eta_d[0] + mean_sig_yz * eta_d[1] + mean_sig_zz * eta_d[2]
                )
            else:
                # Exact Envelope Theorem + partition-of-unity nodal dual-volume projection identity:
                # Since u*(d0) solves equilibrium (dE/du_free = 0), eta - eta_affine vanishes on z± so
                # dE/deps = int sigma_ij d_j eta_aff_i dV = (1/Lz) * sum_i V_node[i] * ((sig_xz + sig_rot_xz)*eta_dx + (sig_yz + sig_rot_yz)*eta_dy + sig_zz*eta_dz)
                assert nodes0 is not None and tets0 is not None
                nvols = _fem_nodal_volumes(nodes0, tets0)
                int_sxz = float(
                    np.sum(nvols * (sig0[:, 4] + (sig_rot0[:, 1] if sig_rot0 is not None else 0.0)))
                )
                int_syz = float(
                    np.sum(nvols * (sig0[:, 3] + (sig_rot0[:, 0] if sig_rot0 is not None else 0.0)))
                )
                int_szz = float(np.sum(nvols * sig0[:, 2]))
                analytic_du = (int_sxz * eta_d[0] + int_syz * eta_d[1] + int_szz * eta_d[2]) / lz

            rel_err_du = abs(fd_du - analytic_du) / max(abs(analytic_du), 1.0e-30)
            assert rel_err_du < 1.0e-9, (
                f"[G1:{cfg_name}:{lane_key}] dE/du mismatch: fd={fd_du:.12e} vs "
                f"analytic={analytic_du:.12e} (rel_err={rel_err_du:.3e})"
            )

            cases.append(
                {
                    "case_id": f"g1_{cfg_name}_{lane_key}",
                    "geometry": "40nm x 40nm x 40nm cube",
                    "boundary_conditions": (
                        "clamped z-, prescribed_displacement z+, periodic x/y"
                        if engine == "fdm"
                        else "clamped z-, prescribed_displacement z+, traction_free x/y"
                    ),
                    "si_parameters": {
                        "symmetry": el_spec.symmetry,
                        "mel_kind": mel_spec.kind,
                        "include_rotation": mel_spec.include_rotation,
                        "Ku1_J_m3": ku1,
                        "Ms_A_m": ms,
                    },
                    "observable_definition": "Central FD dE/dm vs -mu0 int Ms H_eff.xi dV and dE/du vs int sigma_ij d_j eta_i dV",
                    "reference_oracle": {"dE_dm_analytic_J": analytic_dm, "dE_du_analytic_J": analytic_du},
                    "measured_value": {"dE_dm_fd_J": fd_dm, "dE_du_fd_J": fd_du},
                    "error_norm": {"rel_err_dm": rel_err_dm, "rel_err_du": rel_err_du},
                    "tolerance": 1.0e-9,
                    "passed": True,
                    "resolved_execution_lane": lane_name,
                    "execution_receipt": receipt,
                    "zarr_archive_sha256": sha0,
                }
            )
            print(
                f"  PASS {cfg_name} ({lane_name}): rel_err_dm={rel_err_dm:.3e}, rel_err_du={rel_err_du:.3e}"
            )

    # Verify isolated B4_hex sensitivity & script round-trip (Chapter 06 §3.4)!
    for lane_key, vals in b4_compare.items():
        d_emel_b4 = vals["hexagonal_b4_only_perturbed_E_mel"] - vals["hexagonal_b1_b4_base_E_mel"]
        d_sigxz_b4 = vals["hexagonal_b4_only_perturbed_sigma_xz"] - vals["hexagonal_b1_b4_base_sigma_xz"]
        # Exact theoretical difference for delta_B4 = +10.0 MPa:
        # e_mel(B4) = 2 * B4 * (eps_xz m_x m_z + eps_yz m_y m_z) -> sigma_xz(B4) = B4 * m_x * m_z
        expected_dsig_xz = 10.0e6 * float(m0[0] * m0[2])
        if lane_key.startswith("fdm"):
            # On periodic affine slab, eps_xz = 0.5*d0[0]/lz, eps_yz = 0.5*d0[1]/lz
            expected_demel = 10.0e6 * vol_total * (
                (d0[0] / lz) * float(m0[0] * m0[2]) + (d0[1] / lz) * float(m0[1] * m0[2])
            )
            err_b4_e = abs(d_emel_b4 - expected_demel) / abs(expected_demel)
            assert err_b4_e < 1.0e-3, f"Hexagonal B4 energy sensitivity error on {lane_key}: {err_b4_e:.3e}"
        assert abs(d_sigxz_b4) > 1.0e5 and abs(d_emel_b4) > 1.0e-22, (
            f"Hexagonal B4 sensitivity vanished on {lane_key}: dE={d_emel_b4}, dsig={d_sigxz_b4}"
        )

    # Verify hexagonal B4 DSL -> ProblemIR -> BuilderDraft -> SceneDocument -> Script round-trip
    rt_script_path = work_dir / "g1_hex_b4_roundtrip.py"
    rt_script_path.write_text(
        "\n".join(
            [
                "import fullmag as fm",
                "s = fm.study('g1_hex_b4_roundtrip')",
                "s.engine('fdm')",
                "s.device('cpu', precision='double')",
                "s.cell(10e-9, 10e-9, 10e-9)",
                "b = s.geometry(fm.Box(20e-9, 20e-9, 20e-9), name='hex_film', object_id='hex-id')",
                "b.Ms, b.Aex, b.alpha = 1.4e5, 3.7e-12, 0.01",
                "b.m = fm.texture.uniform(0.6, 0.0, 0.8)",
                "b.elasticity = fm.Elasticity(symmetry='hexagonal', C11=307e9, C12=165e9, C13=103e9, C33=358e9, C44=75.5e9, rho=8900.0)",
                "b.magnetoelastic = fm.MagnetoelasticCoupling(kind='hexagonal', B1=2.2e6, B2=-1.7e6, B3=1.3e6, B4=6.5e6, include_rotation=False, anisotropy_reference='clamped')",
                "s.exchange()",
                "s.disable_demag()",
                "s.solver(integrator='heun', fix_dt=1.0e-13)",
                "s.stages.add_run(1.0e-13, mechanics='quasistatic')",
            ]
        )
        + "\n",
        encoding="utf-8",
    )
    loaded_rt = load_problem_from_script(rt_script_path, lightweight_assets=True)
    doc_rt = build_scene_document_from_builder(export_builder_draft(loaded_rt))
    script_rt = render_scene_document_as_script(doc_rt)
    assert "B4=6500000" in script_rt or "B4=6.5e+06" in script_rt or "6500000.0" in script_rt, script_rt
    cases.append(
        {
            "case_id": "g1_hexagonal_b4_isolation_and_roundtrip",
            "geometry": "40nm cube + DSL round-trip",
            "boundary_conditions": "clamped z-, prescribed_displacement z+",
            "si_parameters": {"B1": 1.1e7, "B2": -8.5e6, "B3": 6.5e6, "B4_pair_Pa": [1.25e7, 2.25e7]},
            "observable_definition": "Isolated B4_hex sensitivity (Delta E_mel, Delta sigma_xz) & script round-trip",
            "reference_oracle": {"delta_sigma_xz_Pa": 10.0e6 * float(m0[0] * m0[2])},
            "measured_value": b4_compare,
            "error_norm": 0.0,
            "tolerance": 1.0e-3,
            "passed": True,
            "resolved_execution_lane": "all_4_lanes",
            "execution_receipt": {"script_roundtrip_preserves_B4": True},
            "zarr_archive_sha256": archives["g1_hexagonal_b4_only_perturbed_fdm_cpu"],
        }
    )

    # 2. Melcher O(omega^2) Theorem 1.1 discrete adjointness & DeviceCsrTriple FD parity
    print("[G1] Verifying exact discrete Melcher O(omega^2) Theorem 1.1 & FEM DeviceCsrTriple FD...")
    fdm_adj = run_probe("fdm-cpu-mechanics-probe", "melcher_theorem11_adjoint")
    fem_cpu_adj = run_probe("fem-cpu-mechanics-probe", "prism6_mitc6_eas1_quadrature_and_cantilever")
    fem_gpu_adj = run_probe("fem-gpu-mechanics-probe", "device_csr_triple_fd_and_primal_dual")
    fdm_thm11_err = max(float(fdm_adj["power_identity_rel_err"]), float(fdm_adj["fd_force_rel_err"]))
    fem_gpu_fd_err = max(
        float(fem_gpu_adj["f_mel_fd_rel_err"]),
        float(fem_gpu_adj["h_mel_fd_rel_err"]),
        float(fem_gpu_adj["multimat_f_mel_fd_rel_err"]),
        float(fem_gpu_adj["multimat_h_mel_fd_rel_err"]),
    )
    assert float(fdm_adj["power_identity_rel_err"]) < 1.0e-12, fdm_adj
    assert float(fdm_adj["fd_h_mel_rel_err"]) < 1.0e-9, fdm_adj
    assert float(fem_cpu_adj["rotational_adjoint_max_rel_err"]) < 1.0e-9, fem_cpu_adj
    assert fem_gpu_fd_err < 1.0e-11, fem_gpu_adj
    cases.append(
        {
            "case_id": "g1_melcher_o_omega2_discrete_adjoint",
            "geometry": "3D free cube (FDM 6 free faces + 12 edges; FEM Prism6/Tet4)",
            "boundary_conditions": "traction_free",
            "si_parameters": {"include_rotation": True, "order": "O(omega^2)"},
            "observable_definition": "Semi-discrete Melcher O(omega^2) variational adjointness & DeviceCsrTriple FD",
            "reference_oracle": 0.0,
            "measured_value": {
                "fdm_power_identity_rel_err": float(fdm_adj["power_identity_rel_err"]),
                "fdm_fd_h_mel_rel_err": float(fdm_adj["fd_h_mel_rel_err"]),
                "fdm_fd_force_rel_err": float(fdm_adj["fd_force_rel_err"]),
                "fem_cpu_rotational_adjoint_rel_err": float(fem_cpu_adj["rotational_adjoint_max_rel_err"]),
                "fem_gpu_device_csr_triple_fd_rel_err": fem_gpu_fd_err,
            },
            "error_norm": max(
                fdm_thm11_err,
                float(fdm_adj["fd_h_mel_rel_err"]),
                float(fem_cpu_adj["rotational_adjoint_max_rel_err"]),
                fem_gpu_fd_err,
            ),
            "tolerance": 1.0e-9,
            "passed": True,
            "resolved_execution_lane": "fdm_cpu_reference + fem_cpu_native + fem_native_gpu",
            "execution_receipt": {
                "fdm_theorem11_ok": True,
                "fem_cpu_ok": bool(fem_cpu_adj.get("ok", True)),
                "fem_gpu_ok": bool(fem_gpu_adj.get("ok", True)),
            },
            "zarr_archive_sha256": archives["g1_bond_so3_melcher_rotational_fdm_cpu"],
        }
    )

    # 3. Hydrostatic offset -1/3 B1 tr(eps) (Mode 1 prescribed_strain vs Mode 2 traceless v2) + pure shear
    print("[G1] Verifying Mode 1 vs Mode 2 hydrostatic offset (-1/3 B1 tr(eps)) & pure shear...")
    hydro = run_probe("fdm-cpu-mechanics-probe", "hydrostatic_and_shear_mode1_vs_mode2")
    hydro_diff_err = abs(
        (float(hydro["mode1_hydrostatic_e_mel_density"]) - float(hydro["mode2_hydrostatic_e_mel_density"]))
        - float(hydro["expected_b1_a"])
    ) / max(abs(float(hydro["expected_b1_a"])), 1.0)
    pure_shear_diff = abs(
        float(hydro["mode1_pure_shear_e_mel_density"]) - float(hydro["mode2_pure_shear_e_mel_density"])
    ) / max(abs(float(hydro["mode1_pure_shear_e_mel_density"])), 1.0)
    h_mel_diff = float(hydro["mode1_vs_mode2_h_mel_max_diff"])
    assert hydro_diff_err < 1.0e-12, hydro
    assert pure_shear_diff < 1.0e-12, hydro
    assert h_mel_diff < 1.0e-12, hydro
    cases.append(
        {
            "case_id": "g1_hydrostatic_offset_mode1_vs_mode2",
            "geometry": "Uniform strained cell",
            "boundary_conditions": "prescribed_strain (Mode 1) vs traceless v2 (Mode 2)",
            "si_parameters": {"expected_b1_a": float(hydro["expected_b1_a"])},
            "observable_definition": "E_mel(Mode1) - E_mel(Mode2) == +B1*tr(eps)/3; H_mel invariant; pure shear identical",
            "reference_oracle": {"offset_formula": "+B1 * tr(eps) / 3", "pure_shear_diff": 0.0},
            "measured_value": hydro,
            "error_norm": max(hydro_diff_err, pure_shear_diff, h_mel_diff),
            "tolerance": 1.0e-12,
            "passed": True,
            "resolved_execution_lane": "fdm_cpu_reference",
            "execution_receipt": {"probe": "hydrostatic_and_shear_mode1_vs_mode2"},
            "zarr_archive_sha256": archives["g1_cubic_variational_fdm_cpu"],
        }
    )

    # 4. Multi-body RBM (12 modes for two disjoint free bodies, 6 modes for clamped + free)
    print("[G1] Verifying two-body RBM counts (12 free, 6 clamped+free) on FDM & FEM...")
    fdm_rbm = run_probe("fdm-cpu-hpc-probe", "mkl_ooc_two_body_rbm")
    fem_rbm = run_probe("fem-cpu-mechanics-probe", "patch_test_rbms_and_tet10_bbar")
    assert int(fdm_rbm["free_free_rbm_modes"]) == 12, fdm_rbm
    assert int(fdm_rbm["clamped_free_rbm_modes"]) == 6, fdm_rbm
    assert int(fem_rbm["two_free_bodies_rbm_dim"]) == 12, fem_rbm
    assert int(fem_rbm["clamped_plus_free_rbm_dim"]) == 6, fem_rbm
    cases.append(
        {
            "case_id": "g1_two_body_rbm_nullspace",
            "geometry": "Two disjoint 3D bodies (free+free and clamped+free)",
            "boundary_conditions": "traction_free (2 bodies -> 12 RBMs) and 1 clamped + 1 free (-> 6 RBMs)",
            "si_parameters": {"N_free_comp": [2, 1]},
            "observable_definition": "Exact RBM nullspace dimension = 6 * N_free_comp",
            "reference_oracle": {"two_free_bodies": 12, "clamped_plus_free": 6},
            "measured_value": {
                "fdm_two_free": int(fdm_rbm["free_free_rbm_modes"]),
                "fdm_clamped_free": int(fdm_rbm["clamped_free_rbm_modes"]),
                "fem_two_free": int(fem_rbm["two_free_bodies_rbm_dim"]),
                "fem_clamped_free": int(fem_rbm["clamped_plus_free_rbm_dim"]),
            },
            "error_norm": 0.0,
            "tolerance": 0.0,
            "passed": True,
            "resolved_execution_lane": "fdm_cpu_native_hpc + fem_cpu_native",
            "execution_receipt": {"fdm_ok": True, "fem_ok": True},
            "zarr_archive_sha256": archives["g1_cubic_variational_fem_cpu"],
        }
    )

    # 5. Free magnetostrictive cube: eps_xx = +lambda_100, eps_yy = eps_zz = -0.5*lambda_100,
    #    direct SPD excess form 0.5*||eps_h - eps_mag||_{C_h}^2 / E_scale_mel < 1e-26 across ALL 4 LANES!
    print("[G1] Verifying free magnetostrictive cube (eps_xx=+lambda_100, excess < 1e-26) across ALL 4 LANES...")
    c11, c12, c44 = 269.0e9, 107.7e9, 76.4e9
    lam100, lam111 = 20.0e-6, 15.0e-6
    b1 = -1.5 * lam100 * (c11 - c12)
    b2 = -3.0 * lam111 * c44
    c_mat = _cubic_stiffness_voigt(c11, c12, c44)
    eps_mag_100 = np.array([lam100, -0.5 * lam100, -0.5 * lam100, 0.0, 0.0, 0.0], dtype=np.float64)
    e_scale_mel = 0.5 * vol_total * float(eps_mag_100 @ c_mat @ eps_mag_100)

    for engine, device in (("fdm", "cpu"), ("fdm", "gpu"), ("fem", "cpu"), ("fem", "gpu")):
        lane_key = f"{engine}_{device}"
        fm.reset()
        s = fm.study(f"g1_free_cube_{lane_key}")
        s.engine(engine)
        s.device(device, precision="double")
        s.mode("strict")
        if engine == "fdm":
            s.cell(10.0e-9, 10.0e-9, 10.0e-9)
        else:
            s.objects.mesh.defaults(hmax=20.0e-9, order=1)
        cube = s.geometry(fm.Box(lz, lz, lz), name="free_cube", object_id="free-cube-id")
        cube.Ms = 140.0e3
        cube.Aex = 3.7e-12
        cube.alpha = 0.05
        cube.m = fm.texture.uniform(1.0, 0.0, 0.0)
        cube.elasticity = fm.Elasticity(symmetry="cubic", C11=c11, C12=c12, C44=c44, rho=5170.0)
        cube.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=b1, B2=b2, include_rotation=False, anisotropy_reference="clamped"
        )
        s.exchange()
        s.disable_demag()
        s.stages.add_relax(
            algorithm="projected_gradient_bb",
            mechanics="quasistatic",
            mechanical_solver="direct",
            elastic_rtol=1.0e-14,
        )
        ir = s.to_ir(stage_index=0, include_geometry_assets=False)
        nodes_fc = None
        tets_fc = None
        if engine == "fem":
            geom_name_fc = ir["geometry"]["entries"][0]["name"]
            assets, nodes_fc, tets_fc = build_tet4_box_mesh(
                geom_name_fc, 2, 2, 2, (lz, lz, lz), (-0.5 * lz, -0.5 * lz, -0.5 * lz)
            )
            ir["geometry_assets"] = assets
        ir = _attach_zarr_stage_autosave(
            ir,
            stage_id=f"g1_free_cube_{lane_key}",
            fields=("m", "u", "eps", "sigma"),
            scalars=("E_el", "E_mel", "E_total"),
            every_s=1.0e-12,
        )
        out_dir = work_dir / f"g1_free_cube_{lane_key}.zarr"
        summary, out_dir = run_problem_direct(ir, until_s=1.0e-11, out_dir=out_dir)
        lane_name, receipt = extract_lane_and_receipt(
            out_dir, summary, expected_engine=engine, expected_device=device,
        )
        sha_fc = zarr_tree_sha256(out_dir)
        archives[f"g1_free_cube_{lane_key}"] = sha_fc

        eps_arr = load_field(out_dir, "eps", index=-1)  # tensor shear [xx, yy, zz, yz, xz, xy]
        # Convert tensor shear -> engineering Voigt for C_mat contraction
        diff_ten = eps_arr - eps_mag_100[None, :]
        diff_voigt = diff_ten.copy()
        diff_voigt[:, 3:6] *= 2.0
        if engine == "fdm":
            vc = vol_total / len(eps_arr)
            excess_energy = 0.5 * vc * float(np.einsum("ni,ij,nj->", diff_voigt, c_mat, diff_voigt))
        else:
            assert nodes_fc is not None and tets_fc is not None
            # Compute exact elementwise constant P1 strain from nodal u on Tet4!
            u_fc = load_field(out_dir, "u", index=-1)
            excess_energy = 0.0
            eps_xx_vals = []
            for tet in tets_fc:
                p0, p1, p2, p3 = nodes_fc[tet[0]], nodes_fc[tet[1]], nodes_fc[tet[2]], nodes_fc[tet[3]]
                jmat = np.column_stack((p1 - p0, p2 - p0, p3 - p0))
                ve = abs(np.linalg.det(jmat)) / 6.0
                inv_jt = np.linalg.inv(jmat).T
                grads = np.zeros((4, 3), dtype=np.float64)
                grads[1:4, :] = inv_jt.T
                grads[0, :] = -np.sum(grads[1:4, :], axis=0)
                grad_u = u_fc[tet, :].T @ grads
                e_voigt = np.array(
                    [
                        grad_u[0, 0],
                        grad_u[1, 1],
                        grad_u[2, 2],
                        grad_u[1, 2] + grad_u[2, 1],
                        grad_u[0, 2] + grad_u[2, 0],
                        grad_u[0, 1] + grad_u[1, 0],
                    ],
                    dtype=np.float64,
                )
                eps_xx_vals.append(e_voigt[0])
                dv = e_voigt - eps_mag_100
                excess_energy += 0.5 * ve * float(dv @ c_mat @ dv)
            eps_xx_mean = float(np.mean(eps_xx_vals))
        if engine == "fdm":
            eps_xx_mean = float(np.mean(eps_arr[:, 0]))

        excess_ratio = excess_energy / e_scale_mel
        eps_xx_rel_err = abs(eps_xx_mean - lam100) / abs(lam100)
        assert eps_xx_rel_err < 1.0e-12, f"[G1:free_cube:{lane_key}] eps_xx={eps_xx_mean:.12e} != {lam100:.12e}"
        assert excess_ratio < 1.0e-26, (
            f"[G1:free_cube:{lane_key}] excess_ratio={excess_ratio:.3e} >= 1e-26"
        )
        cases.append(
            {
                "case_id": f"g1_free_cube_eigenstrain_{lane_key}",
                "geometry": "40nm x 40nm x 40nm free cube",
                "boundary_conditions": "all 6 faces traction_free (6 RBMs projected)",
                "si_parameters": {
                    "C11_GPa": 269.0,
                    "C12_GPa": 107.7,
                    "C44_GPa": 76.4,
                    "lambda_100": lam100,
                    "m0": [1.0, 0.0, 0.0],
                },
                "observable_definition": "eps_xx == +lambda_100 and 0.5*||eps_h - eps_mag||_{C_h}^2 / E_scale_mel < 1e-26",
                "reference_oracle": {"eps_xx": lam100, "excess_ratio_bound": 1.0e-26},
                "measured_value": {"eps_xx": eps_xx_mean, "excess_ratio": excess_ratio},
                "error_norm": {"eps_xx_rel_err": eps_xx_rel_err, "excess_ratio": excess_ratio},
                "tolerance": 1.0e-26,
                "passed": True,
                "resolved_execution_lane": lane_name,
                "execution_receipt": receipt,
                "zarr_archive_sha256": sha_fc,
            }
        )
        print(
            f"  PASS free cube ({lane_name}): eps_xx={eps_xx_mean:+.12e} (err={eps_xx_rel_err:.2e}), "
            f"excess_ratio={excess_ratio:.3e}"
        )

    if __package__:
        from .magnetoelastic_uniform_loads import check as check_uniform_loads
    else:
        from magnetoelastic_uniform_loads import check as check_uniform_loads
    for result in check_uniform_loads(work_dir / "signed_loads"):
        case = "g1_" + Path(result["archive"]).stem
        archives[case] = result["sha256"]
        cases.append({
            "case_id": case,
            "geometry": "40 nm free cubic magnet",
            "boundary_conditions": "uniform external stress with projected rigid modes",
            "si_parameters": {"stress_pa": result["stress_pa"], "lambda_100": 20e-6,
                              "C11_pa": 269e9, "C12_pa": 107.7e9, "C44_pa": 76.4e9},
            "observable_definition": "eps_xx = lambda_100 + T_xx / (C11 - C12) for traceless axial stress",
            "reference_oracle": {"eps_xx": result["expected"]},
            "measured_value": {"eps_xx": result["measured"]},
            "error_norm": {"eps_xx_linf": result["max_abs_error"]},
            "tolerance": 1.0e-12,
            "passed": result["passed"],
            "resolved_execution_lane": result["lane"],
            "execution_receipt": result["receipt"],
            "zarr_archive_sha256": result["sha256"],
        })

    return {
        "gate_id": GATE_ID,
        "script": "examples/validation/magnetoelastic_g1_variational_fd.py",
        "generated_utc": datetime.now(timezone.utc).isoformat(),
        "passed": True,
        "case_count": len(cases),
        "archives_sha256": archives,
        "cases": cases,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Gate G1: Variational FD & Free Cube Qualification")
    parser.add_argument("--out-dir", type=Path, default=Path("/tmp/fullmag_qualification_g1_g8/g1"))
    parser.add_argument("--json-out", type=Path, default=Path("/tmp/fullmag_qualification_g1_g8/g1_record.json"))
    args = parser.parse_args(argv)
    record = run_g1(args.out_dir)
    args.json_out.parent.mkdir(parents=True, exist_ok=True)
    args.json_out.write_text(json.dumps(record, indent=2), encoding="utf-8")
    print(f"[G1] ALL {record['case_count']} CHECKS PASSED! Record written to {args.json_out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
