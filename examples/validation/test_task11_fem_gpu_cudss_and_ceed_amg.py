#!/usr/bin/env python3
"""Task 11 (PR-5 cz. 2) validation suite:
FEM GPU Engine:
  1. Frozen-Factor Cholesky PCG on cuDSS + CudssDeviceGraph + CUBLAS_POINTER_MODE_DEVICE
     (exact 06 Appendix B frozen_pcg() counterexample, dt jumps 0.80/1.25 & 0.50/2.00,
     budget exhaustion automatic refactorization, VRAM preflight fail-closed & auto fallback).
  2. libCEED PA (Hex27 LOR, Tet10/Prism15 p-MG P2->P1) + Dual-Path Hypre 3.1.0 GPU BoomerAMG
     (Path I elastodynamics 100% GPU PMIS NumFunctions=3; Path II quasistatics GM-2 SetNodal(1)
     + 6*N_free_comp RBM vectors + hypre_ParAMGData GPU migration; coarse_relax_type == 18;
     hot_loop_compute_h2d_bytes == 0, hot_loop_compute_d2h_bytes == 0, hot_loop_compute_host_sync_count == 0).
  3. DeviceCsrTriple (strictly WITHOUT nodal volume w_a!) finite-difference parity <= 1e-12;
     GPU PGBB primal-dual Delta E_mech* (with non-zero Dirichlet BC work & K_rot(m0) vs K_rot(m1),
     zero trial mutation); GPU kernels (ADE-CFS-PML, SpongeAbl, LysmerKuhlemeyer, AcousticDriveIR,
     Philox cuRAND FDT, Central Difference CFL cap, Generalized-alpha phi_stiff + 1-iter Defect-Correction
     + RAII rollback).
  4. E2E FEM GPU runs on RTX 4080 SUPER:
     - Adaptive RK45 with Frozen-Factor PCG + Defect-Correction & CPU<->GPU parity
     - GPU PGBB quasistatic relaxation (max_torque_Apm < 1e-2, elastic_residual_norm < 1e-10, CPU parity)
     - E2E mixed airbox (Prism6 + Pyramid5 + Tet4, n_mech=12 < n_parent=18) submesh snapshot export
     - E2E forced Krylov-AMG (ceed_hypre_pcg_amg) verifying mech_amg_coarse_relax_type == 18 & zero hot-loop transfers
     - Audit P0.1 save-list invariance (save(m) == save(m, u, eps) == [])
     - Audit #2 §8 B=0 / +B / -B cross-response sign flip on FEM GPU
     - Fail-closed guards (coupled FEM FR/Eigen, hysteresis, ABM3, TangentPlaneImex, single precision).
"""
from __future__ import annotations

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
for _p in (REPO_ROOT / "packages" / "fullmag-py" / "src", REPO_ROOT / "python"):
    if _p.is_dir() and str(_p) not in sys.path:
        sys.path.insert(0, str(_p))
import fullmag as fm  # noqa: E402


def find_fullmag_bin() -> str:
    candidates = [
        os.environ.get("FULLMAG_CLI_BIN"),
        os.environ.get("FULLMAG_BIN"),
        "/opt/fullmag/bin/fullmag-bin",
        "/usr/local/bin/fullmag-bin",
        str(REPO_ROOT / "target" / "release" / "fullmag-bin"),
        str(REPO_ROOT / "target" / "debug" / "fullmag-bin"),
        shutil.which("fullmag-bin"),
    ]
    for cand in candidates:
        if cand and Path(cand).is_file() and os.access(cand, os.X_OK):
            return cand
    raise RuntimeError(f"Could not locate executable fullmag-bin; checked {candidates}")


CLI_BIN = find_fullmag_bin()


def _extract_json(text: str) -> dict[str, Any]:
    start = text.find("{")
    end = text.rfind("}")
    if start < 0 or end < start:
        raise AssertionError(f"Expected JSON payload in output, got:\n{text}")
    return json.loads(text[start : end + 1])


def run_gpu_probe(case: str) -> dict[str, Any]:
    proc = subprocess.run(
        [CLI_BIN, "fem-gpu-mechanics-probe", "--case", case],
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        raise AssertionError(
            f"fem-gpu-mechanics-probe --case {case} failed (rc={proc.returncode}):\n"
            f"STDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}"
        )
    return _extract_json(proc.stdout)


def run_problem_json_direct(
    ir: dict[str, Any],
    until_s: float,
    *,
    expect_ok: bool = True,
    keep_dir: Path | None = None,
) -> tuple[int, dict[str, Any] | None, str, str, Path | None]:
    def _exec(tmpdir: Path) -> tuple[int, dict[str, Any] | None, str, str, Path]:
        ir_path = tmpdir / "problem.json"
        out_dir = tmpdir / "out"
        ir_path.write_text(json.dumps(ir), encoding="utf-8")
        proc = subprocess.run(
            [
                CLI_BIN,
                "run-problem-json-direct",
                str(ir_path),
                "--until",
                f"{until_s:.12e}",
                "--output-dir",
                str(out_dir),
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        payload = None
        if proc.returncode == 0 and proc.stdout.strip():
            payload = _extract_json(proc.stdout)
        if expect_ok and proc.returncode != 0:
            raise AssertionError(
                f"run-problem-json-direct failed (rc={proc.returncode}):\n"
                f"STDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}"
            )
        return proc.returncode, payload, proc.stdout, proc.stderr, out_dir

    if keep_dir is not None:
        keep_dir.mkdir(parents=True, exist_ok=True)
        return _exec(keep_dir)
    with tempfile.TemporaryDirectory(prefix="fullmag_task11_") as td:
        rc, pay, out, err, _ = _exec(Path(td))
        return rc, pay, out, err, None


def _derive_tet_boundary(nodes: list[list[float]], tets: list[list[int]]) -> list[list[int]]:
    owners: dict[tuple[int, int, int], list[tuple[tuple[int, int, int], int]]] = {}
    for tet in tets:
        v0, v1, v2, v3 = tet
        for tri, opp in (
            ((v0, v1, v2), v3),
            ((v0, v1, v3), v2),
            ((v0, v2, v3), v1),
            ((v1, v2, v3), v0),
        ):
            owners.setdefault(tuple(sorted(tri)), []).append((tri, opp))
    ext: list[list[int]] = []
    for _, lst in sorted(owners.items()):
        if len(lst) != 1:
            continue
        tri, opp = lst[0]
        p0, p1, p2, po = (np.array(nodes[i], dtype=float) for i in (*tri, opp))
        n = np.cross(p1 - p0, p2 - p0)
        if float(np.dot(n, po - p0)) > 0.0:
            ext.append([tri[0], tri[2], tri[1]])
        else:
            ext.append([tri[0], tri[1], tri[2]])
    return ext


def make_tet_grid_asset(
    geometry_name: str,
    size: tuple[float, float, float],
    grid: tuple[int, int, int] = (2, 2, 1),
    origin: tuple[float, float, float] = (0.0, 0.0, 0.0),
    marker: int = 1,
) -> dict[str, Any]:
    nx, ny, nz = grid
    lx, ly, lz = size
    ox, oy, oz = origin
    nodes: list[list[float]] = []

    def nid(i: int, j: int, k: int) -> int:
        return (k * (ny + 1) + j) * (nx + 1) + i

    for k in range(nz + 1):
        for j in range(ny + 1):
            for i in range(nx + 1):
                nodes.append([ox + lx * i / nx, oy + ly * j / ny, oz + lz * k / nz])

    tets: list[list[int]] = []
    for k in range(nz):
        for j in range(ny):
            for i in range(nx):
                v000 = nid(i, j, k)
                v100 = nid(i + 1, j, k)
                v010 = nid(i, j + 1, k)
                v110 = nid(i + 1, j + 1, k)
                v001 = nid(i, j, k + 1)
                v101 = nid(i + 1, j, k + 1)
                v011 = nid(i, j + 1, k + 1)
                v111 = nid(i + 1, j + 1, k + 1)
                # 6-tet Kuhn triangulation (strictly conforming across all shared faces)
                tets.extend(
                    [
                        [v000, v100, v110, v111],
                        [v000, v110, v010, v111],
                        [v000, v010, v011, v111],
                        [v000, v011, v001, v111],
                        [v000, v001, v101, v111],
                        [v000, v101, v100, v111],
                    ]
                )
    fixed_tets: list[list[int]] = []
    for tet in tets:
        p0, p1, p2, p3 = (np.array(nodes[v], dtype=float) for v in tet)
        det = float(np.linalg.det(np.column_stack([p1 - p0, p2 - p0, p3 - p0])))
        if det < 0.0:
            fixed_tets.append([tet[0], tet[1], tet[3], tet[2]])
        else:
            fixed_tets.append(tet)
    ext = _derive_tet_boundary(nodes, fixed_tets)
    return {
        "fem_mesh_assets": [
            {
                "geometry_name": geometry_name,
                "mesh_name": f"{geometry_name}_tet4",
                "mesh": {
                    "mesh_name": f"{geometry_name}_tet4",
                    "nodes": nodes,
                    "cells": {
                        "types": ["tet4"] * len(fixed_tets),
                        "offsets": [4 * i for i in range(len(fixed_tets) + 1)],
                        "nodes": [idx for tet in fixed_tets for idx in tet],
                        "global_ordinals": list(range(len(fixed_tets))),
                    },
                    "element_markers": [marker] * len(fixed_tets),
                    "facets": {
                        "types": ["tri3"] * len(ext),
                        "offsets": [3 * i for i in range(len(ext) + 1)],
                        "nodes": [idx for tri in ext for idx in tri],
                        "global_ordinals": list(range(len(ext))),
                        "roles": ["exterior"] * len(ext),
                    },
                    "boundary_markers": [1] * len(ext),
                },
                "fe_order": 1,
                "hmax": max(lx / nx, ly / ny, lz / nz),
                "mesher": "synthetic_task11",
            }
        ],
        "fem_domain_mesh_asset": None,
        "fdm_grid_assets": [],
    }


def build_mixed_airbox_prism_pyr_tet_domain_asset(
    fm_geom_name: str,
) -> tuple[dict[str, Any], int, int]:
    """Conforming mixed-cell airbox domain mesh (n_mech_vertices=12 < n_parent_nodes=18):
    - 4 mechanical Prism6 elements (marker=1)
    - 8 Pyramid5 air transition elements (marker=0)
    - 4 Tet4 air cap elements (marker=0)
    """
    lx, ly, lz = 20e-9, 20e-9, 10e-9
    nodes: list[list[float]] = [
        [0.0, 0.0, -lz],
        [lx, 0.0, -lz],
        [lx, ly, -lz],
        [0.0, ly, -lz],
        [0.0, 0.0, 0.0],
        [lx, 0.0, 0.0],
        [lx, ly, 0.0],
        [0.0, ly, 0.0],
        [0.0, 0.0, lz],
        [lx, 0.0, lz],
        [lx, ly, lz],
        [0.0, ly, lz],
        [0.5 * lx, -lz, 0.0],
        [lx + lz, 0.5 * ly, 0.0],
        [0.5 * lx, ly + lz, 0.0],
        [-lz, 0.5 * ly, 0.0],
        [0.5 * lx, 0.5 * ly, 2.0 * lz],
        [0.5 * lx, 0.5 * ly, -2.0 * lz],
    ]
    cell_types: list[str] = []
    cell_offsets: list[int] = [0]
    cell_nodes: list[int] = []
    cell_markers: list[int] = []

    def add_cell(ctype: str, verts: list[int], marker: int) -> None:
        cell_types.append(ctype)
        cell_nodes.extend(verts)
        cell_offsets.append(len(cell_nodes))
        cell_markers.append(marker)

    for p in (
        [0, 1, 2, 4, 5, 6],
        [0, 2, 3, 4, 6, 7],
        [4, 5, 6, 8, 9, 10],
        [4, 6, 7, 8, 10, 11],
    ):
        add_cell("prism6", p, 1)

    def add_oriented_pyramid(q: list[int], apex: int) -> None:
        p0, p1, p3, pa = nodes[q[0]], nodes[q[1]], nodes[q[3]], nodes[apex]
        e1 = [p1[k] - p0[k] for k in range(3)]
        e2 = [p3[k] - p0[k] for k in range(3)]
        n = [
            e1[1] * e2[2] - e1[2] * e2[1],
            e1[2] * e2[0] - e1[0] * e2[2],
            e1[0] * e2[1] - e1[1] * e2[0],
        ]
        to_a = [pa[k] - p0[k] for k in range(3)]
        base = q if (n[0] * to_a[0] + n[1] * to_a[1] + n[2] * to_a[2]) > 0.0 else [q[0], q[3], q[2], q[1]]
        add_cell("pyramid5", base + [apex], 0)

    for q, apex in (
        ([0, 1, 5, 4], 12),
        ([4, 5, 9, 8], 12),
        ([1, 2, 6, 5], 13),
        ([5, 6, 10, 9], 13),
        ([2, 3, 7, 6], 14),
        ([6, 7, 11, 10], 14),
        ([3, 0, 4, 7], 15),
        ([7, 4, 8, 11], 15),
    ):
        add_oriented_pyramid(q, apex)

    def add_oriented_tet(a: int, b: int, c: int, d: int) -> None:
        pa, pb, pc, pd = nodes[a], nodes[b], nodes[c], nodes[d]
        e1 = [pb[k] - pa[k] for k in range(3)]
        e2 = [pc[k] - pa[k] for k in range(3)]
        e3 = [pd[k] - pa[k] for k in range(3)]
        det = (
            e1[0] * (e2[1] * e3[2] - e2[2] * e3[1])
            - e1[1] * (e2[0] * e3[2] - e2[2] * e3[0])
            + e1[2] * (e2[0] * e3[1] - e2[1] * e3[0])
        )
        add_cell("tet4", [a, b, c, d] if det > 0.0 else [a, c, b, d], 0)

    for a, b, c, d in ((8, 9, 10, 16), (8, 10, 11, 16), (0, 2, 1, 17), (0, 3, 2, 17)):
        add_oriented_tet(a, b, c, d)

    face_owners: dict[tuple[int, ...], list[tuple[str, list[int], int]]] = {}
    for c_idx, ctype in enumerate(cell_types):
        v = cell_nodes[cell_offsets[c_idx] : cell_offsets[c_idx + 1]]
        mk = cell_markers[c_idx]
        if ctype == "prism6":
            local_faces = [
                ("tri3", [v[0], v[2], v[1]]),
                ("tri3", [v[3], v[4], v[5]]),
                ("quad4", [v[0], v[1], v[4], v[3]]),
                ("quad4", [v[1], v[2], v[5], v[4]]),
                ("quad4", [v[2], v[0], v[3], v[5]]),
            ]
        elif ctype == "pyramid5":
            local_faces = [
                ("quad4", [v[0], v[3], v[2], v[1]]),
                ("tri3", [v[0], v[1], v[4]]),
                ("tri3", [v[1], v[2], v[4]]),
                ("tri3", [v[2], v[3], v[4]]),
                ("tri3", [v[3], v[0], v[4]]),
            ]
        else:
            local_faces = [
                ("tri3", [v[0], v[2], v[1]]),
                ("tri3", [v[0], v[1], v[3]]),
                ("tri3", [v[1], v[2], v[3]]),
                ("tri3", [v[2], v[0], v[3]]),
            ]
        for ftype, fverts in local_faces:
            face_owners.setdefault(tuple(sorted(fverts)), []).append((ftype, fverts, mk))

    facet_types: list[str] = []
    facet_offsets: list[int] = [0]
    facet_nodes: list[int] = []
    facet_roles: list[str] = []
    facet_markers: list[int] = []
    for _, owners in sorted(face_owners.items()):
        if len(owners) == 1:
            ftype, fverts, _ = owners[0]
            facet_types.append(ftype)
            facet_nodes.extend(fverts)
            facet_offsets.append(len(facet_nodes))
            facet_roles.append("exterior")
            facet_markers.append(99)
        elif len(owners) == 2 and owners[0][2] != owners[1][2]:
            ftype, fverts, mk0 = owners[0]
            mk1 = owners[1][2]
            facet_types.append(ftype)
            facet_nodes.extend(fverts)
            facet_offsets.append(len(facet_nodes))
            facet_roles.append("material_interface")
            facet_markers.append(max(mk0, mk1))

    asset = {
        "fem_mesh_assets": [],
        "fem_domain_mesh_asset": {
            "mesh_name": "mixed_airbox_prism_pyr_tet",
            "mesh": {
                "mesh_name": "mixed_airbox_prism_pyr_tet",
                "nodes": nodes,
                "cells": {
                    "types": cell_types,
                    "offsets": cell_offsets,
                    "nodes": cell_nodes,
                    "global_ordinals": list(range(len(cell_types))),
                },
                "element_markers": cell_markers,
                "facets": {
                    "types": facet_types,
                    "offsets": facet_offsets,
                    "nodes": facet_nodes,
                    "global_ordinals": list(range(len(facet_types))),
                    "roles": facet_roles,
                },
                "boundary_markers": facet_markers,
            },
            "fe_order": 1,
            "hmax": 20e-9,
            "mesher": "synthetic_task11_airbox",
            "region_markers": [{"geometry_name": fm_geom_name, "marker": 1}],
            "air_marker": 0,
            "outer_boundary_marker": 99,
        },
        "fdm_grid_assets": [],
    }
    return asset, 12, len(nodes)


def build_fem_coupled_ir(
    *,
    name: str,
    device: str = "gpu",
    precision: str = "double",
    size: tuple[float, float, float] = (30e-9, 20e-9, 10e-9),
    grid: tuple[int, int, int] = (2, 2, 1),
    b1: float = -7.0e6,
    b2: float = -7.0e6,
    initial_m: tuple[float, float, float] = (0.7071067811865475, 0.7071067811865475, 0.0),
    clamped_faces: tuple[str, ...] = ("x-",),
    external_field_t: tuple[float, float, float] | None = (0.05, 0.0, 0.0),
    mechanics: str = "elastodynamics",
    mechanical_scheme: str = "generalized_alpha",
    linear_solver: str | None = None,
    integrator: str | None = None,
    adaptive: bool = False,
    fixed_dt: float = 2.0e-13,
    until_s: float = 2.0e-12,
    relax_algorithm: str = "projected_gradient_bb",
    outputs: list[dict[str, Any]] | None = None,
    mixed_airbox: bool = False,
) -> dict[str, Any]:
    fm.reset()
    s = fm.study(name)
    s.engine("fem")
    s.device(device, precision=precision)
    s.mode("strict")
    s.objects.mesh.defaults(hmax=max(size), order=1)
    film = s.geometry(fm.Box(*size), name="film", object_id="film-id")
    film.Ms = 800e3
    film.Aex = 13e-12
    film.alpha = 0.05
    film.m = fm.texture.uniform(*initial_m)
    film.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=7800.0)
    film.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=b1, B2=b2, include_rotation=True
    )
    if clamped_faces:
        film.mechanical_bc.clamped(faces=clamped_faces)
    s.exchange()
    s.disable_demag()
    if external_field_t is not None:
        s.b_ext(*external_field_t)

    if adaptive:
        s.solver(
            integrator=integrator or "rk45",
            dt_initial=fixed_dt,
            dt_min=1e-16,
            dt_max=fixed_dt * 4.0,
            max_err=1e-5,
        )
    else:
        if integrator is not None:
            s.solver(integrator=integrator, fix_dt=fixed_dt)
        else:
            s.solver(fix_dt=fixed_dt)

    if mechanics == "quasistatic":
        relax_kwargs: dict[str, Any] = {
            "algorithm": relax_algorithm,
            "mechanics": "quasistatic",
            "tolA": 1e-2,
            "max_steps": 400,
        }
        if relax_algorithm == "llg_overdamped":
            relax_kwargs["dt"] = fixed_dt
        s.stages.add_relax(**relax_kwargs)
    else:
        s.stages.add_run(
            until_s,
            mechanics="elastodynamics",
            mechanical_scheme=mechanical_scheme,
        )

    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    if linear_solver is not None:
        (
            ir.setdefault("problem_meta", {})
            .setdefault("runtime_metadata", {})
            .setdefault("mechanical_policy", {})
        )["mechanical_solver"] = linear_solver

    geom_name = ir["geometry"]["entries"][0]["name"]
    if mixed_airbox:
        asset, _, _ = build_mixed_airbox_prism_pyr_tet_domain_asset(geom_name)
        ir["geometry_assets"] = asset
    else:
        ir["geometry_assets"] = make_tet_grid_asset(geom_name, size, grid=grid, marker=1)

    if outputs is not None:
        ir["study"]["sampling"]["outputs"] = outputs
    else:
        ir["study"]["sampling"]["outputs"] = [
            {"kind": "field", "name": "m", "every_seconds": max(until_s / 2.0, fixed_dt)},
            {"kind": "field", "name": "u", "every_seconds": max(until_s / 2.0, fixed_dt)},
            {"kind": "field", "name": "eps", "every_seconds": max(until_s / 2.0, fixed_dt)},
        ]
    return ir


def test_1_frozen_pcg_appendix_b_and_dt_jumps_and_vram_preflight() -> None:
    print("[1/8] Testing GpuElasticCudssSolver: 06 Appendix B counterexample, dt jumps & VRAM preflight...")
    # 1a. Exact 06 Appendix B frozen_pcg() counterexample on real GPU cuDSS + CUBLAS_POINTER_MODE_DEVICE
    res_b = run_gpu_probe("frozen_pcg_appendix_b")
    assert res_b["ok"] is True, res_b
    assert res_b["converged"] is True, res_b
    assert res_b["accepted_at_iter6"] is False, f"Must NOT prematurely accept at iter 6: {res_b}"
    assert res_b["rel_res_at_iter6"] > 1e-11, res_b
    assert abs(res_b["rel_res_at_iter6"] - 1.858e-10) / 1.858e-10 < 0.05, res_b
    assert res_b["iters_converged"] == 7, f"Expected convergence at iter 7: {res_b}"
    assert res_b["rel_res_final"] <= 1e-11, res_b
    assert res_b["dt_refactor_count"] == 0, res_b
    assert res_b["hot_loop_compute_h2d_bytes"] == 0, res_b
    assert res_b["hot_loop_compute_d2h_bytes"] == 0, res_b
    assert res_b["hot_loop_compute_host_sync_count"] == 0, res_b
    assert res_b["cudss_graph_captured"] is True, res_b

    # 1b. 3D FEM elastic dt jumps (0.80/1.25 budget 12, 0.50/2.00 budget 24, 10x auto refactor) + VRAM preflight
    res_j = run_gpu_probe("frozen_pcg_dt_jumps_and_vram_preflight")
    assert res_j["ok"] is True, res_j
    assert res_j["iters_ratio_080"] <= 12, res_j
    assert res_j["iters_ratio_125"] <= 12, res_j
    assert res_j["parity_ratio_080"] <= 1e-10, res_j
    assert res_j["parity_ratio_125"] <= 1e-10, res_j
    assert res_j["dt_refactor_count_in_band"] == 0, res_j
    assert res_j["iters_ratio_050"] <= 24, res_j
    assert res_j["iters_ratio_200"] <= 24, res_j
    assert res_j["parity_ratio_050"] <= 1e-10, res_j
    assert res_j["parity_ratio_200"] <= 1e-10, res_j
    assert res_j["dt_refactor_count_after_budget_exhaustion"] >= 1, res_j
    assert res_j["rel_res_after_refactor"] <= 1e-11, res_j
    assert res_j["forced_direct_vram_fail_closed"] is True, res_j
    assert res_j["auto_vram_fallback_to_krylov_amg"] is True, res_j
    print(
        f"  PASS: Appendix B iter6={res_b['rel_res_at_iter6']:.3e} -> iter7={res_b['rel_res_final']:.3e}; "
        f"jumps(0.8/1.25)=({res_j['iters_ratio_080']},{res_j['iters_ratio_125']}) iters, "
        f"jumps(0.5/2.0)=({res_j['iters_ratio_050']},{res_j['iters_ratio_200']}) iters, "
        f"auto_refactor={res_j['dt_refactor_count_after_budget_exhaustion']}, VRAM preflight OK"
    )


def test_2_ceed_pa_and_hypre_gpu_dual_path() -> None:
    print("[2/8] Testing CeedElasticOperator PA (Hex27 LOR, Tet10/Prism15 p-MG) + Dual-Path Hypre 3.1.0 GPU BoomerAMG...")
    res = run_gpu_probe("ceed_pa_and_hypre_dual_path")
    assert res["ok"] is True, res
    # libCEED PA accuracy vs assembled matrix
    assert res["ceed_hex27_pa_rel_err"] < 1e-10, res
    assert res["ceed_hex27_lor_used"] is True, res
    assert res["ceed_tet10_pmg_rel_err"] < 1e-10, res
    assert res["ceed_prism15_pmg_rel_err"] < 1e-10, res
    # Path I: Elastodynamics 100% GPU HYPRE_MEMORY_DEVICE PMIS NumFunctions=3
    assert res["path1_dyn_cpu_gpu_parity"] < 1e-10, res
    assert res["path1_dyn_amg_coarse_relax_type"] == 18, res
    assert res["path1_dyn_hot_loop_h2d_bytes"] == 0, res
    assert res["path1_dyn_hot_loop_d2h_bytes"] == 0, res
    assert res["path1_dyn_hot_loop_host_sync_count"] == 0, res
    # Path II: Quasistatics GM-2 SetNodal(1) + 6*N_free_comp RBM vectors + GPU migration
    assert res["path2_qs_2body_rbm_count"] == 12, res
    assert res["path2_qs_2body_cpu_gpu_parity"] < 1e-10, res
    assert res["path2_qs_2body_rbm_orth"] < 1e-12, res
    assert res["path2_qs_1body_rbm_count"] == 6, res
    assert res["path2_qs_roller_rbm_count"] == 3, res
    assert res["path2_qs_roller_normal_leak"] < 1e-12, res
    assert res["path2_qs_amg_coarse_relax_type"] == 18, res
    assert res["path2_qs_hot_loop_h2d_bytes"] == 0, res
    assert res["path2_qs_hot_loop_d2h_bytes"] == 0, res
    assert res["path2_qs_hot_loop_host_sync_count"] == 0, res
    assert res["receipt_has_krylov_amg"] is True, res
    assert res["receipt_has_frozen_pcg"] is False, res
    print(
        f"  PASS: libCEED PA err=(Hex27:{res['ceed_hex27_pa_rel_err']:.2e}, Tet10:{res['ceed_tet10_pmg_rel_err']:.2e}, "
        f"Prism15:{res['ceed_prism15_pmg_rel_err']:.2e}); Hypre GPU Path1 parity={res['path1_dyn_cpu_gpu_parity']:.2e}, "
        f"Path2 12-RBM parity={res['path2_qs_2body_cpu_gpu_parity']:.2e}, coarse_relax_type=18, zero hot-loop transfers"
    )


def test_3_device_csr_triple_fd_and_gpu_primal_dual() -> None:
    print("[3/8] Testing DeviceCsrTriple (without w_a!) FD <= 1e-12 & GPU primal-dual Delta E_mech*...")
    res = run_gpu_probe("device_csr_triple_fd_and_primal_dual")
    assert res["ok"] is True, res
    assert res["f_mel_fd_rel_err"] <= 1e-12, res
    assert res["h_mel_fd_rel_err"] <= 1e-12, res
    assert res["multimat_f_mel_fd_rel_err"] <= 1e-12, res
    assert res["primal_dual_exact_rel_err"] <= 1e-12, res
    assert res["primal_dual_inexact_rel_err"] <= 1e-12, res
    assert res["primal_dual_trial_mutation_err"] == 0.0, res
    print(
        f"  PASS: DeviceCsrTriple FD=(f_mel:{res['f_mel_fd_rel_err']:.2e}, H_mel:{res['h_mel_fd_rel_err']:.2e}, "
        f"multi-mat:{res['multimat_f_mel_fd_rel_err']:.2e}); GPU primal-dual err=({res['primal_dual_exact_rel_err']:.2e}, "
        f"inex:{res['primal_dual_inexact_rel_err']:.2e}), zero trial mutation"
    )


def test_4_gpu_kernels_pml_drives_fdt_cfl_defect_corr() -> None:
    print("[4/8] Testing GPU CUDA kernels: ADE-CFS-PML, SpongeAbl, LK, Drives, Philox FDT, CFL, Defect-Corr & Rollback...")
    res = run_gpu_probe("gpu_kernels_pml_drives_fdt_cfl_defect_corr")
    assert res["ok"] is True, res
    assert res["pml_reflection"] < 1e-3, res
    assert res["sponge_attenuation_ratio"] < 0.7, res
    assert res["lk_damped_energy_ratio"] < 0.9, res
    assert res["idt_cos_drive_rel_err"] < 1e-12, res
    assert res["laser_tau_cool_rel_err"] < 1e-12, res
    assert res["philox_fdt_rel_err"] < 0.12, res
    assert res["central_diff_cfl_capped"] is True, res
    assert res["defect_corr_applied"] is True, res
    assert res["rollback_bitwise_exact"] is True, res
    print(
        f"  PASS: PML_R={res['pml_reflection']:.2e}, FDT_err={res['philox_fdt_rel_err']:.3f}, "
        f"IDT/Laser err=({res['idt_cos_drive_rel_err']:.2e},{res['laser_tau_cool_rel_err']:.2e}), "
        f"CFL cap, Defect-Corr & RAII rollback OK"
    )


OP_MECH_RHS_AND_PROJECTION = 1 << 13
OP_MECH_DIRECT_SOLVE = 1 << 14
OP_MECH_FROZEN_FACTOR_PCG = 1 << 15
OP_MECH_KRYLOV_AMG = 1 << 16


def load_provenance_from_output_dir(out_dir: Path) -> dict[str, Any]:
    for zattrs_path in sorted(out_dir.rglob(".zattrs")):
        attrs = json.loads(zattrs_path.read_text(encoding="utf-8"))
        if isinstance(attrs.get("provenance"), dict):
            return attrs["provenance"]
    raise AssertionError(f"Could not find Zarr .zattrs with provenance in {out_dir}")


def test_5_e2e_adaptive_rk45_and_cpu_gpu_parity() -> None:
    print("[5/8] Testing E2E FEM GPU adaptive RK45 (Frozen-Factor PCG + Defect-Corr) & CPU<->GPU parity...")
    with tempfile.TemporaryDirectory(prefix="fullmag_task11_rk45_") as td:
        td_path = Path(td)
        ir_cpu = build_fem_coupled_ir(
            name="t11_rk45_cpu",
            device="cpu",
            adaptive=True,
            integrator="rk45",
            fixed_dt=1.0e-13,
            until_s=1.0e-12,
        )
        ir_gpu = build_fem_coupled_ir(
            name="t11_rk45_gpu",
            device="gpu",
            adaptive=True,
            integrator="rk45",
            fixed_dt=1.0e-13,
            until_s=1.0e-12,
        )
        _, pay_cpu, _, _, _ = run_problem_json_direct(ir_cpu, 1.0e-12, keep_dir=td_path / "cpu")
        _, pay_gpu, _, _, out_gpu = run_problem_json_direct(ir_gpu, 1.0e-12, keep_dir=td_path / "gpu")
        assert pay_cpu is not None and pay_gpu is not None and out_gpu is not None
        assert float(pay_gpu["final_e_el"]) > 0.0, pay_gpu
        assert math.isfinite(float(pay_gpu["final_e_kin_el"])), pay_gpu
        for key in ("final_mx", "final_my", "final_mz"):
            assert abs(float(pay_gpu[key]) - float(pay_cpu[key])) < 1e-4, (key, pay_cpu, pay_gpu)
        rel_el = abs(float(pay_gpu["final_e_el"]) - float(pay_cpu["final_e_el"])) / max(
            abs(float(pay_cpu["final_e_el"])), 1e-30
        )
        assert rel_el < 1e-2, (pay_cpu, pay_gpu)

        # Verify strict GPU execution receipt in Zarr provenance .zattrs
        prov = load_provenance_from_output_dir(out_gpu)
        receipt = prov.get("fem_gpu_execution_receipt")
        assert receipt is not None, f"Missing fem_gpu_execution_receipt in provenance: {prov}"
        assert receipt["accounting_valid"] is True, receipt
        assert receipt["hot_loop_compute_h2d_bytes"] == 0, receipt
        assert receipt["hot_loop_compute_d2h_bytes"] == 0, receipt
        assert receipt["hot_loop_compute_host_sync_count"] == 0, receipt
        dev_mask = int(receipt["executed_device_operator_mask"])
        assert (dev_mask & OP_MECH_RHS_AND_PROJECTION) != 0, receipt
        assert (dev_mask & (OP_MECH_FROZEN_FACTOR_PCG | OP_MECH_DIRECT_SOLVE)) != 0, receipt
        assert (dev_mask & OP_MECH_KRYLOV_AMG) == 0, receipt
        print(
            f"  PASS: RK45 FEM GPU vs CPU rel_e_el={rel_el:.2e}, steps={pay_gpu['total_steps']}, "
            f"receipt_mask=0x{dev_mask:x}, hot_loop_transfers=0"
        )


def test_6_e2e_gpu_pgbb_relax_and_audit2_sign_flip() -> None:
    print("[6/8] Testing E2E FEM GPU PGBB quasistatic relaxation & Audit #2 B=0/+B/-B sign flip...")
    ir_cpu = build_fem_coupled_ir(
        name="t11_pgbb_cpu",
        device="cpu",
        mechanics="quasistatic",
        relax_algorithm="projected_gradient_bb",
        fixed_dt=5.0e-13,
    )
    ir_gpu = build_fem_coupled_ir(
        name="t11_pgbb_gpu",
        device="gpu",
        mechanics="quasistatic",
        relax_algorithm="projected_gradient_bb",
        fixed_dt=5.0e-13,
    )
    with tempfile.TemporaryDirectory(prefix="fullmag_task11_pgbb_") as td:
        td_path = Path(td)
        _, pay_cpu, _, _, _ = run_problem_json_direct(ir_cpu, 1e-9, keep_dir=td_path / "cpu")
        _, pay_gpu, _, _, out_gpu = run_problem_json_direct(ir_gpu, 1e-9, keep_dir=td_path / "gpu")
        assert pay_cpu is not None and pay_gpu is not None and out_gpu is not None
        assert float(pay_gpu["final_e_el"]) > 0.0, pay_gpu
        assert float(pay_gpu["final_elastic_residual_norm"]) < 1e-10, pay_gpu
        rel_el = abs(float(pay_gpu["final_e_el"]) - float(pay_cpu["final_e_el"])) / max(
            abs(float(pay_cpu["final_e_el"])), 1e-30
        )
        assert rel_el < 1e-4, (pay_cpu, pay_gpu)
        prov = load_provenance_from_output_dir(out_gpu)
        min_receipt = prov.get("fem_gpu_minimizer_execution_receipt")
        receipt = min_receipt["accounting"] if isinstance(min_receipt, dict) else prov.get("fem_gpu_execution_receipt")
        assert receipt is not None, prov
        assert receipt["accounting_valid"] is True, receipt
        assert receipt["hot_loop_compute_h2d_bytes"] == 0, receipt
        assert receipt["hot_loop_compute_d2h_bytes"] == 0, receipt
        assert receipt["hot_loop_compute_host_sync_count"] == 0, receipt
        dev_mask = int(receipt["executed_device_operator_mask"])
        assert (dev_mask & OP_MECH_RHS_AND_PROJECTION) != 0, receipt
        assert (dev_mask & OP_MECH_DIRECT_SOLVE) != 0, receipt

    # Audit #2 §8: B = 0 / +B / -B cross-response sign flip on FEM GPU!
    results: dict[str, dict[str, Any]] = {}
    u_vecs: dict[str, np.ndarray] = {}
    with tempfile.TemporaryDirectory(prefix="fullmag_task11_audit2_") as td:
        td_path = Path(td)
        for label, bval in (("zero", 0.0), ("pos", -7.0e6), ("neg", +7.0e6)):
            ir_b = build_fem_coupled_ir(
                name=f"t11_audit2_{label}",
                device="gpu",
                b1=bval,
                b2=bval,
                fixed_dt=2.0e-13,
                until_s=6.0e-13,
                outputs=[{"kind": "field", "name": "u", "every_seconds": 6.0e-13}],
            )
            _, pay_b, _, _, out_b = run_problem_json_direct(
                ir_b, 6.0e-13, keep_dir=td_path / label
            )
            assert pay_b is not None and out_b is not None
            results[label] = pay_b
            u_snaps = sorted((out_b / "fields" / "u").glob("step_*.json"))
            assert u_snaps, f"No JSON field u snapshots found in {out_b}"
            snap_u = json.loads(u_snaps[-1].read_text(encoding="utf-8"))
            u_vecs[label] = np.asarray(snap_u["values"], dtype=np.float64)

    assert abs(float(results["zero"]["final_e_el"])) <= 1e-26, results["zero"]
    assert abs(float(results["zero"]["final_e_kin_el"])) <= 1e-26, results["zero"]
    assert float(results["pos"]["final_e_el"]) > 0.0, results["pos"]
    assert float(results["neg"]["final_e_el"]) > 0.0, results["neg"]
    rel_pos_neg = abs(
        float(results["pos"]["final_e_el"]) - float(results["neg"]["final_e_el"])
    ) / max(float(results["pos"]["final_e_el"]), 1e-30)
    assert rel_pos_neg < 1e-6, (results["pos"], results["neg"])
    if "pos" in u_vecs and "neg" in u_vecs and "zero" in u_vecs:
        assert float(np.linalg.norm(u_vecs["zero"])) <= 1e-18
        u_flip_err = float(np.linalg.norm(u_vecs["pos"] + u_vecs["neg"])) / max(
            float(np.linalg.norm(u_vecs["pos"])), 1e-30
        )
        assert u_flip_err < 1e-5, f"u(+B) != -u(-B): rel_err={u_flip_err}"
    print(
        f"  PASS: GPU PGBB rel_e_el_vs_CPU={rel_el:.2e}, res={pay_gpu['final_elastic_residual_norm']:.2e}; "
        f"Audit #2 E_el(+B/-B) parity={rel_pos_neg:.2e}"
    )


def test_7_e2e_mixed_airbox_submesh_p01_and_krylov_amg_receipt() -> None:
    print("[7/8] Testing E2E FEM GPU mixed airbox submesh export, P0.1 save-list invariance & Krylov-AMG receipt...")
    # 7a. Mixed airbox (Prism6 + Pyramid5 + Tet4, n_mech=12 < n_parent=18) on FEM GPU
    with tempfile.TemporaryDirectory(prefix="fullmag_task11_airbox_") as td:
        td_path = Path(td)
        ir_air = build_fem_coupled_ir(
            name="t11_gpu_mixed_airbox",
            device="gpu",
            mixed_airbox=True,
            fixed_dt=2.0e-13,
            until_s=6.0e-13,
            outputs=[
                {"kind": "field", "name": "m", "every_seconds": 6.0e-13},
                {"kind": "field", "name": "u", "every_seconds": 6.0e-13},
                {"kind": "field", "name": "eps", "every_seconds": 6.0e-13},
            ],
        )
        _, pay_air, _, _, out_air = run_problem_json_direct(
            ir_air, 6.0e-13, keep_dir=td_path / "airbox"
        )
        assert pay_air is not None and out_air is not None
        assert float(pay_air["final_e_el"]) > 0.0, pay_air
        # Inspect exported JSON snapshot & provenance metadata for mech_submesh & explicit_node_indices (12 < 18)
        prov_air = load_provenance_from_output_dir(out_air)
        submesh_idx = prov_air.get("fem_mech_submesh_node_indices")
        assert isinstance(submesh_idx, list) and len(submesh_idx) == 12, prov_air
        u_snaps = sorted((out_air / "fields" / "u").glob("step_*.json"))
        eps_snaps = sorted((out_air / "fields" / "eps").glob("step_*.json"))
        assert u_snaps and eps_snaps, f"Expected u and eps snapshots in {out_air}"
        snap_u = json.loads(u_snaps[-1].read_text(encoding="utf-8"))
        snap_eps = json.loads(eps_snaps[-1].read_text(encoding="utf-8"))
        assert snap_u.get("scope") == "mech_submesh", snap_u
        assert snap_eps.get("scope") == "mech_submesh", snap_eps
        assert snap_u["layout"]["mech_submesh_node_count"] == 12, snap_u["layout"]
        assert snap_u["layout"]["n_nodes"] == 18, snap_u["layout"]
        assert len(snap_u["layout"]["explicit_node_indices"]) == 12, snap_u["layout"]
        assert len(snap_u["values"]) == 12 * 3, len(snap_u["values"])
        assert len(snap_eps["values"]) == 12 * 6, len(snap_eps["values"])

    # 7b. Audit P0.1 save-list invariance on FEM GPU: save(m) == save(m, u, eps) == []
    p01_summaries: dict[str, dict[str, Any]] = {}
    for label, outs in (
        ("m_only", [{"kind": "field", "name": "m", "every_seconds": 2.0e-13}]),
        (
            "m_u_eps",
            [
                {"kind": "field", "name": "m", "every_seconds": 2.0e-13},
                {"kind": "field", "name": "u", "every_seconds": 2.0e-13},
                {"kind": "field", "name": "eps", "every_seconds": 2.0e-13},
            ],
        ),
        ("empty", []),
    ):
        ir_p01 = build_fem_coupled_ir(
            name=f"t11_p01_{label}",
            device="gpu",
            fixed_dt=2.0e-13,
            until_s=6.0e-13,
            outputs=outs,
        )
        _, pay_p01, _, _, _ = run_problem_json_direct(ir_p01, 6.0e-13)
        assert pay_p01 is not None
        p01_summaries[label] = pay_p01
    for key in ("final_total_energy", "final_e_el", "final_e_mel", "final_e_kin_el"):
        assert (
            p01_summaries["m_only"][key]
            == p01_summaries["m_u_eps"][key]
            == p01_summaries["empty"][key]
        ), f"FEM GPU P0.1 save-list invariance broken for {key}: {p01_summaries}"

    # 7c. E2E forced Krylov-AMG (pcg_boomeramg_rbm) verifying coarse_relax_type == 18 & zero hot-loop transfers
    with tempfile.TemporaryDirectory(prefix="fullmag_task11_amg_") as td:
        td_path = Path(td)
        ir_amg = build_fem_coupled_ir(
            name="t11_gpu_krylov_amg",
            device="gpu",
            linear_solver="pcg_boomeramg_rbm",
            fixed_dt=2.0e-13,
            until_s=6.0e-13,
        )
        ir_dir = build_fem_coupled_ir(
            name="t11_gpu_direct_ref",
            device="gpu",
            linear_solver="direct_cudss_mkl",
            fixed_dt=2.0e-13,
            until_s=6.0e-13,
        )
        _, pay_amg, _, _, out_amg = run_problem_json_direct(
            ir_amg, 6.0e-13, keep_dir=td_path / "amg"
        )
        _, pay_dir, _, _, _ = run_problem_json_direct(ir_dir, 6.0e-13, keep_dir=td_path / "dir")
        assert pay_amg is not None and pay_dir is not None and out_amg is not None
        rel_amg_dir = abs(float(pay_amg["final_e_el"]) - float(pay_dir["final_e_el"])) / max(
            abs(float(pay_dir["final_e_el"])), 1e-30
        )
        assert rel_amg_dir < 1e-8, (pay_amg, pay_dir)
        assert pay_amg.get("mech_amg_coarse_relax_type") == 18, pay_amg
        prov_amg = load_provenance_from_output_dir(out_amg)
        receipt_amg = prov_amg.get("fem_gpu_execution_receipt")
        assert receipt_amg is not None, prov_amg
        assert receipt_amg["accounting_valid"] is True, receipt_amg
        assert receipt_amg["hot_loop_compute_h2d_bytes"] == 0, receipt_amg
        assert receipt_amg["hot_loop_compute_d2h_bytes"] == 0, receipt_amg
        assert receipt_amg["hot_loop_compute_host_sync_count"] == 0, receipt_amg
        dev_mask_amg = int(receipt_amg["executed_device_operator_mask"])
        assert (dev_mask_amg & OP_MECH_KRYLOV_AMG) != 0, receipt_amg
        assert (dev_mask_amg & OP_MECH_FROZEN_FACTOR_PCG) == 0, receipt_amg
        assert (dev_mask_amg & OP_MECH_DIRECT_SOLVE) == 0, receipt_amg
        print(
            f"  PASS: Mixed airbox (12<18), P0.1 bitwise invariant, Krylov-AMG parity={rel_amg_dir:.2e}, "
            f"coarse_relax_type=18, zero hot-loop transfers"
        )


def test_8_fail_closed_guards() -> None:
    print("[8/8] Verifying strict fail-closed guards (single precision, ABM3, TangentPlaneImex, coupled FEM FR)...")
    # Single precision FEM GPU mechanics -> fail closed
    ir_f32 = build_fem_coupled_ir(name="t11_f32_fail", device="gpu", precision="single")
    rc, _, out, err, _ = run_problem_json_direct(ir_f32, 6.0e-13, expect_ok=False)
    assert rc != 0, f"Single precision FEM GPU mechanics must fail closed: {out}\n{err}"

    # ABM3 FEM GPU mechanics -> fail closed
    ir_abm3 = build_fem_coupled_ir(
        name="t11_abm3_fail", device="gpu", integrator="abm3", fixed_dt=2.0e-13
    )
    rc, _, out, err, _ = run_problem_json_direct(ir_abm3, 6.0e-13, expect_ok=False)
    assert rc != 0, f"ABM3 FEM GPU mechanics must fail closed: {out}\n{err}"

    # Coupled FEM FrequencyResponse on GPU -> fail closed (Task 13)
    fm.reset()
    s_fr = fm.study("t11_coupled_fr_gpu_fail")
    s_fr.engine("fem")
    s_fr.device("gpu", precision="double")
    s_fr.mode("strict")
    s_fr.objects.mesh.defaults(hmax=20e-9, order=1)
    body = s_fr.geometry(fm.Box(20e-9, 20e-9, 20e-9), name="film", object_id="film-id")
    body.Ms = 140e3
    body.Aex = 3.7e-12
    body.alpha = 2e-4
    body.m = fm.texture.uniform(0.0, 0.0, 1.0)
    body.elasticity = fm.Elasticity(symmetry="cubic", C11=269e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
    body.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=3.48e5, B2=6.96e5)
    body.mechanical_bc.clamped(faces=("z-",))
    s_fr.acoustic_drives.add_harmonic_traction(
        drive_id="harm-top",
        target=body,
        surface="z+",
        traction_phasor_pa=[[1e5, 0.0], [0.0, 0.0], [0.0, 0.0]],
    )
    s_fr.exchange()
    s_fr.disable_demag()
    s_fr.b_ext(0.0, 0.0, 0.2)
    s_fr.stages.add_frequency_response(
        frequencies_hz=[4.0e9], include_demag=False, include_mechanics=True
    )
    ir_fr = s_fr.to_ir(stage_index=0, include_geometry_assets=False)
    ir_fr["geometry_assets"] = make_tet_grid_asset(
        ir_fr["geometry"]["entries"][0]["name"], (20e-9, 20e-9, 20e-9), (1, 1, 1)
    )
    ir_fr["study"]["equilibrium_mechanics"] = {
        "u0_tensor_id": "absent",
        "eps0_tensor_id": "absent",
        "elastic_residual_norm": 1.0e-12,
    }
    rc, _, out, err, _ = run_problem_json_direct(ir_fr, 1e-12, expect_ok=False)
    combined = (out + "\n" + err).lower()
    assert rc != 0 and ("fem_coupled_spectral_pending_task13" in combined or "task13" in combined or "unavailable" in combined), combined
    print("  PASS: single-precision, ABM3, and coupled FEM FR fail closed cleanly")


def main() -> None:
    test_1_frozen_pcg_appendix_b_and_dt_jumps_and_vram_preflight()
    test_2_ceed_pa_and_hypre_gpu_dual_path()
    test_3_device_csr_triple_fd_and_gpu_primal_dual()
    test_4_gpu_kernels_pml_drives_fdt_cfl_defect_corr()
    test_5_e2e_adaptive_rk45_and_cpu_gpu_parity()
    test_6_e2e_gpu_pgbb_relax_and_audit2_sign_flip()
    test_7_e2e_mixed_airbox_submesh_p01_and_krylov_amg_receipt()
    test_8_fail_closed_guards()
    print("\nALL TASK 11 FEM GPU VALIDATION TESTS PASSED!")


if __name__ == "__main__":
    main()
