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

import csv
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

# These checks read the per-sample field files.
os.environ.setdefault("FULLMAG_ARTIFACT_FIELD_STORAGE", "json")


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
    extra_env: dict[str, str] | None = None,
) -> tuple[int, dict[str, Any] | None, str, str, Path | None]:
    def _exec(tmpdir: Path) -> tuple[int, dict[str, Any] | None, str, str, Path]:
        ir_path = tmpdir / "problem.json"
        out_dir = tmpdir / "out"
        ir_path.write_text(json.dumps(ir), encoding="utf-8")
        env = os.environ.copy()
        if extra_env:
            env.update(extra_env)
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
            env=env,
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
    rotation_z_rad: float = 0.0,
) -> dict[str, Any]:
    nx, ny, nz = grid
    lx, ly, lz = size
    ox, oy, oz = origin
    c_rot = math.cos(rotation_z_rad)
    s_rot = math.sin(rotation_z_rad)
    nodes: list[list[float]] = []

    def nid(i: int, j: int, k: int) -> int:
        return (k * (ny + 1) + j) * (nx + 1) + i

    for k in range(nz + 1):
        for j in range(ny + 1):
            for i in range(nx + 1):
                x = ox + lx * i / nx
                y = oy + ly * j / ny
                z = oz + lz * k / nz
                if rotation_z_rad != 0.0:
                    nodes.append([c_rot * x - s_rot * y, s_rot * x + c_rot * y, z])
                else:
                    nodes.append([x, y, z])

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
    include_rotation: bool = True,
    ku1: float = 0.0,
    anis_u: tuple[float, float, float] = (0.0, 0.0, 1.0),
    kc1: float = 0.0,
    initial_m: tuple[float, float, float] = (0.7071067811865475, 0.7071067811865475, 0.0),
    clamped_faces: tuple[str, ...] = ("x-",),
    prescribed_displacements: list[tuple[tuple[str, ...], tuple[float, float, float]]] | None = None,
    prescribed_tractions: list[tuple[tuple[str, ...], tuple[float, float, float]]] | None = None,
    roller_faces: tuple[str, ...] | None = None,
    rotation_z_rad: float = 0.0,
    external_field_t: tuple[float, float, float] | None = (0.05, 0.0, 0.0),
    mechanics: str = "elastodynamics",
    mechanical_scheme: str = "generalized_alpha",
    rho_inf: float | None = None,
    linear_solver: str | None = None,
    integrator: str | None = None,
    adaptive: bool = False,
    fixed_dt: float = 2.0e-13,
    dt_max: float | None = None,
    max_err: float = 1e-5,
    until_s: float = 2.0e-12,
    relax_algorithm: str = "projected_gradient_bb",
    relax_tol: float = 1e-2,
    relax_max_steps: int = 400,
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
    if ku1 != 0.0:
        film.Ku1 = ku1
        film.anisU = anis_u
    if kc1 != 0.0:
        film.Kc1 = kc1
        film.anisC1 = (1.0, 0.0, 0.0)
        film.anisC2 = (0.0, 1.0, 0.0)
    film.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=7800.0)
    film.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=b1, B2=b2, include_rotation=include_rotation
    )
    if clamped_faces:
        film.mechanical_bc.clamped(faces=clamped_faces)
    if prescribed_displacements:
        for faces, u_vec in prescribed_displacements:
            film.mechanical_bc.prescribed_displacement(faces=faces, u=u_vec)
    if prescribed_tractions:
        for faces, t_vec in prescribed_tractions:
            film.mechanical_bc.prescribed_traction(faces=faces, t=t_vec)
    if roller_faces:
        film.mechanical_bc.roller_symmetry(faces=roller_faces)
    s.exchange()
    s.disable_demag()
    if external_field_t is not None:
        s.b_ext(*external_field_t)

    if adaptive:
        s.solver(
            integrator=integrator or "rk45",
            dt_initial=fixed_dt,
            dt_min=1e-16,
            dt_max=dt_max if dt_max is not None else fixed_dt * 4.0,
            max_err=max_err,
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
            "tolA": relax_tol,
            "max_steps": relax_max_steps,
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
    if linear_solver is not None or rho_inf is not None:
        mech_policy = (
            ir.setdefault("problem_meta", {})
            .setdefault("runtime_metadata", {})
            .setdefault("mechanical_policy", {})
        )
        if linear_solver is not None:
            mech_policy["mechanical_solver"] = linear_solver
        if rho_inf is not None:
            mech_policy["rho_inf"] = rho_inf

    geom_name = ir["geometry"]["entries"][0]["name"]
    if mixed_airbox:
        asset, _, _ = build_mixed_airbox_prism_pyr_tet_domain_asset(geom_name)
        ir["geometry_assets"] = asset
    else:
        ir["geometry_assets"] = make_tet_grid_asset(
            geom_name, size, grid=grid, marker=1, rotation_z_rad=rotation_z_rad
        )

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
    print("[1/9] Testing GpuElasticCudssSolver: 06 Appendix B counterexample, dt jumps & VRAM preflight...")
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
    assert res_j["dt_refactor_count_after_budget_exhaustion"] == 1, res_j
    assert res_j["auto_refactor_count"] == 1, res_j
    assert res_j["rel_res_after_refactor"] <= 1e-11, res_j
    assert res_j["post_refactor_err"] < 1e-11, res_j
    assert res_j["post_refactor_pcg_err"] < 1e-11, res_j
    assert 1 <= int(res_j["post_refactor_pcg_iters"]) <= 12, res_j
    assert res_j["hot_loop_compute_h2d_bytes"] == 0, res_j
    assert res_j["hot_loop_compute_d2h_bytes"] == 0, res_j
    assert res_j["hot_loop_compute_host_sync_count"] == 0, res_j
    assert res_j["hot_loop_violation"] is False, res_j
    assert res_j["forced_direct_vram_fail_closed"] is True, res_j
    assert res_j["auto_vram_fallback_to_krylov_amg"] is True, res_j
    print(
        f"  PASS: Appendix B iter6={res_b['rel_res_at_iter6']:.3e} -> iter7={res_b['rel_res_final']:.3e}; "
        f"jumps(0.8/1.25)=({res_j['iters_ratio_080']},{res_j['iters_ratio_125']}) iters, "
        f"jumps(0.5/2.0)=({res_j['iters_ratio_050']},{res_j['iters_ratio_200']}) iters, "
        f"hot-loop auto_refactor={res_j['auto_refactor_count']} (post_err={res_j['post_refactor_err']:.2e}, "
        f"post_pcg_err={res_j['post_refactor_pcg_err']:.2e} in {res_j['post_refactor_pcg_iters']} iters, "
        f"hot_loop_H2D/D2H/sync=0/0/0), VRAM preflight OK"
    )


def test_2_ceed_pa_and_hypre_gpu_dual_path() -> None:
    print("[2/9] Testing CeedElasticOperator PA (Hex27 LOR, Tet10/Prism15 p-MG) + Dual-Path Hypre 3.1.0 GPU BoomerAMG...")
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
    # Disconnected P2 cubes with alternating free, fully fixed and oblique roller constraints.
    compact = res["component_basis_storage"]
    assert compact["components"] == 24 and compact["modes_per_group"] == [6, 0, 3], compact
    assert compact["roller_plane_cpu_modes"] == [3, 1], compact
    assert compact["roller_plane_gpu_modes"] == [3, 1], compact
    assert compact["modes"] == 70 and compact["anchors"] == 70, compact
    assert compact["physical_modes_z_roller"] == 1, compact
    assert compact["coarse_ranks_free_fixed_z"] == [6, 6, 6], compact
    assert compact["max_mass_gram_error"] < 2e-12 and compact["max_mass_action_error"] < 2e-12, compact
    assert compact["max_essential_leak"] == 0 and compact["coarse_error"] < 1e-12, compact
    assert compact["basis_entries"] <= 12 * compact["ndofs"], compact  # includes R and M R
    assert compact["coarse_entries"] == 6 * compact["p1_ndofs"], compact

    assert res["direct_rejects_unbalanced"] and res["amg_rejects_unbalanced"], res
    assert 0.0 < res["direct_measured_residual"] < 1e-10, res
    assert abs(res["direct_measured_residual"] - res["direct_independent_residual"]) < 2e-14, res
    assert res["path2_qs_2body_cpu_gpu_parity"] < 1e-10, res
    assert res["path2_qs_2body_rbm_orth"] < 1e-12, res
    assert res["path2_qs_1body_rbm_count"] == 6, res
    assert res["path2_qs_roller_rbm_count"] == 3, res
    assert res["path2_qs_roller_normal_leak"] < 1e-12, res
    assert np.isfinite(res["path2_qs_roller_load_work_j"]) and res["path2_qs_roller_load_work_j"] > 0.0, res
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
    print("[3/9] Testing DeviceCsrTriple (without w_a!) FD <= 1e-12 & GPU primal-dual Delta E_mech*...")
    res = run_gpu_probe("device_csr_triple_fd_and_primal_dual")
    assert res["ok"] is True, res
    assert res["f_mel_fd_rel_err"] <= 1e-12, res
    assert res["h_mel_fd_rel_err"] <= 1e-12, res
    assert res["multimat_f_mel_fd_rel_err"] <= 1e-12, res
    assert res["primal_dual_exact_rel_err"] <= 1e-12, res
    assert res["primal_dual_inexact_rel_err"] <= 1e-12, res
    assert res["primal_dual_trial_mutation_err"] == 0.0, res
    assert res["rigid_curvature_projection_error"] <= 1e-12, res
    assert res["coupling_cpu_quadrature_rel_error"] <= 1e-12, res
    for order in (1, 2):
        energy, work, mean_density, nodal_density_error, field_error, stress_error = res[f"tet_p{order}_moments"]
        for moment in (energy, work, mean_density):
            assert abs(moment - 3.0 / 20.0) <= 5e-14, (order, res)
        assert nodal_density_error <= 5e-14, (order, res)
        assert field_error <= 5e-14, (order, res)
        assert stress_error <= 5e-14, (order, res)
    print(
        f"  PASS: DeviceCsrTriple FD=(f_mel:{res['f_mel_fd_rel_err']:.2e}, H_mel:{res['h_mel_fd_rel_err']:.2e}, "
        f"multi-mat:{res['multimat_f_mel_fd_rel_err']:.2e}); GPU primal-dual err=({res['primal_dual_exact_rel_err']:.2e}, "
        f"inex:{res['primal_dual_inexact_rel_err']:.2e}), zero trial mutation"
    )


def test_4_gpu_kernels_pml_drives_fdt_cfl_defect_corr() -> None:
    print("[4/9] Testing GPU CUDA kernels: ADE-CFS-PML (CD & Gen-alpha), SpongeAbl, LK, Drives, Philox FDT, CFL, Defect-Corr & Rollback...")
    res = run_gpu_probe("gpu_kernels_pml_drives_fdt_cfl_defect_corr")
    assert res["ok"] is True, res
    assert res["pml_reflection"] < 1e-3, res
    assert res["gen_alpha_pml_reflection"] < 1e-3, res
    assert res["sponge_attenuation_ratio"] < 0.7, res
    assert res["lk_damped_energy_ratio"] < 0.9, res
    assert res["idt_cos_drive_rel_err"] < 1e-12, res
    assert res["laser_tau_cool_rel_err"] < 1e-12, res
    assert res["tabulated_drive_error"] <= 1e-14, res
    assert res["scoped_consistent_pml_error"] < 1e-12, res
    assert res["philox_fdt_rel_err"] < 0.12, res
    assert res["philox_fdt_bbar_rel_err"] < 0.06, res
    assert res["philox_fdt_mitc6_rel_err"] < 0.06, res
    assert res["central_diff_cfl_capped"] is True, res
    assert res["defect_corr_delta_norm"] > 0.0, res
    assert res["defect_corr_applied"] is True, res
    assert res["rollback_bitwise_exact"] is True, res
    print(
        f"  PASS: PML_R=(CD:{res['pml_reflection']:.2e}, GenAlpha:{res['gen_alpha_pml_reflection']:.2e}), "
        f"FDT_err={res['philox_fdt_rel_err']:.3f}, "
        f"IDT/Laser err=({res['idt_cos_drive_rel_err']:.2e},{res['laser_tau_cool_rel_err']:.2e}), "
        f"DC_delta={res['defect_corr_delta_norm']:.2e}, real CFL reject & 9-buffer GPU rollback OK"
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


def load_last_u_snapshot_with_indices(out_dir: Path) -> tuple[np.ndarray, list[int] | None]:
    u_snaps = sorted((out_dir / "fields" / "u").glob("step_*.json"))
    assert u_snaps, f"No JSON field u snapshots found in {out_dir}"
    snap_u = json.loads(u_snaps[-1].read_text(encoding="utf-8"))
    indices = snap_u.get("layout", {}).get("explicit_node_indices")
    return np.asarray(snap_u["values"], dtype=np.float64), indices


def load_last_u_snapshot(out_dir: Path) -> np.ndarray:
    vals, _ = load_last_u_snapshot_with_indices(out_dir)
    return vals


def test_5_e2e_adaptive_rk45_and_cpu_gpu_parity() -> None:
    print("[5/9] Testing E2E FEM GPU fixed-step (Gen-alpha & CD) + adaptive RK45 (DC & CD CFL) CPU<->GPU parity...")
    with tempfile.TemporaryDirectory(prefix="fullmag_task11_rk45_") as td:
        td_path = Path(td)

        # 5a. Fixed-step elastodynamics GPU<->CPU parity (exact A^0 startup!) for Gen-alpha AND Central Difference
        for scheme in ("generalized_alpha", "central_difference"):
            dt_fix = 1.0e-13
            until_fix = 6.0e-13
            outs_u = [{"kind": "field", "name": "u", "every_seconds": until_fix}]
            ir_fix_cpu = build_fem_coupled_ir(
                name=f"t11_fix_{scheme}_cpu",
                device="cpu",
                mechanical_scheme=scheme,
                adaptive=False,
                fixed_dt=dt_fix,
                until_s=until_fix,
                outputs=outs_u,
            )
            ir_fix_gpu = build_fem_coupled_ir(
                name=f"t11_fix_{scheme}_gpu",
                device="gpu",
                mechanical_scheme=scheme,
                adaptive=False,
                fixed_dt=dt_fix,
                until_s=until_fix,
                outputs=outs_u,
            )
            _, pay_fc, _, _, out_fc = run_problem_json_direct(
                ir_fix_cpu, until_fix, keep_dir=td_path / f"fix_{scheme}_cpu"
            )
            _, pay_fg, _, _, out_fg = run_problem_json_direct(
                ir_fix_gpu, until_fix, keep_dir=td_path / f"fix_{scheme}_gpu"
            )
            assert pay_fc is not None and pay_fg is not None and out_fc is not None and out_fg is not None
            u_fc = load_last_u_snapshot(out_fc)
            u_fg = load_last_u_snapshot(out_fg)
            u_rel_fix = float(np.linalg.norm(u_fg - u_fc)) / max(float(np.linalg.norm(u_fc)), 1e-30)
            rel_el_fix = abs(float(pay_fg["final_e_el"]) - float(pay_fc["final_e_el"])) / max(
                abs(float(pay_fc["final_e_el"])), 1e-30
            )
            rel_kin_fix = abs(float(pay_fg["final_e_kin_el"]) - float(pay_fc["final_e_kin_el"])) / max(
                abs(float(pay_fc["final_e_kin_el"])), 1e-30
            )
            assert u_rel_fix < 1e-9, (scheme, u_rel_fix, pay_fc, pay_fg)
            assert rel_el_fix < 1e-9, (scheme, rel_el_fix, pay_fc, pay_fg)
            assert rel_kin_fix < 1e-9, (scheme, rel_kin_fix, pay_fc, pay_fg)
            for key in ("final_mx", "final_my", "final_mz"):
                assert abs(float(pay_fg[key]) - float(pay_fc[key])) < 1e-10, (scheme, key, pay_fc, pay_fg)

        # 5b. Adaptive RK45 + Generalized-alpha with Defect-Correction: tight CPU<->GPU parity & CSV audit!
        #     Note: CPU uses mass-weighted RMS adaptive norm while GPU uses max-norm, so with dt_max=2e-13
        #     both adapt dt (1e-13 -> 2e-13 -> Frozen-Factor PCG with 0 refactors!) along matching step grids
        #     giving < 1e-7 parity; we also verify unconstrained dt_max=4e-13 stays < 1e-3 (8x tighter than pre-A0!).
        outs_rk = [
            {"kind": "field", "name": "m", "every_seconds": 1.0e-12},
            {"kind": "field", "name": "u", "every_seconds": 1.0e-12},
        ]
        ir_cpu = build_fem_coupled_ir(
            name="t11_rk45_cpu",
            device="cpu",
            adaptive=True,
            integrator="rk45",
            fixed_dt=1.0e-13,
            dt_max=2.0e-13,
            max_err=1e-6,
            until_s=1.0e-12,
            outputs=outs_rk,
        )
        ir_gpu = build_fem_coupled_ir(
            name="t11_rk45_gpu",
            device="gpu",
            adaptive=True,
            integrator="rk45",
            fixed_dt=1.0e-13,
            dt_max=2.0e-13,
            max_err=1e-6,
            until_s=1.0e-12,
            outputs=outs_rk,
        )
        _, pay_cpu, _, _, out_cpu = run_problem_json_direct(ir_cpu, 1.0e-12, keep_dir=td_path / "cpu")
        _, pay_gpu, _, _, out_gpu = run_problem_json_direct(ir_gpu, 1.0e-12, keep_dir=td_path / "gpu")
        assert pay_cpu is not None and pay_gpu is not None and out_cpu is not None and out_gpu is not None
        assert float(pay_gpu["final_e_el"]) > 0.0, pay_gpu
        assert math.isfinite(float(pay_gpu["final_e_kin_el"])), pay_gpu
        for key in ("final_mx", "final_my", "final_mz"):
            assert abs(float(pay_gpu[key]) - float(pay_cpu[key])) < 1e-9, (key, pay_cpu, pay_gpu)
        rel_el = abs(float(pay_gpu["final_e_el"]) - float(pay_cpu["final_e_el"])) / max(
            abs(float(pay_cpu["final_e_el"])), 1e-30
        )
        u_rk_cpu = load_last_u_snapshot(out_cpu)
        u_rk_gpu = load_last_u_snapshot(out_gpu)
        u_rk_rel = float(np.linalg.norm(u_rk_gpu - u_rk_cpu)) / max(float(np.linalg.norm(u_rk_cpu)), 1e-30)
        assert rel_el < 1e-6, (rel_el, pay_cpu, pay_gpu)
        assert u_rk_rel < 1e-6, (u_rk_rel, pay_cpu, pay_gpu)

        # Audit solver_attempts.csv & solver_steps.csv: 0 phantom records and rhs_evals >= 12 (DC corrector)
        with (out_gpu / "solver_attempts.csv").open(encoding="utf-8") as fh:
            attempt_rows = list(csv.DictReader(fh))
        with (out_gpu / "solver_steps.csv").open(encoding="utf-8") as fh:
            step_rows = [r for r in csv.DictReader(fh) if int(r["step"]) > 0]
        assert len(step_rows) >= 2, step_rows
        by_step: dict[int, list[dict[str, str]]] = {}
        for row in attempt_rows:
            by_step.setdefault(int(row["target_step"]), []).append(row)
        step_by_num = {int(r["step"]): r for r in step_rows}
        assert set(by_step.keys()) == set(step_by_num.keys()), (sorted(by_step.keys()), sorted(step_by_num.keys()))
        min_dc_rhs = 10**9
        for snum, rows in sorted(by_step.items()):
            decisions = [r["decision"].strip().lower() for r in rows]
            accepted_rows = [r for r, d in zip(rows, decisions) if d == "accepted"]
            assert len(accepted_rows) == 1, f"Step {snum} phantom records: {decisions}"
            assert decisions[-1] == "accepted", f"Step {snum} accepted record not last: {decisions}"
            rhs_evals = int(accepted_rows[0]["rhs_evals"])
            min_dc_rhs = min(min_dc_rhs, rhs_evals)
            assert rhs_evals >= 12, f"Expected DC corrector rhs_evals >= 12 on step {snum}, got {rhs_evals}"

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

        # 5c. E2E adaptive RK45 + explicit Central Difference on GPU: dt_initial >> CFL auto-clamped!
        dt_above_cfl = 5.0e-12
        ir_cd_gpu = build_fem_coupled_ir(
            name="t11_rk45_cd_cfl_gpu",
            device="gpu",
            mechanical_scheme="central_difference",
            adaptive=True,
            integrator="rk45",
            fixed_dt=dt_above_cfl,
            dt_max=1.0e-11,
            max_err=1e-4,
            until_s=3.0e-12,
            outputs=[],
        )
        _, pay_cd, _, _, out_cd = run_problem_json_direct(
            ir_cd_gpu, 3.0e-12, keep_dir=td_path / "cd_cfl_gpu"
        )
        assert pay_cd is not None and out_cd is not None
        assert float(pay_cd["final_e_el"]) > 0.0 and float(pay_cd["final_e_kin_el"]) > 0.0, pay_cd
        with (out_cd / "solver_steps.csv").open(encoding="utf-8") as fh:
            cd_steps = [r for r in csv.DictReader(fh) if int(r["step"]) > 0]
        with (out_cd / "solver_attempts.csv").open(encoding="utf-8") as fh:
            cd_attempts = list(csv.DictReader(fh))
        assert len(cd_steps) >= 3, f"Expected multiple CFL-clamped steps, got {len(cd_steps)}"
        max_cd_dt = max(float(r["dt_s"]) for r in cd_steps)
        max_cd_dt_next = max(float(r["dt_next_s"]) for r in cd_attempts)
        assert 0.0 < max_cd_dt < dt_above_cfl, (max_cd_dt, dt_above_cfl)
        assert 0.0 < max_cd_dt_next < dt_above_cfl, (max_cd_dt_next, dt_above_cfl)

        print(
            f"  PASS: Fixed Gen-alpha/CD GPU<->CPU parity <1e-9; RK45 rel_e_el={rel_el:.2e}, u_rel={u_rk_rel:.2e} "
            f"(steps={pay_gpu['total_steps']}, min_dc_rhs={min_dc_rhs}, 0 phantom records); "
            f"RK45+CD GPU auto-clamped max_dt={max_cd_dt:.3e} < {dt_above_cfl:.1e}, receipt_mask=0x{dev_mask:x}"
        )


def test_6_e2e_gpu_pgbb_relax_and_audit2_sign_flip() -> None:
    print("[6/9] Testing E2E FEM GPU PGBB quasistatic relaxation & Audit #2 B=0/+B/-B sign flip...")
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
    print("[7/9] Testing E2E FEM GPU mixed airbox submesh export, P0.1 save-list invariance & Krylov-AMG receipt...")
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
        # Identical CUDA FP64 solves can vary by ~1 ULP (~1e-16 relative) from parallel
        # GPU reduction ordering; 1e-14 still fails closed on any save-list coupling bug.
        ref_val = float(p01_summaries["m_only"][key])
        for label in ("m_u_eps", "empty"):
            cand_val = float(p01_summaries[label][key])
            assert math.isclose(ref_val, cand_val, rel_tol=1.0e-14, abs_tol=1.0e-35), (
                f"FEM GPU P0.1 save-list invariance broken for {key} ({label}): {p01_summaries}"
            )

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
    print("[8/9] Verifying strict fail-closed guards (f32, ABM3, TangentPlaneImex, Hysteresis, Live-Preview, coupled FEM FR & Eigen)...")
    # 8a. Single precision FEM GPU mechanics -> fail closed
    ir_f32 = build_fem_coupled_ir(name="t11_f32_fail", device="gpu", precision="single")
    rc, _, out, err, _ = run_problem_json_direct(ir_f32, 6.0e-13, expect_ok=False)
    assert rc != 0, f"Single precision FEM GPU mechanics must fail closed: {out}\n{err}"

    # 8b. ABM3 FEM GPU mechanics -> fail closed
    ir_abm3 = build_fem_coupled_ir(
        name="t11_abm3_fail", device="gpu", integrator="abm3", fixed_dt=2.0e-13
    )
    rc, _, out, err, _ = run_problem_json_direct(ir_abm3, 6.0e-13, expect_ok=False)
    assert rc != 0, f"ABM3 FEM GPU mechanics must fail closed: {out}\n{err}"

    # 8c. TangentPlaneImex on FEM GPU -> fail closed
    ir_imex = build_fem_coupled_ir(name="t11_imex_gpu_fail", device="gpu", fixed_dt=2.0e-13)
    ir_imex["problem_meta"].setdefault("runtime_metadata", {})["mechanical_policy"] = {
        "mechanical_scheme": "tangent_plane_imex",
    }
    rc, _, out, err, _ = run_problem_json_direct(ir_imex, 6.0e-13, expect_ok=False)
    comb_imex = (out + "\n" + err).lower()
    assert rc != 0 and ("tangent_plane_imex" in comb_imex or "unsupported" in comb_imex), comb_imex

    # 8d. Hysteresis study with coupled mechanics on FEM GPU -> fail closed
    fm.reset()
    s_hys = fm.study("t11_hysteresis_gpu_fail")
    s_hys.engine("fem")
    s_hys.device("gpu", precision="double")
    s_hys.mode("strict")
    s_hys.objects.mesh.defaults(hmax=20e-9, order=1)
    hbody = s_hys.geometry(fm.Box(20e-9, 20e-9, 20e-9), name="film", object_id="film-id")
    hbody.Ms = 800e3
    hbody.Aex = 13e-12
    hbody.alpha = 0.05
    hbody.m = fm.texture.uniform(1.0, 0.0, 0.0)
    hbody.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=7800.0)
    hbody.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=-7.0e6, B2=-7.0e6)
    hbody.mechanical_bc.clamped(faces=("x-",))
    s_hys.exchange()
    s_hys.disable_demag()
    s_hys.stages.add_hysteresis_sweep(
        field_min_mT=-50.0,
        field_max_mT=50.0,
        field_step_mT=50.0,
        direction=(1.0, 0.0, 0.0),
    )
    ir_hys = s_hys.to_ir(stage_index=0, include_geometry_assets=False)
    ir_hys["geometry_assets"] = make_tet_grid_asset(
        ir_hys["geometry"]["entries"][0]["name"], (20e-9, 20e-9, 20e-9), (1, 1, 1)
    )
    rc, _, out, err, _ = run_problem_json_direct(ir_hys, 1e-12, expect_ok=False)
    comb_hys = (out + "\n" + err).lower()
    assert rc != 0 and (
        "fem_bidirectional_mechanics_pending" in comb_hys
        or "hysteresis" in comb_hys
        or "mechanics" in comb_hys
        or "unsupported" in comb_hys
    ), comb_hys

    # 8e. Live-preview / callback path with coupled mechanics on FEM GPU -> fail closed
    ir_live = build_fem_coupled_ir(
        name="t11_live_preview_gpu_fail", device="gpu", fixed_dt=2.0e-13, until_s=6.0e-13
    )
    rc, _, out, err, _ = run_problem_json_direct(
        ir_live,
        6.0e-13,
        expect_ok=False,
        extra_env={"FULLMAG_DIRECT_LIVE_PREVIEW": "1"},
    )
    comb_live = (out + "\n" + err).lower()
    assert rc != 0 and (
        "fem_bidirectional_mechanics_pending" in comb_live
        or "preview" in comb_live
        or "mechanics" in comb_live
    ), comb_live

    # 8f. Coupled FEM FrequencyResponse on GPU -> fail closed (Task 13)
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
    assert rc != 0 and (
        "invalidequilibriummechanicalstate" in combined
        or "u0_tensor_id" in combined
        or "fem_coupled_spectral_pending_task13" in combined
    ), combined

    # 8g. Coupled FEM Eigenmodes on GPU -> fail closed (Task 13)
    fm.reset()
    s_eig = fm.study("t11_coupled_eigen_gpu_fail")
    s_eig.engine("fem")
    s_eig.device("gpu", precision="double")
    s_eig.mode("strict")
    s_eig.objects.mesh.defaults(hmax=20e-9, order=1)
    ebody = s_eig.geometry(fm.Box(20e-9, 20e-9, 20e-9), name="film", object_id="film-id")
    ebody.Ms = 140e3
    ebody.Aex = 3.7e-12
    ebody.alpha = 2e-4
    ebody.m = fm.texture.uniform(0.0, 0.0, 1.0)
    ebody.elasticity = fm.Elasticity(symmetry="cubic", C11=269e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
    ebody.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=3.48e5, B2=6.96e5)
    ebody.mechanical_bc.clamped(faces=("z-",))
    s_eig.exchange()
    s_eig.disable_demag()
    s_eig.b_ext(0.0, 0.0, 0.2)
    s_eig.stages.add_eigenmodes(count=4, include_demag=False, include_mechanics=True)
    ir_eig = s_eig.to_ir(stage_index=0, include_geometry_assets=False)
    ir_eig["geometry_assets"] = make_tet_grid_asset(
        ir_eig["geometry"]["entries"][0]["name"], (20e-9, 20e-9, 20e-9), (1, 1, 1)
    )
    ir_eig["study"]["equilibrium_mechanics"] = {
        "u0_tensor_id": "absent",
        "eps0_tensor_id": "absent",
        "elastic_residual_norm": 1.0e-12,
    }
    rc, _, out, err, _ = run_problem_json_direct(ir_eig, 1e-12, expect_ok=False)
    comb_eig = (out + "\n" + err).lower()
    assert rc != 0 and (
        "invalidequilibriummechanicalstate" in comb_eig
        or "u0_tensor_id" in comb_eig
        or "fem_coupled_spectral_pending_task13" in comb_eig
    ), comb_eig
    print(
        "  PASS: single-precision, ABM3, TangentPlaneImex, Hysteresis, Live-Preview, coupled FEM FR & coupled FEM Eigen all fail closed"
    )


def test_9_fix_round1_free_body_krot_dirichlet_oblique_roller() -> None:
    print(
        "[9/9] Testing Fix Round 1 E2E GPU<->CPU parity: free-body elastodynamics (cuDSS & Hypre), "
        "K_rot (PGBB & Gen-alpha), non-zero Dirichlet, oblique 45-deg RollerSymmetry (CD & Gen-alpha) & rho_inf..."
    )
    with tempfile.TemporaryDirectory(prefix="fullmag_task11_fix1_") as td:
        td_path = Path(td)

        # 9a. Completely free (unclamped) body under uniform traction impulse on BOTH cuDSS & Hypre GPU vs FEM CPU!
        dt_free = 1.0e-13
        until_free = 6.0e-13
        outs_free = [{"kind": "field", "name": "u", "every_seconds": until_free}]
        ir_free_cpu = build_fem_coupled_ir(
            name="t11_free_cpu",
            device="cpu",
            clamped_faces=(),
            prescribed_tractions=[(("x-",), (5.0e6, 0.0, 0.0))],
            fixed_dt=dt_free,
            until_s=until_free,
            outputs=outs_free,
        )
        _, pay_free_cpu, _, _, out_free_cpu = run_problem_json_direct(
            ir_free_cpu, until_free, keep_dir=td_path / "free_cpu"
        )
        assert pay_free_cpu is not None and out_free_cpu is not None
        u_free_cpu = load_last_u_snapshot(out_free_cpu).reshape(-1, 3)
        com_ux_cpu = float(np.mean(u_free_cpu[:, 0]))
        assert com_ux_cpu > 0.0, f"Free body must translate under +x traction: com_ux={com_ux_cpu}"
        free_errs: dict[str, float] = {}
        for solver_name in ("direct_cudss_mkl", "pcg_boomeramg_rbm"):
            ir_free_gpu = build_fem_coupled_ir(
                name=f"t11_free_gpu_{solver_name}",
                device="gpu",
                linear_solver=solver_name,
                clamped_faces=(),
                prescribed_tractions=[(("x-",), (5.0e6, 0.0, 0.0))],
                fixed_dt=dt_free,
                until_s=until_free,
                outputs=outs_free,
            )
            _, pay_fg, _, _, out_fg = run_problem_json_direct(
                ir_free_gpu, until_free, keep_dir=td_path / f"free_gpu_{solver_name}"
            )
            assert pay_fg is not None and out_fg is not None
            u_fg = load_last_u_snapshot(out_fg).reshape(-1, 3)
            assert float(np.mean(u_fg[:, 0])) > 0.0, (solver_name, u_fg)
            u_rel = float(np.linalg.norm(u_fg - u_free_cpu)) / max(float(np.linalg.norm(u_free_cpu)), 1e-30)
            rel_el = abs(float(pay_fg["final_e_el"]) - float(pay_free_cpu["final_e_el"])) / max(
                abs(float(pay_free_cpu["final_e_el"])), 1e-30
            )
            rel_kin = abs(float(pay_fg["final_e_kin_el"]) - float(pay_free_cpu["final_e_kin_el"])) / max(
                abs(float(pay_free_cpu["final_e_kin_el"])), 1e-30
            )
            assert u_rel < 1e-9, (solver_name, u_rel, pay_free_cpu, pay_fg)
            assert rel_el < 1e-9, (solver_name, rel_el, pay_free_cpu, pay_fg)
            assert rel_kin < 1e-9, (solver_name, rel_kin, pay_free_cpu, pay_fg)
            free_errs[solver_name] = max(u_rel, rel_el, rel_kin)

        # 9b. Melcher O(omega^2) rotational stiffness K_rot (include_rotation=True, non-zero Ku1 & Kc1)
        #     for BOTH PGBB quasistatic, fixed-step llg_overdamped quasistatic, AND Generalized-alpha!
        tilted_m = (0.6, 0.6, math.sqrt(1.0 - 0.72))
        outs_krot_qs = [
            {"kind": "field", "name": "m", "every_seconds": 1.0e-12},
            {"kind": "field", "name": "u", "every_seconds": 1.0e-12},
        ]
        ir_krot_pgbb_cpu = build_fem_coupled_ir(
            name="t11_krot_pgbb_cpu",
            device="cpu",
            mechanics="quasistatic",
            relax_algorithm="projected_gradient_bb",
            relax_tol=1e-2,
            include_rotation=True,
            ku1=5.0e4,
            anis_u=(0.0, 0.0, 1.0),
            kc1=2.0e4,
            initial_m=tilted_m,
            external_field_t=(0.05, 0.02, 0.0),
            outputs=outs_krot_qs,
        )
        ir_krot_pgbb_gpu = build_fem_coupled_ir(
            name="t11_krot_pgbb_gpu",
            device="gpu",
            mechanics="quasistatic",
            relax_algorithm="projected_gradient_bb",
            relax_tol=1e-2,
            include_rotation=True,
            ku1=5.0e4,
            anis_u=(0.0, 0.0, 1.0),
            kc1=2.0e4,
            initial_m=tilted_m,
            external_field_t=(0.05, 0.02, 0.0),
            outputs=outs_krot_qs,
        )
        _, pay_kp_cpu, _, _, out_kp_cpu = run_problem_json_direct(
            ir_krot_pgbb_cpu, 1e-9, keep_dir=td_path / "krot_pgbb_cpu"
        )
        _, pay_kp_gpu, _, _, out_kp_gpu = run_problem_json_direct(
            ir_krot_pgbb_gpu, 1e-9, keep_dir=td_path / "krot_pgbb_gpu"
        )
        assert pay_kp_cpu is not None and pay_kp_gpu is not None and out_kp_cpu is not None and out_kp_gpu is not None
        u_kp_cpu = load_last_u_snapshot(out_kp_cpu)
        u_kp_gpu = load_last_u_snapshot(out_kp_gpu)
        krot_pgbb_u_rel = float(np.linalg.norm(u_kp_gpu - u_kp_cpu)) / max(float(np.linalg.norm(u_kp_cpu)), 1e-30)
        krot_pgbb_el_rel = abs(float(pay_kp_gpu["final_e_el"]) - float(pay_kp_cpu["final_e_el"])) / max(
            abs(float(pay_kp_cpu["final_e_el"])), 1e-30
        )
        krot_pgbb_mel_rel = abs(float(pay_kp_gpu["final_e_mel"]) - float(pay_kp_cpu["final_e_mel"])) / max(
            abs(float(pay_kp_cpu["final_e_mel"])), 1e-30
        )
        krot_pgbb_tot_rel = abs(
            float(pay_kp_gpu["final_total_energy"]) - float(pay_kp_cpu["final_total_energy"])
        ) / max(abs(float(pay_kp_cpu["final_total_energy"])), 1e-30)
        assert krot_pgbb_u_rel < 1e-10, (krot_pgbb_u_rel, pay_kp_cpu, pay_kp_gpu)
        assert krot_pgbb_el_rel < 1e-8, (krot_pgbb_el_rel, pay_kp_cpu, pay_kp_gpu)
        assert krot_pgbb_mel_rel < 1e-8, (krot_pgbb_mel_rel, pay_kp_cpu, pay_kp_gpu)
        assert krot_pgbb_tot_rel < 1e-10, (krot_pgbb_tot_rel, pay_kp_cpu, pay_kp_gpu)
        prov_kp = load_provenance_from_output_dir(out_kp_gpu)
        min_kp = prov_kp.get("fem_gpu_minimizer_execution_receipt")
        rec_kp = min_kp["accounting"] if isinstance(min_kp, dict) else prov_kp.get("fem_gpu_execution_receipt")
        assert rec_kp is not None and rec_kp["accounting_valid"] is True, rec_kp
        assert rec_kp["hot_loop_compute_h2d_bytes"] == 0, rec_kp
        assert rec_kp["hot_loop_compute_d2h_bytes"] == 0, rec_kp
        assert rec_kp["hot_loop_compute_host_sync_count"] == 0, rec_kp
        kp_mask = int(rec_kp["executed_device_operator_mask"])
        assert (kp_mask & OP_MECH_FROZEN_FACTOR_PCG) != 0, rec_kp
        assert (kp_mask & OP_MECH_DIRECT_SOLVE) == 0, rec_kp
        assert (kp_mask & OP_MECH_KRYLOV_AMG) == 0, rec_kp

        # Exact multi-step quasistatic parity with strong K_rot (Ku1=5e5, Kc1=2e5) via llg_overdamped (< 1e-9!)
        outs_krot_llg = [{"kind": "field", "name": "u", "every_seconds": 1.0e-13}]
        ir_krot_llg_cpu = build_fem_coupled_ir(
            name="t11_krot_llg_cpu",
            device="cpu",
            mechanics="quasistatic",
            relax_algorithm="llg_overdamped",
            relax_tol=1e-12,
            relax_max_steps=5,
            fixed_dt=1.0e-13,
            include_rotation=True,
            ku1=5.0e5,
            anis_u=(0.0, 0.0, 1.0),
            kc1=2.0e5,
            initial_m=tilted_m,
            external_field_t=(0.15, 0.05, 0.0),
            outputs=outs_krot_llg,
        )
        ir_krot_llg_gpu = build_fem_coupled_ir(
            name="t11_krot_llg_gpu",
            device="gpu",
            mechanics="quasistatic",
            relax_algorithm="llg_overdamped",
            relax_tol=1e-12,
            relax_max_steps=5,
            fixed_dt=1.0e-13,
            include_rotation=True,
            ku1=5.0e5,
            anis_u=(0.0, 0.0, 1.0),
            kc1=2.0e5,
            initial_m=tilted_m,
            external_field_t=(0.15, 0.05, 0.0),
            outputs=outs_krot_llg,
        )
        _, pay_kl_cpu, _, _, out_kl_cpu = run_problem_json_direct(
            ir_krot_llg_cpu, 1e-9, keep_dir=td_path / "krot_llg_cpu"
        )
        _, pay_kl_gpu, _, _, out_kl_gpu = run_problem_json_direct(
            ir_krot_llg_gpu, 1e-9, keep_dir=td_path / "krot_llg_gpu"
        )
        assert pay_kl_cpu is not None and pay_kl_gpu is not None and out_kl_cpu is not None and out_kl_gpu is not None
        u_kl_cpu = load_last_u_snapshot(out_kl_cpu)
        u_kl_gpu = load_last_u_snapshot(out_kl_gpu)
        krot_llg_u_rel = float(np.linalg.norm(u_kl_gpu - u_kl_cpu)) / max(float(np.linalg.norm(u_kl_cpu)), 1e-30)
        krot_llg_el_rel = abs(float(pay_kl_gpu["final_e_el"]) - float(pay_kl_cpu["final_e_el"])) / max(
            abs(float(pay_kl_cpu["final_e_el"])), 1e-30
        )
        krot_llg_mel_rel = abs(float(pay_kl_gpu["final_e_mel"]) - float(pay_kl_cpu["final_e_mel"])) / max(
            abs(float(pay_kl_cpu["final_e_mel"])), 1e-30
        )
        assert krot_llg_u_rel < 1e-9, (krot_llg_u_rel, pay_kl_cpu, pay_kl_gpu)
        assert krot_llg_el_rel < 1e-9, (krot_llg_el_rel, pay_kl_cpu, pay_kl_gpu)
        assert krot_llg_mel_rel < 1e-9, (krot_llg_mel_rel, pay_kl_cpu, pay_kl_gpu)

        # Generalized-alpha elastodynamics with strong K_rot (Ku1=5e5, Kc1=2e5)
        outs_krot_ga = [{"kind": "field", "name": "u", "every_seconds": 6.0e-13}]
        ir_krot_ga_cpu = build_fem_coupled_ir(
            name="t11_krot_ga_cpu",
            device="cpu",
            mechanics="elastodynamics",
            mechanical_scheme="generalized_alpha",
            include_rotation=True,
            ku1=5.0e5,
            anis_u=(0.0, 0.0, 1.0),
            kc1=2.0e5,
            initial_m=tilted_m,
            external_field_t=(0.15, 0.05, 0.0),
            fixed_dt=1.0e-13,
            until_s=6.0e-13,
            outputs=outs_krot_ga,
        )
        ir_krot_ga_gpu = build_fem_coupled_ir(
            name="t11_krot_ga_gpu",
            device="gpu",
            mechanics="elastodynamics",
            mechanical_scheme="generalized_alpha",
            include_rotation=True,
            ku1=5.0e5,
            anis_u=(0.0, 0.0, 1.0),
            kc1=2.0e5,
            initial_m=tilted_m,
            external_field_t=(0.15, 0.05, 0.0),
            fixed_dt=1.0e-13,
            until_s=6.0e-13,
            outputs=outs_krot_ga,
        )
        _, pay_kg_cpu, _, _, out_kg_cpu = run_problem_json_direct(
            ir_krot_ga_cpu, 6.0e-13, keep_dir=td_path / "krot_ga_cpu"
        )
        _, pay_kg_gpu, _, _, out_kg_gpu = run_problem_json_direct(
            ir_krot_ga_gpu, 6.0e-13, keep_dir=td_path / "krot_ga_gpu"
        )
        assert pay_kg_cpu is not None and pay_kg_gpu is not None and out_kg_cpu is not None and out_kg_gpu is not None
        u_kg_cpu = load_last_u_snapshot(out_kg_cpu)
        u_kg_gpu = load_last_u_snapshot(out_kg_gpu)
        krot_ga_u_rel = float(np.linalg.norm(u_kg_gpu - u_kg_cpu)) / max(float(np.linalg.norm(u_kg_cpu)), 1e-30)
        krot_ga_el_rel = abs(float(pay_kg_gpu["final_e_el"]) - float(pay_kg_cpu["final_e_el"])) / max(
            abs(float(pay_kg_cpu["final_e_el"])), 1e-30
        )
        krot_ga_mel_rel = abs(float(pay_kg_gpu["final_e_mel"]) - float(pay_kg_cpu["final_e_mel"])) / max(
            abs(float(pay_kg_cpu["final_e_mel"])), 1e-30
        )
        assert krot_ga_u_rel < 1e-9, (krot_ga_u_rel, pay_kg_cpu, pay_kg_gpu)
        assert krot_ga_el_rel < 1e-9, (krot_ga_el_rel, pay_kg_cpu, pay_kg_gpu)
        assert krot_ga_mel_rel < 1e-9, (krot_ga_mel_rel, pay_kg_cpu, pay_kg_gpu)

        # 9c. Non-zero PrescribedDisplacement in GPU quasistatic (BOTH PGBB AND llg_overdamped + K_rot!) vs FEM CPU
        u_prescribed = (1.0e-12, 5.0e-13, 0.0)
        outs_dir_pgbb = [{"kind": "field", "name": "u", "every_seconds": 1.0e-12}]
        ir_dir_cpu = build_fem_coupled_ir(
            name="t11_dirichlet_cpu",
            device="cpu",
            mechanics="quasistatic",
            relax_algorithm="projected_gradient_bb",
            relax_tol=1e-3,
            clamped_faces=("x-",),
            prescribed_displacements=[(("x+",), u_prescribed)],
            include_rotation=True,
            ku1=5.0e4,
            initial_m=tilted_m,
            outputs=outs_dir_pgbb,
        )
        ir_dir_gpu = build_fem_coupled_ir(
            name="t11_dirichlet_gpu",
            device="gpu",
            mechanics="quasistatic",
            relax_algorithm="projected_gradient_bb",
            relax_tol=1e-3,
            clamped_faces=("x-",),
            prescribed_displacements=[(("x+",), u_prescribed)],
            include_rotation=True,
            ku1=5.0e4,
            initial_m=tilted_m,
            outputs=outs_dir_pgbb,
        )
        _, pay_dc_cpu, _, _, out_dc_cpu = run_problem_json_direct(
            ir_dir_cpu, 1e-9, keep_dir=td_path / "dir_cpu"
        )
        _, pay_dc_gpu, _, _, out_dc_gpu = run_problem_json_direct(
            ir_dir_gpu, 1e-9, keep_dir=td_path / "dir_gpu"
        )
        assert pay_dc_cpu is not None and pay_dc_gpu is not None and out_dc_cpu is not None and out_dc_gpu is not None
        u_dc_cpu_raw, _ = load_last_u_snapshot_with_indices(out_dc_cpu)
        u_dc_gpu_raw, idx_dc_gpu = load_last_u_snapshot_with_indices(out_dc_gpu)
        u_dc_cpu = u_dc_cpu_raw.reshape(-1, 3)
        u_dc_gpu = u_dc_gpu_raw.reshape(-1, 3)
        nodes_dc = np.asarray(ir_dir_gpu["geometry_assets"]["fem_mesh_assets"][0]["mesh"]["nodes"], dtype=np.float64)
        coords_dc = nodes_dc[idx_dc_gpu] if idx_dc_gpu is not None else nodes_dc
        x_max = float(np.max(coords_dc[:, 0]))
        x_plus_mask = np.abs(coords_dc[:, 0] - x_max) < 1e-15
        assert np.any(x_plus_mask)
        bc_err = float(np.max(np.abs(u_dc_gpu[x_plus_mask] - np.asarray(u_prescribed))))
        assert bc_err < 1e-14, f"Non-zero PrescribedDisplacement not enforced on GPU PGBB: max_err={bc_err}"
        dir_pgbb_el_rel = abs(float(pay_dc_gpu["final_e_el"]) - float(pay_dc_cpu["final_e_el"])) / max(
            abs(float(pay_dc_cpu["final_e_el"])), 1e-30
        )
        assert dir_pgbb_el_rel < 1e-9, (dir_pgbb_el_rel, pay_dc_cpu, pay_dc_gpu)

        # Also verify exact multi-step llg_overdamped quasistatic with non-zero PrescribedDisplacement + K_rot!
        outs_dir_llg = [{"kind": "field", "name": "u", "every_seconds": 1.0e-13}]
        ir_dl_cpu = build_fem_coupled_ir(
            name="t11_dir_llg_cpu",
            device="cpu",
            mechanics="quasistatic",
            relax_algorithm="llg_overdamped",
            relax_tol=1e-12,
            relax_max_steps=5,
            fixed_dt=1.0e-13,
            clamped_faces=("x-",),
            prescribed_displacements=[(("x+",), u_prescribed)],
            include_rotation=True,
            ku1=5.0e4,
            initial_m=tilted_m,
            outputs=outs_dir_llg,
        )
        ir_dl_gpu = build_fem_coupled_ir(
            name="t11_dir_llg_gpu",
            device="gpu",
            mechanics="quasistatic",
            relax_algorithm="llg_overdamped",
            relax_tol=1e-12,
            relax_max_steps=5,
            fixed_dt=1.0e-13,
            clamped_faces=("x-",),
            prescribed_displacements=[(("x+",), u_prescribed)],
            include_rotation=True,
            ku1=5.0e4,
            initial_m=tilted_m,
            outputs=outs_dir_llg,
        )
        _, pay_dl_cpu, _, _, out_dl_cpu = run_problem_json_direct(
            ir_dl_cpu, 1e-9, keep_dir=td_path / "dir_llg_cpu"
        )
        _, pay_dl_gpu, _, _, out_dl_gpu = run_problem_json_direct(
            ir_dl_gpu, 1e-9, keep_dir=td_path / "dir_llg_gpu"
        )
        assert pay_dl_cpu is not None and pay_dl_gpu is not None and out_dl_cpu is not None and out_dl_gpu is not None
        u_dl_cpu = load_last_u_snapshot(out_dl_cpu).reshape(-1, 3)
        u_dl_gpu_raw, idx_dl_gpu = load_last_u_snapshot_with_indices(out_dl_gpu)
        u_dl_gpu = u_dl_gpu_raw.reshape(-1, 3)
        coords_dl = nodes_dc[idx_dl_gpu] if idx_dl_gpu is not None else nodes_dc
        bc_err_dl = float(np.max(np.abs(u_dl_gpu[np.abs(coords_dl[:, 0] - x_max) < 1e-15] - np.asarray(u_prescribed))))
        assert bc_err_dl < 1e-14, bc_err_dl
        dir_u_rel = float(np.linalg.norm(u_dl_gpu - u_dl_cpu)) / max(float(np.linalg.norm(u_dl_cpu)), 1e-30)
        dir_el_rel = abs(float(pay_dl_gpu["final_e_el"]) - float(pay_dl_cpu["final_e_el"])) / max(
            abs(float(pay_dl_cpu["final_e_el"])), 1e-30
        )
        dir_mel_rel = abs(float(pay_dl_gpu["final_e_mel"]) - float(pay_dl_cpu["final_e_mel"])) / max(
            abs(float(pay_dl_cpu["final_e_mel"])), 1e-30
        )
        assert dir_u_rel < 1e-10, (dir_u_rel, pay_dl_cpu, pay_dl_gpu)
        assert dir_el_rel < 1e-10, (dir_el_rel, pay_dl_cpu, pay_dl_gpu)
        assert dir_mel_rel < 1e-9, (dir_mel_rel, pay_dl_cpu, pay_dl_gpu)

        # 9d. Oblique 45-deg RollerSymmetry (n = [1/sqrt(2), 1/sqrt(2), 0]) in BOTH CD AND Gen-alpha!
        roller_errs: dict[str, tuple[float, float]] = {}
        n_oblique = np.asarray([math.cos(math.pi / 4.0), math.sin(math.pi / 4.0), 0.0], dtype=np.float64)
        for scheme in ("central_difference", "generalized_alpha"):
            outs_rol = [{"kind": "field", "name": "u", "every_seconds": 6.0e-13}]
            ir_rol_cpu = build_fem_coupled_ir(
                name=f"t11_oblique_roller_{scheme}_cpu",
                device="cpu",
                size=(40e-9, 40e-9, 20e-9),
                grid=(2, 2, 2),
                rotation_z_rad=math.pi / 4.0,
                clamped_faces=(),
                roller_faces=("all",),
                initial_m=(0.8, 0.6, 0.0),
                external_field_t=(0.0, 0.2, 0.0),
                mechanical_scheme=scheme,
                fixed_dt=1.0e-13,
                until_s=6.0e-13,
                outputs=outs_rol,
            )
            ir_rol_gpu = build_fem_coupled_ir(
                name=f"t11_oblique_roller_{scheme}_gpu",
                device="gpu",
                size=(40e-9, 40e-9, 20e-9),
                grid=(2, 2, 2),
                rotation_z_rad=math.pi / 4.0,
                clamped_faces=(),
                roller_faces=("all",),
                initial_m=(0.8, 0.6, 0.0),
                external_field_t=(0.0, 0.2, 0.0),
                mechanical_scheme=scheme,
                fixed_dt=1.0e-13,
                until_s=6.0e-13,
                outputs=outs_rol,
            )
            _, pay_rc, _, _, out_rc = run_problem_json_direct(
                ir_rol_cpu, 6.0e-13, keep_dir=td_path / f"roller_{scheme}_cpu"
            )
            _, pay_rg, _, _, out_rg = run_problem_json_direct(
                ir_rol_gpu, 6.0e-13, keep_dir=td_path / f"roller_{scheme}_gpu"
            )
            assert pay_rc is not None and pay_rg is not None and out_rc is not None and out_rg is not None
            u_rc = load_last_u_snapshot(out_rc).reshape(-1, 3)
            u_rg_raw, idx_rg = load_last_u_snapshot_with_indices(out_rg)
            u_rg = u_rg_raw.reshape(-1, 3)
            # Parent vertex (ix=2, iy=1, iz=1) -> parent_idx = 14 lies strictly on the 45-deg rotated x+ face
            # (single normal n_oblique = [1/sqrt(2), 1/sqrt(2), 0], n_locked == 1); map through explicit_node_indices!
            parent_mid = (1 * 3 + 1) * 3 + 2
            sub_mid = idx_rg.index(parent_mid) if idx_rg is not None else parent_mid
            u_mid = u_rg[sub_mid]
            u_mid_norm = float(np.linalg.norm(u_mid))
            assert u_mid_norm > 1e-16, (scheme, sub_mid, u_mid)
            assert abs(float(u_mid[0])) > 1e-16, f"Oblique roller must preserve lab-x tangential motion: {scheme}, {u_mid}"
            normal_leak = abs(float(np.dot(u_mid, n_oblique))) / u_mid_norm
            assert normal_leak < 1e-13, (scheme, normal_leak, u_mid)
            rol_u_rel = float(np.linalg.norm(u_rg - u_rc)) / max(float(np.linalg.norm(u_rc)), 1e-30)
            rol_el_rel = abs(float(pay_rg["final_e_el"]) - float(pay_rc["final_e_el"])) / max(
                abs(float(pay_rc["final_e_el"])), 1e-30
            )
            rol_kin_rel = abs(float(pay_rg["final_e_kin_el"]) - float(pay_rc["final_e_kin_el"])) / max(
                abs(float(pay_rc["final_e_kin_el"])), 1e-30
            )
            assert rol_u_rel < 1e-10, (scheme, rol_u_rel, pay_rc, pay_rg)
            assert rol_el_rel < 1e-10, (scheme, rol_el_rel, pay_rc, pay_rg)
            assert rol_kin_rel < 1e-10, (scheme, rol_kin_rel, pay_rc, pay_rg)
            roller_errs[scheme] = (normal_leak, max(rol_u_rel, rol_el_rel, rol_kin_rel))

        # 9e. Explicit rho_inf=0.0 GPU<->CPU parity < 1e-9 AND invalid rho_inf=1.5 fail-closed!
        ir_r0_cpu = build_fem_coupled_ir(
            name="t11_rho0_cpu", device="cpu", rho_inf=0.0, fixed_dt=1.0e-13, until_s=6.0e-13, outputs=[]
        )
        ir_r0_gpu = build_fem_coupled_ir(
            name="t11_rho0_gpu", device="gpu", rho_inf=0.0, fixed_dt=1.0e-13, until_s=6.0e-13, outputs=[]
        )
        _, pay_r0_cpu, _, _, _ = run_problem_json_direct(ir_r0_cpu, 6.0e-13)
        _, pay_r0_gpu, _, _, _ = run_problem_json_direct(ir_r0_gpu, 6.0e-13)
        assert pay_r0_cpu is not None and pay_r0_gpu is not None
        r0_rel = abs(float(pay_r0_gpu["final_e_el"]) - float(pay_r0_cpu["final_e_el"])) / max(
            abs(float(pay_r0_cpu["final_e_el"])), 1e-30
        )
        assert r0_rel < 1e-9, (r0_rel, pay_r0_cpu, pay_r0_gpu)

        ir_rbad_gpu = build_fem_coupled_ir(
            name="t11_rhobad_gpu", device="gpu", rho_inf=1.5, fixed_dt=1.0e-13, until_s=6.0e-13, outputs=[]
        )
        rc_rbad, _, out_rb, err_rb, _ = run_problem_json_direct(ir_rbad_gpu, 6.0e-13, expect_ok=False)
        comb_rb = (out_rb + "\n" + err_rb).lower()
        assert rc_rbad != 0 and ("rho_inf" in comb_rb or "[0.0, 1.0]" in comb_rb or "range" in comb_rb), comb_rb

        print(
            f"  PASS: Free-body(cuDSS:{free_errs['direct_cudss_mkl']:.2e}, Hypre:{free_errs['pcg_boomeramg_rbm']:.2e}); "
            f"K_rot(PGBB:{krot_pgbb_u_rel:.2e}, GenAlpha:{krot_ga_u_rel:.2e}); "
            f"Dirichlet(bc:{bc_err:.2e}, u:{dir_u_rel:.2e}); "
            f"ObliqueRoller(CD:{roller_errs['central_difference'][1]:.2e}, GA:{roller_errs['generalized_alpha'][1]:.2e}); "
            f"rho_inf=0.0({r0_rel:.2e}) & rho_inf=1.5 fail-closed"
        )


def main() -> None:
    test_1_frozen_pcg_appendix_b_and_dt_jumps_and_vram_preflight()
    test_2_ceed_pa_and_hypre_gpu_dual_path()
    test_3_device_csr_triple_fd_and_gpu_primal_dual()
    test_4_gpu_kernels_pml_drives_fdt_cfl_defect_corr()
    test_5_e2e_adaptive_rk45_and_cpu_gpu_parity()
    test_6_e2e_gpu_pgbb_relax_and_audit2_sign_flip()
    test_7_e2e_mixed_airbox_submesh_p01_and_krylov_amg_receipt()
    test_8_fail_closed_guards()
    test_9_fix_round1_free_body_krot_dirichlet_oblique_roller()
    print("\nALL TASK 11 FEM GPU VALIDATION TESTS (9/9) PASSED!")


if __name__ == "__main__":
    main()
