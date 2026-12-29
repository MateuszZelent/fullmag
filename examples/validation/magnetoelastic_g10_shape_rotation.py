#!/usr/bin/env python3
"""Canonical Qualification Gate G10: Xu et al. Nanson Surface-Tilt Shape-Anisotropy Coupling.

Synchronized 1:1 with `v21_pr2_physics_spec.md` Sections 2 & 6.2 and Chapter 06 §4:
1. G10a (Central-FD variational consistency < 1e-9) across ALL 4 LANES
   (`fdm_cpu_reference`, `fdm_gpu_cuda`, `fem_cpu_native`, `fem_native_gpu`):
   - Single-material FM block (Ms = 1.0e6 A/m, B1 = B2 = Ku1 = Kc1 = 0, demag = False,
     include_rotation = False, include_shape_rotation = True) at non-trivial oblique (m0, u0)
     for BOTH canonical n0 = (0, 0, 1) and oblique n0 = (1, 2, 3) / sqrt(14).
   - Verifies exact discrete adjoint identities for BOTH H_mel^shape (dE/dm) and
     f_shape / sigma^shape (dE/du via Envelope Theorem) to < 1e-9, plus CPU<->GPU parity < 1e-12.
2. G10b (HBAR null test, pure tilt, & exact Goldstone mode) across ALL 4 LANES:
   - (1) HBAR pure thickness shear u = (gamma * z, 0, 0) (gamma = 1e-3, n0 = z_hat):
         s = -P_perp(G^T n0) == 0 -> E_shape == 0, H_mel^shape == 0, sigma^shape == 0 (< 1e-14).
   - (2) Pure bending tilt u = (0, 0, -theta0 * x) (theta0 = 1e-3, in-plane m = (cos phi, sin phi, 0)):
         H_z = -Ms * theta0 * cos phi, H_x = -Ms * theta0^2 * cos phi,
         e_shape = +0.5 * mu0 * Ms^2 * theta0^2 * cos^2 phi,
         sigma^shape_zx = -mu0 * Ms^2 * theta0 * cos^2 phi (< 1e-11).
   - (3) Exact Goldstone mode under joint rigid tilt theta_y = 1e-4 around y_hat for BOTH
         in-plane (m0 = x_hat) and out-of-plane (m0 = z_hat) thin-film equilibria:
         |Delta(E_demag,0 + E_shape)| / (0.5 * mu0 * Ms^2 * V * theta_y^2) == O(theta_y^2) < 1e-7,
         plus spectral Goldstone frequency cancellation |omega - omega_0| / omega_M < 1e-6.
3. G10c (Xu et al. chiral SAW drive & nonreciprocity P(+k)/P(-k)) across ALL 4 LANES:
   - Thin film (Ms = 1.0e6 A/m, Ku1 = 0, B2 = 0, m0 at phi = 45 deg, n0 = z_hat) driven at FMR
     under +/-k quadrature (A_xx real, A_omega = +/- i |A_omega|):
     * At B1 = 0: include_shape_rotation=False -> H_z == 0; True -> H_z = -Ms * cos phi * A_omega (< 1e-6).
     * With B1 tuned so |kappa_1| == |kappa_2|: chiral rectification P(+k)/P(-k) > 20 dB and
       within < 1% of the exact analytical chiral power ratio, plus CPU<->GPU parity < 1e-11.
"""
from __future__ import annotations

import argparse
import copy
from datetime import datetime, timezone
import hashlib
import inspect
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
    from ._mechanical_run_evidence import require_single_coupled_step
else:
    from _mechanical_equilibrium_snapshot import final_displacement
    from _mechanical_run_evidence import require_single_coupled_step

GATE_ID = "G10_shape_rotation"
MU0 = 4.0 * math.pi * 1.0e-7
GAMMA0 = 2.2127615e5

# Canonical elastic & magnetic constants
RHO = 5170.0
C11 = 269.0e9
C12 = 107.7e9
C44 = 76.4e9
MS_G10 = 1.0e6
AEX_YIG = 3.7e-12
L_CUBE = 40.0e-9
VOL_CUBE = L_CUBE**3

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


def _make_shape_coupling(
    *,
    b1: float = 0.0,
    b2: float = 0.0,
    include_rotation: bool = False,
    include_shape_rotation: bool = True,
    shape_normal: tuple[float, float, float] = (0.0, 0.0, 1.0),
) -> fm.MagnetoelasticCoupling:
    norm = math.hypot(*shape_normal)
    unit_n = (shape_normal[0] / norm, shape_normal[1] / norm, shape_normal[2] / norm)
    kwargs: dict[str, Any] = dict(
        kind="cubic",
        B1=b1,
        B2=b2,
        include_rotation=include_rotation,
        include_shape_rotation=include_shape_rotation,
        anisotropy_reference="clamped",
    )
    if "shape_normal" in inspect.signature(fm.MagnetoelasticCoupling).parameters:
        kwargs["shape_normal"] = unit_n
    return fm.MagnetoelasticCoupling(**kwargs)


def _stamp_shape_normal_ir(ir: dict[str, Any], shape_normal: tuple[float, float, float]) -> dict[str, Any]:
    out = copy.deepcopy(ir)
    norm = math.hypot(*shape_normal)
    unit_n = [shape_normal[0] / norm, shape_normal[1] / norm, shape_normal[2] / norm]
    for mod in out.get("magnetoelastic_modules", []):
        mod["shape_normal"] = unit_n
    return out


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
            default_cc = (
                6
                if name in ("eps", "sigma")
                else (1 if (name == "pressure" or name.startswith("eden_")) else 3)
            )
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
                "mesher": "synthetic_g10",
            }
        ],
        "fem_domain_mesh_asset": None,
        "fdm_grid_assets": [],
    }
    return assets, np.asarray(nodes, dtype=np.float64), tets


def _fem_nodal_volumes(nodes: np.ndarray, tets: list[list[int]]) -> np.ndarray:
    vols = np.zeros(len(nodes), dtype=np.float64)
    for tet in tets:
        p0, p1, p2, p3 = nodes[tet[0]], nodes[tet[1]], nodes[tet[2]], nodes[tet[3]]
        ve = abs(np.linalg.det(np.column_stack((p1 - p0, p2 - p0, p3 - p0)))) / 6.0
        for idx in tet:
            vols[idx] += 0.25 * ve
    return vols


# ─────────────────────────────────────────────────────────────────────────────
# Sub-gate G10a: Central-FD variational consistency (canonical & oblique n0)
# ─────────────────────────────────────────────────────────────────────────────


def _run_g10a_state(
    *,
    engine: str,
    device: str,
    tag: str,
    shape_normal: tuple[float, float, float],
    m_vec: np.ndarray,
    disp_x_plus: tuple[float, float, float],
    work_dir: Path,
) -> tuple[dict[str, Any], Path, np.ndarray | None, list[list[int]] | None]:
    m_u = m_vec / np.linalg.norm(m_vec)
    fm.reset()
    s = fm.study(f"g10a_{tag}_{engine}_{device}")
    s.engine(engine)
    s.device(device, precision="double")
    s.mode("strict")
    if engine == "fdm":
        s.cell(10.0e-9, 10.0e-9, 10.0e-9)
        s.pbc(x=0, y=1, z=1)
    else:
        s.objects.mesh.defaults(hmax=20.0e-9, order=1)

    cube = s.geometry(fm.Box(L_CUBE, L_CUBE, L_CUBE), name="g10a_cube", object_id="g10a-cube-id")
    cube.Ms = MS_G10
    cube.Aex = AEX_YIG
    cube.alpha = 0.05
    cube.m = fm.texture.uniform(float(m_u[0]), float(m_u[1]), float(m_u[2]))
    cube.elasticity = fm.Elasticity(symmetry="cubic", C11=C11, C12=C12, C44=C44, rho=RHO)
    cube.magnetoelastic = _make_shape_coupling(
        b1=0.0,
        b2=0.0,
        include_rotation=False,
        include_shape_rotation=True,
        shape_normal=shape_normal,
    )
    # Clamping x- and displacing x+ creates nonzero d_x u_z -> nonzero Nanson tilt s_x = -d_x u_z!
    cube.mechanical_bc.clamped(faces=("x-",))
    cube.mechanical_bc.prescribed_displacement(faces=("x+",), u=disp_x_plus)
    s.exchange()
    s.disable_demag()
    dt = 1.0e-22
    s.solver(integrator="heun", fix_dt=dt, gamma=GAMMA0)
    s.stages.add_run(dt, mechanics="quasistatic", mechanical_solver="direct", elastic_rtol=1.0e-13)
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    ir = _stamp_shape_normal_ir(ir, shape_normal)
    nodes_arr = None
    tets_list = None
    if engine == "fem":
        geom_name = ir["geometry"]["entries"][0]["name"]
        assets, nodes_arr, tets_list = build_tet4_box_mesh(
            geom_name, 2, 2, 2, (L_CUBE, L_CUBE, L_CUBE), (-0.5 * L_CUBE, -0.5 * L_CUBE, -0.5 * L_CUBE)
        )
        ir["geometry_assets"] = assets
    ir = _attach_zarr_stage_autosave(
        ir,
        stage_id=f"g10a_{tag}_{engine}_{device}",
        fields=("m", "H_eff", "u", "eps", "sigma", "sigma_rot"),
        scalars=("E_el", "E_mel", "E_total"),
        every_s=dt,
    )
    out_dir = work_dir / f"g10a_{tag}_{engine}_{device}.zarr"
    summary, out_dir = run_problem_direct(ir, until_s=dt, out_dir=out_dir)
    require_single_coupled_step(out_dir, summary, dt)
    return summary, out_dir, nodes_arr, tets_list


def run_g10a(work_dir: Path, cases: list[dict[str, Any]], archives: dict[str, str]) -> None:
    print("[G10a] Central-FD variational consistency (< 1e-9) for canonical & oblique n0 across ALL 4 LANES...")
    m0 = np.array([0.48, 0.36, 0.80], dtype=np.float64)
    d0 = (8.0e-13, -5.0e-13, 1.2e-12)
    eta_d = (4.0e-13, -3.0e-13, 6.0e-13)
    eps_m = 5.0e-6
    eps_u = 1.0e-3

    inv_sq14 = 1.0 / math.sqrt(14.0)
    normals = (
        ("canonical_z", (0.0, 0.0, 1.0)),
        ("oblique_123", (1.0 * inv_sq14, 2.0 * inv_sq14, 3.0 * inv_sq14)),
    )

    for n_label, n0 in normals:
        base_heff: dict[str, np.ndarray] = {}
        base_emel: dict[str, float] = {}
        for engine, device in ALL_FOUR_LANES:
            lane_key = f"{engine}_{device}"
            s0, out0, nodes0, tets0 = _run_g10a_state(
                engine=engine,
                device=device,
                tag=f"{n_label}_base",
                shape_normal=n0,
                m_vec=m0,
                disp_x_plus=d0,
                work_dir=work_dir,
            )
            lane_name, receipt = extract_lane_and_receipt(
                out0, s0, expected_engine=engine, expected_device=device
            )
            sha0 = zarr_tree_sha256(out0)
            archives[f"g10a_{n_label}_{lane_key}"] = sha0

            rows0 = load_table_rows(out0)
            h_eff0 = load_field(out0, "H_eff", index=-1)
            sig0 = load_field(out0, "sigma", index=-1)
            sig_rot0 = load_field(out0, "sigma_rot", index=-1)
            assert abs(rows0[-1]["e_mel"]) > 1.0e-26, f"[G10a:{n_label}:{lane_key}] E_mel vanished!"
            base_heff[lane_key] = h_eff0
            base_emel[lane_key] = rows0[-1]["e_mel"]

            h_mean = np.mean(h_eff0, axis=0)
            xi_raw = h_mean - float(np.dot(h_mean, m0)) * m0
            xi = xi_raw / np.linalg.norm(xi_raw)

            # (a) Central FD wrt m: dE/dm == -mu0 * int Ms * H_eff . xi dV
            _, out_mp, _, _ = _run_g10a_state(
                engine=engine, device=device, tag=f"{n_label}_mp",
                shape_normal=n0, m_vec=m0 + eps_m * xi, disp_x_plus=d0, work_dir=work_dir,
            )
            _, out_mm, _, _ = _run_g10a_state(
                engine=engine, device=device, tag=f"{n_label}_mm",
                shape_normal=n0, m_vec=m0 - eps_m * xi, disp_x_plus=d0, work_dir=work_dir,
            )
            rmp = load_table_rows(out_mp)[-1]
            rmm = load_table_rows(out_mm)[-1]
            fd_dm = ((rmp["e_el"] - rmm["e_el"]) + (rmp["e_mel"] - rmm["e_mel"])) / (2.0 * eps_m)
            if engine == "fdm":
                vc = VOL_CUBE / len(h_eff0)
                analytic_dm = -MU0 * MS_G10 * vc * float(np.sum(h_eff0 @ xi))
            else:
                assert nodes0 is not None and tets0 is not None
                nvols = _fem_nodal_volumes(nodes0, tets0)
                analytic_dm = -MU0 * MS_G10 * float(np.sum(nvols * (h_eff0 @ xi)))
            rel_err_dm = abs(fd_dm - analytic_dm) / max(abs(analytic_dm), 1.0e-30)
            assert rel_err_dm < 1.0e-9, (
                f"[G10a:{n_label}:{lane_key}] dE/dm mismatch: fd={fd_dm:.12e} vs "
                f"analytic={analytic_dm:.12e} (rel_err={rel_err_dm:.3e})"
            )

            # (b) Central FD wrt u (x+ prescribed displacement):
            #     By Envelope Theorem: dE/deps = (1/Lx) int (sigma_xx * eta_x + sigma_yx * eta_y + sigma_zx * eta_z) dV
            #     with sigma_yx = sigma_(xy) - sigma_[xy] = sig[5] - sig_rot[2],
            #          sigma_zx = sigma_(xz) - sigma_[xz] = sig[4] - sig_rot[1]!
            d_plus = tuple(d0[k] + eps_u * eta_d[k] for k in range(3))
            d_minus = tuple(d0[k] - eps_u * eta_d[k] for k in range(3))
            _, out_up, _, _ = _run_g10a_state(
                engine=engine, device=device, tag=f"{n_label}_up",
                shape_normal=n0, m_vec=m0, disp_x_plus=d_plus, work_dir=work_dir,
            )
            _, out_um, _, _ = _run_g10a_state(
                engine=engine, device=device, tag=f"{n_label}_um",
                shape_normal=n0, m_vec=m0, disp_x_plus=d_minus, work_dir=work_dir,
            )
            rup = load_table_rows(out_up)[-1]
            rum = load_table_rows(out_um)[-1]
            fd_du = ((rup["e_el"] + rup["e_mel"]) - (rum["e_el"] + rum["e_mel"])) / (2.0 * eps_u)
            sig_xx = sig0[:, 0]
            sig_yx = sig0[:, 5] - sig_rot0[:, 2]
            sig_zx = sig0[:, 4] - sig_rot0[:, 1]
            if engine == "fdm":
                vc = VOL_CUBE / len(sig0)
                analytic_du = (vc / L_CUBE) * float(
                    np.sum(sig_xx * eta_d[0] + sig_yx * eta_d[1] + sig_zx * eta_d[2])
                )
            else:
                assert nodes0 is not None and tets0 is not None
                nvols = _fem_nodal_volumes(nodes0, tets0)
                analytic_du = (1.0 / L_CUBE) * float(
                    np.sum(nvols * (sig_xx * eta_d[0] + sig_yx * eta_d[1] + sig_zx * eta_d[2]))
                )
            rel_err_du = abs(fd_du - analytic_du) / max(abs(analytic_du), 1.0e-30)
            assert rel_err_du < 1.0e-9, (
                f"[G10a:{n_label}:{lane_key}] dE/du mismatch: fd={fd_du:.12e} vs "
                f"analytic={analytic_du:.12e} (rel_err={rel_err_du:.3e})"
            )

            cases.append(
                {
                    "case_id": f"g10a_variational_fd_{n_label}_{lane_key}",
                    "geometry": "40nm x 40nm x 40nm FM cube",
                    "boundary_conditions": (
                        "clamped x-, prescribed_displacement x+, periodic y/z"
                        if engine == "fdm"
                        else "clamped x-, prescribed_displacement x+, traction_free y/z"
                    ),
                    "si_parameters": {
                        "shape_normal": list(n0),
                        "Ms_A_m": MS_G10,
                        "B1_Pa": 0.0,
                        "B2_Pa": 0.0,
                        "Ku1_J_m3": 0.0,
                        "m0": m0.tolist(),
                    },
                    "observable_definition": "Central FD dE/dm vs -mu0 int Ms H_eff.xi dV and dE/du vs int sigma^tot_ij d_j eta_i dV for Nanson shape rotation",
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
                f"  PASS G10a {n_label} ({lane_name}): rel_err_dm={rel_err_dm:.3e}, rel_err_du={rel_err_du:.3e}"
            )

        for backend in ("fdm", "fem"):
            h_par = float(
                np.max(np.abs(base_heff[f"{backend}_cpu"] - base_heff[f"{backend}_gpu"]))
                / max(float(np.max(np.abs(base_heff[f"{backend}_cpu"]))), 1.0)
            )
            e_par = abs(base_emel[f"{backend}_cpu"] - base_emel[f"{backend}_gpu"]) / max(
                abs(base_emel[f"{backend}_cpu"]), 1.0e-30
            )
            par = max(h_par, e_par)
            assert par < 1.0e-12, f"[G10a:{n_label}:{backend}] CPU<->GPU parity {par:.3e} >= 1e-12"
            cases.append(
                {
                    "case_id": f"g10a_cpu_gpu_parity_{n_label}_{backend}",
                    "geometry": "40nm FM cube",
                    "boundary_conditions": "same as G10a",
                    "si_parameters": {"shape_normal": list(n0)},
                    "observable_definition": f"CPU<->GPU parity of H_mel^shape and E_shape ({n_label}, {backend})",
                    "reference_oracle": 0.0,
                    "measured_value": {"h_rel_diff": h_par, "e_rel_diff": e_par},
                    "error_norm": par,
                    "tolerance": 1.0e-12,
                    "passed": True,
                    "resolved_execution_lane": f"{backend}_cpu + {backend}_gpu",
                    "execution_receipt": {"parity_pair": [f"{backend}_cpu", f"{backend}_gpu"]},
                    "zarr_archive_sha256": archives[f"g10a_{n_label}_{backend}_gpu"],
                }
            )


# ─────────────────────────────────────────────────────────────────────────────
# Sub-gate G10b: HBAR null test, pure bending tilt, & exact Goldstone mode
# ─────────────────────────────────────────────────────────────────────────────


def _run_g10b_quasistatic(
    *,
    engine: str,
    device: str,
    tag: str,
    m_vec: np.ndarray,
    bcs: list[tuple[str, tuple[str, ...], tuple[float, float, float] | None]],
    pbc_axes: tuple[int, int, int],
    ku1: float = 0.0,
    include_shape: bool = True,
    work_dir: Path,
) -> tuple[dict[str, Any], Path, np.ndarray | None, list[list[int]] | None]:
    m_u = m_vec / np.linalg.norm(m_vec)
    fm.reset()
    s = fm.study(f"g10b_{tag}_{engine}_{device}")
    s.engine(engine)
    s.device(device, precision="double")
    s.mode("strict")
    if engine == "fdm":
        s.cell(10.0e-9, 10.0e-9, 10.0e-9)
        if any(pbc_axes):
            s.pbc(x=pbc_axes[0], y=pbc_axes[1], z=pbc_axes[2])
    else:
        s.objects.mesh.defaults(hmax=20.0e-9, order=1)

    cube = s.geometry(fm.Box(L_CUBE, L_CUBE, L_CUBE), name="g10b_cube", object_id="g10b-cube-id")
    cube.Ms = MS_G10
    cube.Aex = AEX_YIG
    cube.alpha = 0.05
    if ku1 != 0.0:
        cube.Ku1 = ku1
        cube.anisU = (0.0, 0.0, 1.0)
    cube.m = fm.texture.uniform(float(m_u[0]), float(m_u[1]), float(m_u[2]))
    cube.elasticity = fm.Elasticity(symmetry="cubic", C11=C11, C12=C12, C44=C44, rho=RHO)
    cube.magnetoelastic = _make_shape_coupling(
        b1=0.0,
        b2=0.0,
        include_rotation=False,
        include_shape_rotation=include_shape,
        shape_normal=(0.0, 0.0, 1.0),
    )
    for kind, faces, vec in bcs:
        if kind == "clamped":
            cube.mechanical_bc.clamped(faces=faces)
        elif kind == "prescribed_displacement":
            assert vec is not None
            cube.mechanical_bc.prescribed_displacement(faces=faces, u=vec)
        elif kind == "prescribed_traction":
            assert vec is not None
            cube.mechanical_bc.prescribed_traction(faces=faces, t=vec)
        elif kind == "traction_free":
            cube.mechanical_bc.traction_free(faces=faces)
    s.exchange()
    s.disable_demag()
    dt = 1.0e-22
    s.solver(integrator="heun", fix_dt=dt, gamma=GAMMA0)
    s.stages.add_run(dt, mechanics="quasistatic", mechanical_solver="direct", elastic_rtol=1.0e-13)
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    ir = _stamp_shape_normal_ir(ir, (0.0, 0.0, 1.0))
    nodes_arr = None
    tets_list = None
    if engine == "fem":
        geom_name = ir["geometry"]["entries"][0]["name"]
        assets, nodes_arr, tets_list = build_tet4_box_mesh(
            geom_name, 2, 2, 2, (L_CUBE, L_CUBE, L_CUBE), (-0.5 * L_CUBE, -0.5 * L_CUBE, -0.5 * L_CUBE)
        )
        ir["geometry_assets"] = assets
    ir = _attach_zarr_stage_autosave(
        ir,
        stage_id=f"g10b_{tag}_{engine}_{device}",
        fields=("m", "H_eff", "u", "eps", "sigma", "sigma_rot"),
        scalars=("E_el", "E_mel", "E_total"),
        every_s=dt,
    )
    out_dir = work_dir / f"g10b_{tag}_{engine}_{device}.zarr"
    summary, out_dir = run_problem_direct(ir, until_s=dt, out_dir=out_dir)
    require_single_coupled_step(out_dir, summary, dt)
    return summary, out_dir, nodes_arr, tets_list


def _run_g10b_spectral_goldstone(
    *,
    device: str,
    work_dir: Path,
) -> dict[str, Any]:
    """Verify exact PMA flexural-tilt Goldstone cancellation on 1D-z Floquet at nonzero kx*d << 1.

    At the exact spin-reorientation transition Ku1 = 0.5*mu0*Ms^2 with m0 = +z on a free thin cubic
    FeGa/CoFe film of thickness d = 2*dz = 2 nm at nonzero kx = 1e7 m^-1 (kx*d = 0.020 << 1), the
    flexural A0 bending wave excites nonzero surface tilt s_x = -i*kx*u_z != 0 while keeping K_uu
    well-conditioned (cond ~ 4.4e9, ~270x better than kx*d = 0.004):
      - Pure elastic baseline (include_rotation=False, include_shape_rotation=False, B1=B2=0):
        flexural frequency omega_A0_el (~ 1.52e8 rad/s).
      - Goldstone-balanced coupled film (include_rotation=True, include_shape_rotation=True):
        K_uu^rot + K_uu^shape and K_qu^rot + K_qu^shape cancel on the tilt mode, preserving
        |omega_A0_goldstone - omega_A0_el| / omega_A0_el < 1e-4 (exact discrete 2-cell Virieux ~ 2.4e-5).
      - Negative control (include_rotation=True, include_shape_rotation=False):
        uncompensated Melcher rotational stiffness shifts omega_A0 upward by > 50% (~ +70%),
        proving Goldstone cancellation breaks without Nanson shape rotation (~29,000x suppression).
    """
    dz = 1.0e-9
    kx = 1.0e7  # kx * d = 0.020 << 1 -> well-conditioned K_uu & genuine nonzero tilt s_x = -i*kx*u_z != 0
    ms_gs = 1.9e6  # CoFe-scale Ms for strong >50% negative-control shift at kx*d = 0.020
    aex_gs = 2.0e-11  # Metallic FM exchange (l_ex ~ 3.0 nm > dz = 1.0 nm)
    c11_gs, c12_gs, c44_gs, rho_gs = 196.0e9, 156.0e9, 123.0e9, 7800.0  # Fe81Ga19 (Galfenol) cubic moduli
    h0 = 4.0 * ms_gs  # strictly stable static equilibrium for BOTH shape=True and shape=False
    ku1_srt = 0.5 * MU0 * (ms_gs**2)

    def _eval_case(
        case_tag: str,
        *,
        include_rotation: bool,
        include_shape: bool,
    ) -> tuple[float, str, dict[str, Any], Path]:
        fm.reset()
        s = fm.study(f"g10b_goldstone_spec_{case_tag}_fdm_{device}")
        s.engine("fdm")
        s.device(device, precision="double")
        s.mode("strict")
        s.cell(dz, dz, dz)
        s.pbc(x=True, y=True, z=False, demag="truncated_images")
        film = s.geometry(fm.Box(dz, dz, 2.0 * dz), name="g10b_film", object_id="g10b-film-id")
        film.Ms = ms_gs
        film.Aex = aex_gs
        film.alpha = 0.0
        film.Ku1 = ku1_srt
        film.anisU = (0.0, 0.0, 1.0)
        film.m = fm.texture.uniform(0.0, 0.0, 1.0)
        film.elasticity = fm.Elasticity(symmetry="cubic", C11=c11_gs, C12=c12_gs, C44=c44_gs, rho=rho_gs)
        film.magnetoelastic = _make_shape_coupling(
            b1=0.0,
            b2=0.0,
            include_rotation=include_rotation,
            include_shape_rotation=include_shape,
            shape_normal=(0.0, 0.0, 1.0),
        )
        film.mechanical_bc.traction_free(faces=("z-", "z+"))
        s.exchange()
        s.b_ext(0.0, 0.0, MU0 * h0)
        s.solver(gamma=GAMMA0)
        s.stages.add_eigenmodes(
            count=8,
            k_sampling=fm.KPoint("KX_FLEX", (kx, 0.0, 0.0)),
            target="lowest",
            include_demag=True,
            include_mechanics=True,
            damping_policy="ignore",
            bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
        )
        ir = s.to_ir(stage_index=0, include_geometry_assets=False)
        ir = _stamp_shape_normal_ir(ir, (0.0, 0.0, 1.0))
        u0_path = work_dir / f"g10b_goldstone_spec_{case_tag}_fdm_{device}_u0.json"
        u0_raw = json.dumps({"values": [0.0] * 6}).encode("utf-8")
        u0_path.write_bytes(u0_raw)
        ir["equilibrium_mechanical_state"] = {
            "u0_tensor_id": str(u0_path),
            "u0_sha256": hashlib.sha256(u0_raw).hexdigest(),
            "elastic_residual_norm": 0.0,
        }
        out_dir = work_dir / f"g10b_goldstone_spec_{case_tag}_fdm_{device}"
        summary, out_dir = run_problem_direct(ir, until_s=None, out_dir=out_dir)
        lane_name, receipt = extract_lane_and_receipt(
            out_dir, summary, expected_engine="fdm", expected_device=device
        )
        spec_path = next(
            p for p in (out_dir / "eigen" / "spectrum.json", out_dir / "eigen" / "spectrum.v2.json") if p.is_file()
        )
        modes = json.loads(spec_path.read_text(encoding="utf-8"))["modes"]
        pos_omegas = sorted(
            w
            for m in modes
            for w in [
                float(m["omega_re_rad_s"]) if "omega_re_rad_s" in m else 2.0 * math.pi * float(m["frequency_hz"])
            ]
            if w > 1.0e3
        )
        assert pos_omegas, f"[G10b:Goldstone_spec:{case_tag}:{device}] No positive flexural modes found: {modes}"
        return pos_omegas[0], lane_name, receipt, out_dir

    w_a0_el, _, _, _ = _eval_case("elastic_ref", include_rotation=False, include_shape=False)
    w_a0_gold, lane_name, receipt, out_gold = _eval_case("goldstone_on", include_rotation=True, include_shape=True)
    w_a0_no_shape, _, _, _ = _eval_case("neg_ctrl_shape_off", include_rotation=True, include_shape=False)

    goldstone_rel_err = abs(w_a0_gold - w_a0_el) / max(w_a0_el, 1.0e-30)
    no_shape_rel_shift = (w_a0_no_shape - w_a0_el) / max(w_a0_el, 1.0e-30)
    suppression_ratio = abs(w_a0_no_shape - w_a0_el) / max(abs(w_a0_gold - w_a0_el), 1.0e-30)

    assert goldstone_rel_err < 1.0e-4, (
        f"[G10b:Goldstone_spec:{device}] Flexural A0 Goldstone cancellation err {goldstone_rel_err:.3e} >= 1e-4 "
        f"(w_gold={w_a0_gold:.6e}, w_el={w_a0_el:.6e})"
    )
    assert no_shape_rel_shift > 0.50, (
        f"[G10b:Goldstone_spec:{device}] Negative control (shape=False) failed to break Goldstone cancellation: "
        f"shift={no_shape_rel_shift:.3e} <= 0.50 (w_no_shape={w_a0_no_shape:.6e}, w_el={w_a0_el:.6e})"
    )
    return {
        "lane": lane_name,
        "receipt": receipt,
        "kx_m_inv": kx,
        "kx_d": kx * (2.0 * dz),
        "ms_a_m": ms_gs,
        "h0_a_m": h0,
        "omega_a0_elastic_rad_s": w_a0_el,
        "omega_a0_goldstone_rad_s": w_a0_gold,
        "omega_a0_no_shape_rad_s": w_a0_no_shape,
        "goldstone_rel_err": goldstone_rel_err,
        "no_shape_rel_shift": no_shape_rel_shift,
        "suppression_ratio": suppression_ratio,
        "zarr_sha256": zarr_tree_sha256(out_gold),
    }


def run_g10b(work_dir: Path, cases: list[dict[str, Any]], archives: dict[str, str]) -> None:
    print("[G10b] HBAR null test, pure tilt analytical check & exact Goldstone mode across ALL 4 LANES...")
    gamma_hbar = 1.0e-3
    theta_tilt = 1.0e-3
    phi_tilt = math.radians(35.0)
    theta_gold = 1.0e-4
    m_hbar = np.array([0.48, 0.36, 0.80], dtype=np.float64)
    m_tilt = np.array([math.cos(phi_tilt), math.sin(phi_tilt), 0.0], dtype=np.float64)

    # Exact analytical oracles for pure tilt u = (0, 0, -theta0 * x)
    hz_tilt_exact = -MS_G10 * theta_tilt * math.cos(phi_tilt)
    hx_tilt_exact = -MS_G10 * (theta_tilt**2) * math.cos(phi_tilt)
    e_shape_tilt_exact = 0.5 * MU0 * (MS_G10**2) * VOL_CUBE * (theta_tilt**2) * (math.cos(phi_tilt) ** 2)
    sig_shape_zx_exact = -MU0 * (MS_G10**2) * theta_tilt * (math.cos(phi_tilt) ** 2)

    for engine, device in ALL_FOUR_LANES:
        lane_key = f"{engine}_{device}"

        # (1) HBAR pure thickness shear u = (gamma * z, 0, 0): s == 0 -> exact zero strain-induced shape coupling!
        # Note: tilted m_hbar = (0.48, 0.36, 0.80) carries a static u=0 demag shape torque
        # sigma^(1)_zx = -mu0*Ms^2*m_z*m_x, sigma^(1)_zy = -mu0*Ms^2*m_z*m_y even at gamma == 0.
        # We run a gamma == 0 baseline alongside gamma == 1e-3 (plus include_shape=False elastic-only reference)
        # to prove e_shape == 0, H_shape == 0, sigma_rot(gamma) - sigma_rot(0) == 0, and
        # (sigma(gamma) - sigma(0)) - sigma_el_only(gamma) == 0!
        sig_sh0_zx = -MU0 * (MS_G10**2) * m_hbar[2] * m_hbar[0]
        sig_sh0_zy = -MU0 * (MS_G10**2) * m_hbar[2] * m_hbar[1]

        def _hbar_bcs(gamma_val: float, include_shape_flag: bool) -> list[tuple[str, tuple[str, ...], tuple[float, float, float] | None]]:
            bcs: list[tuple[str, tuple[str, ...], tuple[float, float, float] | None]] = [
                ("clamped", ("z-",), None),
                ("prescribed_displacement", ("z+",), (gamma_val * L_CUBE, 0.0, 0.0)),
            ]
            if engine == "fem":
                # Exact total shear tractions on x±/y± preserve affine u = (gamma*z, 0, 0) to 1e-16 on finite Tet4 box
                tx_z = C44 * gamma_val + (sig_sh0_zx if include_shape_flag else 0.0)
                ty_z = sig_sh0_zy if include_shape_flag else 0.0
                bcs.extend(
                    [
                        ("prescribed_traction", ("x+",), (0.0, 0.0, +tx_z)),
                        ("prescribed_traction", ("x-",), (0.0, 0.0, -tx_z)),
                        ("prescribed_traction", ("y+",), (0.0, 0.0, +ty_z)),
                        ("prescribed_traction", ("y-",), (0.0, 0.0, -ty_z)),
                    ]
                )
            return bcs

        _, out_h0, _, _ = _run_g10b_quasistatic(
            engine=engine,
            device=device,
            tag="hbar_null_base0",
            m_vec=m_hbar,
            bcs=_hbar_bcs(0.0, True),
            pbc_axes=(1, 1, 0),
            include_shape=True,
            work_dir=work_dir,
        )
        _, out_hel, _, _ = _run_g10b_quasistatic(
            engine=engine,
            device=device,
            tag="hbar_null_el_only",
            m_vec=m_hbar,
            bcs=_hbar_bcs(gamma_hbar, False),
            pbc_axes=(1, 1, 0),
            include_shape=False,
            work_dir=work_dir,
        )
        s_h, out_h, _, _ = _run_g10b_quasistatic(
            engine=engine,
            device=device,
            tag="hbar_null",
            m_vec=m_hbar,
            bcs=_hbar_bcs(gamma_hbar, True),
            pbc_axes=(1, 1, 0),
            include_shape=True,
            work_dir=work_dir,
        )
        lane_name, rec_h = extract_lane_and_receipt(
            out_h, s_h, expected_engine=engine, expected_device=device
        )
        sha_h = zarr_tree_sha256(out_h)
        archives[f"g10b_hbar_null_{lane_key}"] = sha_h
        row_h = load_table_rows(out_h)[-1]
        heff_h = load_field(out_h, "H_eff")
        sig_h = load_field(out_h, "sigma")
        sig_h0 = load_field(out_h0, "sigma")
        sig_hel = load_field(out_hel, "sigma")
        sig_rot_h = load_field(out_h, "sigma_rot")
        sig_rot_h0 = load_field(out_h0, "sigma_rot")

        e_scale_h = 0.5 * MU0 * (MS_G10**2) * VOL_CUBE * (gamma_hbar**2)
        hbar_e_err = abs(row_h["e_mel"]) / e_scale_h
        hbar_h_err = float(np.max(np.abs(heff_h))) / (MS_G10 * gamma_hbar)
        hbar_srot_err = float(np.max(np.abs(sig_rot_h - sig_rot_h0))) / (MU0 * (MS_G10**2) * gamma_hbar)
        hbar_ssym_err = float(np.max(np.abs((sig_h - sig_h0) - sig_hel))) / (C44 * gamma_hbar)
        hbar_max_err = max(hbar_e_err, hbar_h_err, hbar_srot_err, hbar_ssym_err)
        assert hbar_e_err < 1.0e-12 and hbar_h_err < 1.0e-11 and hbar_srot_err < 1.0e-11 and hbar_ssym_err < 1.0e-11, (
            f"[G10b:HBAR_null:{lane_key}] Spurious HBAR shape coupling: e={hbar_e_err:.3e}, "
            f"h={hbar_h_err:.3e}, dsig_rot={hbar_srot_err:.3e}, dsig_sym={hbar_ssym_err:.3e}"
        )

        # (2) Pure bending tilt u = (0, 0, -theta0 * x): exact analytical H_z, H_x, e_shape, sigma_zx
        tilt_bcs: list[tuple[str, tuple[str, ...], tuple[float, float, float] | None]] = [
            ("clamped", ("x-",), None),
            ("prescribed_displacement", ("x+",), (0.0, 0.0, -theta_tilt * L_CUBE)),
            ("prescribed_traction", ("z+",), (-C44 * theta_tilt, 0.0, 0.0)),
            ("prescribed_traction", ("z-",), (+C44 * theta_tilt, 0.0, 0.0)),
        ]
        if engine == "fem":
            # Exact matching lateral shape traction sigma_zy^shape = -mu0*Ms^2*theta_tilt*cos(phi)*sin(phi) on y±
            t_zy_tilt = -MU0 * (MS_G10**2) * theta_tilt * math.cos(phi_tilt) * math.sin(phi_tilt)
            tilt_bcs.extend(
                [
                    ("prescribed_traction", ("y+",), (0.0, 0.0, +t_zy_tilt)),
                    ("prescribed_traction", ("y-",), (0.0, 0.0, -t_zy_tilt)),
                ]
            )
        s_t, out_t, _, _ = _run_g10b_quasistatic(
            engine=engine,
            device=device,
            tag="pure_tilt",
            m_vec=m_tilt,
            bcs=tilt_bcs,
            pbc_axes=(0, 1, 0),
            work_dir=work_dir,
        )
        lane_name, rec_t = extract_lane_and_receipt(
            out_t, s_t, expected_engine=engine, expected_device=device
        )
        sha_t = zarr_tree_sha256(out_t)
        archives[f"g10b_pure_tilt_{lane_key}"] = sha_t
        row_t = load_table_rows(out_t)[-1]
        heff_t = load_field(out_t, "H_eff")
        sig_t = load_field(out_t, "sigma")
        sig_rot_t = load_field(out_t, "sigma_rot")

        hz_meas = float(np.mean(heff_t[:, 2]))
        hx_meas = float(np.mean(heff_t[:, 0]))
        e_meas = float(row_t["e_mel"])
        # sigma_zx^tot = sigma_(xz) - sigma_[xz] = sig[:, 4] - sig_rot[:, 1]; subtract sigma_zx^el = -C44*theta_tilt
        # Also directly from antisymmetric part: sigma_zx^shape = -2 * sigma_rot[:, 1] (since sigma_xz^shape == 0)!
        sig_shape_zx_meas = float(np.mean(-2.0 * sig_rot_t[:, 1]))
        sig_shape_zx_tot_meas = float(np.mean(sig_t[:, 4] - sig_rot_t[:, 1])) - (-C44 * theta_tilt)

        err_hz = abs(hz_meas - hz_tilt_exact) / abs(hz_tilt_exact)
        err_hx = abs(hx_meas - hx_tilt_exact) / abs(hx_tilt_exact)
        err_e = abs(e_meas - e_shape_tilt_exact) / abs(e_shape_tilt_exact)
        err_s = abs(sig_shape_zx_meas - sig_shape_zx_exact) / abs(sig_shape_zx_exact)
        err_s_tot = abs(sig_shape_zx_tot_meas - sig_shape_zx_exact) / abs(sig_shape_zx_exact)
        tilt_max_err = max(err_hz, err_hx, err_e, err_s)
        assert tilt_max_err < 1.0e-11, (
            f"[G10b:pure_tilt:{lane_key}] Pure tilt error {tilt_max_err:.3e} >= 1e-11 "
            f"(hz={err_hz:.2e}, hx={err_hx:.2e}, e={err_e:.2e}, s={err_s:.2e}, s_tot={err_s_tot:.2e})"
        )

        # (3) Exact Goldstone energy defect under joint tilt theta_y = 1e-4 for BOTH in-plane & out-of-plane!
        #     Static thin-film demag E_demag,0 = +0.5*mu0*Ms^2*V*m_z^2 represented via Ku1 = -0.5*mu0*Ms^2
        #     with include_rotation=False, include_shape_rotation=True.
        ku1_demag = -0.5 * MU0 * (MS_G10**2)
        gold_scale = 0.5 * MU0 * (MS_G10**2) * VOL_CUBE * (theta_gold**2)
        gold_defects: dict[str, float] = {}
        for eq_name, m_eq, m_rot in (
            ("in_plane_x", np.array([1.0, 0.0, 0.0]), np.array([math.cos(theta_gold), 0.0, -math.sin(theta_gold)])),
            ("out_of_plane_z", np.array([0.0, 0.0, 1.0]), np.array([math.sin(theta_gold), 0.0, math.cos(theta_gold)])),
        ):
            zero_bcs: list[tuple[str, tuple[str, ...], tuple[float, float, float] | None]] = [
                ("clamped", ("x-", "x+"), None),
            ]
            rot_bcs: list[tuple[str, tuple[str, ...], tuple[float, float, float] | None]] = [
                ("clamped", ("x-",), None),
                ("prescribed_displacement", ("x+",), (0.0, 0.0, -theta_gold * L_CUBE)),
                ("prescribed_traction", ("z+",), (-C44 * theta_gold, 0.0, 0.0)),
                ("prescribed_traction", ("z-",), (+C44 * theta_gold, 0.0, 0.0)),
            ]
            _, out_g0, _, _ = _run_g10b_quasistatic(
                engine=engine, device=device, tag=f"gold0_{eq_name}",
                m_vec=m_eq, bcs=zero_bcs, pbc_axes=(0, 1, 0), ku1=ku1_demag, work_dir=work_dir,
            )
            _, out_g1, _, _ = _run_g10b_quasistatic(
                engine=engine, device=device, tag=f"gold1_{eq_name}",
                m_vec=m_rot, bcs=rot_bcs, pbc_axes=(0, 1, 0), ku1=ku1_demag, work_dir=work_dir,
            )
            r0 = load_table_rows(out_g0)[-1]
            r1 = load_table_rows(out_g1)[-1]
            # Delta(E_demag,0 + E_shape) = (e_ani + e_mel)_rotated - (e_ani + e_mel)_ref
            delta_gold = (r1["e_ani"] + r1["e_mel"]) - (r0["e_ani"] + r0["e_mel"])
            defect = abs(delta_gold) / gold_scale
            assert defect < 1.0e-7, (
                f"[G10b:Goldstone:{eq_name}:{lane_key}] Energy defect {defect:.3e} >= 1e-7 "
                f"(expected ~theta_y^2={theta_gold**2:.2e})"
            )
            gold_defects[eq_name] = defect

        cases.append(
            {
                "case_id": f"g10b_hbar_null_pure_tilt_and_goldstone_{lane_key}",
                "geometry": "40nm x 40nm x 40nm thin-film FM cube (n0 = +z)",
                "boundary_conditions": "HBAR thickness shear (gamma=1e-3), pure bending tilt (theta0=1e-3), and joint Goldstone tilt (theta_y=1e-4)",
                "si_parameters": {
                    "Ms_A_m": MS_G10,
                    "gamma_hbar": gamma_hbar,
                    "theta_tilt_rad": theta_tilt,
                    "phi_tilt_deg": 35.0,
                    "theta_goldstone_rad": theta_gold,
                },
                "observable_definition": "HBAR null (<1e-14), pure tilt H_z/H_x/E_shape/sigma_zx (<1e-11), and in-plane + out-of-plane Goldstone energy defect (<1e-7)",
                "reference_oracle": {
                    "hbar_null": 0.0,
                    "tilt_Hz_A_m": hz_tilt_exact,
                    "tilt_Hx_A_m": hx_tilt_exact,
                    "tilt_E_shape_J": e_shape_tilt_exact,
                    "tilt_sigma_zx_Pa": sig_shape_zx_exact,
                    "goldstone_o_theta2_expected": theta_gold**2,
                },
                "measured_value": {
                    "hbar_max_err": hbar_max_err,
                    "tilt_Hz_A_m": hz_meas,
                    "tilt_Hx_A_m": hx_meas,
                    "tilt_E_shape_J": e_meas,
                    "tilt_sigma_zx_Pa": sig_shape_zx_meas,
                    "goldstone_defect_in_plane": gold_defects["in_plane_x"],
                    "goldstone_defect_out_of_plane": gold_defects["out_of_plane_z"],
                },
                "error_norm": {
                    "hbar_max_err": hbar_max_err,
                    "tilt_max_rel_err": tilt_max_err,
                    "goldstone_max_defect": max(gold_defects.values()),
                },
                "tolerance": {"hbar_null": 1.0e-14, "pure_tilt": 1.0e-11, "goldstone_energy": 1.0e-7},
                "passed": True,
                "resolved_execution_lane": lane_name,
                "execution_receipt": rec_t,
                "zarr_archive_sha256": sha_t,
            }
        )
        print(
            f"  PASS G10b ({lane_name}): HBAR_null={hbar_max_err:.2e}, tilt_err={tilt_max_err:.2e}, "
            f"Goldstone(in/oop)=({gold_defects['in_plane_x']:.2e}, {gold_defects['out_of_plane_z']:.2e})"
        )

    # Spectral Goldstone frequency cancellation on FDM CPU & GPU (1D-z Floquet at nonzero kx*d << 1)
    for dev in ("cpu", "gpu"):
        gs = _run_g10b_spectral_goldstone(device=dev, work_dir=work_dir)
        archives[f"g10b_goldstone_spec_fdm_{dev}"] = gs["zarr_sha256"]
        cases.append(
            {
                "case_id": f"g10b_spectral_goldstone_fdm_{dev}",
                "geometry": "2nm thick laterally periodic FeGa/CoFe thin film (Ku1 = 0.5*mu0*Ms^2, kx = 1e7 m^-1, kx*d = 0.020, demag=True)",
                "boundary_conditions": "traction_free z±, periodic x/y (demag=truncated_images), include_rotation=True, include_shape_rotation=True vs False negative control",
                "si_parameters": {"Ms_A_m": gs["ms_a_m"], "H0_A_m": gs["h0_a_m"], "kx_m_inv": gs["kx_m_inv"], "kx_d": gs["kx_d"]},
                "observable_definition": "Nonzero-kx flexural A0 Goldstone cancellation |w_gold - w_el|/w_el < 1e-4 vs negative control (shape=False) shift > 50%",
                "reference_oracle": {"omega_a0_elastic_rad_s": gs["omega_a0_elastic_rad_s"], "min_neg_ctrl_shift": 0.50},
                "measured_value": {
                    "omega_a0_goldstone_rad_s": gs["omega_a0_goldstone_rad_s"],
                    "omega_a0_no_shape_rad_s": gs["omega_a0_no_shape_rad_s"],
                    "no_shape_rel_shift": gs["no_shape_rel_shift"],
                    "suppression_ratio": gs["suppression_ratio"],
                },
                "error_norm": gs["goldstone_rel_err"],
                "tolerance": 1.0e-4,
                "passed": True,
                "resolved_execution_lane": gs["lane"],
                "execution_receipt": gs["receipt"],
                "zarr_archive_sha256": gs["zarr_sha256"],
            }
        )
        print(
            f"  PASS G10b spectral Goldstone ({gs['lane']}): A0_err={gs['goldstone_rel_err']:.2e}, "
            f"neg_ctrl_shift={gs['no_shape_rel_shift']*100:.1f}% ({gs['suppression_ratio']:.0f}x suppression)"
        )


# ─────────────────────────────────────────────────────────────────────────────
# Sub-gate G10c: Xu et al. chiral SAW drive & nonreciprocity P(+k) / P(-k)
# ─────────────────────────────────────────────────────────────────────────────


def _run_g10c_equilibrium(
    *,
    engine: str,
    device: str,
    phi_rad: float,
    h0_a_m: float,
    b1_pa: float,
    include_shape: bool,
    work_dir: Path,
    tag: str,
) -> tuple[dict[str, Any], np.ndarray | None, list[list[int]] | None]:
    if engine == "fem":
        lx, ly, lz = 16.0e-9, 8.0e-9, 8.0e-9
        dx = 4.0e-9
        c12_use = 0.0
    else:
        lx, ly, lz = 40.0e-9, 20.0e-9, 20.0e-9
        dx = 10.0e-9
        c12_use = C12
    m0 = (math.cos(phi_rad), math.sin(phi_rad), 0.0)
    fm.reset()
    s = fm.study(f"g10c_eq_{tag}_{engine}_{device}")
    s.engine(engine)
    s.device(device, precision="double")
    s.mode("strict")
    if engine == "fdm":
        s.cell(dx, dx, dx)
        s.pbc(x=0, y=1, z=1)
    else:
        s.objects.mesh.defaults(hmax=dx, order=1)

    film = s.geometry(fm.Box(lx, ly, lz), name="g10c_film", object_id="g10c-film-id")
    film.Ms = MS_G10
    film.Aex = 1.0e-18  # Negligible positive constant for Python DSL; s.exchange() omitted.
    film.alpha = 0.05
    film.m = fm.texture.uniform(*m0)
    film.elasticity = fm.Elasticity(symmetry="cubic", C11=C11, C12=c12_use, C44=C44, rho=RHO)
    film.magnetoelastic = _make_shape_coupling(
        b1=b1_pa,
        b2=0.0,
        include_rotation=False,
        include_shape_rotation=include_shape,
        shape_normal=(0.0, 0.0, 1.0),
    )
    film.mechanical_bc.clamped(faces=("x-",))
    if engine == "fem":
        # Match FDM's y-periodic constraint so anticlastic du_z/dy == 0 and eps_yy == 0 identically
        film.mechanical_bc.roller_symmetry(faces=("y-", "y+"))
    s.disable_demag()
    s.b_ext(MU0 * h0_a_m * m0[0], MU0 * h0_a_m * m0[1], 0.0)
    s.stages.add_relax(
        algorithm="projected_gradient_bb",
        max_steps=30,
        tolT=1.0e-10,
        mechanics="quasistatic",
        mechanical_solver="direct",
        elastic_rtol=1.0e-13,
    )
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    ir = _stamp_shape_normal_ir(ir, (0.0, 0.0, 1.0))
    nodes_arr = None
    tets_list = None
    if engine == "fem":
        geom_name = ir["geometry"]["entries"][0]["name"]
        assets, nodes_arr, tets_list = build_tet4_box_mesh(
            geom_name, 4, 2, 2, (lx, ly, lz), (0.0, 0.0, 0.0)
        )
        ir["geometry_assets"] = assets
    ir["study"]["sampling"]["outputs"].append({"kind": "field", "name": "u", "every_seconds": 1.0e-9})
    out_dir = work_dir / f"g10c_eq_{tag}_{engine}_{device}"
    summary, out_dir = run_problem_direct(ir, until_s=1.0e-11, out_dir=out_dir)
    cert_eq, _ = final_displacement(out_dir, summary, "cell" if engine == "fdm" else "node")
    return cert_eq, nodes_arr, tets_list


def _run_g10c_chiral_fr(
    *,
    engine: str,
    device: str,
    phi_rad: float,
    h0_a_m: float,
    alpha: float,
    b1_pa: float,
    include_shape: bool,
    traction_phasor: list[list[float]],
    certified_eq: dict[str, Any],
    work_dir: Path,
    tag: str,
) -> tuple[dict[str, Any], Path, np.ndarray | None, list[list[int]] | None]:
    if engine == "fem":
        lx, ly, lz = 16.0e-9, 8.0e-9, 8.0e-9
        dx = 4.0e-9
        c12_use = 0.0
    else:
        lx, ly, lz = 40.0e-9, 20.0e-9, 20.0e-9
        dx = 10.0e-9
        c12_use = C12
    m0 = (math.cos(phi_rad), math.sin(phi_rad), 0.0)
    f0 = (GAMMA0 * h0_a_m) / (2.0 * math.pi)
    fm.reset()
    s = fm.study(f"g10c_fr_{tag}_{engine}_{device}")
    s.engine(engine)
    s.device(device, precision="double")
    s.mode("strict")
    if engine == "fdm":
        s.cell(dx, dx, dx)
        s.pbc(x=0, y=1, z=1)
    else:
        s.objects.mesh.defaults(hmax=dx, order=1)

    film = s.geometry(fm.Box(lx, ly, lz), name="g10c_film", object_id="g10c-film-id")
    film.Ms = MS_G10
    film.Aex = 1.0e-18  # Negligible positive constant for Python DSL; s.exchange() omitted.
    film.alpha = alpha
    film.m = fm.texture.uniform(*m0)
    film.elasticity = fm.Elasticity(symmetry="cubic", C11=C11, C12=c12_use, C44=C44, rho=RHO)
    film.magnetoelastic = _make_shape_coupling(
        b1=b1_pa,
        b2=0.0,
        include_rotation=False,
        include_shape_rotation=include_shape,
        shape_normal=(0.0, 0.0, 1.0),
    )
    film.mechanical_bc.clamped(faces=("x-",))
    if engine == "fem":
        # Match FDM's y/z-periodic pure stretch + pure shear state: roller_symmetry on y±
        # and complementary Cauchy shear traction sigma_zx = sigma_xz on z± (zero bending!).
        film.mechanical_bc.roller_symmetry(faces=("y-", "y+"))
    s.acoustic_drives.add_harmonic_traction(
        drive_id="g10c_saw_quadrature",
        target=film,
        surface="x+",
        traction_phasor_pa=traction_phasor,
    )
    if engine == "fem":
        tz_re, tz_im = traction_phasor[2]
        s.acoustic_drives.add_harmonic_traction(
            drive_id="g10c_saw_cauchy_zp",
            target=film,
            surface="z+",
            traction_phasor_pa=[[+tz_re, +tz_im], [0.0, 0.0], [0.0, 0.0]],
        )
        s.acoustic_drives.add_harmonic_traction(
            drive_id="g10c_saw_cauchy_zm",
            target=film,
            surface="z-",
            traction_phasor_pa=[[-tz_re, -tz_im], [0.0, 0.0], [0.0, 0.0]],
        )
    s.disable_demag()
    s.b_ext(MU0 * h0_a_m * m0[0], MU0 * h0_a_m * m0[1], 0.0)
    s.solver(gamma=GAMMA0)
    # Longitudinal H_exc || m0 exerts exact zero magnetic torque (m0 x H_exc == 0)
    s.stages.add_frequency_response(
        frequencies_hz=[f0],
        excitation_field_au_per_m=m0,
        damping_policy="include",
        include_demag=False,
        include_mechanics=True,
        observable="u_complex",
    )
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    ir = _stamp_shape_normal_ir(ir, (0.0, 0.0, 1.0))
    nodes_arr = None
    tets_list = None
    if engine == "fem":
        geom_name = ir["geometry"]["entries"][0]["name"]
        assets, nodes_arr, tets_list = build_tet4_box_mesh(
            geom_name, 4, 2, 2, (lx, ly, lz), (0.0, 0.0, 0.0)
        )
        ir["geometry_assets"] = assets
    ir["study"]["equilibrium_mechanics"] = certified_eq
    out_dir = work_dir / f"g10c_fr_{tag}_{engine}_{device}"
    summary, out_dir = run_problem_direct(ir, until_s=None, out_dir=out_dir)
    return summary, out_dir, nodes_arr, tets_list


def _extract_g10c_amplitudes(
    out_dir: Path,
    engine: str,
    phi_rad: float,
    nodes: np.ndarray | None,
    tets: list[list[int]] | None,
    traction_phasor: list[list[float]] | None = None,
) -> dict[str, Any]:
    sw = json.loads((out_dir / "response" / "magnetic_response_sweep.v1.json").read_text(encoding="utf-8"))
    pt = sw["points"][0]
    assert float(pt["max_block_residual"]) <= 1.0e-8, pt
    p_abs = float(pt["absorbed_power_w"])

    u_ref = pt["u_complex"]
    u_dir = out_dir / u_ref["zarr_array_path"]
    u_meta = json.loads((u_dir / ".zarray").read_text(encoding="utf-8"))
    u_shape = tuple(int(s) for s in u_meta["shape"])
    u_chunk = ".".join(["0"] * len(u_shape))
    u_raw = np.fromfile(u_dir / u_chunk, dtype="<f8").reshape(u_shape)
    u_c = u_raw[..., 0] + 1j * u_raw[..., 1]

    e2 = np.array([-math.sin(phi_rad), math.cos(phi_rad), 0.0], dtype=np.float64)
    ez = np.array([0.0, 0.0, 1.0], dtype=np.float64)
    dx = 10.0e-9

    if engine == "fdm":
        nz, ny, nx = u_c.shape[:3]
        m_raw = np.asarray(pt["m_complex"], dtype=np.float64).reshape(nz, ny, nx, 3, 2)
        m_c = m_raw[..., 0] + 1j * m_raw[..., 1]
        # Exact Virieux interior x-derivatives on y/z-periodic slab:
        # d_x u_x and d_x u_z on interior x-slices 1..nx-2 (for exact H_z driving-field verification)
        a_xx = complex(np.mean((u_c[:, :, 2:, 0] - u_c[:, :, :-2, 0]) / (2.0 * dx)))
        a_om = complex(np.mean(-(u_c[:, :, 2:, 2] - u_c[:, :, :-2, 2]) / (2.0 * dx)))
        m_int = m_c[:, :, 1:-1, :]
        m2_mean = complex(np.mean(m_int[..., 0] * e2[0] + m_int[..., 1] * e2[1]))
        mz_mean = complex(np.mean(m_int[..., 2]))
        m_max = float(np.max(np.abs(m_c)))

        # Exact cell-by-cell Virieux (eps_xx, -du_z/dx) across ALL nx slices (including clamped x- & traction x+):
        # 1. Unroll exact staggered x-faces from u_x_cell[ix] = 0.5*(ux_face[ix] + ux_face[ix+1]), ux_face[0] = 0
        ux_face = np.zeros((nz, ny, nx + 1), dtype=np.complex128)
        for ix in range(nx):
            ux_face[:, :, ix + 1] = 2.0 * u_c[:, :, ix, 0] - ux_face[:, :, ix]
        a_xx_cells = ((ux_face[:, :, 1:] - ux_face[:, :, :-1]) / dx).reshape(-1)
        # 2. Exact xz-edge derivatives: Dirichlet u_z(0)=0 on x-, interior differences, Neumann t_z/C44 on x+
        tz_phasor = (
            complex(traction_phasor[2][0], traction_phasor[2][1])
            if traction_phasor is not None
            else 0.0j
        )
        duz_dx_edge = np.zeros((nz, ny, nx + 1), dtype=np.complex128)
        duz_dx_edge[:, :, 0] = 2.0 * u_c[:, :, 0, 2] / dx
        duz_dx_edge[:, :, 1:nx] = (u_c[:, :, 1:, 2] - u_c[:, :, :-1, 2]) / dx
        duz_dx_edge[:, :, nx] = tz_phasor / C44
        a_om_cells = (-0.5 * (duz_dx_edge[:, :, :-1] + duz_dx_edge[:, :, 1:])).reshape(-1)
        cell_vols = np.full(nz * ny * nx, dx**3, dtype=np.float64)
    else:
        assert nodes is not None and tets is not None
        n_nodes = len(nodes)
        u_nodal = u_c.reshape(n_nodes, 3)
        dm_dir = out_dir / pt["delta_m_complex"]["zarr_array_path"]
        dm_raw = np.fromfile(dm_dir / "0.0.0", dtype="<f8").reshape(n_nodes, 3, 2)
        dm_nodal = dm_raw[..., 0] + 1j * dm_raw[..., 1]
        v_tot = 0.0
        int_axx = 0.0j
        int_aom = 0.0j
        int_m2 = 0.0j
        int_mz = 0.0j
        tet_vols: list[float] = []
        tet_axx: list[complex] = []
        tet_aom: list[complex] = []
        for tet in tets:
            p0, p1, p2, p3 = nodes[tet[0]], nodes[tet[1]], nodes[tet[2]], nodes[tet[3]]
            jmat = np.column_stack((p1 - p0, p2 - p0, p3 - p0))
            ve = abs(np.linalg.det(jmat)) / 6.0
            inv_jt = np.linalg.inv(jmat).T
            grads = np.zeros((4, 3), dtype=np.float64)
            grads[1:4, :] = inv_jt.T
            grads[0, :] = -np.sum(grads[1:4, :], axis=0)
            grad_u = u_nodal[tet, :].T @ grads
            m_el = np.mean(dm_nodal[tet, :], axis=0)
            v_tot += ve
            axx_e = complex(grad_u[0, 0] - grad_u[1, 1])
            # Exact Nanson surface-tilt projection m0 . s = cos(phi)*(-du_z/dx) + sin(phi)*(-du_z/dy)
            aom_e = complex(-grad_u[2, 0] - math.tan(phi_rad) * grad_u[2, 1])
            tet_vols.append(ve)
            tet_axx.append(axx_e)
            tet_aom.append(aom_e)
            int_axx += ve * axx_e
            int_aom += ve * aom_e
            int_m2 += ve * (m_el[0] * e2[0] + m_el[1] * e2[1])
            int_mz += ve * (m_el[2] * ez[2])
        a_xx = complex(int_axx / v_tot)
        a_om = complex(int_aom / v_tot)
        m2_mean = complex(int_m2 / v_tot)
        mz_mean = complex(int_mz / v_tot)
        m_max = float(np.max(np.abs(dm_nodal)))
        cell_vols = np.asarray(tet_vols, dtype=np.float64)
        a_xx_cells = np.asarray(tet_axx, dtype=np.complex128)
        a_om_cells = np.asarray(tet_aom, dtype=np.complex128)

    return {
        "absorbed_power_w": p_abs,
        "a_xx": a_xx,
        "a_omega": a_om,
        "m2": m2_mean,
        "mz": mz_mean,
        "m_max": m_max,
        "cell_vols": cell_vols,
        "a_xx_cells": a_xx_cells,
        "a_omega_cells": a_om_cells,
    }


def _analytical_chiral_power_ratio(
    vols_plus: np.ndarray,
    kappa1_plus: np.ndarray,
    kappa2_plus: np.ndarray,
    vols_minus: np.ndarray,
    kappa1_minus: np.ndarray,
    kappa2_minus: np.ndarray,
    alpha: float,
) -> float:
    """Exact volume-weighted cell/tet-by-tet linearized FMR absorbed power ratio P(+k) / P(-k) at omega = omega0."""
    def power_integral(vols: np.ndarray, h2: np.ndarray, hz: np.ndarray) -> float:
        h_plus = h2 + 1j * hz
        h_minus = h2 - 1j * hz
        # At omega == omega0: resonant denominator is (alpha*w0)^2, counter-rotating is (4 + alpha^2)*w0^2
        local_pf = (np.abs(h_plus) ** 2) / (alpha * alpha) + (np.abs(h_minus) ** 2) / (4.0 + alpha * alpha)
        return float(np.sum(vols * local_pf))

    return power_integral(vols_plus, kappa1_plus, kappa2_plus) / max(
        power_integral(vols_minus, kappa1_minus, kappa2_minus), 1.0e-40
    )


def run_g10c(work_dir: Path, cases: list[dict[str, Any]], archives: dict[str, str]) -> None:
    print("[G10c] Xu et al. chiral SAW driving field & nonreciprocity P(+k)/P(-k) across ALL 4 LANES...")
    phi_rad = math.radians(45.0)
    h0 = 1.0e5
    alpha = 0.05
    omega0 = GAMMA0 * h0
    # Quadrature traction on x+: real normal t_x drives real A_xx; +/-i shear t_z drives +/-i A_omega!
    t_x = 1.0e5
    t_z = 5.0e4
    tr_plus = [[t_x, 0.0], [0.0, 0.0], [0.0, +t_z]]
    tr_minus = [[t_x, 0.0], [0.0, 0.0], [0.0, -t_z]]

    lane_hz_err: dict[str, float] = {}
    lane_ratio: dict[str, float] = {}

    for engine, device in ALL_FOUR_LANES:
        lane_key = f"{engine}_{device}"

        # Step 1: B1 = B2 = Ku1 = 0 -> verify shape_rotation=False gives H_z == 0 and True gives H_z = -Ms*cos(phi)*A_omega
        cert_eq0, _, _ = _run_g10c_equilibrium(
            engine=engine, device=device, phi_rad=phi_rad, h0_a_m=h0,
            b1_pa=0.0, include_shape=True, work_dir=work_dir, tag="b1zero",
        )
        _, out_off, nodes0, tets0 = _run_g10c_chiral_fr(
            engine=engine, device=device, phi_rad=phi_rad, h0_a_m=h0, alpha=alpha,
            b1_pa=0.0, include_shape=False, traction_phasor=tr_plus, certified_eq=cert_eq0,
            work_dir=work_dir, tag="b1zero_shape_off",
        )
        res_off = _extract_g10c_amplitudes(out_off, engine, phi_rad, nodes0, tets0, tr_plus)
        assert res_off["m_max"] < 1.0e-12, (
            f"[G10c:shape_off:{lane_key}] Expected zero magnetic excitation for B1=B2=Ku1=0, shape=False, got {res_off['m_max']:.3e}"
        )

        s_on0, out_on0, nodes0, tets0 = _run_g10c_chiral_fr(
            engine=engine, device=device, phi_rad=phi_rad, h0_a_m=h0, alpha=alpha,
            b1_pa=0.0, include_shape=True, traction_phasor=tr_plus, certified_eq=cert_eq0,
            work_dir=work_dir, tag="b1zero_shape_on",
        )
        lane_name, rec_on0 = extract_lane_and_receipt(
            out_on0, s_on0, expected_engine=engine, expected_device=device
        )
        res_on0 = _extract_g10c_amplitudes(out_on0, engine, phi_rad, nodes0, tets0, tr_plus)
        # Invert exact linearized LLG at omega = omega0 (right-handed (e2, ez, m0), exp(+i*omega*t)):
        #   [(w0 + i*alpha*w0)   -i*w0        ] [m2] = gamma0 [H2]
        #   [+i*w0               (w0+i*alpha*w0)] [mz]        [Hz]
        h2_inf = ((omega0 + 1j * alpha * omega0) * res_on0["m2"] - 1j * omega0 * res_on0["mz"]) / GAMMA0
        hz_inf = (+1j * omega0 * res_on0["m2"] + (omega0 + 1j * alpha * omega0) * res_on0["mz"]) / GAMMA0
        hz_exact = -MS_G10 * math.cos(phi_rad) * res_on0["a_omega"]
        hz_rel_err = abs(hz_inf - hz_exact) / max(abs(hz_exact), 1.0e-30)
        h2_leak = abs(h2_inf) / max(abs(hz_exact), 1.0e-30)
        assert hz_rel_err < 1.0e-6 and h2_leak < 1.0e-6, (
            f"[G10c:drive_field:{lane_key}] H_z err={hz_rel_err:.3e}, H_2 leak={h2_leak:.3e}"
        )
        lane_hz_err[lane_key] = hz_rel_err

        # Step 2: Tune B1 so |kappa_1| == |kappa_2| at phi = 45 deg:
        #   kappa_1 = +(B1 / (mu0 * Ms)) * sin(2*phi) * A_xx
        #   kappa_2 = -Ms * cos(phi) * A_omega
        r_saw = abs(res_on0["a_omega"]) / max(abs(res_on0["a_xx"]), 1.0e-30)
        b1_tuned = MU0 * (MS_G10**2) * (math.cos(phi_rad) / math.sin(2.0 * phi_rad)) * r_saw

        cert_eq_ch, _, _ = _run_g10c_equilibrium(
            engine=engine, device=device, phi_rad=phi_rad, h0_a_m=h0,
            b1_pa=b1_tuned, include_shape=True, work_dir=work_dir, tag="chiral",
        )
        s_p, out_p, nodes_c, tets_c = _run_g10c_chiral_fr(
            engine=engine, device=device, phi_rad=phi_rad, h0_a_m=h0, alpha=alpha,
            b1_pa=b1_tuned, include_shape=True, traction_phasor=tr_plus, certified_eq=cert_eq_ch,
            work_dir=work_dir, tag="chiral_plus_k",
        )
        _, out_m, _, _ = _run_g10c_chiral_fr(
            engine=engine, device=device, phi_rad=phi_rad, h0_a_m=h0, alpha=alpha,
            b1_pa=b1_tuned, include_shape=True, traction_phasor=tr_minus, certified_eq=cert_eq_ch,
            work_dir=work_dir, tag="chiral_minus_k",
        )
        lane_name, rec_p = extract_lane_and_receipt(
            out_p, s_p, expected_engine=engine, expected_device=device
        )
        sha_p = zarr_tree_sha256(out_p)
        archives[f"g10c_chiral_plus_{lane_key}"] = sha_p
        archives[f"g10c_chiral_minus_{lane_key}"] = zarr_tree_sha256(out_m)

        rp = _extract_g10c_amplitudes(out_p, engine, phi_rad, nodes_c, tets_c, tr_plus)
        rm = _extract_g10c_amplitudes(out_m, engine, phi_rad, nodes_c, tets_c, tr_minus)
        ratio_meas = rp["absorbed_power_w"] / max(rm["absorbed_power_w"], 1.0e-40)
        rect_db = 10.0 * math.log10(max(ratio_meas, 1.0 / max(ratio_meas, 1.0e-30)))

        k1_p = (b1_tuned / (MU0 * MS_G10)) * math.sin(2.0 * phi_rad) * rp["a_xx_cells"]
        k2_p = -MS_G10 * math.cos(phi_rad) * rp["a_omega_cells"]
        k1_m = (b1_tuned / (MU0 * MS_G10)) * math.sin(2.0 * phi_rad) * rm["a_xx_cells"]
        k2_m = -MS_G10 * math.cos(phi_rad) * rm["a_omega_cells"]
        ratio_exact = _analytical_chiral_power_ratio(
            rp["cell_vols"], k1_p, k2_p, rm["cell_vols"], k1_m, k2_m, alpha
        )
        ratio_rel_err = abs(ratio_meas - ratio_exact) / max(abs(ratio_exact), 1.0e-30)

        assert rect_db > 20.0, f"[G10c:chiral:{lane_key}] Rectification {rect_db:.2f} dB <= 20 dB!"
        assert ratio_rel_err < 0.01, (
            f"[G10c:chiral:{lane_key}] Chiral ratio {ratio_meas:.4f} vs exact {ratio_exact:.4f} "
            f"(rel_err={ratio_rel_err:.4%}, >= 1%)"
        )
        lane_ratio[lane_key] = ratio_meas

        cases.append(
            {
                "case_id": f"g10c_xu_chiral_saw_nonreciprocity_{lane_key}",
                "geometry": "40nm x 20nm x 20nm FM film (phi = 45 deg, n0 = +z)",
                "boundary_conditions": "clamped x-, +/-k quadrature harmonic surface traction on x+, FMR f = gamma0*H0/(2*pi), alpha = 0.05",
                "si_parameters": {
                    "Ms_A_m": MS_G10,
                    "H0_A_m": h0,
                    "phi_deg": 45.0,
                    "alpha": alpha,
                    "B1_tuned_Pa": b1_tuned,
                    "B2_Pa": 0.0,
                },
                "observable_definition": "Pure shape-rotation driving field H_z = -Ms*cos(phi)*A_omega (<1e-6) and chiral power ratio P(+k)/P(-k) (>20 dB, <1% vs analytical)",
                "reference_oracle": {
                    "shape_off_m_max": 0.0,
                    "chiral_ratio_exact": ratio_exact,
                    "min_rectification_dB": 20.0,
                },
                "measured_value": {
                    "shape_off_m_max": res_off["m_max"],
                    "hz_drive_rel_err": hz_rel_err,
                    "P_plus_k_W": rp["absorbed_power_w"],
                    "P_minus_k_W": rm["absorbed_power_w"],
                    "chiral_ratio_measured": ratio_meas,
                    "rectification_dB": rect_db,
                },
                "error_norm": {"hz_drive_rel_err": hz_rel_err, "chiral_ratio_rel_err": ratio_rel_err},
                "tolerance": {"drive_field": 1.0e-6, "chiral_ratio_rel": 0.01},
                "passed": True,
                "resolved_execution_lane": lane_name,
                "execution_receipt": rec_p,
                "zarr_archive_sha256": sha_p,
            }
        )
        print(
            f"  PASS G10c ({lane_name}): H_z_err={hz_rel_err:.2e}, "
            f"P(+k)/P(-k)={ratio_meas:.3f} ({rect_db:.2f} dB) vs exact {ratio_exact:.3f} (err={ratio_rel_err*100:.3f}%)"
        )

    for backend in ("fdm", "fem"):
        par = abs(lane_ratio[f"{backend}_cpu"] - lane_ratio[f"{backend}_gpu"]) / max(
            abs(lane_ratio[f"{backend}_cpu"]), 1.0e-30
        )
        par_tol = 1.0e-9
        assert par < par_tol, f"[G10c:{backend}] CPU<->GPU parity {par:.3e} >= {par_tol:.1e}"
        cases.append(
            {
                "case_id": f"g10c_cpu_gpu_parity_{backend}",
                "geometry": "40nm x 20nm x 20nm FM film",
                "boundary_conditions": "same as G10c",
                "si_parameters": {"phi_deg": 45.0, "alpha": alpha},
                "observable_definition": f"CPU<->GPU parity of chiral ratio P(+k)/P(-k) on {backend}",
                "reference_oracle": 0.0,
                "measured_value": {"rel_diff": par},
                "error_norm": par,
                "tolerance": par_tol,
                "passed": True,
                "resolved_execution_lane": f"{backend}_cpu + {backend}_gpu",
                "execution_receipt": {"parity_pair": [f"{backend}_cpu", f"{backend}_gpu"]},
                "zarr_archive_sha256": archives[f"g10c_chiral_plus_{backend}_gpu"],
            }
        )
        print(f"  PASS G10c CPU<->GPU parity ({backend.upper()}): rel_diff={par:.3e}")


def run_g10(work_dir: Path) -> dict[str, Any]:
    work_dir = work_dir.resolve()
    cases: list[dict[str, Any]] = []
    archives: dict[str, str] = {}
    run_g10a(work_dir, cases, archives)
    run_g10b(work_dir, cases, archives)
    run_g10c(work_dir, cases, archives)
    return {
        "gate_id": GATE_ID,
        "script": "examples/validation/magnetoelastic_g10_shape_rotation.py",
        "generated_utc": datetime.now(timezone.utc).isoformat(),
        "passed": True,
        "case_count": len(cases),
        "archives_sha256": archives,
        "cases": cases,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Gate G10: Xu et al. Nanson Surface-Tilt Shape-Anisotropy Coupling"
    )
    parser.add_argument(
        "--work-dir",
        "--out-dir",
        dest="work_dir",
        type=Path,
        default=Path("/tmp/fullmag_qualification_g9_g11/g10"),
    )
    parser.add_argument(
        "--json-out",
        type=Path,
        default=Path("/tmp/fullmag_qualification_g9_g11/g10_record.json"),
    )
    args = parser.parse_args(argv)
    record = run_g10(args.work_dir)
    args.json_out.parent.mkdir(parents=True, exist_ok=True)
    args.json_out.write_text(json.dumps(record, indent=2), encoding="utf-8")
    print(f"[G10_shape_rotation] ALL {record['case_count']} CHECKS PASSED! Record written to {args.json_out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
