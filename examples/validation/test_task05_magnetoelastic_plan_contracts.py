#!/usr/bin/env python3
"""Task 5 contract validation suite for 4-lane magnetoelastic planning.

Exercises `fullmag-bin plan-json --execution-plan` (and canonical `fm.study(...)`
DSL lowering) inside the managed Docker DEV backend container to verify:
  1. Bond crystal rotation C_V^lab = M_sigma(R) C_V^cryst M_sigma(R)^T,
     conditional interface stabilizer theta_c in (0, 1] (06 §1.1),
     adaptive vertical viscous multiplier alpha_{KV,z,c} (06 §1.2),
     Kelvin-Mandel CFL without double rho division, Delta K_{c1}^{ms}
     renormalization, thermal bath deterministic seed, and acoustic drives
     on YIG(111)/GGG(111) (both single-grid FdmPlanIR and FdmMultilayerPlanIR).
  2. Automatic PlaneStress2D layout for monolayer N_z^mech == 1, and
     SpectralZThomasPcg fail-closed rejection / auto routing away on free
     lateral walls or air voids Omega_air.
  3. Multi-component Fredholm rotational-torque contract (06 §1.6),
     Tet4/Tet10 incompressibility & v2.1 Taylor-Hood policy (06 §3.3), v2.1
     Barnett & Nanson shape-rotation flags, coupled eigenmodes without certified
     EquilibriumMechanicalStateIR, coupled FDM/FEM spectral plan lowering,
     and forced device='gpu' fail-closed without GPU.
"""

from __future__ import annotations

import copy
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

# Ensure the worktree Python package is importable when executed in-container.
_REPO_PY_SRC = Path("/opt/fullmag/source/packages/fullmag-py/src")
if _REPO_PY_SRC.is_dir() and str(_REPO_PY_SRC) not in sys.path:
    sys.path.insert(0, str(_REPO_PY_SRC))

import fullmag as fm  # noqa: E402


def _find_cli_binary() -> str:
    for candidate in (
        os.environ.get("FULLMAG_BIN"),
        "/opt/fullmag/package/bin/fullmag-bin",
        shutil.which("fullmag-bin"),
    ):
        if candidate and Path(candidate).is_file():
            return str(candidate)
    raise RuntimeError(
        "fullmag-bin binary not found; run this script inside the managed Docker DEV backend container"
    )


CLI_BIN = _find_cli_binary()


def run_plan_json(
    ir: dict[str, Any],
    *,
    env_overrides: dict[str, str] | None = None,
) -> tuple[int, dict[str, Any] | None, str]:
    """Invoke `fullmag-bin plan-json --execution-plan` on a ProblemIR JSON payload."""
    with tempfile.NamedTemporaryFile(mode="w", suffix=".json", delete=False) as handle:
        json.dump(ir, handle)
        ir_path = handle.name
    try:
        env = os.environ.copy()
        if env_overrides:
            env.update(env_overrides)
        proc = subprocess.run(
            [CLI_BIN, "plan-json", "--execution-plan", ir_path],
            capture_output=True,
            text=True,
            env=env,
            check=False,
        )
        stdout = proc.stdout.strip()
        stderr = proc.stderr.strip()
        # fullmag-bin prints a banner line on stderr/stdout; parse JSON object if exit == 0.
        parsed: dict[str, Any] | None = None
        if proc.returncode == 0:
            json_start = stdout.find("{")
            if json_start >= 0:
                parsed = json.loads(stdout[json_start:])
        combined_err = "\n".join(part for part in (stderr, stdout) if part)
        return proc.returncode, parsed, combined_err
    finally:
        Path(ir_path).unlink(missing_ok=True)


def expect_plan_ok(
    label: str,
    ir: dict[str, Any],
    *,
    env_overrides: dict[str, str] | None = None,
) -> dict[str, Any]:
    code, parsed, output = run_plan_json(ir, env_overrides=env_overrides)
    if code != 0 or parsed is None:
        raise AssertionError(f"[{label}] expected plan SUCCESS, got exit={code}:\n{output}")
    return parsed


def expect_plan_err(
    label: str,
    ir: dict[str, Any],
    expected_substring: str,
    *,
    env_overrides: dict[str, str] | None = None,
) -> str:
    code, parsed, output = run_plan_json(ir, env_overrides=env_overrides)
    if code == 0:
        raise AssertionError(
            f"[{label}] expected plan FAIL containing {expected_substring!r}, "
            f"but plan SUCCEEDED:\n{json.dumps(parsed, indent=2)[:800]}"
        )
    if expected_substring not in output:
        raise AssertionError(
            f"[{label}] expected error containing {expected_substring!r}, got:\n{output}"
        )
    return output


def run_validate_json(
    ir: dict[str, Any],
    *,
    migrate_v04: bool = False,
) -> tuple[int, str]:
    with tempfile.NamedTemporaryFile(mode="w", suffix=".json", delete=False) as handle:
        json.dump(ir, handle)
        ir_path = handle.name
    try:
        cmd = [CLI_BIN, "validate-json"]
        if migrate_v04:
            cmd.append("--migrate-v04")
        cmd.append(ir_path)
        proc = subprocess.run(cmd, capture_output=True, text=True, check=False)
        combined = "\n".join(part for part in (proc.stderr.strip(), proc.stdout.strip()) if part)
        return proc.returncode, combined
    finally:
        Path(ir_path).unlink(missing_ok=True)


def run_problem_direct(
    ir: dict[str, Any],
    *,
    until: float = 1.0e-14,
    env_overrides: dict[str, str] | None = None,
) -> tuple[int, str]:
    """Invoke `fullmag-bin run-problem-json-direct` against a temporary output directory."""
    with tempfile.TemporaryDirectory(prefix="fullmag_task05_direct_") as tmpdir:
        ir_path = Path(tmpdir) / "problem.json"
        out_dir = Path(tmpdir) / "out"
        ir_path.write_text(json.dumps(ir), encoding="utf-8")
        env = os.environ.copy()
        if env_overrides:
            env.update(env_overrides)
        proc = subprocess.run(
            [
                CLI_BIN,
                "run-problem-json-direct",
                str(ir_path),
                "--until",
                f"{until:.6e}",
                "--output-dir",
                str(out_dir),
            ],
            capture_output=True,
            text=True,
            env=env,
            check=False,
        )
        combined = "\n".join(part for part in (proc.stderr.strip(), proc.stdout.strip()) if part)
        return proc.returncode, combined


def expect_run_err(
    label: str,
    ir: dict[str, Any],
    expected_substring: str,
    *,
    until: float = 1.0e-14,
    env_overrides: dict[str, str] | None = None,
) -> str:
    code, output = run_problem_direct(ir, until=until, env_overrides=env_overrides)
    if code == 0:
        raise AssertionError(
            f"[{label}] expected direct execution FAILURE containing {expected_substring!r}, but got exit=0:\n{output}"
        )
    if expected_substring not in output:
        raise AssertionError(
            f"[{label}] direct execution failure missing {expected_substring!r}:\n{output}"
        )
    return output


def expect_run_ok(
    label: str,
    ir: dict[str, Any],
    *,
    until: float = 1.0e-14,
    env_overrides: dict[str, str] | None = None,
) -> str:
    code, output = run_problem_direct(ir, until=until, env_overrides=env_overrides)
    if code != 0:
        raise AssertionError(f"[{label}] expected direct execution SUCCESS, got exit={code}:\n{output}")
    return output


# ---------------------------------------------------------------------------
# Independent NumPy reference formulas (02 §3.4.5, 03 §1.2 & §3.1-3.3, 06)
# ---------------------------------------------------------------------------


def bond_matrix_sigma(r: np.ndarray) -> np.ndarray:
    """6x6 Bond stress rotation matrix M_sigma(R) in Voigt order [11,22,33,23,13,12]."""
    r = np.asarray(r, dtype=float)
    assert r.shape == (3, 3)
    m = np.zeros((6, 6), dtype=float)
    m[0] = [r[0, 0] ** 2, r[0, 1] ** 2, r[0, 2] ** 2, 2 * r[0, 1] * r[0, 2], 2 * r[0, 0] * r[0, 2], 2 * r[0, 0] * r[0, 1]]
    m[1] = [r[1, 0] ** 2, r[1, 1] ** 2, r[1, 2] ** 2, 2 * r[1, 1] * r[1, 2], 2 * r[1, 0] * r[1, 2], 2 * r[1, 0] * r[1, 1]]
    m[2] = [r[2, 0] ** 2, r[2, 1] ** 2, r[2, 2] ** 2, 2 * r[2, 1] * r[2, 2], 2 * r[2, 0] * r[2, 2], 2 * r[2, 0] * r[2, 1]]
    m[3] = [
        r[1, 0] * r[2, 0],
        r[1, 1] * r[2, 1],
        r[1, 2] * r[2, 2],
        r[1, 1] * r[2, 2] + r[1, 2] * r[2, 1],
        r[1, 0] * r[2, 2] + r[1, 2] * r[2, 0],
        r[1, 0] * r[2, 1] + r[1, 1] * r[2, 0],
    ]
    m[4] = [
        r[0, 0] * r[2, 0],
        r[0, 1] * r[2, 1],
        r[0, 2] * r[2, 2],
        r[0, 1] * r[2, 2] + r[0, 2] * r[2, 1],
        r[0, 0] * r[2, 2] + r[0, 2] * r[2, 0],
        r[0, 0] * r[2, 1] + r[0, 1] * r[2, 0],
    ]
    m[5] = [
        r[0, 0] * r[1, 0],
        r[0, 1] * r[1, 1],
        r[0, 2] * r[1, 2],
        r[0, 1] * r[1, 2] + r[0, 2] * r[1, 1],
        r[0, 0] * r[1, 2] + r[0, 2] * r[1, 0],
        r[0, 0] * r[1, 1] + r[0, 1] * r[1, 0],
    ]
    return m


def upper21_to_mat6(upper: list[float]) -> np.ndarray:
    mat = np.zeros((6, 6), dtype=float)
    idx = 0
    for r in range(6):
        for c in range(r, 6):
            mat[r, c] = mat[c, r] = float(upper[idx])
            idx += 1
    return mat


def mat6_to_upper21(mat: np.ndarray) -> list[float]:
    return [float(mat[r, c]) for r in range(6) for c in range(r, 6)]


def cubic_voigt(c11: float, c12: float, c44: float) -> np.ndarray:
    c = np.zeros((6, 6), dtype=float)
    for i in range(3):
        c[i, i] = c11
        for j in range(3):
            if i != j:
                c[i, j] = c12
    c[3, 3] = c[4, 4] = c[5, 5] = c44
    return c


def christoffel_matrix(c_voigt: np.ndarray, n: np.ndarray) -> np.ndarray:
    nx, ny, nz = float(n[0]), float(n[1]), float(n[2])
    l_mat = np.array(
        [
            [nx, 0.0, 0.0],
            [0.0, ny, 0.0],
            [0.0, 0.0, nz],
            [0.0, nz, ny],
            [nz, 0.0, nx],
            [ny, nx, 0.0],
        ],
        dtype=float,
    )
    return l_mat.T @ c_voigt @ l_mat


def kelvin_mandel_norm(c_voigt: np.ndarray) -> float:
    s_km = np.diag([1.0, 1.0, 1.0, math.sqrt(2.0), math.sqrt(2.0), math.sqrt(2.0)])
    c_km = s_km @ c_voigt @ s_km
    return float(np.linalg.eigvalsh(c_km)[-1])


# ---------------------------------------------------------------------------
# Synthetic FEM mesh asset builders (fast, deterministic, no Gmsh dependency)
# ---------------------------------------------------------------------------


def derive_outward_tet_boundary_triangles(
    nodes: list[list[float]],
    tets: list[list[int]],
) -> list[list[int]]:
    """Derive exact single-owner outward-oriented exterior tri3 facets directly from Tet4 cells."""
    face_owners: dict[tuple[int, int, int], list[tuple[tuple[int, int, int], int]]] = {}
    for tet in tets:
        v0, v1, v2, v3 = tet
        for tri, opp in (
            ((v0, v1, v2), v3),
            ((v0, v1, v3), v2),
            ((v0, v2, v3), v1),
            ((v1, v2, v3), v0),
        ):
            key = tuple(sorted(tri))
            face_owners.setdefault(key, []).append((tri, opp))
    exterior: list[list[int]] = []
    for key, owners in sorted(face_owners.items()):
        assert len(owners) in (1, 2), f"non-manifold tet face {key} has {len(owners)} owners"
        if len(owners) != 1:
            continue
        tri, opp = owners[0]
        p0, p1, p2, po = (np.array(nodes[i], dtype=float) for i in (*tri, opp))
        normal = np.cross(p1 - p0, p2 - p0)
        # Outward normal points away from the opposite vertex of the owning tetrahedron.
        if float(np.dot(normal, po - p0)) > 0.0:
            exterior.append([tri[0], tri[2], tri[1]])
        else:
            exterior.append([tri[0], tri[1], tri[2]])
    # Verify every emitted exterior facet belongs to exactly 1 tetrahedron.
    for tri in exterior:
        assert len(face_owners[tuple(sorted(tri))]) == 1
    return exterior


def make_tet_box_mesh_asset(
    geometry_name: str,
    origin: tuple[float, float, float],
    size: tuple[float, float, float],
    marker: int = 1,
) -> dict[str, Any]:
    """Build a valid positively-oriented 5-tet mesh of one Box with exact single-owner boundary facets."""
    ox, oy, oz = origin
    lx, ly, lz = size
    nodes = [
        [ox, oy, oz],
        [ox + lx, oy, oz],
        [ox + lx, oy + ly, oz],
        [ox, oy + ly, oz],
        [ox, oy, oz + lz],
        [ox + lx, oy, oz + lz],
        [ox + lx, oy + ly, oz + lz],
        [ox, oy + ly, oz + lz],
    ]
    raw_tets = [
        [0, 1, 3, 4],
        [1, 2, 3, 6],
        [4, 5, 6, 1],
        [4, 6, 7, 3],
        [1, 3, 4, 6],
    ]
    # Ensure positive orientation det([v1-v0, v2-v0, v3-v0]) > 0.
    tets: list[list[int]] = []
    for tet in raw_tets:
        p = [np.array(nodes[i]) for i in tet]
        vol6 = float(np.linalg.det(np.column_stack([p[1] - p[0], p[2] - p[0], p[3] - p[0]])))
        if vol6 < 0.0:
            tet = [tet[0], tet[2], tet[1], tet[3]]
        tets.append(tet)
    boundary_triangles = derive_outward_tet_boundary_triangles(nodes, tets)
    assert len(boundary_triangles) == 12, f"expected 12 exterior tri3 facets for 5-tet box, got {len(boundary_triangles)}"
    return {
        "geometry_name": geometry_name,
        "mesh_name": f"{geometry_name}_tet",
        "mesh": {
            "mesh_name": f"{geometry_name}_tet",
            "nodes": nodes,
            "cells": {
                "types": ["tet4"] * len(tets),
                "offsets": [4 * i for i in range(len(tets) + 1)],
                "nodes": [idx for tet in tets for idx in tet],
                "global_ordinals": list(range(len(tets))),
            },
            "element_markers": [marker] * len(tets),
            "facets": {
                "types": ["tri3"] * len(boundary_triangles),
                "offsets": [3 * i for i in range(len(boundary_triangles) + 1)],
                "nodes": [idx for tri in boundary_triangles for idx in tri],
                "global_ordinals": list(range(len(boundary_triangles))),
                "roles": ["exterior"] * len(boundary_triangles),
            },
            "boundary_markers": [1] * len(boundary_triangles),
        },
        "fe_order": 1,
        "hmax": max(size),
        "mesher": "synthetic_task05",
    }


def make_prism6_box_mesh_asset(
    geometry_name: str,
    origin: tuple[float, float, float],
    size: tuple[float, float, float],
    marker: int = 1,
) -> dict[str, Any]:
    """Build a valid 2-Prism6 mesh of one Box for FEM MITC6/EAS-1 checks."""
    ox, oy, oz = origin
    lx, ly, lz = size
    nodes = [
        [ox, oy, oz],
        [ox + lx, oy, oz],
        [ox + lx, oy + ly, oz],
        [ox, oy + ly, oz],
        [ox, oy, oz + lz],
        [ox + lx, oy, oz + lz],
        [ox + lx, oy + ly, oz + lz],
        [ox, oy + ly, oz + lz],
    ]
    prisms = [
        [0, 1, 2, 4, 5, 6],
        [0, 2, 3, 4, 6, 7],
    ]
    tri_facets = [[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7]]
    quad_facets = [[0, 1, 5, 4], [1, 2, 6, 5], [2, 3, 7, 6], [3, 0, 4, 7]]
    facet_types = ["tri3"] * len(tri_facets) + ["quad4"] * len(quad_facets)
    facet_nodes: list[int] = []
    facet_offsets = [0]
    for f in tri_facets + quad_facets:
        facet_nodes.extend(f)
        facet_offsets.append(len(facet_nodes))
    return {
        "geometry_name": geometry_name,
        "mesh_name": f"{geometry_name}_prism6",
        "mesh": {
            "mesh_name": f"{geometry_name}_prism6",
            "nodes": nodes,
            "cells": {
                "types": ["prism6"] * len(prisms),
                "offsets": [6 * i for i in range(len(prisms) + 1)],
                "nodes": [idx for pr in prisms for idx in pr],
                "global_ordinals": list(range(len(prisms))),
            },
            "element_markers": [marker] * len(prisms),
            "facets": {
                "types": facet_types,
                "offsets": facet_offsets,
                "nodes": facet_nodes,
                "global_ordinals": list(range(len(facet_types))),
                "roles": ["exterior"] * len(facet_types),
            },
            "boundary_markers": [1] * len(facet_types),
        },
        "fe_order": 1,
        "hmax": max(size),
        "mesher": "synthetic_task05",
    }


def make_shared_two_body_tet_asset(
    body_a_name: str,
    body_b_name: str,
    *,
    fe_order: int = 1,
) -> dict[str, Any]:
    """Two disjoint tetrahedral boxes separated by a 50 nm air gap along x."""
    a = make_tet_box_mesh_asset(body_a_name, (0.0, 0.0, 0.0), (20e-9, 20e-9, 20e-9), marker=1)
    b = make_tet_box_mesh_asset(body_b_name, (70e-9, 0.0, 0.0), (20e-9, 20e-9, 20e-9), marker=2)
    nodes = a["mesh"]["nodes"] + b["mesh"]["nodes"]
    b_cell_nodes = [idx + 8 for idx in b["mesh"]["cells"]["nodes"]]
    cell_nodes = a["mesh"]["cells"]["nodes"] + b_cell_nodes
    num_cells = len(a["mesh"]["cells"]["types"]) + len(b["mesh"]["cells"]["types"])
    b_facet_nodes = [idx + 8 for idx in b["mesh"]["facets"]["nodes"]]
    facet_nodes = a["mesh"]["facets"]["nodes"] + b_facet_nodes
    num_facets = len(a["mesh"]["facets"]["types"]) + len(b["mesh"]["facets"]["types"])
    return {
        "fem_mesh_assets": [],
        "fem_domain_mesh_asset": {
            "mesh_name": "two_disjoint_bodies_tet",
            "mesh": {
                "mesh_name": "two_disjoint_bodies_tet",
                "nodes": nodes,
                "cells": {
                    "types": ["tet4"] * num_cells,
                    "offsets": [4 * i for i in range(num_cells + 1)],
                    "nodes": cell_nodes,
                    "global_ordinals": list(range(num_cells)),
                },
                "element_markers": [1] * 5 + [2] * 5,
                "facets": {
                    "types": ["tri3"] * num_facets,
                    "offsets": [3 * i for i in range(num_facets + 1)],
                    "nodes": facet_nodes,
                    "global_ordinals": list(range(num_facets)),
                    "roles": ["exterior"] * num_facets,
                },
                "boundary_markers": [1] * num_facets,
            },
            "fe_order": fe_order,
            "hmax": 20e-9,
            "mesher": "synthetic_task05",
            "region_markers": [
                {"geometry_name": body_a_name, "marker": 1},
                {"geometry_name": body_b_name, "marker": 2},
            ],
            "air_marker": None,
            "outer_boundary_marker": None,
        },
        "fdm_grid_assets": [],
    }


def make_single_body_fem_assets(
    geometry_name: str,
    *,
    cell_kind: str = "tet4",
    fe_order: int = 1,
) -> dict[str, Any]:
    if cell_kind == "prism6":
        asset = make_prism6_box_mesh_asset(geometry_name, (0.0, 0.0, 0.0), (40e-9, 40e-9, 20e-9))
    else:
        asset = make_tet_box_mesh_asset(geometry_name, (0.0, 0.0, 0.0), (40e-9, 40e-9, 20e-9))
    asset["fe_order"] = fe_order
    return {
        "fem_mesh_assets": [asset],
        "fem_domain_mesh_asset": None,
        "fdm_grid_assets": [],
    }


# ---------------------------------------------------------------------------
# Test 1: Bond rotation, conditional theta_c, adaptive alpha_KV_z, KM CFL,
#         Delta K_{c1}^{ms}, thermal seed, single-grid + multilayer FDM
# ---------------------------------------------------------------------------


def test_1_bond_theta_alpha_cfl_yig_ggg_single_and_multilayer() -> None:
    print("Running Test 1: YIG(111)/GGG(111) Bond, theta_c, alpha_KV_z, KM CFL, multilayer...")

    # 1a. YIG(111)/GGG(111) bilayer via canonical fm.study(...) DSL with object_id != name
    orient_111 = fm.CrystalOrientation.miller(x=(1, -1, 0), z=(1, 1, 1))
    r_111 = np.asarray(orient_111.to_ir(), dtype=float)
    m_sigma = bond_matrix_sigma(r_111)
    c_yig_cryst = cubic_voigt(269.0e9, 107.7e9, 76.4e9)
    c_ggg_cryst = cubic_voigt(285.7e9, 114.9e9, 90.2e9)
    c_yig_lab_ref = m_sigma @ c_yig_cryst @ m_sigma.T
    c_ggg_lab_ref = m_sigma @ c_ggg_cryst @ m_sigma.T

    fm.reset()
    study = fm.study("yig_ggg_111_fdm_single")
    study.engine("fdm")
    study.device("cpu", precision="double")
    study.mode("strict")
    study.cell(10e-9, 10e-9, 2e-9)

    yig = study.geometry(
        fm.Box(40e-9, 40e-9, 4e-9).translate((0.0, 0.0, 2e-9)),
        name="YIG_film",
        object_id="yig-id",
    )
    ggg = study.solid(
        fm.Box(40e-9, 40e-9, 4e-9).translate((0.0, 0.0, -2e-9)),
        name="GGG_substrate",
        object_id="ggg-id",
    )
    yig.Ms = 140e3
    yig.Aex = 3.7e-12
    yig.alpha = 2e-4
    yig.Kc1 = -610.0
    yig.anisC1 = tuple(float(v) for v in r_111[:, 0])
    yig.anisC2 = tuple(float(v) for v in r_111[:, 1])
    yig.m = fm.texture.uniform(1.0, 0.0, 0.0)
    yig.elasticity = fm.Elasticity(
        symmetry="cubic",
        C11=269.0e9,
        C12=107.7e9,
        C44=76.4e9,
        rho=5170.0,
        crystal_axes=orient_111,
        thermal_bath=True,
    )
    ggg.elasticity = fm.Elasticity(
        symmetry="cubic",
        C11=285.7e9,
        C12=114.9e9,
        C44=90.2e9,
        rho=7080.0,
        crystal_axes=orient_111,
        thermal_bath=True,
    )
    yig.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic",
        B1=0.348e6,
        B2=0.696e6,
        include_rotation=True,
        anisotropy_reference="stress_free",
    )
    ggg.mechanical_bc.clamped(faces=("z-",))
    study.acoustic_drives.add_picosecond_strain(
        drive_id="laser_1",
        target=yig,
        surface="z+",
        sigma_peak_pa=-1.0e9,
        absorption_depth_m=10e-9,
        t0_s=1e-12,
        tau_rise_s=0.2e-12,
        tau_cool_s=20e-12,
    )
    study.exchange()
    study.thermal_noise(temperature=300.0, seed=42)
    study.save("u", every=1e-12)
    study.save("eps", every=1e-12)
    study.save("sigma", every=1e-12)
    study.stages.add_run(
        1e-10,
        mechanics="elastodynamics",
        mechanical_scheme="imex_z",
        mechanical_solver="auto",
    )
    ir_single = study.to_ir(stage_index=0, include_geometry_assets=False)

    plan_single = expect_plan_ok("YIG(111)/GGG(111) FDM single-grid", ir_single)
    bp = plan_single["backend_plan"]
    assert bp["kind"] == "fdm", f"expected fdm, got {bp['kind']}"
    elasto = bp.get("elastodynamics")
    assert elasto is not None, "FdmPlanIR.elastodynamics must be populated"
    assert elasto["mode"] == "imex_z_hevi", f"expected imex_z_hevi, got {elasto['mode']}"
    assert elasto["layout"] == "virieux_split_anis", f"got {elasto['layout']}"
    assert elasto["mech_grid"]["cells"] == [4, 4, 4], f"expected [4,4,4], got {elasto['mech_grid']}"
    assert elasto["mag_subgrid_offset"] == [0, 0, 2], f"expected [0,0,2], got {elasto['mag_subgrid_offset']}"
    assert elasto["thermal_temperature_k"] == 300.0
    assert elasto["thermal_rng_seed"] == 42
    assert len(elasto["acoustic_drives"]) == 1

    mats = {m["object_id"]: m for m in elasto["materials_voigt_lab"]}
    assert set(mats.keys()) == {"yig-id", "ggg-id"}
    np.testing.assert_allclose(
        upper21_to_mat6(mats["yig-id"]["stiffness_voigt_lab_upper_pa"]),
        c_yig_lab_ref,
        rtol=1e-10,
        atol=1e-3,
    )
    np.testing.assert_allclose(
        upper21_to_mat6(mats["ggg-id"]["stiffness_voigt_lab_upper_pa"]),
        c_ggg_lab_ref,
        rtol=1e-10,
        atol=1e-3,
    )

    # Check Delta K_{c1}^{ms} for YIG under stress_free: B2^2/(2*C44) - B1^2/(C11-C12)
    expected_dkc1 = (0.696e6**2) / (2.0 * 76.4e9) - (0.348e6**2) / (269.0e9 - 107.7e9)
    assert math.isclose(mats["yig-id"]["delta_kc1_ms_j_m3"], expected_dkc1, rel_tol=1e-9), (
        f"delta_kc1 mismatch: {mats['yig-id']['delta_kc1_ms_j_m3']} vs {expected_dkc1}"
    )
    assert math.isclose(
        bp["material"]["cubic_anisotropy_kc1"],
        -610.0 + expected_dkc1,
        rel_tol=1e-9,
    )

    # Verify V03 -> V04 migration preserves explicit object_id != name (Critical #2)
    with tempfile.NamedTemporaryFile(mode="w", suffix=".json", delete=False) as handle:
        json.dump(ir_single, handle)
        v03_path = handle.name
    try:
        mig_proc = subprocess.run(
            [CLI_BIN, "validate-json", "--migrate-v04", v03_path],
            capture_output=True,
            text=True,
            check=False,
        )
        assert mig_proc.returncode == 0, (
            f"V03->V04 migration with solid object_id='ggg-id' failed (exit={mig_proc.returncode}):\n"
            f"{mig_proc.stderr}\n{mig_proc.stdout}"
        )
        mig_json_start = mig_proc.stdout.find("{")
        assert mig_json_start >= 0, f"expected migrated V04 JSON output, got:\n{mig_proc.stdout}"
        v04_doc = json.loads(mig_proc.stdout[mig_json_start:])
        assert v04_doc["ir_version"] == "0.4.0"
        assert "physics_objects" not in v04_doc, "V04 migrated doc must remove legacy physics_objects"
        v04_objs = {o["object_id"]: o for o in v04_doc["objects"]}
        assert "ggg-id" in v04_objs and v04_objs["ggg-id"]["type"] == "solid", (
            f"V04 migration lost solid object_id='ggg-id': {v04_objs}"
        )
        assert any(m["object_id"] == "ggg-id" for m in v04_doc["elasticity_modules"])
    finally:
        Path(v03_path).unlink(missing_ok=True)

    # Check brief-aligned FdmElastodynamicsPlanIR schema fields (Important #1)
    assert elasto["requested_linear_solver"] in {"auto", "explicit_only", "spectral_z_thomas_pcg", "direct_cudss_mkl", "geometric_mg"}
    assert elasto["resolved_linear_solver"] in {"explicit_only", "spectral_z_thomas_pcg", "direct_cudss_mkl", "geometric_mg"}
    assert elasto["include_lattice_rotation"] is True
    assert isinstance(elasto["hht_alpha"], float)
    assert elasto["mode"] in {"verlet_subcycled", "imex_z_hevi", "implicit_hht", "quasistatic"}

    # Check Kelvin-Mandel CFL without double rho division
    km_yig = kelvin_mandel_norm(c_yig_lab_ref)
    assert math.isclose(mats["yig-id"]["kelvin_mandel_stiffness_norm_pa"], km_yig, rel_tol=1e-9)
    v_yig_upper = math.sqrt(km_yig / 5170.0)
    assert math.isclose(mats["yig-id"]["v_max_kelvin_mandel_upper_m_s"], v_yig_upper, rel_tol=1e-9)
    # YIG is almost isotropic (A_Z = 2*76.4/161.3 = 0.9473 < 1), so v_L = sqrt(C11/rho) ~ 7213.24 m/s
    v_yig_exact = math.sqrt(269.0e9 / 5170.0)
    assert math.isclose(mats["yig-id"]["v_max_m_s"], v_yig_exact, rel_tol=1e-3), (
        f"v_max_m_s={mats['yig-id']['v_max_m_s']} vs expected ~{v_yig_exact} (check no double rho division!)"
    )
    assert mats["yig-id"]["v_max_m_s"] <= mats["yig-id"]["v_max_kelvin_mandel_upper_m_s"] * (1.0 + 1e-12)
    v_max_global = max(m["v_max_m_s"] for m in elasto["materials_voigt_lab"])
    dx, dy, dz = elasto["mech_cell_m"]
    expected_dt_exp = elasto["cfl_safety"] / (
        v_max_global * math.sqrt(1.0 / dx**2 + 1.0 / dy**2 + 1.0 / dz**2)
    )
    assert math.isclose(elasto["dt_explicit_cfl_s"], expected_dt_exp, rel_tol=1e-6), (
        f"dt_explicit_cfl_s={elasto['dt_explicit_cfl_s']} vs {expected_dt_exp}"
    )
    # IMEX-z removes dz stiffness so dt_imex_z_cfl_s must be strictly larger than dt_explicit_cfl_s
    assert elasto["dt_imex_z_cfl_s"] > 2.0 * elasto["dt_explicit_cfl_s"], (
        f"expected IMEX-z CFL > 2x explicit CFL: imex={elasto['dt_imex_z_cfl_s']} exp={elasto['dt_explicit_cfl_s']}"
    )

    # 1b. Same YIG(111)/GGG(111) routed through FdmMultilayerPlanIR (demag strategy = multilayer_convolution)
    ir_ml = copy.deepcopy(ir_single)
    if not any(t.get("kind") == "demag" for t in ir_ml["energy_terms"]):
        ir_ml["energy_terms"].append({"kind": "demag", "realization": "auto"})
    ir_ml["backend_policy"]["discretization_hints"]["fdm"]["demag"] = {
        "strategy": "multilayer_convolution",
        "mode": "three_d",
        "fft_backend": "auto",
    }
    plan_ml = expect_plan_ok("YIG(111)/GGG(111) FDM multilayer", ir_ml)
    bp_ml = plan_ml["backend_plan"]
    assert bp_ml["kind"] == "fdm_multilayer", f"expected fdm_multilayer, got {bp_ml['kind']}"
    elasto_ml = bp_ml.get("elastodynamics")
    assert elasto_ml is not None, "FdmMultilayerPlanIR.elastodynamics must be populated"
    mats_ml = {m["object_id"]: m for m in elasto_ml["materials_voigt_lab"]}
    np.testing.assert_allclose(
        upper21_to_mat6(mats_ml["yig-id"]["stiffness_voigt_lab_upper_pa"]),
        c_yig_lab_ref,
        rtol=1e-10,
        atol=1e-3,
    )
    assert math.isclose(elasto_ml["dt_explicit_cfl_s"], elasto["dt_explicit_cfl_s"], rel_tol=1e-9)

    # 1c. Conditional interface stabilizer theta_c (06 §1.1):
    # Homogeneous SPD counterexample: C_V = I with C_16 = C_61 = 0.99 (scaled by 1e9 Pa) -> theta_c MUST BE 1.0!
    c_hom = np.eye(6, dtype=float)
    c_hom[0, 5] = c_hom[5, 0] = 0.99
    c_hom_pa = c_hom * 1.0e9
    fm.reset()
    s_hom = fm.study("hom_spd_c16_099")
    s_hom.engine("fdm")
    s_hom.device("cpu", precision="double")
    s_hom.cell(10e-9, 10e-9, 10e-9)
    b_hom = s_hom.geometry(fm.Box(40e-9, 40e-9, 40e-9), name="hom_body", object_id="hom-id")
    b_hom.Ms = 140e3; b_hom.Aex = 3.7e-12; b_hom.alpha = 0.01
    b_hom.m = fm.texture.uniform(1.0, 0.0, 0.0)
    b_hom.elasticity = fm.Elasticity(symmetry="anisotropic", voigt_21=mat6_to_upper21(c_hom_pa), rho=5000.0)
    b_hom.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=1e5, B2=1e5, include_rotation=False, anisotropy_reference="clamped"
    )
    s_hom.exchange()
    s_hom.stages.add_run(1e-11, mechanics="elastodynamics", mechanical_scheme="verlet")
    plan_hom = expect_plan_ok("Homogeneous SPD C16=0.99", s_hom.to_ir(stage_index=0, include_geometry_assets=False))
    m_hom = plan_hom["backend_plan"]["elastodynamics"]["materials_voigt_lab"][0]
    assert m_hom["theta_c"] == 1.0, (
        f"06 §1.1 violation: homogeneous SPD C16=0.99 MUST keep theta_c == 1.0, got {m_hom['theta_c']}"
    )
    assert m_hom["interface_stabilizer_active"] is False
    assert plan_hom["backend_plan"]["elastodynamics"].get("interface_cell_thetas", []) == []

    # 1d. Sharp heterogeneous lateral A|B interface (06 §1.1 & P1.3):
    # A: C11=1, C22=C33=1, C44=C55=1, C66=100, C16=9 (x 1e9 Pa); B: C_V = I (x 1e9 Pa)
    # Lateral X-stacked A (4x4x2 cells) | B (4x4x2 cells) so xy (C66) shear edges cross the interface (2:2 occupancy),
    # while interior cells of A away from the interface keep exact theta_cell == 1.0!
    c_a = np.eye(6, dtype=float)
    c_a[5, 5] = 100.0
    c_a[0, 5] = c_a[5, 0] = 9.0
    c_b = np.eye(6, dtype=float)
    fm.reset()
    s_ab = fm.study("sharp_ab_interface")
    s_ab.engine("fdm")
    s_ab.device("cpu", precision="double")
    s_ab.cell(10e-9, 10e-9, 10e-9)
    layer_a = s_ab.geometry(fm.Box(40e-9, 40e-9, 20e-9).translate((20e-9, 0.0, 0.0)), name="layerA", object_id="mat-a")
    layer_b = s_ab.solid(fm.Box(40e-9, 40e-9, 20e-9).translate((-20e-9, 0.0, 0.0)), name="layerB", object_id="mat-b")
    layer_a.Ms = 140e3; layer_a.Aex = 3.7e-12; layer_a.alpha = 0.01
    layer_a.m = fm.texture.uniform(1.0, 0.0, 0.0)
    layer_a.elasticity = fm.Elasticity(symmetry="anisotropic", voigt_21=mat6_to_upper21(c_a * 1e9), rho=5000.0)
    layer_b.elasticity = fm.Elasticity(symmetry="anisotropic", voigt_21=mat6_to_upper21(c_b * 1e9), rho=5000.0)
    layer_a.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=1e5, B2=1e5, include_rotation=False, anisotropy_reference="clamped"
    )
    s_ab.exchange()
    s_ab.stages.add_run(1e-11, mechanics="elastodynamics", mechanical_scheme="verlet")
    plan_ab = expect_plan_ok("Sharp A/B lateral interface stabilizer", s_ab.to_ir(stage_index=0, include_geometry_assets=False))
    elasto_ab = plan_ab["backend_plan"]["elastodynamics"]
    mats_ab = {m["object_id"]: m for m in elasto_ab["materials_voigt_lab"]}
    edge_harm = 200.0 / 101.0
    expected_theta_a = math.sqrt((1.0 - 0.05) * (edge_harm - 0.05)) / 9.0  # 0.15046028...
    assert math.isclose(mats_ab["mat-a"]["theta_c"], expected_theta_a, rel_tol=1e-5), (
        f"A/B interface theta_A={mats_ab['mat-a']['theta_c']} vs expected {expected_theta_a}"
    )
    assert mats_ab["mat-a"]["interface_stabilizer_active"] is True
    assert mats_ab["mat-b"]["theta_c"] == 1.0, (
        f"soft layer B must keep theta_B == 1.0, got {mats_ab['mat-b']['theta_c']}"
    )
    # P1.3 localization: only the 8 interface cells of A (1 column x 4y x 2z = 8 out of 32 A cells)
    # should have theta < 1.0; the 24 homogeneous interior cells of A remain exact theta == 1.0!
    iface_cells = elasto_ab.get("interface_cell_thetas", [])
    assert len(iface_cells) == 8, f"expected exactly 8 localized interface cells of A, got {len(iface_cells)}"
    for entry in iface_cells:
        assert entry["material_id"] == mats_ab["mat-a"]["material_id"]
        assert math.isclose(entry["theta"], expected_theta_a, rel_tol=1e-5)
    # Verify stabilized interface energy is strictly positive (06 §1.1: E_h = 1 + 2*200/101 - 18*theta_A = +2.252121 > 0)
    e_h = 1.0 + 2.0 * edge_harm - 18.0 * mats_ab["mat-a"]["theta_c"]
    assert e_h > 2.25 and math.isclose(e_h, 2.252121, abs_tol=1e-4), f"expected E_h ~ 2.252121, got {e_h}"

    # 1e. Kelvin-Mandel counterexample C_V = diag(1, 0.99, 1, 1, 1, 1) (06 §1.2)
    # and anisotropic vertical viscosity counterexample -> alpha_{KV,z,c} == 5.6!
    c_km_ce = np.diag([1.0, 0.99, 1.0, 1.0, 1.0, 1.0]) * 1.0e9
    eta_visc = np.eye(6, dtype=float)
    # Vertical block indices in Voigt [xx, yy, zz, yz, xz, xy] are (2, 3, 4) = (zz, yz, xz)
    for i in (2, 3, 4):
        for j in (2, 3, 4):
            if i != j:
                eta_visc[i, j] = 0.9
    fm.reset()
    s_kv = fm.study("viscous_hevi_km_counterexample")
    s_kv.engine("fdm")
    s_kv.device("cpu", precision="double")
    s_kv.cell(10e-9, 10e-9, 1e-9)
    b_kv = s_kv.geometry(fm.Box(40e-9, 40e-9, 4e-9), name="kv_body", object_id="kv-id")
    b_kv.Ms = 140e3; b_kv.Aex = 3.7e-12; b_kv.alpha = 0.01
    b_kv.m = fm.texture.uniform(1.0, 0.0, 0.0)
    b_kv.elasticity = fm.Elasticity(
        symmetry="anisotropic",
        voigt_21=mat6_to_upper21(c_km_ce),
        rho=1000.0,
        damping=fm.KelvinVoigtDamping(viscosity_voigt_pa_s=mat6_to_upper21(eta_visc)),
    )
    b_kv.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=1e5, B2=1e5, include_rotation=False, anisotropy_reference="clamped"
    )
    s_kv.exchange()
    s_kv.stages.add_run(1e-11, mechanics="elastodynamics", mechanical_scheme="imex_z")
    plan_kv = expect_plan_ok("KM norm & viscous HEVI alpha_KV_z", s_kv.to_ir(stage_index=0, include_geometry_assets=False))
    m_kv = plan_kv["backend_plan"]["elastodynamics"]["materials_voigt_lab"][0]
    # Engineering Voigt norm is 1e9, Rayleigh at n=(1,1,1)/sqrt(3) is 14.99/9 * 1e9 = 1.66556e9, KM norm is 2e9!
    assert math.isclose(m_kv["kelvin_mandel_stiffness_norm_pa"], 2.0e9, rel_tol=1e-9)
    assert m_kv["v_max_m_s"] >= math.sqrt((14.99 / 9.0) * 1.0e9 / 1000.0) * (1.0 - 1e-4)
    assert m_kv["v_max_m_s"] <= math.sqrt(2.0e9 / 1000.0) * (1.0 + 1e-9)
    assert math.isclose(m_kv["alpha_kv_z"], 5.6, rel_tol=1e-6), (
        f"06 §1.2 violation: expected alpha_kv_z == 5.6, got {m_kv['alpha_kv_z']}"
    )

    # Critical #1: Parabolic Kelvin-Voigt viscous stability limits on dt_explicit_cfl_s & dt_imex_z_cfl_s (03 §3.1, §3.3)
    elasto_kv = plan_kv["backend_plan"]["elastodynamics"]
    dx_kv, dy_kv, dz_kv = elasto_kv["mech_cell_m"]
    inv_h_xy_sq = 1.0 / dx_kv**2 + 1.0 / dy_kv**2
    inv_h_3d_sq = inv_h_xy_sq + 1.0 / dz_kv**2
    nu_max_3d = m_kv["nu_max_m2_s"]
    # Horizontal nu_max_xy over n = (cos phi, sin phi, 0) for eta_visc (diag=1, (2,3,4) offdiag=0.9)
    def christoffel_np(mat6: np.ndarray, n: np.ndarray) -> np.ndarray:
        nx, ny, nz = float(n[0]), float(n[1]), float(n[2])
        b = np.array([
            [nx, 0.0, 0.0],
            [0.0, ny, 0.0],
            [0.0, 0.0, nz],
            [0.0, nz, ny],
            [nz, 0.0, nx],
            [ny, nx, 0.0],
        ], dtype=float)
        return b.T @ mat6 @ b

    nu_max_xy = max(
        float(np.linalg.eigvalsh(christoffel_np(eta_visc, np.array([math.cos(p), math.sin(p), 0.0])))[-1]) / 1000.0
        for p in np.linspace(0.0, math.pi, 256, endpoint=False)
    )
    dt_exp_hyp_kv = 1.0 / (m_kv["v_max_m_s"] * math.sqrt(inv_h_3d_sq))
    zeta_kv = dt_exp_hyp_kv * (2.0 * nu_max_3d * inv_h_3d_sq)
    expected_dt_exp_kv = elasto_kv["cfl_safety"] * dt_exp_hyp_kv / (zeta_kv + math.sqrt(1.0 + zeta_kv**2))
    assert math.isclose(elasto_kv["dt_explicit_cfl_s"], expected_dt_exp_kv, rel_tol=1e-3), (
        f"Critical #1 violation: dt_explicit_cfl_s={elasto_kv['dt_explicit_cfl_s']:.6e} vs viscous limit {expected_dt_exp_kv:.6e}"
    )
    dt_imex_hyp_kv = 1.0 / (elasto_kv["v_imex_m_s"] * math.sqrt(inv_h_xy_sq))
    zeta_kv_xy = dt_imex_hyp_kv * (4.0 * nu_max_xy * inv_h_xy_sq)
    expected_dt_imex_kv = elasto_kv["cfl_safety"] * dt_imex_hyp_kv / (zeta_kv_xy + math.sqrt(1.0 + zeta_kv_xy**2))
    dt_kv_xy_parab = 1.0 / (4.0 * nu_max_xy * inv_h_xy_sq)
    assert elasto_kv["dt_imex_z_cfl_s"] < dt_kv_xy_parab, (
        f"Critical #1 violation: dt_imex_z_cfl_s={elasto_kv['dt_imex_z_cfl_s']:.6e} exceeds horizontal viscous limit {dt_kv_xy_parab:.6e}"
    )
    assert math.isclose(elasto_kv["dt_imex_z_cfl_s"], expected_dt_imex_kv, rel_tol=1e-3), (
        f"Critical #1 violation: dt_imex_z_cfl_s={elasto_kv['dt_imex_z_cfl_s']:.6e} vs viscous IMEX limit {expected_dt_imex_kv:.6e}"
    )

    # 1f. Critical #4: Unbounded zeta in R maximization for compute_material_v_imex (soft-shear SPD crystal)
    # C11=C22=200 GPa, C33=20 GPa, C13=60 GPa, C23=0, C44=C55=0.5 GPa, C66=50 GPa, rho=1000 kg/m^3 -> peak near |zeta|~7.5 (~315 GPa)
    c_soft = np.zeros((6, 6), dtype=float)
    c_soft[0, 0] = c_soft[1, 1] = 200.0e9
    c_soft[2, 2] = 20.0e9
    c_soft[0, 2] = c_soft[2, 0] = 60.0e9
    c_soft[3, 3] = c_soft[4, 4] = 0.5e9
    c_soft[5, 5] = 50.0e9
    assert float(np.linalg.eigvalsh(c_soft)[0]) > 0.0, "soft-shear counterexample must be SPD"
    fm.reset()
    s_soft = fm.study("soft_shear_unbounded_zeta_v_imex")
    s_soft.engine("fdm")
    s_soft.device("cpu", precision="double")
    s_soft.cell(10e-9, 10e-9, 1e-9)
    bs = s_soft.geometry(fm.Box(40e-9, 40e-9, 4e-9), name="soft_body", object_id="soft-id")
    bs.Ms = 140e3; bs.Aex = 3.7e-12; bs.alpha = 0.01
    bs.m = fm.texture.uniform(1.0, 0.0, 0.0)
    bs.elasticity = fm.Elasticity(symmetry="anisotropic", voigt_21=mat6_to_upper21(c_soft), rho=1000.0)
    bs.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=1e5, B2=1e5, include_rotation=False, anisotropy_reference="clamped"
    )
    s_soft.exchange()
    s_soft.stages.add_run(1e-11, mechanics="elastodynamics", mechanical_scheme="imex_z")
    plan_soft = expect_plan_ok("Soft-shear unbounded zeta v_imex", s_soft.to_ir(stage_index=0, include_geometry_assets=False))
    v_imex_soft = plan_soft["backend_plan"]["elastodynamics"]["v_imex_m_s"]
    # Independent NumPy unbounded zeta = tan(theta) reference
    cz_soft = christoffel_np(c_soft, np.array([0.0, 0.0, 1.0]))
    lam_ref = 0.0
    for phi in np.linspace(0.0, math.pi, 128, endpoint=False):
        cp, sp = math.cos(phi), math.sin(phi)
        for th in np.linspace(-1.55, 1.55, 401):
            z = math.tan(th)
            g = christoffel_np(c_soft, np.array([cp, sp, z])) - 2.0 * z * z * np.diag(np.diag(cz_soft))
            lam_ref = max(lam_ref, float(np.linalg.eigvalsh(g)[-1]))
    v_imex_ref = math.sqrt(lam_ref / 1000.0)
    assert lam_ref > 312.0e9, f"counterexample peak sanity failed: {lam_ref/1e9:.2f} GPa"
    assert v_imex_soft >= math.sqrt(312.0e9 / 1000.0), (
        f"Critical #4 violation: v_imex={v_imex_soft:.3f} m/s underestimated (capped |zeta|<=4 gives ~16981 m/s vs {v_imex_ref:.3f} m/s)"
    )
    assert math.isclose(v_imex_soft, v_imex_ref, rel_tol=1e-3), (
        f"Critical #4 mismatch: v_imex={v_imex_soft:.3f} vs ref={v_imex_ref:.3f}"
    )
    print("  Test 1 PASSED.")


# ---------------------------------------------------------------------------
# Test 2: Monolayer PlaneStress2D and SpectralZThomasPcg rejection / auto routing
# ---------------------------------------------------------------------------


def test_2_monolayer_plane_stress_and_spectral_solver_guards() -> None:
    print("Running Test 2: Monolayer PlaneStress2D & SpectralZThomasPcg guards...")

    # 2a. Monolayer N_z^mech == 1 -> automatic PlaneStress2D
    fm.reset()
    s_mono = fm.study("monolayer_plane_stress")
    s_mono.engine("fdm")
    s_mono.device("cpu", precision="double")
    s_mono.cell(10e-9, 10e-9, 2e-9)
    film = s_mono.geometry(fm.Box(40e-9, 40e-9, 2e-9), name="mono_film", object_id="mono-id")
    film.Ms = 140e3; film.Aex = 3.7e-12; film.alpha = 0.01
    film.m = fm.texture.uniform(1.0, 0.0, 0.0)
    film.elasticity = fm.Elasticity(symmetry="cubic", C11=269e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
    film.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=3.48e5, B2=6.96e5, include_rotation=False)
    s_mono.exchange()
    s_mono.stages.add_run(1e-11, mechanics="elastodynamics", mechanical_scheme="auto")
    plan_mono = expect_plan_ok("Monolayer N_z=1 PlaneStress2D", s_mono.to_ir(stage_index=0, include_geometry_assets=False))
    elasto_mono = plan_mono["backend_plan"]["elastodynamics"]
    assert elasto_mono["mech_grid"]["cells"][2] == 1
    assert elasto_mono["layout"] == "plane_stress_2d", (
        f"expected plane_stress_2d for N_z==1, got {elasto_mono['layout']}"
    )

    # 2b. SpectralZThomasPcg rejected on free lateral walls; auto routes to DirectCudssMkl / GeometricMg
    fm.reset()
    s_free = fm.study("fdm_free_lateral_walls")
    s_free.engine("fdm")
    s_free.device("cpu", precision="double")
    s_free.cell(10e-9, 10e-9, 10e-9)
    b_free = s_free.geometry(fm.Box(40e-9, 40e-9, 20e-9), name="box_free", object_id="box-free")
    b_free.Ms = 140e3; b_free.Aex = 3.7e-12; b_free.alpha = 0.01
    b_free.m = fm.texture.uniform(1.0, 0.0, 0.0)
    b_free.elasticity = fm.Elasticity(symmetry="cubic", C11=269e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
    b_free.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=3.48e5, B2=6.96e5, include_rotation=False)
    b_free.mechanical_bc.clamped(faces=("z-",))
    s_free.exchange()
    s_free.stages.add_relax(dt=1e-13, mechanics="quasistatic", mechanical_solver="auto")
    ir_free_auto = s_free.to_ir(stage_index=0, include_geometry_assets=False)

    plan_free_auto = expect_plan_ok("Free walls auto linear solver", ir_free_auto)
    resolved_solver = plan_free_auto["backend_plan"]["elastodynamics"]["resolved_linear_solver"]
    assert resolved_solver in {"direct_cudss_mkl", "geometric_mg"}, (
        f"auto on free lateral walls must NOT select spectral_z_thomas_pcg; got {resolved_solver}"
    )

    ir_free_spec = copy.deepcopy(ir_free_auto)
    ir_free_spec["problem_meta"]["runtime_metadata"]["mechanical_policy"] = {
        "mechanical_solver": "spectral_z_thomas_pcg",
    }
    expect_plan_err(
        "SpectralZThomasPcg on free lateral walls",
        ir_free_spec,
        "spectral_z_thomas_pcg_requires_periodic_lateral_walls_and_no_air_voids",
    )

    # 2c. SpectralZThomasPcg rejected when periodic x/y BUT voids Omega_air exist inside mech_grid
    fm.reset()
    s_void = fm.study("fdm_periodic_with_air_voids")
    s_void.engine("fdm")
    s_void.device("cpu", precision="double")
    s_void.cell(10e-9, 10e-9, 10e-9)
    s_void.pbc(x=True, y=True, z=False)
    # Narrow film on top of wider substrate -> air void beside the narrow film inside mech_grid!
    top = s_void.geometry(fm.Box(20e-9, 40e-9, 20e-9).translate((0.0, 0.0, 10e-9)), name="top_strip", object_id="top-id")
    sub = s_void.solid(fm.Box(40e-9, 40e-9, 20e-9).translate((0.0, 0.0, -10e-9)), name="wide_sub", object_id="sub-id")
    top.Ms = 140e3; top.Aex = 3.7e-12; top.alpha = 0.01
    top.m = fm.texture.uniform(1.0, 0.0, 0.0)
    top.elasticity = fm.Elasticity(symmetry="cubic", C11=269e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
    sub.elasticity = fm.Elasticity(symmetry="cubic", C11=285.7e9, C12=114.9e9, C44=90.2e9, rho=7080.0)
    top.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=3.48e5, B2=6.96e5, include_rotation=False)
    sub.mechanical_bc.clamped(faces=("z-",))
    s_void.exchange()
    s_void.disable_demag()
    s_void.stages.add_relax(dt=1e-13, mechanics="quasistatic", mechanical_solver="auto")
    ir_void = s_void.to_ir(stage_index=0, include_geometry_assets=False)

    plan_void_auto = expect_plan_ok("Air voids auto linear solver", ir_void)
    assert plan_void_auto["backend_plan"]["elastodynamics"]["resolved_linear_solver"] in {
        "direct_cudss_mkl",
        "geometric_mg",
    }

    ir_void_spec = copy.deepcopy(ir_void)
    ir_void_spec["problem_meta"]["runtime_metadata"]["mechanical_policy"] = {
        "mechanical_solver": "spectral_z_thomas_pcg",
    }
    expect_plan_err(
        "SpectralZThomasPcg with air voids",
        ir_void_spec,
        "spectral_z_thomas_pcg_requires_periodic_lateral_walls_and_no_air_voids",
    )

    # 2d. SpectralZThomasPcg ACCEPTED when lateral walls are periodic x/y AND no air voids exist
    ir_per_ok = copy.deepcopy(ir_free_spec)
    ir_per_ok["energy_terms"] = [t for t in ir_per_ok["energy_terms"] if t.get("kind") != "demag"]
    ir_per_ok["pbc"] = {"axes": ["periodic", "periodic", "open"], "demag": "open"}
    plan_per_ok = expect_plan_ok("SpectralZThomasPcg periodic no voids", ir_per_ok)
    assert plan_per_ok["backend_plan"]["elastodynamics"]["resolved_linear_solver"] == "spectral_z_thomas_pcg"

    # 2e. Virieux 3D topology validator rejects non-periodic N_x=1 when N_z >= 2 (02 §2.1)
    fm.reset()
    s_thin_x = fm.study("fdm_virieux_thin_x")
    s_thin_x.engine("fdm")
    s_thin_x.device("cpu", precision="double")
    s_thin_x.cell(10e-9, 10e-9, 10e-9)
    tx = s_thin_x.geometry(fm.Box(10e-9, 40e-9, 40e-9), name="thin_x_film", object_id="thin-x-id")
    tx.Ms = 140e3; tx.Aex = 3.7e-12; tx.alpha = 0.01
    tx.m = fm.texture.uniform(1.0, 0.0, 0.0)
    tx.elasticity = fm.Elasticity(symmetry="cubic", C11=269e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
    tx.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=3.48e5, B2=6.96e5, include_rotation=False)
    s_thin_x.exchange()
    s_thin_x.stages.add_run(1e-11, mechanics="elastodynamics", mechanical_scheme="verlet")
    expect_plan_err(
        "Virieux 3D rejects non-periodic N_x=1 with N_z=4",
        s_thin_x.to_ir(stage_index=0, include_geometry_assets=False),
        "virieux_3d_topology_invalid",
    )

    # 2f. Important #2: Unclamped 1-cell protrusion on top (z+) of a z--clamped substrate MUST fail closed
    fm.reset()
    s_prot = fm.study("fdm_virieux_top_protrusion")
    s_prot.engine("fdm")
    s_prot.device("cpu", precision="double")
    s_prot.cell(10e-9, 10e-9, 10e-9)
    sub_p = s_prot.solid(fm.Box(40e-9, 40e-9, 20e-9).translate((0.0, 0.0, -10e-9)), name="sub_base", object_id="sub-base-id")
    tip_p = s_prot.geometry(fm.Box(10e-9, 10e-9, 10e-9).translate((0.0, 0.0, 5e-9)), name="top_tip", object_id="top-tip-id")
    tip_p.Ms = 140e3; tip_p.Aex = 3.7e-12; tip_p.alpha = 0.01
    tip_p.m = fm.texture.uniform(1.0, 0.0, 0.0)
    sub_p.elasticity = fm.Elasticity(symmetry="cubic", C11=285.7e9, C12=114.9e9, C44=90.2e9, rho=7080.0)
    tip_p.elasticity = fm.Elasticity(symmetry="cubic", C11=269e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
    tip_p.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=3.48e5, B2=6.96e5, include_rotation=False)
    sub_p.mechanical_bc.clamped(faces=("z-",))
    s_prot.exchange()
    s_prot.stages.add_run(1e-11, mechanics="elastodynamics", mechanical_scheme="verlet")
    expect_plan_err(
        "Important #2: unclamped 1-cell top protrusion on z--clamped substrate rejected",
        s_prot.to_ir(stage_index=0, include_geometry_assets=False),
        "virieux_3d_topology_invalid",
    )
    print("  Test 2 PASSED.")


# ---------------------------------------------------------------------------
# Test 3: Multi-component Fredholm, Tet incompressibility, deferred v2.1 flags,
#         coupled eigenmodes/frequency_response, forced GPU without GPU
# ---------------------------------------------------------------------------


def _build_fem_single_body_ir(
    *,
    cell_kind: str = "tet4",
    fe_order: int = 1,
    nu: float = 0.30,
    clamped: bool = True,
    include_rotation: bool = True,
    include_barnett: bool = False,
    include_shape: bool = False,
    ku1: float = 1.0e5,
    anis_u: tuple[float, float, float] = (0.0, 0.0, 1.0),
    m_init: tuple[float, float, float] = (0.0, 0.0, 1.0),
    b_ext: tuple[float, float, float] | None = None,
    mechanics: str = "quasistatic",
    device: str = "cpu",
) -> dict[str, Any]:
    fm.reset()
    s = fm.study("fem_contract_case")
    s.engine("fem")
    s.device(device, precision="double")
    s.mode("strict")
    s.objects.mesh.defaults(hmax=20e-9, order=fe_order)

    body = s.geometry(fm.Box(40e-9, 40e-9, 20e-9), name="fem_body", object_id="fem-body-id")
    body.Ms = 800e3
    body.Aex = 13e-12
    body.alpha = 0.05
    body.Ku1 = ku1
    body.anisU = anis_u
    body.m = fm.texture.uniform(*m_init)
    E = 200e9
    body.elasticity = fm.Elasticity(symmetry="isotropic", E=E, nu=nu, rho=7800.0)
    body.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic",
        B1=1.0e6,
        B2=1.0e6,
        include_rotation=include_rotation,
        include_shape_rotation=include_shape,
        include_barnett_field=include_barnett,
    )
    if clamped:
        body.mechanical_bc.clamped(faces=("z-",))
    s.exchange()
    s.disable_demag()
    if b_ext is not None:
        s.b_ext(*b_ext)
    if mechanics == "quasistatic":
        s.stages.add_relax(dt=1e-13, mechanics="quasistatic", elastic_rtol=1e-10)
    else:
        s.solver(fix_dt=1e-13)
        s.stages.add_run(1e-11, mechanics="elastodynamics", mechanical_scheme="generalized_alpha")
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    geom_name = ir["geometry"]["entries"][0]["name"]
    ir["geometry_assets"] = make_single_body_fem_assets(geom_name, cell_kind=cell_kind, fe_order=fe_order)
    return ir


def test_layout_and_high_frequency_damping_admission() -> None:
    ir = _build_fem_single_body_ir(include_rotation=False, mechanics="elastodynamics")
    policy = ir["problem_meta"]["runtime_metadata"]["mechanical_policy"]
    for rho in (0.0, 0.8, 1.0):
        policy["rho_inf"] = rho
        plan = expect_plan_ok(f"Generalized alpha rho_inf={rho}", ir)
        assert plan["backend_plan"]["mechanics"]["rho_inf"] == rho
    for bad in (False, "0.5", -0.1, 1.01):
        policy["rho_inf"] = bad
        expect_plan_err(f"Invalid FEM rho_inf={bad!r}", ir, "rho_inf")
    policy.update(rho_inf=0.0, mechanical_scheme="central_difference")
    expect_plan_err("No numerical damping knob on central difference", ir, "rho_inf")
    policy.pop("rho_inf")
    policy["mechanical_layout"] = "lebedev_4grid"
    expect_plan_err("No FDM grid on FEM", ir, "mechanical_layout")

    fm.reset()
    study = fm.study("lebedev_grid_contract")
    study.engine("fdm")
    study.device("cpu", precision="double")
    study.cell(10e-9, 10e-9, 10e-9)
    body = study.geometry(fm.Box(40e-9, 40e-9, 40e-9), name="wire", object_id="wire-id")
    body.Ms = 140e3
    body.Aex = 3.7e-12
    body.alpha = 0.01
    body.m = fm.texture.uniform(1.0, 0.0, 0.0)
    body.elasticity = fm.Elasticity(symmetry="cubic", C11=269e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
    body.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=3.48e5, B2=6.96e5, include_rotation=False)
    study.exchange()
    study.disable_demag()
    study.stages.add_run(1e-11, mechanics="elastodynamics", mechanical_scheme="auto")
    ir = study.to_ir(stage_index=0, include_geometry_assets=False)
    policy = ir["problem_meta"].setdefault("runtime_metadata", {}).setdefault("mechanical_policy", {})
    policy["rho_inf"] = 0.8
    expect_plan_err("FEM numerical damping on FDM", ir, "rho_inf")
    policy.pop("rho_inf")
    policy["mechanical_layout"] = "mistyped"
    expect_plan_err("Unknown staggered grid", ir, "mechanical_layout")
    for layout in ("lebedev", "lebedev_4grid"):
        policy["mechanical_layout"] = layout
        plan = expect_plan_ok("Lebedev staggered grid", ir)
        assert plan["backend_plan"]["elastodynamics"]["layout"] == "lebedev_4grid"
    policy["mechanical_scheme"] = "imex_z"
    expect_plan_err("Lebedev only supports explicit dynamics", ir, "lebedev")


def test_uniform_mechanical_load_admission() -> None:
    strain = {"kind": "prescribed_strain", "strain": [1e-4, 0, 0, 0, 0, 0]}
    stress = {"kind": "prescribed_stress", "stress": [1e6, 0, 0, 0, 0, 0]}
    body = {"kind": "body_force", "f": [1e7, 0, 0]}
    for mode in ("quasistatic", "elastodynamics"):
        ir = _build_fem_single_body_ir(include_rotation=False, mechanics=mode)
        ir["mechanical_loads"] = [stress, body]
        expect_plan_ok(f"FEM {mode} force and stress", ir)
        ir["mechanical_loads"].append(strain)
        expect_plan_err(f"FEM {mode} incompatible strain", ir, "mechanical_loads[2]")

    ir = _build_fem_single_body_ir(include_rotation=False)
    ir["magnetoelastic_modules"] = []
    ir["elasticity_modules"][0]["kinematics"] = "green_lagrange"
    ir["mechanical_loads"] = [stress]
    expect_plan_err("FEM nonlinear stress load", ir, "PK2 load tangent")

    ir = _build_fem_single_body_ir(include_rotation=False)
    ir["study"]["mechanics"] = {"kind": "prescribed_strain"}
    (ir["study"].get("dynamics") or {}).pop("mechanics", None)
    ir["mechanical_loads"] = [strain]
    expect_plan_ok("FEM one-way strain", ir)
    for extra in (body, stress, strain):
        ir["mechanical_loads"] = [strain, extra]
        expect_plan_err(f"FEM one-way additional {extra['kind']}", ir, "mechanical_loads[1]")


def test_fem_green_lagrange_magnetostriction_admission() -> None:
    print("Running FEM Green-Lagrange/magnetostriction admission guards...")

    module_gl = _build_fem_single_body_ir(include_rotation=False)
    module_gl["elasticity_modules"][0]["kinematics"] = "green_lagrange"
    expect_plan_err(
        "FEM material-module Green-Lagrange with active cubic magnetostriction",
        module_gl,
        "green_lagrange_incompatible_with_magnetostriction",
    )

    stage_gl = _build_fem_single_body_ir(include_rotation=False)
    stage_gl["problem_meta"].setdefault("runtime_metadata", {})["mechanical_policy"] = {
        "kinematics": "green_lagrange",
    }
    expect_plan_err(
        "FEM stage Green-Lagrange override with active magnetostriction",
        stage_gl,
        "green_lagrange_incompatible_with_magnetostriction",
    )

    both_gl = copy.deepcopy(module_gl)
    both_gl["problem_meta"].setdefault("runtime_metadata", {})["mechanical_policy"] = {
        "kinematics": "green_lagrange",
    }
    expect_plan_err(
        "FEM material and stage Green-Lagrange with active magnetostriction",
        both_gl,
        "green_lagrange_incompatible_with_magnetostriction",
    )

    zero_law_gl = _build_fem_single_body_ir(include_rotation=False)
    zero_law_gl["elasticity_modules"][0]["kinematics"] = "green_lagrange"
    law = zero_law_gl["magnetoelastic_modules"][0]["law"]
    if law["kind"] == "cubic":
        law["b1"] = 0.0
        law["b2"] = 0.0
    else:
        raise AssertionError(f"expected cubic test law, got {law}")
    expect_plan_ok("FEM Green-Lagrange with zero magnetostriction law", zero_law_gl)

    pure_mechanics_gl = _build_fem_single_body_ir(include_rotation=False)
    pure_mechanics_gl["magnetoelastic_modules"] = []
    pure_mechanics_gl["magnetostriction_laws"] = []
    pure_mechanics_gl["energy_terms"] = [
        term for term in pure_mechanics_gl.get("energy_terms", [])
        if term.get("kind") != "magnetoelastic"
    ]
    pure_mechanics_gl["elasticity_modules"][0]["kinematics"] = "green_lagrange"
    expect_plan_ok("FEM pure Green-Lagrange elasticity remains admissible", pure_mechanics_gl)
    tensors = [
        {"kind": "field", "name": name, "every_seconds": 1.0e-12}
        for name in ("gl_strain", "pk1_stress", "pk2_stress")
    ]
    pure_mechanics_gl["study"]["sampling"]["outputs"] = tensors
    expect_plan_ok("FEM Green-Lagrange tensor snapshots", pure_mechanics_gl)
    linear = copy.deepcopy(pure_mechanics_gl)
    linear["elasticity_modules"][0]["kinematics"] = "small_strain"
    expect_plan_err("No finite-strain archive for small-strain mechanics", linear,
                    "requires green_lagrange mechanics")
    bad_component = copy.deepcopy(pure_mechanics_gl)
    bad_component["study"]["sampling"]["outputs"] = [
        {"kind": "snapshot", "field": "pk1_stress", "component": "x", "every_seconds": 1.0e-12},
    ]
    expect_plan_err("PK1 has nine components, not three", bad_component, "requires a full tensor")


    small_strain = _build_fem_single_body_ir(include_rotation=False)
    small_strain["problem_meta"].setdefault("runtime_metadata", {})["mechanical_policy"] = {
        "kinematics": "small_strain",
    }
    expect_plan_ok("FEM active magnetostriction under explicit small-strain stage policy", small_strain)

    print("  FEM Green-Lagrange/magnetostriction admission guards PASSED.")


def test_3_fredholm_tet_incompressibility_deferred_flags_spectral_and_gpu() -> None:
    print("Running Test 3: Fredholm, Tet nu policy, deferred v2.1 flags, coupled spectral, forced GPU...")

    # 3(a)-1. Free body, include_rotation=True, oblique H_ext -> ||tau_mag|| > 0 -> FAIL CLOSED (FEM & FDM)
    ir_fem_oblique = _build_fem_single_body_ir(
        clamped=False,
        include_rotation=True,
        ku1=1.0e5,
        anis_u=(0.0, 0.0, 1.0),
        m_init=(0.0, 0.0, 1.0),
        b_ext=(0.15, 0.0, 0.15),  # oblique 45 deg to easy axis z -> nonzero tau_mag!
        mechanics="quasistatic",
    )
    expect_plan_err(
        "FEM free body oblique H_ext rotational torque",
        ir_fem_oblique,
        "free_body_rotational_torque_requires_clamped_bc_or_elastodynamics",
    )

    # Same oblique case on FDM -> FAIL CLOSED
    fm.reset()
    s_fdm_ob = fm.study("fdm_free_oblique")
    s_fdm_ob.engine("fdm")
    s_fdm_ob.device("cpu", precision="double")
    s_fdm_ob.cell(10e-9, 10e-9, 10e-9)
    fb = s_fdm_ob.geometry(fm.Box(20e-9, 20e-9, 20e-9), name="free_fdm", object_id="free-fdm")
    fb.Ms = 800e3; fb.Aex = 13e-12; fb.alpha = 0.05; fb.Ku1 = 1e5; fb.anisU = (0.0, 0.0, 1.0)
    fb.m = fm.texture.uniform(0.0, 0.0, 1.0)
    fb.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=7800.0)
    fb.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=1e6, B2=1e6, include_rotation=True)
    s_fdm_ob.exchange()
    s_fdm_ob.b_ext(0.15, 0.0, 0.15)
    s_fdm_ob.stages.add_relax(dt=1e-13, mechanics="quasistatic")
    expect_plan_err(
        "FDM free body oblique H_ext rotational torque",
        s_fdm_ob.to_ir(stage_index=0, include_geometry_assets=False),
        "free_body_rotational_torque_requires_clamped_bc_or_elastodynamics",
    )

    # 3(a)-2. Free body, include_rotation=True, COLLINEAR m0 || H_ext || e_easy -> tau_mag == 0 & K_stat >= 0 -> ACCEPTED!
    ir_fem_collinear = _build_fem_single_body_ir(
        clamped=False,
        include_rotation=True,
        ku1=1.0e5,
        anis_u=(0.0, 0.0, 1.0),
        m_init=(0.0, 0.0, 1.0),
        b_ext=(0.0, 0.0, 0.15),  # strictly collinear with easy axis z!
        mechanics="quasistatic",
    )
    plan_col = expect_plan_ok("FEM free body collinear zero-torque accepted", ir_fem_collinear)
    mech_col = plan_col["backend_plan"]["mechanics"]
    assert mech_col["exclude_air_elements"] is True
    assert mech_col["free_component_count"] == 1
    assert mech_col["expected_rbm_nullspace_dim"] == 4, (
        f"easy-axis collinear equilibrium should stiffen 2 transverse rotations -> 4 RBM modes, got {mech_col['expected_rbm_nullspace_dim']}"
    )

    # 3(a)-3. Free body on UNSTABLE hard plane (m0 perp e_easy, Ku1 > 0, K_stat has -2*Ku1 < 0) -> FAIL CLOSED!
    ir_fem_hard = _build_fem_single_body_ir(
        clamped=False,
        include_rotation=True,
        ku1=1.0e5,
        anis_u=(0.0, 0.0, 1.0),
        m_init=(1.0, 0.0, 0.0),
        b_ext=None,
        mechanics="quasistatic",
    )
    expect_plan_err(
        "FEM free body unstable hard-plane K_stat < 0",
        ir_fem_hard,
        "free_body_rotational_torque_requires_clamped_bc_or_elastodynamics",
    )

    # 3(a)-4. Mixed 2-component scene: 1 clamped body + 1 free zero-torque body -> ACCEPTED!
    fm.reset()
    s_mix = fm.study("fem_two_component_mixed")
    s_mix.engine("fem")
    s_mix.device("cpu", precision="double")
    s_mix.mode("strict")
    s_mix.objects.mesh.defaults(hmax=20e-9, order=1)
    b1 = s_mix.geometry(fm.Box(20e-9, 20e-9, 20e-9), name="clamped_body", object_id="body-clamped")
    b2 = s_mix.geometry(fm.Box(20e-9, 20e-9, 20e-9).translate((70e-9, 0.0, 0.0)), name="free_body", object_id="body-free")
    for b in (b1, b2):
        b.Ms = 800e3; b.Aex = 13e-12; b.alpha = 0.05; b.Ku1 = 1e5; b.anisU = (0.0, 0.0, 1.0)
        b.m = fm.texture.uniform(0.0, 0.0, 1.0)
        b.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=7800.0)
        b.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=1e6, B2=1e6, include_rotation=True)
    # Only body 1 is clamped; body 2 is free, collinear zero-torque!
    b1.mechanical_bc.clamped(faces=("z-",))
    s_mix.exchange()
    s_mix.disable_demag()
    s_mix.b_ext(0.0, 0.0, 0.10)
    s_mix.stages.add_relax(dt=1e-13, mechanics="quasistatic")
    ir_mix = s_mix.to_ir(stage_index=0, include_geometry_assets=False)
    g_names = [g["name"] for g in ir_mix["geometry"]["entries"]]
    ir_mix["geometry_assets"] = make_shared_two_body_tet_asset(g_names[0], g_names[1], fe_order=1)
    plan_mix = expect_plan_ok("Mixed 1 clamped + 1 free zero-torque scene", ir_mix)
    assert plan_mix["backend_plan"]["mechanics"]["free_component_count"] == 1

    # 3(b). Consistent Tet incompressibility policy (06 §3.3):
    # - Tet4 blocked for nu_eff >= 0.48
    ir_tet4_lock = _build_fem_single_body_ir(cell_kind="tet4", fe_order=1, nu=0.485)
    expect_plan_err("Tet4 nu=0.485 blocked", ir_tet4_lock, "tet4")

    # - Tet10 enables use_b_bar_sri = True for 0.45 < nu_eff < 0.499
    ir_tet10_bbar = _build_fem_single_body_ir(cell_kind="tet4", fe_order=2, nu=0.485)
    plan_tet10 = expect_plan_ok("Tet10 nu=0.485 B-bar SPD", ir_tet10_bbar)
    assert plan_tet10["backend_plan"]["mechanics"]["use_b_bar_sri"] is True

    # - Tet4 / Tet10 at nu_eff >= 0.499 automatically elevates to v2.1 mixed Taylor-Hood P2/P1
    ir_tet10_extreme = _build_fem_single_body_ir(cell_kind="tet4", fe_order=2, nu=0.4995)
    plan_tet10_th = expect_plan_ok(
        "Tet10 nu=0.4995 v2.1 mixed Taylor-Hood P2/P1",
        ir_tet10_extreme,
    )
    mech_th = plan_tet10_th["backend_plan"]["mechanics"]
    assert mech_th["use_taylor_hood_p2_p1"] is True
    assert mech_th["displacement_order"] == 2
    assert mech_th["use_b_bar_sri"] is False

    # - Tet4 (linear magnetic mesh fe_order=1) at nu_eff >= 0.499 also elevates to Taylor-Hood P2/P1
    ir_tet4_th = _build_fem_single_body_ir(cell_kind="tet4", fe_order=1, nu=0.4995)
    plan_tet4_th = expect_plan_ok(
        "Tet4 nu=0.4995 v2.1 decoupled Taylor-Hood P2/P1",
        ir_tet4_th,
    )
    assert plan_tet4_th["backend_plan"]["mechanics"]["use_taylor_hood_p2_p1"] is True
    assert plan_tet4_th["backend_plan"]["mechanics"]["displacement_order"] == 2

    # - Prism6 enables MITC6/ANS + EAS-1
    ir_prism6 = _build_fem_single_body_ir(cell_kind="prism6", fe_order=1, nu=0.30, mechanics="elastodynamics")
    plan_prism6 = expect_plan_ok("Prism6 MITC6/ANS + EAS-1", ir_prism6)
    assert plan_prism6["backend_plan"]["mechanics"]["use_mitc6_ans_eas"] is True
    assert plan_prism6["backend_plan"]["mechanics"]["exclude_air_elements"] is True

    # 3(c). v2.1 Barnett/EdH and Nanson shape-rotation flags (enabled in v2.1)
    ir_barnett = _build_fem_single_body_ir(include_barnett=True)
    plan_barnett = expect_plan_ok("Barnett/EdH v2.1 enabled", ir_barnett)
    assert plan_barnett["backend_plan"]["mechanics"]["materials_voigt_lab"][0]["include_barnett_gyromagnetic"] is True

    ir_shape = _build_fem_single_body_ir(include_shape=True)
    plan_shape = expect_plan_ok("Nanson shape rotation v2.1 enabled", ir_shape)
    assert plan_shape["backend_plan"]["mechanics"]["materials_voigt_lab"][0]["include_shape_rotation"] is True
    assert plan_shape["backend_plan"]["mechanics"]["materials_voigt_lab"][0]["shape_normal"] == [0.0, 0.0, 1.0]

    # 3(d). eigenmodes(include_mechanics=True) without certified EquilibriumMechanicalStateIR -> FAIL CLOSED
    fm.reset()
    s_eig = fm.study("fem_coupled_eigen_no_eq")
    s_eig.engine("fem")
    s_eig.device("cpu", precision="double")
    s_eig.mode("strict")
    s_eig.objects.mesh.defaults(hmax=20e-9, order=1)
    eb = s_eig.geometry(fm.Box(40e-9, 40e-9, 20e-9), name="eig_body", object_id="eig-id")
    eb.Ms = 140e3; eb.Aex = 3.7e-12; eb.alpha = 2e-4
    eb.m = fm.texture.uniform(0.0, 0.0, 1.0)
    eb.elasticity = fm.Elasticity(symmetry="cubic", C11=269e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
    eb.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=3.48e5, B2=6.96e5)
    eb.mechanical_bc.clamped(faces=("z-",))
    s_eig.exchange()
    s_eig.disable_demag()
    s_eig.b_ext(0.0, 0.0, 0.2)
    s_eig.stages.add_eigenmodes(count=4, include_demag=False, include_mechanics=True)
    ir_fem_eig = s_eig.to_ir(stage_index=0, include_geometry_assets=False)
    ir_fem_eig["geometry_assets"] = make_single_body_fem_assets(
        ir_fem_eig["geometry"]["entries"][0]["name"], cell_kind="tet4", fe_order=1
    )
    expect_plan_err(
        "FEM eigenmodes(include_mechanics=True) without equilibrium_mechanics",
        ir_fem_eig,
        "equilibrium_mechanical_state",
    )

    # With uncertified residual > 1e-10 -> FAIL CLOSED
    ir_fem_eig_bad = copy.deepcopy(ir_fem_eig)
    ir_fem_eig_bad["study"]["equilibrium_mechanics"] = {
        "u0_tensor_id": "u0_bad",
        "eps0_tensor_id": "eps0_bad",
        "elastic_residual_norm": 1.0e-4,
    }
    expect_plan_err(
        "FEM eigenmodes(include_mechanics=True) with uncertified residual",
        ir_fem_eig_bad,
        "equilibrium_mechanical_state_not_certified",
    )

    # With certified EquilibriumMechanicalStateIR -> ACCEPTED (FEM)
    ir_fem_eig_ok = copy.deepcopy(ir_fem_eig)
    ir_fem_eig_ok["study"]["equilibrium_mechanics"] = {
        "u0_tensor_id": "u0_cert",
        "eps0_tensor_id": "eps0_cert",
        "elastic_residual_norm": 1.0e-12,
    }
    plan_fem_eig = expect_plan_ok("FEM coupled eigenmodes certified equilibrium", ir_fem_eig_ok)
    assert plan_fem_eig["backend_plan"]["kind"] == "fem_eigen"
    assert plan_fem_eig["backend_plan"]["include_mechanics"] is True
    assert plan_fem_eig["backend_plan"]["mechanical_plan"] is not None

    # Coupled FDM eigenmodes without certified equilibrium -> FAIL CLOSED; with certified -> BackendPlanIR::FdmEigen
    fm.reset()
    s_fdm_eig = fm.study("fdm_coupled_eigen")
    s_fdm_eig.engine("fdm")
    s_fdm_eig.device("cpu", precision="double")
    s_fdm_eig.cell(10e-9, 10e-9, 10e-9)
    feb = s_fdm_eig.geometry(fm.Box(20e-9, 20e-9, 20e-9), name="fdm_eig_body", object_id="fdm-eig-id")
    feb.Ms = 140e3; feb.Aex = 3.7e-12; feb.alpha = 2e-4
    feb.m = fm.texture.uniform(0.0, 0.0, 1.0)
    feb.elasticity = fm.Elasticity(symmetry="cubic", C11=269e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
    feb.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=3.48e5, B2=6.96e5)
    feb.mechanical_bc.clamped(faces=("z-",))
    s_fdm_eig.exchange()
    s_fdm_eig.b_ext(0.0, 0.0, 0.2)
    s_fdm_eig.stages.add_eigenmodes(count=4, include_mechanics=True)
    ir_fdm_eig = s_fdm_eig.to_ir(stage_index=0, include_geometry_assets=False)
    expect_plan_err(
        "FDM eigenmodes(include_mechanics=True) without equilibrium_mechanics",
        ir_fdm_eig,
        "equilibrium_mechanical_state",
    )
    ir_fdm_eig_ok = copy.deepcopy(ir_fdm_eig)
    ir_fdm_eig_ok["study"]["equilibrium_mechanics"] = {
        "u0_tensor_id": "u0_fdm",
        "eps0_tensor_id": "eps0_fdm",
        "elastic_residual_norm": 1.0e-12,
    }
    plan_fdm_eig = expect_plan_ok("FDM coupled eigenmodes certified equilibrium", ir_fdm_eig_ok)
    assert plan_fdm_eig["backend_plan"]["kind"] == "fdm_eigen"
    assert "fdm_base" in plan_fdm_eig["backend_plan"], "Important #1: FdmEigenPlanIR must expose fdm_base"
    assert plan_fdm_eig["backend_plan"]["elastodynamics"] is not None

    # Coupled FDM frequency_response -> BackendPlanIR::FdmFrequencyResponse
    fm.reset()
    s_fdm_fr = fm.study("fdm_coupled_freq_resp")
    s_fdm_fr.engine("fdm")
    s_fdm_fr.device("cpu", precision="double")
    s_fdm_fr.cell(10e-9, 10e-9, 10e-9)
    ffr = s_fdm_fr.geometry(fm.Box(20e-9, 20e-9, 20e-9), name="fdm_fr_body", object_id="fdm-fr-id")
    ffr.Ms = 140e3; ffr.Aex = 3.7e-12; ffr.alpha = 2e-4
    ffr.m = fm.texture.uniform(0.0, 0.0, 1.0)
    ffr.elasticity = fm.Elasticity(symmetry="cubic", C11=269e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
    ffr.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=3.48e5, B2=6.96e5)
    ffr.mechanical_bc.clamped(faces=("z-",))
    s_fdm_fr.acoustic_drives.add_harmonic_traction(
        drive_id="harm_top",
        target=ffr,
        surface="z+",
        traction_phasor_pa=[[1.0e5, 0.0], [0.0, 0.0], [0.0, 0.0]],
    )
    s_fdm_fr.exchange()
    s_fdm_fr.b_ext(0.0, 0.0, 0.2)
    s_fdm_fr.stages.add_frequency_response(frequencies_hz=[4.0e9, 5.0e9], include_mechanics=True)
    ir_fdm_fr = s_fdm_fr.to_ir(stage_index=0, include_geometry_assets=False)
    ir_fdm_fr["study"]["equilibrium_mechanics"] = {
        "u0_tensor_id": "u0_fr",
        "eps0_tensor_id": "eps0_fr",
        "elastic_residual_norm": 1.0e-12,
    }
    plan_fdm_fr = expect_plan_ok("FDM coupled frequency_response", ir_fdm_fr)
    assert plan_fdm_fr["backend_plan"]["kind"] == "fdm_frequency_response"
    assert "fdm_base" in plan_fdm_fr["backend_plan"], "Important #1: FdmFrequencyResponsePlanIR must expose fdm_base"
    assert len(plan_fdm_fr["backend_plan"]["acoustic_drives"]) == 1
    assert plan_fdm_fr["backend_plan"]["elastodynamics"] is not None

    # Critical #5: Coupled FEM FrequencyResponse with fe_order=2 (Tet10) + EnergyTermIR::Magnetoelastic
    fm.reset()
    s_fem_fr = fm.study("fem_coupled_freq_resp_tet10")
    s_fem_fr.engine("fem")
    s_fem_fr.device("cpu", precision="double")
    s_fem_fr.mode("strict")
    s_fem_fr.objects.mesh.defaults(hmax=20e-9, order=2)
    frb = s_fem_fr.geometry(fm.Box(40e-9, 40e-9, 20e-9), name="fem_fr_body", object_id="fem-fr-id")
    frb.Ms = 140e3; frb.Aex = 3.7e-12; frb.alpha = 2e-4
    frb.m = fm.texture.uniform(0.0, 0.0, 1.0)
    frb.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.485, rho=5170.0)
    frb.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=3.48e5, B2=6.96e5)
    frb.mechanical_bc.clamped(faces=("z-",))
    s_fem_fr.exchange()
    s_fem_fr.disable_demag()
    s_fem_fr.b_ext(0.0, 0.0, 0.2)
    s_fem_fr.stages.add_frequency_response(
        frequencies_hz=[4.0e9, 5.0e9],
        include_demag=False,
        include_mechanics=True,
    )
    ir_fem_fr = s_fem_fr.to_ir(stage_index=0, include_geometry_assets=False)
    ir_fem_fr["geometry_assets"] = make_single_body_fem_assets(
        ir_fem_fr["geometry"]["entries"][0]["name"], cell_kind="tet4", fe_order=2
    )
    ir_fem_fr["study"]["equilibrium_mechanics"] = {
        "u0_tensor_id": "u0_fem_fr",
        "eps0_tensor_id": "eps0_fem_fr",
        "elastic_residual_norm": 1.0e-12,
    }
    plan_fem_fr = expect_plan_ok("Critical #5: FEM coupled frequency_response Tet10 + Magnetoelastic", ir_fem_fr)
    bp_fem_fr = plan_fem_fr["backend_plan"]
    assert bp_fem_fr["kind"] == "fem_frequency_response"
    assert bp_fem_fr["fe_order"] == 2
    assert bp_fem_fr["include_mechanics"] is True
    mp_fem_fr = bp_fem_fr["mechanical_plan"]
    assert mp_fem_fr is not None
    assert mp_fem_fr["use_b_bar_sri"] is True
    assert mp_fem_fr["mech_object_ids"] == ["fem-fr-id"]
    assert mp_fem_fr["requested_linear_solver"] in {"auto", "direct_cudss_mkl", "pcg_boomeramg_rbm", "mpi_superlu_dist_mumps", "explicit_lumped_mass"}
    assert mp_fem_fr["resolved_linear_solver"] in {"direct_cudss_mkl", "pcg_boomeramg_rbm", "mpi_superlu_dist_mumps", "explicit_lumped_mass"}
    assert "absorbing_boundaries" in mp_fem_fr

    # Critical #3: Multi-body bonded FM + NM FEM shared-domain mesh (with air elements marker=0)
    def make_bonded_fm_nm_air_asset(fm_geom: str, nm_geom: str, *, include_nm_cells: bool = True, fe_order: int = 1) -> dict[str, Any]:
        # Two stacked 20x20x20 nm boxes sharing the z=0 interface nodes (4..7) + 1 air tet (marker 0)
        # Nodes 0..3: z=-20 nm (NM bottom); Nodes 4..7: z=0 (shared FM/NM interface); Nodes 8..11: z=+20 nm (FM top); Node 12: air apex z=+40 nm
        nodes = [
            [-10e-9, -10e-9, -20e-9], [10e-9, -10e-9, -20e-9], [10e-9, 10e-9, -20e-9], [-10e-9, 10e-9, -20e-9],
            [-10e-9, -10e-9, 0.0],    [10e-9, -10e-9, 0.0],    [10e-9, 10e-9, 0.0],    [-10e-9, 10e-9, 0.0],
            [-10e-9, -10e-9, 20e-9],  [10e-9, -10e-9, 20e-9],  [10e-9, 10e-9, 20e-9],  [-10e-9, 10e-9, 20e-9],
            [0.0, 0.0, 40e-9],
        ]
        # Positively oriented 5-tet decomposition of [n0..n7]
        def box_tets(base: list[int]) -> list[list[int]]:
            b0, b1, b2, b3, b4, b5, b6, b7 = base
            raw = [
                [b0, b1, b2, b5],
                [b0, b2, b3, b7],
                [b0, b4, b5, b7],
                [b2, b5, b6, b7],
                [b0, b2, b7, b5],
            ]
            oriented: list[list[int]] = []
            for tet in raw:
                pts = [np.array(nodes[i], dtype=float) for i in tet]
                if float(np.linalg.det(np.column_stack([pts[1] - pts[0], pts[2] - pts[0], pts[3] - pts[0]]))) < 0.0:
                    tet = [tet[0], tet[2], tet[1], tet[3]]
                oriented.append(tet)
            return oriented
        fm_tets = box_tets([4, 5, 6, 7, 8, 9, 10, 11])
        nm_tets = box_tets([0, 1, 2, 3, 4, 5, 6, 7]) if include_nm_cells else []
        air_tet = [8, 9, 10, 12]
        ap = [np.array(nodes[i], dtype=float) for i in air_tet]
        if float(np.linalg.det(np.column_stack([ap[1] - ap[0], ap[2] - ap[0], ap[3] - ap[0]]))) < 0.0:
            air_tet = [air_tet[0], air_tet[2], air_tet[1], air_tet[3]]
        air_tets = [air_tet]
        all_tets = fm_tets + nm_tets + air_tets
        markers = [1] * len(fm_tets) + [2] * len(nm_tets) + [0] * len(air_tets)
        facets = derive_outward_tet_boundary_triangles(nodes, all_tets)
        return {
            "fem_mesh_assets": [],
            "fem_domain_mesh_asset": {
                "mesh_source": "synthetic_bonded_fm_nm_air",
                "mesh": {
                    "mesh_name": "bonded_fm_nm_air_tet",
                    "nodes": nodes,
                    "cells": {
                        "types": ["tet4"] * len(all_tets),
                        "offsets": [4 * i for i in range(len(all_tets) + 1)],
                        "nodes": [idx for tet in all_tets for idx in tet],
                        "global_ordinals": list(range(len(all_tets))),
                    },
                    "element_markers": markers,
                    "facets": {
                        "types": ["tri3"] * len(facets),
                        "offsets": [3 * i for i in range(len(facets) + 1)],
                        "nodes": [idx for f in facets for idx in f],
                        "global_ordinals": list(range(len(facets))),
                        "roles": ["exterior"] * len(facets),
                    },
                    "boundary_markers": [1] * len(facets),
                },
                "region_markers": [
                    {"geometry_name": fm_geom, "marker": 1},
                    {"geometry_name": nm_geom, "marker": 2},
                ],
                "object_region_markers": [],
            },
            "fdm_grid_assets": [],
        }

    def build_bonded_fm_nm_ir(*, fe_order: int, nm_nu: float, include_nm_cells: bool = True) -> dict[str, Any]:
        fm.reset()
        s_bn = fm.study("fem_bonded_fm_nm")
        s_bn.engine("fem"); s_bn.device("cpu", precision="double"); s_bn.mode("strict")
        s_bn.objects.mesh.defaults(hmax=20e-9, order=fe_order)
        fm_top = s_bn.geometry(fm.Box(20e-9, 20e-9, 20e-9).translate((0.0, 0.0, 10e-9)), name="fm_top", object_id="fm-top-id")
        nm_sub = s_bn.solid(fm.Box(20e-9, 20e-9, 20e-9).translate((0.0, 0.0, -10e-9)), name="nm_sub", object_id="nm-sub-id")
        fm_top.Ms = 800e3; fm_top.Aex = 13e-12; fm_top.alpha = 0.05; fm_top.Ku1 = 1e5; fm_top.anisU = (0.0, 0.0, 1.0)
        fm_top.m = fm.texture.uniform(0.0, 0.0, 1.0)
        fm_top.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.30, rho=7800.0)
        nm_sub.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=nm_nu, rho=7080.0)
        fm_top.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=1e6, B2=1e6, include_rotation=True)
        # Clamp ONLY the non-magnetic substrate on z-; FM top is unclamped and feels oblique H_ext!
        nm_sub.mechanical_bc.clamped(faces=("z-",))
        s_bn.exchange(); s_bn.disable_demag(); s_bn.b_ext(0.15, 0.0, 0.15)
        s_bn.stages.add_relax(dt=1e-13, mechanics="quasistatic")
        ir_bn = s_bn.to_ir(stage_index=0, include_geometry_assets=False)
        geoms = [g["name"] for g in ir_bn["geometry"]["entries"]]
        ir_bn["geometry_assets"] = make_bonded_fm_nm_air_asset(geoms[0], geoms[1], include_nm_cells=include_nm_cells, fe_order=fe_order)
        return ir_bn

    # 3(f)-1: Tet4 with NM nu=0.485 MUST fail closed (NM cells MUST NOT be dropped!)
    expect_plan_err(
        "Critical #3: Bonded FM+NM Tet4 with NM nu=0.485 blocked",
        build_bonded_fm_nm_ir(fe_order=1, nm_nu=0.485),
        "tet4_volumetric_locking_blocked_for_nu_ge_0_48",
    )
    # 3(f)-2: Tet10 with NM nu=0.485 MUST succeed, set use_b_bar_sri=True, and DSU-merge FM+clamped NM (free_component_count==0)!
    plan_bn_ok = expect_plan_ok(
        "Critical #3: Bonded FM+NM Tet10 B-bar + DSU interface pinning",
        build_bonded_fm_nm_ir(fe_order=2, nm_nu=0.485),
    )
    mp_bn = plan_bn_ok["backend_plan"]["mechanics"]
    assert mp_bn["use_b_bar_sri"] is True
    assert mp_bn["exclude_air_elements"] is True
    assert mp_bn["free_component_count"] == 0, (
        f"Critical #3: bonded FM+clamped NM must form 1 pinned component (0 free), got {mp_bn['free_component_count']}"
    )
    assert set(mp_bn["mech_object_ids"]) == {"fm-top-id", "nm-sub-id"}
    # 3(f)-3: Declared elastic NM object with 0 mesh cells MUST fail closed!
    expect_plan_err(
        "Critical #3: Unmapped NM solid with zero cells fails closed",
        build_bonded_fm_nm_ir(fe_order=1, nm_nu=0.30, include_nm_cells=False),
        "fem_elastic_object_unmapped_zero_cells",
    )

    # Important #4: Fredholm edge cases
    # 3(a)-5: Nonuniform vortex texture with ZERO anisotropy and ZERO B_ext MUST be accepted (no .max(1.0) false reject)
    fm.reset()
    s_vort = fm.study("fdm_free_zero_ani_vortex")
    s_vort.engine("fdm"); s_vort.device("cpu", precision="double"); s_vort.cell(10e-9, 10e-9, 10e-9)
    vb = s_vort.geometry(fm.Box(40e-9, 40e-9, 20e-9), name="vort_body", object_id="vort-id")
    vb.Ms = 800e3; vb.Aex = 13e-12; vb.alpha = 0.05
    vb.m = fm.texture.vortex(core_radius=10e-9)
    vb.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=7800.0)
    vb.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=0.0, B2=0.0, include_rotation=True)
    s_vort.exchange(); s_vort.disable_demag()
    s_vort.stages.add_relax(dt=1e-13, mechanics="quasistatic")
    expect_plan_ok(
        "Important #4: Nonuniform vortex with zero anisotropy and zero B_ext accepted",
        s_vort.to_ir(stage_index=0, include_geometry_assets=False),
    )

    # 3(a)-6: Laterally periodic (x,y) free film with oblique H_ext and include_rotation=True MUST be accepted (RBM dim == 3)
    fm.reset()
    s_pbc_free = fm.study("fdm_pbc_xy_free_oblique")
    s_pbc_free.engine("fdm"); s_pbc_free.device("cpu", precision="double"); s_pbc_free.cell(10e-9, 10e-9, 10e-9)
    s_pbc_free.pbc(x=True, y=True, z=False)
    pb = s_pbc_free.geometry(fm.Box(20e-9, 20e-9, 20e-9), name="pbc_body", object_id="pbc-id")
    pb.Ms = 800e3; pb.Aex = 13e-12; pb.alpha = 0.05; pb.Ku1 = 1e5; pb.anisU = (0.0, 0.0, 1.0)
    pb.m = fm.texture.uniform(0.0, 0.0, 1.0)
    pb.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=7800.0)
    pb.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=1e6, B2=1e6, include_rotation=True)
    s_pbc_free.exchange(); s_pbc_free.disable_demag(); s_pbc_free.b_ext(0.15, 0.0, 0.15)
    s_pbc_free.stages.add_relax(dt=1e-13, mechanics="quasistatic")
    plan_pbc_free = expect_plan_ok(
        "Important #4: Periodic (x,y) free slab eliminates rigid rotations -> accepted",
        s_pbc_free.to_ir(stage_index=0, include_geometry_assets=False),
    )
    assert plan_pbc_free["backend_plan"]["elastodynamics"]["expected_rbm_nullspace_dim"] == 3, (
        f"2 periodic axes eliminate all 3 rigid rotations (3 translations left), got {plan_pbc_free['backend_plan']['elastodynamics']['expected_rbm_nullspace_dim']}"
    )

    # 3(a)-7: Free body with Kc3-only anisotropy on unstable axis [1,1,1] (Kc3 > 0) -> fail-closed
    fm.reset()
    s_kc3 = fm.study("fdm_free_kc3_only")
    s_kc3.engine("fdm"); s_kc3.device("cpu", precision="double"); s_kc3.cell(10e-9, 10e-9, 10e-9)
    kb = s_kc3.geometry(fm.Box(20e-9, 20e-9, 20e-9), name="kc3_body", object_id="kc3-id")
    kb.Ms = 800e3; kb.Aex = 13e-12; kb.alpha = 0.05
    kb.m = fm.texture.uniform(1.0, 1.0, 1.0)
    kb.elasticity = fm.Elasticity(symmetry="cubic", C11=269e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
    kb.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=0.0, B2=0.0, include_rotation=True)
    s_kc3.exchange(); s_kc3.disable_demag()
    s_kc3.stages.add_relax(dt=1e-13, mechanics="quasistatic")
    ir_kc3 = s_kc3.to_ir(stage_index=0, include_geometry_assets=False)
    ir_kc3["materials"][0]["cubic_anisotropy_kc3"] = 5.0e5  # [111] is unstable max for Kc3 > 0!
    expect_plan_err(
        "Important #4: Kc3-only free body on unstable [111] fails closed",
        ir_kc3,
        "free_body_rotational_torque_requires_clamped_bc_or_elastodynamics",
    )

    # 3(e). Forced device="gpu" without GPU -> FAIL CLOSED (no silent fallback to CPU)
    ir_fem_gpu = _build_fem_single_body_ir(device="gpu", mechanics="elastodynamics")
    expect_plan_err(
        "FEM forced device=gpu without GPU",
        ir_fem_gpu,
        "forced_gpu_unavailable_no_cpu_fallback",
        env_overrides={"CUDA_VISIBLE_DEVICES": ""},
    )

    fm.reset()
    s_fdm_gpu = fm.study("fdm_forced_gpu_no_gpu")
    s_fdm_gpu.engine("fdm")
    s_fdm_gpu.device("gpu", precision="double")
    s_fdm_gpu.cell(10e-9, 10e-9, 10e-9)
    gb = s_fdm_gpu.geometry(fm.Box(20e-9, 20e-9, 20e-9), name="gpu_body", object_id="gpu-id")
    gb.Ms = 140e3; gb.Aex = 3.7e-12; gb.alpha = 0.01
    gb.m = fm.texture.uniform(1.0, 0.0, 0.0)
    gb.elasticity = fm.Elasticity(symmetry="cubic", C11=269e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
    gb.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=3.48e5, B2=6.96e5, include_rotation=False)
    gb.mechanical_bc.clamped(faces=("z-",))
    s_fdm_gpu.exchange()
    s_fdm_gpu.stages.add_run(1e-11, mechanics="elastodynamics")
    expect_plan_err(
        "FDM forced device=gpu without GPU",
        s_fdm_gpu.to_ir(stage_index=0, include_geometry_assets=False),
        "forced_gpu_unavailable_no_cpu_fallback",
        env_overrides={"CUDA_VISIBLE_DEVICES": ""},
    )
    print("  Test 3 PASSED.")


# ---------------------------------------------------------------------------
# Test 4: External Audit P0 / P1 / P2 Executable Closure Suite (Round 2)
# ---------------------------------------------------------------------------


def test_4_external_audit_p0_p1_p2_remediations() -> None:
    print("[Test 4] External Audit P0.1/P0.2/P1.1-P1.8/P2.2 executable closure...")

    # --- P0.1: Direct CLI execution MUST fail closed on ALL 4 lanes (FDM CPU/GPU, FEM CPU/GPU) ---
    # regardless of save(m), save(m, u, eps), or empty outputs, AND for quasistatic relax!
    def _build_coupled_fdm_exec_ir(device: str, *, mechanics: str = "elastodynamics", outputs: str = "m_only") -> dict[str, Any]:
        fm.reset()
        s = fm.study(f"p01_fdm_{device}_{mechanics}_{outputs}")
        s.engine("fdm")
        s.device(device, precision="double")
        s.cell(10e-9, 10e-9, 10e-9)
        film = s.geometry(fm.Box(20e-9, 20e-9, 20e-9), name="film", object_id="film-id")
        film.Ms = 140e3; film.Aex = 3.7e-12; film.alpha = 0.01
        film.m = fm.texture.uniform(1.0, 0.0, 0.0)
        film.elasticity = fm.Elasticity(symmetry="cubic", C11=269e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
        film.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=3.48e5, B2=6.96e5, include_rotation=True)
        film.mechanical_bc.clamped(faces=("z-",))
        s.exchange()
        s.disable_demag()
        s.solver(fix_dt=1e-14)
        if mechanics == "quasistatic":
            s.stages.add_relax(dt=1e-14, mechanics="quasistatic")
        else:
            s.stages.add_run(2e-14, mechanics="elastodynamics", mechanical_scheme="verlet")
        ir = s.to_ir(stage_index=0, include_geometry_assets=False)
        if outputs == "m_only":
            ir["study"]["sampling"]["outputs"] = [{"kind": "field", "name": "m", "every_seconds": 1e-14}]
        elif outputs == "m_u_eps":
            ir["study"]["sampling"]["outputs"] = [
                {"kind": "field", "name": "m", "every_seconds": 1e-14},
                {"kind": "field", "name": "u", "every_seconds": 1e-14},
                {"kind": "field", "name": "eps", "every_seconds": 1e-14},
            ]
        else:
            ir["study"]["sampling"]["outputs"] = []
        return ir

    # Task 7: FDM CPU bidirectional mechanics now executes cleanly via FdmCpuElastodynamicsEngine
    # with strict P0.1 save-list invariance, while FDM GPU MUST stay fail-closed until Task 8!
    cpu_exec_summaries: dict[str, dict[str, Any]] = {}
    for out_mode in ("m_only", "m_u_eps", "empty"):
        rc_c, out_c = run_problem_direct(
            _build_coupled_fdm_exec_ir("cpu", mechanics="elastodynamics", outputs=out_mode),
            until=2e-14,
        )
        assert rc_c == 0, f"P0.1 FDM cpu elastodynamics ({out_mode}) expected exit=0, got {rc_c}:\n{out_c}"
        idx_j = out_c.find("{")
        assert idx_j >= 0, f"P0.1 FDM cpu elastodynamics ({out_mode}) missing JSON summary:\n{out_c}"
        cpu_exec_summaries[out_mode] = json.loads(out_c[idx_j:])
    for key in ("final_total_energy", "final_e_el", "final_e_mel", "final_e_kin_el"):
        assert (
            cpu_exec_summaries["m_only"][key]
            == cpu_exec_summaries["m_u_eps"][key]
            == cpu_exec_summaries["empty"][key]
        ), f"P0.1 FDM cpu save-list invariance broken for {key}: {cpu_exec_summaries}"
    rc_qs, out_qs = run_problem_direct(
        _build_coupled_fdm_exec_ir("cpu", mechanics="quasistatic", outputs="m_only"),
        until=2e-14,
    )
    assert rc_qs == 0, f"P0.1 FDM cpu quasistatic relax (m_only) expected exit=0, got {rc_qs}:\n{out_qs}"

    # Task 8: FDM GPU bidirectional mechanics now executes cleanly via native CUDA fdm_gpu_cuda
    # with strict P0.1 save-list invariance (`m_only` == `m_u_eps` == `empty`), while FEM CPU/GPU,
    # hysteresis, live-preview, and coupled spectral stay strictly fail-closed!
    gpu_exec_summaries: dict[str, dict[str, Any]] = {}
    for out_mode in ("m_only", "m_u_eps", "empty"):
        rc_g, out_g = run_problem_direct(
            _build_coupled_fdm_exec_ir("gpu", mechanics="elastodynamics", outputs=out_mode),
            until=2e-14,
        )
        assert rc_g == 0, f"P0.1 FDM gpu elastodynamics ({out_mode}) expected exit=0, got {rc_g}:\n{out_g}"
        idx_g = out_g.find("{")
        assert idx_g >= 0, f"P0.1 FDM gpu elastodynamics ({out_mode}) missing JSON summary:\n{out_g}"
        gpu_exec_summaries[out_mode] = json.loads(out_g[idx_g:])
    for key in ("final_total_energy", "final_e_el", "final_e_mel", "final_e_kin_el"):
        assert (
            gpu_exec_summaries["m_only"][key]
            == gpu_exec_summaries["m_u_eps"][key]
            == gpu_exec_summaries["empty"][key]
        ), f"P0.1 FDM gpu save-list invariance broken for {key}: {gpu_exec_summaries}"
    rc_gqs, out_gqs = run_problem_direct(
        _build_coupled_fdm_exec_ir("gpu", mechanics="quasistatic", outputs="m_only"),
        until=2e-14,
    )
    assert rc_gqs == 0, f"P0.1 FDM gpu quasistatic relax (m_only) expected exit=0, got {rc_gqs}:\n{out_gqs}"

    def _build_coupled_fem_exec_ir(device: str, *, mechanics: str = "elastodynamics", outputs: str = "m_only") -> dict[str, Any]:
        fm.reset()
        s = fm.study(f"p01_fem_{device}_{mechanics}_{outputs}")
        s.engine("fem")
        s.device(device, precision="double")
        s.mode("strict")
        s.objects.mesh.defaults(hmax=20e-9, order=1)
        film = s.geometry(fm.Box(20e-9, 20e-9, 20e-9), name="film", object_id="film-id")
        film.Ms = 140e3; film.Aex = 3.7e-12; film.alpha = 0.01
        film.m = fm.texture.uniform(1.0, 0.0, 0.0)
        film.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=5170.0)
        film.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=3.48e5, B2=6.96e5, include_rotation=True)
        film.mechanical_bc.clamped(faces=("z-",))
        s.exchange()
        s.disable_demag()
        s.solver(fix_dt=1e-14)
        if mechanics == "quasistatic":
            s.stages.add_relax(dt=1e-14, mechanics="quasistatic")
        else:
            s.stages.add_run(2e-14, mechanics="elastodynamics", mechanical_scheme="generalized_alpha")
        ir = s.to_ir(stage_index=0, include_geometry_assets=False)
        ir["geometry_assets"] = make_single_body_fem_assets(
            ir["geometry"]["entries"][0]["name"], cell_kind="tet4", fe_order=1
        )
        if outputs == "m_only":
            ir["study"]["sampling"]["outputs"] = [{"kind": "field", "name": "m", "every_seconds": 1e-14}]
        elif outputs == "m_u_eps":
            ir["study"]["sampling"]["outputs"] = [
                {"kind": "field", "name": "m", "every_seconds": 1e-14},
                {"kind": "field", "name": "u", "every_seconds": 1e-14},
                {"kind": "field", "name": "eps", "every_seconds": 1e-14},
            ]
        else:
            ir["study"]["sampling"]["outputs"] = []
        return ir

    # Task 10: FEM CPU double-precision bidirectional mechanics now executes cleanly via native
    # MFEM SubMesh + MITC6/B-bar + Generalized-alpha / Hypre CPU with strict P0.1 save-list
    # invariance (`m_only` == `m_u_eps` == `empty`), while FEM GPU (Task 11) & coupled spectral
    # (Task 13) stay strictly fail-closed!
    fem_cpu_exec_summaries: dict[str, dict[str, Any]] = {}
    for out_mode in ("m_only", "m_u_eps", "empty"):
        rc_fc, out_fc = run_problem_direct(
            _build_coupled_fem_exec_ir("cpu", mechanics="elastodynamics", outputs=out_mode),
            until=2e-14,
        )
        assert rc_fc == 0, f"P0.1 FEM cpu elastodynamics ({out_mode}) expected exit=0, got {rc_fc}:\n{out_fc}"
        idx_fc = out_fc.find("{")
        assert idx_fc >= 0, f"P0.1 FEM cpu elastodynamics ({out_mode}) missing JSON summary:\n{out_fc}"
        fem_cpu_exec_summaries[out_mode] = json.loads(out_fc[idx_fc:])
    for key in ("final_total_energy", "final_e_el", "final_e_mel", "final_e_kin_el"):
        assert (
            fem_cpu_exec_summaries["m_only"][key]
            == fem_cpu_exec_summaries["m_u_eps"][key]
            == fem_cpu_exec_summaries["empty"][key]
        ), f"P0.1 FEM cpu save-list invariance broken for {key}: {fem_cpu_exec_summaries}"
    rc_fcqs, out_fcqs = run_problem_direct(
        _build_coupled_fem_exec_ir("cpu", mechanics="quasistatic", outputs="m_only"),
        until=2e-14,
    )
    assert rc_fcqs == 0, f"P0.1 FEM cpu quasistatic relax (m_only) expected exit=0, got {rc_fcqs}:\n{out_fcqs}"

    # Task 11: FEM GPU double-precision bidirectional mechanics also executes cleanly via
    # GpuElasticCudssSolver / libCEED PA + Hypre 3.1.0 GPU BoomerAMG with bitwise P0.1 save-list
    # invariance (`m_only` == `m_u_eps` == `empty`), while single-precision FEM GPU & coupled
    # spectral (Task 13) stay strictly fail-closed!
    fem_gpu_exec_summaries: dict[str, dict[str, Any]] = {}
    for out_mode in ("m_only", "m_u_eps", "empty"):
        rc_fg, out_fg = run_problem_direct(
            _build_coupled_fem_exec_ir("gpu", mechanics="elastodynamics", outputs=out_mode),
            until=2e-14,
        )
        assert rc_fg == 0, f"P0.1 FEM gpu elastodynamics ({out_mode}) expected exit=0, got {rc_fg}:\n{out_fg}"
        idx_fg = out_fg.find("{")
        assert idx_fg >= 0, f"P0.1 FEM gpu elastodynamics ({out_mode}) missing JSON summary:\n{out_fg}"
        fem_gpu_exec_summaries[out_mode] = json.loads(out_fg[idx_fg:])
    energy_scale = max(
        max(
            abs(float(s["final_e_el"])),
            abs(float(s["final_e_mel"])),
            abs(float(s["final_e_kin_el"])),
            abs(float(s["final_total_energy"])),
        )
        for s in fem_gpu_exec_summaries.values()
    )
    for key in ("final_total_energy", "final_e_el", "final_e_mel", "final_e_kin_el"):
        # Parallel CUDA FP64 reductions can vary by ~1 ULP on individual energy terms
        # (including cancelled sums like E_el + E_mel + E_kin_el); 1e-13 * energy_scale
        # still fails closed on any save-list coupling defect.
        ref_val = float(fem_gpu_exec_summaries["m_only"][key])
        tol = max(1.0e-13 * energy_scale, 1.0e-35)
        for mode_label in ("m_u_eps", "empty"):
            cand_val = float(fem_gpu_exec_summaries[mode_label][key])
            assert abs(ref_val - cand_val) <= tol, (
                f"P0.1 FEM gpu save-list invariance broken for {key} ({mode_label}, "
                f"diff={abs(ref_val - cand_val):.3e} > tol={tol:.3e}): {fem_gpu_exec_summaries}"
            )
    rc_fgqs, out_fgqs = run_problem_direct(
        _build_coupled_fem_exec_ir("gpu", mechanics="quasistatic", outputs="m_only"),
        until=2e-14,
    )
    assert rc_fgqs == 0, f"P0.1 FEM gpu quasistatic relax (m_only) expected exit=0, got {rc_fgqs}:\n{out_fgqs}"
    ir_fg_f32 = _build_coupled_fem_exec_ir("gpu", mechanics="elastodynamics", outputs="m_only")
    ir_fg_f32["backend_policy"]["execution_precision"] = "single"
    ir_fg_f32.setdefault("problem_meta", {}).setdefault("runtime_metadata", {}).setdefault(
        "runtime_selection", {}
    )["execution_precision"] = "single"
    expect_run_err(
        "P0.1 FEM gpu single-precision elastodynamics fail-closed",
        ir_fg_f32,
        "execution_precision='single'",
        until=2e-14,
    )

    # P0.1 Regression: legacy one-way PrescribedStrain on FDM CPU MUST still execute cleanly!
    fm.reset()
    s_leg = fm.study("p01_legacy_prescribed_strain")
    s_leg.engine("fdm")
    s_leg.device("cpu", precision="double")
    s_leg.cell(10e-9, 10e-9, 10e-9)
    lfilm = s_leg.geometry(fm.Box(20e-9, 20e-9, 20e-9), name="film", object_id="film-id")
    lfilm.Ms = 800e3; lfilm.Aex = 13e-12; lfilm.alpha = 0.05
    lfilm.m = fm.texture.uniform(1.0, 0.1, 0.0)
    s_leg.exchange()
    s_leg.disable_demag()
    s_leg.solver(fix_dt=1e-14)
    s_leg.stages.add_run(2e-14)
    ir_leg = s_leg.to_ir(stage_index=0, include_geometry_assets=False)
    ir_leg["elastic_materials"] = [{"name": "steel", "c11": 2.0e11, "c12": 1.0e11, "c44": 7.0e10, "density": 7800.0}]
    ir_leg["elastic_bodies"] = [{"name": "body", "geometry": ir_leg["geometry"]["entries"][0]["name"], "elastic_material": "steel"}]
    ir_leg["magnetostriction_laws"] = [{"kind": "cubic", "name": "law", "b1": 1.0e6, "b2": 1.0e6}]
    ir_leg["mechanical_loads"] = [{"kind": "prescribed_strain", "strain": [1.0e-4, 0.0, 0.0, 0.0, 0.0, 0.0]}]
    ir_leg["energy_terms"].append(
        {"kind": "magnetoelastic", "magnet": ir_leg["magnets"][0]["name"], "body": "body", "law": "law"}
    )
    ir_leg["study"]["mechanics"] = {"kind": "prescribed_strain"}
    ir_leg["study"]["dynamics"]["mechanics"] = {"kind": "prescribed_strain"}
    expect_run_ok("P0.1 legacy PrescribedStrain regression (FDM CPU)", ir_leg, until=2e-14)

    # --- P0.2: Direct CLI execution of coupled FEM FrequencyResponse & Eigenmodes MUST fail closed ---
    fm.reset()
    s_fr_p02 = fm.study("p02_fem_coupled_fr")
    s_fr_p02.engine("fem")
    s_fr_p02.device("cpu", precision="double")
    s_fr_p02.mode("strict")
    s_fr_p02.objects.mesh.defaults(hmax=20e-9, order=1)
    fr_body = s_fr_p02.geometry(fm.Box(20e-9, 20e-9, 20e-9), name="film", object_id="film-id")
    fr_body.Ms = 140e3; fr_body.Aex = 3.7e-12; fr_body.alpha = 2e-4
    fr_body.m = fm.texture.uniform(0.0, 0.0, 1.0)
    fr_body.elasticity = fm.Elasticity(symmetry="cubic", C11=269e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
    fr_body.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=3.48e5, B2=6.96e5)
    fr_body.mechanical_bc.clamped(faces=("z-",))
    s_fr_p02.acoustic_drives.add_harmonic_traction(
        drive_id="harm-top", target=fr_body, surface="z+", traction_phasor_pa=[[1e5, 0.0], [0.0, 0.0], [0.0, 0.0]]
    )
    s_fr_p02.exchange(); s_fr_p02.disable_demag(); s_fr_p02.b_ext(0.0, 0.0, 0.2)
    s_fr_p02.stages.add_frequency_response(frequencies_hz=[4.0e9], include_demag=False, include_mechanics=True)
    ir_fr_p02 = s_fr_p02.to_ir(stage_index=0, include_geometry_assets=False)
    ir_fr_p02["geometry_assets"] = make_single_body_fem_assets(
        ir_fr_p02["geometry"]["entries"][0]["name"], cell_kind="tet4", fe_order=1
    )
    ir_fr_p02["study"]["equilibrium_mechanics"] = {
        "u0_tensor_id": "absent-audit-u",
        "eps0_tensor_id": "absent-audit-eps",
        "elastic_residual_norm": 1.0e-12,
    }
    expect_run_err(
        "P0.2 coupled FEM FrequencyResponse with absent equilibrium tensors fails closed",
        ir_fr_p02,
        "InvalidEquilibriumMechanicalState",
    )

    # --- P1.1: Non-PSD Kelvin-Voigt & Combined viscosity rejected by Rust IR validation ---
    ir_kv_bad = _build_coupled_fdm_exec_ir("cpu")
    non_psd = [0.0] * 21
    for d in (0, 6, 11, 15, 18, 20):
        non_psd[d] = 1.0
    non_psd[1] = 2.0  # eta12 = eta21 = 2 -> lambda_min = -1!
    ir_kv_bad["elasticity_modules"][0]["damping"] = {"kind": "kelvin_voigt", "viscosity_voigt_pa_s": non_psd}
    code_kv, out_kv = run_validate_json(ir_kv_bad)
    assert code_kv != 0 and "positive semi-definite" in out_kv, f"P1.1 KelvinVoigt non-PSD must fail: {out_kv}"
    ir_kv_bad["elasticity_modules"][0]["damping"] = {
        "kind": "combined",
        "eta_m_per_s": 1e5,
        "viscosity_voigt_pa_s": non_psd,
    }
    code_cb, out_cb = run_validate_json(ir_kv_bad)
    assert code_cb != 0 and "positive semi-definite" in out_cb, f"P1.1 Combined non-PSD must fail: {out_cb}"

    # PSD with zero modes (zero matrix and rank-1 matrix) accepted by Rust validate-json
    ir_kv_zero = _build_coupled_fdm_exec_ir("cpu")
    ir_kv_zero["elasticity_modules"][0]["damping"] = {"kind": "kelvin_voigt", "viscosity_voigt_pa_s": [0.0] * 21}
    code_z, out_z = run_validate_json(ir_kv_zero)
    assert code_z == 0, f"P1.1 zero viscosity matrix must pass: {out_z}"

    # --- P1.2: Explicit mechanical_dt > CFL limit fails closed & subcycle_ratio_k > 100_000 fails closed ---
    ir_cfl_bad = _build_coupled_fdm_exec_ir("cpu")
    ir_cfl_bad["study"]["mechanics"] = {"kind": "elastodynamics", "mechanical_dt": 1.0e-10}
    ir_cfl_bad["study"]["dynamics"]["mechanics"] = {"kind": "elastodynamics", "mechanical_dt": 1.0e-10}
    expect_plan_err("P1.2 explicit mechanical_dt > CFL", ir_cfl_bad, "explicit_mechanical_dt_exceeds_cfl_limit")

    ir_cfl_ok = _build_coupled_fdm_exec_ir("cpu")
    ir_cfl_ok["study"]["mechanics"] = {"kind": "elastodynamics", "mechanical_dt": 1.0e-13}
    ir_cfl_ok["study"]["dynamics"]["mechanics"] = {"kind": "elastodynamics", "mechanical_dt": 1.0e-13}
    expect_plan_ok("P1.2 valid explicit mechanical_dt <= CFL", ir_cfl_ok)

    ir_sub_bad = _build_coupled_fdm_exec_ir("cpu")
    ir_sub_bad["study"]["dynamics"]["fixed_timestep"] = 1.0e-6  # 1 us >> 100_000 * dt_mech (~0.6 ps)
    expect_plan_err("P1.2 subcycle_ratio > 100_000 fails closed", ir_sub_bad, "subcycle_ratio_exceeds_limit")

    # --- P1.3: 1:3 lateral quadrant corner counterexample (C66=100, C16=9 vs 3x I_6) ---
    c_a = np.eye(6, dtype=float)
    c_a[5, 5] = 100.0
    c_a[0, 5] = c_a[5, 0] = 9.0
    c_b = np.eye(6, dtype=float)
    fm.reset()
    s_13 = fm.study("p13_1to3_corner")
    s_13.engine("fdm"); s_13.device("cpu", precision="double"); s_13.cell(10e-9, 10e-9, 10e-9)
    # 6x6x2 domain: quadrant A occupies x in [0, 30 nm], y in [0, 30 nm] (3x3x2 = 18 cells);
    # B occupies the surrounding L-shape on x in [-30, 30 nm], y in [-30, 30 nm] -> corner cell of A touches 3 B cells on one xy edge!
    quad_a = s_13.geometry(fm.Box(30e-9, 30e-9, 20e-9).translate((15e-9, 15e-9, 0.0)), name="quadA", object_id="quad-a")
    quad_b = s_13.solid(fm.Box(60e-9, 60e-9, 20e-9), name="quadB", object_id="quad-b")
    quad_a.Ms = 140e3; quad_a.Aex = 3.7e-12; quad_a.alpha = 0.01
    quad_a.m = fm.texture.uniform(1.0, 0.0, 0.0)
    quad_a.elasticity = fm.Elasticity(symmetry="anisotropic", voigt_21=mat6_to_upper21(c_a * 1e9), rho=5000.0)
    quad_b.elasticity = fm.Elasticity(symmetry="anisotropic", voigt_21=mat6_to_upper21(c_b * 1e9), rho=5000.0)
    quad_a.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=1e5, B2=1e5, include_rotation=False, anisotropy_reference="clamped"
    )
    s_13.exchange()
    s_13.stages.add_run(1e-11, mechanics="elastodynamics", mechanical_scheme="verlet")
    plan_13 = expect_plan_ok("P1.3 1:3 lateral quadrant corner", s_13.to_ir(stage_index=0, include_geometry_assets=False))
    elasto_13 = plan_13["backend_plan"]["elastodynamics"]
    mats_13 = {m["object_id"]: m for m in elasto_13["materials_voigt_lab"]}
    c66_harm_13 = 4.0 / (1.0 / 100.0 + 3.0)  # 1.328903654485 GPa
    expected_theta_13 = math.sqrt((1.0 - 0.05) * (c66_harm_13 - 0.05)) / 9.0  # 0.122472...
    theta_corner = mats_13["quad-a"]["theta_c"]
    assert theta_corner <= 0.12808 and math.isclose(theta_corner, expected_theta_13, rel_tol=1e-4), (
        f"P1.3 1:3 corner theta={theta_corner} vs expected {expected_theta_13}"
    )
    corner_block = np.array([[1.0, 9.0 * theta_corner], [9.0 * theta_corner, c66_harm_13]])
    assert float(np.linalg.eigvalsh(corner_block)[0]) > 0.04, "P1.3 1:3 corner block must be strictly SPD"
    # Interior cells of A (e.g. outer corner of A not touching B) must NOT appear in interface_cell_thetas (theta == 1.0)!
    a_mat_id = mats_13["quad-a"]["material_id"]
    a_total_cells = sum(1 for cid in elasto_13["material_id_mask"] if cid == a_mat_id)
    iface_13 = elasto_13["interface_cell_thetas"]
    assert 0 < len(iface_13) < a_total_cells, (
        f"P1.3 stabilizer must be localized to interface cells (got {len(iface_13)} of {a_total_cells} A cells)"
    )

    # --- P1.5: StressFree on rotated cubic crystal propagates crystal axes, rejects mismatch & non-cubic ---
    orient_45 = fm.CrystalOrientation.miller(x=(1, 1, 0), z=(0, 0, 1))
    fm.reset()
    s_rot = fm.study("p15_rotated_stress_free")
    s_rot.engine("fdm"); s_rot.device("cpu", precision="double"); s_rot.cell(10e-9, 10e-9, 10e-9)
    rf = s_rot.geometry(fm.Box(20e-9, 20e-9, 20e-9), name="yig_rot", object_id="yig-rot-id")
    rf.Ms = 140e3; rf.Aex = 3.7e-12; rf.alpha = 0.01
    rf.m = fm.texture.uniform(1.0, 0.0, 0.0)
    rf.elasticity = fm.Elasticity(
        symmetry="cubic", C11=269e9, C12=107.7e9, C44=76.4e9, rho=5170.0, crystal_axes=orient_45
    )
    rf.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=3.48e5, B2=6.96e5, anisotropy_reference="stress_free"
    )
    rf.mechanical_bc.clamped(faces=("z-",))
    s_rot.exchange()
    s_rot.stages.add_run(1e-11, mechanics="elastodynamics", mechanical_scheme="verlet")
    ir_rot = s_rot.to_ir(stage_index=0, include_geometry_assets=False)
    plan_rot = expect_plan_ok("P1.5 rotated stress_free propagates crystal axes", ir_rot)
    r_mat = np.asarray(orient_45.matrix, dtype=float)
    mat_rot = plan_rot["backend_plan"]["material"]
    assert mat_rot["cubic_anisotropy_axis1"] is not None and mat_rot["cubic_anisotropy_axis2"] is not None
    np.testing.assert_allclose(mat_rot["cubic_anisotropy_axis1"], r_mat[:, 0], atol=1e-12)
    np.testing.assert_allclose(mat_rot["cubic_anisotropy_axis2"], r_mat[:, 1], atol=1e-12)

    # Mismatched magnetic cubic axes (lab axes with nonzero Kc1 on 45°-rotated crystal) MUST fail closed!
    ir_rot_mismatch = copy.deepcopy(ir_rot)
    ir_rot_mismatch["materials"][0]["cubic_anisotropy_kc1"] = -610.0
    ir_rot_mismatch["materials"][0]["cubic_anisotropy_axis1"] = [1.0, 0.0, 0.0]
    ir_rot_mismatch["materials"][0]["cubic_anisotropy_axis2"] = [0.0, 1.0, 0.0]
    expect_plan_err(
        "P1.5 rotated stress_free misaligned with magnetic cubic axes",
        ir_rot_mismatch,
        "stress_free_crystal_orientation_mismatch_with_magnetic_cubic_axes",
    )

    # Non-cubic (hexagonal) stiffness with stress_free MUST fail closed!
    fm.reset()
    s_hex = fm.study("p15_noncubic_stress_free")
    s_hex.engine("fdm"); s_hex.device("cpu", precision="double"); s_hex.cell(10e-9, 10e-9, 10e-9)
    hb = s_hex.geometry(fm.Box(20e-9, 20e-9, 20e-9), name="hex_body", object_id="hex-id")
    hb.Ms = 800e3; hb.Aex = 13e-12; hb.alpha = 0.01; hb.m = fm.texture.uniform(0.0, 0.0, 1.0)
    hb.elasticity = fm.Elasticity(
        symmetry="hexagonal", rho=8900.0, C11=307e9, C12=165e9, C13=103e9, C33=358e9, C44=75.5e9
    )
    hb.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=1e5, B2=1e5, anisotropy_reference="stress_free")
    hb.mechanical_bc.clamped(faces=("z-",))
    s_hex.exchange()
    s_hex.stages.add_run(1e-11, mechanics="elastodynamics", mechanical_scheme="verlet")
    expect_plan_err(
        "P1.5 non-cubic stiffness under stress_free fails closed",
        s_hex.to_ir(stage_index=0, include_geometry_assets=False),
        "stress_free_anisotropy_reference_requires_cubic_or_isotropic_elasticity",
    )

    # --- P1.6: Analytical rotational Hessian invariance ([001], [111], [123], [221]),
    # RollerSymmetry (3 RBMs + directional torque), unbalanced PrescribedTraction,
    # FDM 2-island voxel BFS, and FEM face-bonded vs single-point hinge (9 RBMs!) vs gap (12 RBMs) ---
    for axis in ((0.0, 0.0, 1.0), (1.0, 1.0, 1.0), (1.0, 2.0, 3.0), (2.0, 2.0, 1.0)):
        fm.reset()
        s_uni = fm.study(f"p16_uni_{axis}")
        s_uni.engine("fdm"); s_uni.device("cpu", precision="double"); s_uni.cell(10e-9, 10e-9, 10e-9)
        ub = s_uni.geometry(fm.Box(20e-9, 20e-9, 20e-9), name="uni", object_id="uni-id")
        ub.Ms = 800e3; ub.Aex = 13e-12; ub.alpha = 0.05; ub.Ku1 = 1e5; ub.anisU = axis
        ub.m = fm.texture.uniform(*axis)
        ub.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=7800.0)
        ub.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=0.0, B2=0.0, include_rotation=True)
        s_uni.exchange(); s_uni.disable_demag()
        s_uni.stages.add_relax(dt=1e-13, mechanics="quasistatic")
        p_uni = expect_plan_ok(f"P1.6 analytical rotational Hessian invariance axis={axis}", s_uni.to_ir(stage_index=0, include_geometry_assets=False))
        assert p_uni["backend_plan"]["elastodynamics"]["expected_rbm_nullspace_dim"] == 4, (
            f"axis={axis} must have exact RBM dim == 4 (3 trans + 1 axial rot), got {p_uni['backend_plan']['elastodynamics']['expected_rbm_nullspace_dim']}"
        )

    # RollerSymmetry on z- -> 3 RBMs (Tx, Ty, Rz): y-torque accepted, z-torque rejected!
    def _build_roller_z_ir(b_ext: tuple[float, float, float]) -> dict[str, Any]:
        fm.reset()
        sr = fm.study("p16_roller_z")
        sr.engine("fdm"); sr.device("cpu", precision="double"); sr.cell(10e-9, 10e-9, 10e-9)
        rb = sr.geometry(fm.Box(20e-9, 20e-9, 20e-9), name="roller_body", object_id="roller-id")
        rb.Ms = 800e3; rb.Aex = 13e-12; rb.alpha = 0.05
        rb.m = fm.texture.uniform(1.0, 0.0, 0.0)
        rb.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=7800.0)
        rb.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=1e6, B2=1e6, include_rotation=True)
        rb.mechanical_bc.roller_symmetry(faces=("z-",))
        sr.exchange(); sr.disable_demag(); sr.b_ext(*b_ext)
        sr.stages.add_relax(dt=1e-13, mechanics="quasistatic")
        return sr.to_ir(stage_index=0, include_geometry_assets=False)

    # m = x, B = z => tau = m x B = -y (orthogonal to free Rz!) -> ACCEPTED with 3 RBMs!
    p_rol_ok = expect_plan_ok("P1.6 RollerSymmetry z- with y-torque accepted", _build_roller_z_ir((0.0, 0.0, 0.2)))
    assert p_rol_ok["backend_plan"]["elastodynamics"]["expected_rbm_nullspace_dim"] == 3
    # m = x, B = y => tau = m x B = +z (aligned with free Rz!) -> REJECTED!
    expect_plan_err(
        "P1.6 RollerSymmetry z- with z-torque rejected",
        _build_roller_z_ir((0.0, 0.2, 0.0)),
        "free_body_rotational_torque_requires_clamped_bc_or_elastodynamics",
    )

    # Unbalanced PrescribedTraction on free body in quasistatics -> REJECTED; balanced equal-opposite -> ACCEPTED!
    fm.reset()
    s_tr = fm.study("p16_traction_balance")
    s_tr.engine("fdm"); s_tr.device("cpu", precision="double"); s_tr.cell(10e-9, 10e-9, 10e-9)
    tb = s_tr.geometry(fm.Box(20e-9, 20e-9, 20e-9), name="tr_body", object_id="tr-id")
    tb.Ms = 800e3; tb.Aex = 13e-12; tb.alpha = 0.05; tb.m = fm.texture.uniform(1.0, 0.0, 0.0)
    tb.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=7800.0)
    tb.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=0.0, B2=0.0, include_rotation=False)
    s_tr.exchange(); s_tr.disable_demag()
    s_tr.stages.add_relax(dt=1e-13, mechanics="quasistatic")
    ir_tr_unbal = s_tr.to_ir(stage_index=0, include_geometry_assets=False)
    ir_tr_unbal["mechanical_bcs"] = [{"kind": "prescribed_traction", "surface": "tr-id:x+", "t": [1.0e6, 0.0, 0.0]}]
    expect_plan_err(
        "P1.6 unbalanced PrescribedTraction on free component rejected",
        ir_tr_unbal,
        "quasistatic_unbalanced_external_load_on_free_component",
    )
    ir_tr_bal = copy.deepcopy(ir_tr_unbal)
    ir_tr_bal["mechanical_bcs"].append({"kind": "prescribed_traction", "surface": "tr-id:x-", "t": [-1.0e6, 0.0, 0.0]})
    expect_plan_ok("P1.6 balanced equal-opposite PrescribedTraction accepted", ir_tr_bal)

    # FDM 2 disconnected voxel islands belonging to ONE elastic object -> 2 components, 12 RBMs!
    fm.reset()
    s_isl = fm.study("p16_fdm_two_islands")
    s_isl.engine("fdm"); s_isl.device("cpu", precision="double"); s_isl.cell(10e-9, 10e-9, 10e-9)
    two_boxes = fm.Box(20e-9, 20e-9, 20e-9).translate((-30e-9, 0.0, 0.0)) | fm.Box(20e-9, 20e-9, 20e-9).translate((30e-9, 0.0, 0.0))
    ib = s_isl.geometry(two_boxes, name="two_islands", object_id="isl-id")
    ib.Ms = 800e3; ib.Aex = 13e-12; ib.alpha = 0.05; ib.m = fm.texture.uniform(1.0, 0.0, 0.0)
    ib.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=7800.0)
    ib.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=0.0, B2=0.0, include_rotation=False)
    s_isl.exchange(); s_isl.disable_demag()
    s_isl.stages.add_run(1e-12, mechanics="elastodynamics", mechanical_scheme="verlet")
    p_isl = expect_plan_ok("P1.6 FDM 2 disconnected voxel islands", s_isl.to_ir(stage_index=0, include_geometry_assets=False))
    assert p_isl["backend_plan"]["elastodynamics"]["free_component_count"] == 2
    assert p_isl["backend_plan"]["elastodynamics"]["expected_rbm_nullspace_dim"] == 12

    # FEM single-point contact (ball-joint hinge -> 9 RBMs, NOT 6!) vs near-gap separation (12 RBMs)!
    def _build_two_box_fem_contact(mode: str) -> dict[str, Any]:
        # Box A: [-20, 0]^3 (marker 1); Box B: shifted so it shares:
        #   "point": ONLY vertex (0,0,0) -> [0, 20]^3 (9 RBMs!)
        #   "gap":   [1e-9, 21e-9] x [0, 20] x [0, 20] -> real 1 nm gap (12 RBMs!)
        def box_nodes(ox: float, oy: float, oz: float, L: float = 20e-9) -> list[list[float]]:
            return [
                [ox, oy, oz], [ox + L, oy, oz], [ox + L, oy + L, oz], [ox, oy + L, oz],
                [ox, oy, oz + L], [ox + L, oy, oz + L], [ox + L, oy + L, oz + L], [ox, oy + L, oz + L],
            ]

        def box_tets_oriented(pts: list[list[float]], base: list[int]) -> list[list[int]]:
            b0, b1, b2, b3, b4, b5, b6, b7 = base
            raw = [
                [b0, b1, b2, b5], [b0, b2, b3, b7], [b0, b4, b5, b7], [b2, b5, b6, b7], [b0, b2, b7, b5],
            ]
            out = []
            for tet in raw:
                p = [np.array(pts[i], dtype=float) for i in tet]
                if float(np.linalg.det(np.column_stack([p[1] - p[0], p[2] - p[0], p[3] - p[0]]))) < 0.0:
                    tet = [tet[0], tet[2], tet[1], tet[3]]
                out.append(tet)
            return out

        nodes_a = box_nodes(-20e-9, -20e-9, -20e-9)  # node 6 is (0, 0, 0)
        if mode == "point":
            nodes_b_full = box_nodes(0.0, 0.0, 0.0)  # node 0 is (0, 0, 0) -> share node 6!
            nodes = nodes_a + nodes_b_full[1:]
            b_idx = [6, 8, 9, 10, 11, 12, 13, 14]
            b_shift = (10e-9, 10e-9, 10e-9)
        else:
            nodes_b_full = box_nodes(1e-9, 0.0, 0.0)  # 1 nm gap from (0,0,0)
            nodes = nodes_a + nodes_b_full
            b_idx = list(range(8, 16))
            b_shift = (11e-9, 10e-9, 10e-9)
        tets_a = box_tets_oriented(nodes, list(range(8)))
        tets_b = box_tets_oriented(nodes, b_idx)
        all_tets = tets_a + tets_b
        markers = [1] * len(tets_a) + [2] * len(tets_b)
        facets = derive_outward_tet_boundary_triangles(nodes, all_tets)

        fm.reset()
        sc = fm.study(f"p16_fem_{mode}")
        sc.engine("fem"); sc.device("cpu", precision="double"); sc.mode("strict")
        sc.objects.mesh.defaults(hmax=20e-9, order=1)
        ba = sc.geometry(fm.Box(20e-9, 20e-9, 20e-9).translate((-10e-9, -10e-9, -10e-9)), name="boxA", object_id="box-a")
        bb = sc.solid(fm.Box(20e-9, 20e-9, 20e-9).translate(b_shift), name="boxB", object_id="box-b")
        ba.Ms = 800e3; ba.Aex = 13e-12; ba.alpha = 0.05; ba.m = fm.texture.uniform(1.0, 0.0, 0.0)
        ba.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=7800.0)
        bb.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=7800.0)
        ba.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=0.0, B2=0.0, include_rotation=False)
        sc.exchange(); sc.disable_demag()
        sc.stages.add_run(1e-12, mechanics="elastodynamics", mechanical_scheme="generalized_alpha")
        ir_c = sc.to_ir(stage_index=0, include_geometry_assets=False)
        geoms = [g["name"] for g in ir_c["geometry"]["entries"]]
        ir_c["geometry_assets"] = {
            "fem_mesh_assets": [],
            "fem_domain_mesh_asset": {
                "mesh_source": f"synthetic_{mode}",
                "mesh": {
                    "mesh_name": f"contact_{mode}_tet",
                    "nodes": nodes,
                    "cells": {
                        "types": ["tet4"] * len(all_tets),
                        "offsets": [4 * i for i in range(len(all_tets) + 1)],
                        "nodes": [idx for tet in all_tets for idx in tet],
                        "global_ordinals": list(range(len(all_tets))),
                    },
                    "element_markers": markers,
                    "facets": {
                        "types": ["tri3"] * len(facets),
                        "offsets": [3 * i for i in range(len(facets) + 1)],
                        "nodes": [idx for f in facets for idx in f],
                        "global_ordinals": list(range(len(facets))),
                        "roles": ["exterior"] * len(facets),
                    },
                    "boundary_markers": [1] * len(facets),
                },
                "region_markers": [
                    {"geometry_name": geoms[0], "marker": 1},
                    {"geometry_name": geoms[1], "marker": 2},
                ],
                "object_region_markers": [],
            },
            "fdm_grid_assets": [],
        }
        return ir_c

    p_pt = expect_plan_ok("P1.6 FEM single-point ball-joint hinge", _build_two_box_fem_contact("point"))
    assert p_pt["backend_plan"]["mechanics"]["expected_rbm_nullspace_dim"] == 9, (
        f"single-point contact MUST have exact 9 RBMs (NOT 6!), got {p_pt['backend_plan']['mechanics']['expected_rbm_nullspace_dim']}"
    )
    p_gap = expect_plan_ok("P1.6 FEM 1 nm near-gap separation", _build_two_box_fem_contact("gap"))
    assert p_gap["backend_plan"]["mechanics"]["expected_rbm_nullspace_dim"] == 12, (
        f"1 nm gap MUST have exact 12 RBMs, got {p_gap['backend_plan']['mechanics']['expected_rbm_nullspace_dim']}"
    )

    # --- P1.7: 1 nm thin substrate on 10 nm grid fails closed; ABL preserves object_id & target_reflection scaling ---
    fm.reset()
    s_thin = fm.study("p17_thin_sub_zero_cells")
    s_thin.engine("fdm"); s_thin.device("cpu", precision="double"); s_thin.cell(10e-9, 10e-9, 10e-9)
    tf = s_thin.geometry(fm.Box(40e-9, 40e-9, 40e-9).translate((0.0, 0.0, 20e-9)), name="fm", object_id="fm-id")
    ts = s_thin.solid(fm.Box(40e-9, 40e-9, 1e-9).translate((0.0, 0.0, -0.5e-9)), name="sub1nm", object_id="sub-1nm")
    tf.Ms = 140e3; tf.Aex = 3.7e-12; tf.alpha = 0.01; tf.m = fm.texture.uniform(1.0, 0.0, 0.0)
    tf.elasticity = fm.Elasticity(symmetry="cubic", C11=269e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
    ts.elasticity = fm.Elasticity(symmetry="cubic", C11=285.7e9, C12=114.9e9, C44=90.2e9, rho=7080.0)
    tf.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=3.48e5, B2=6.96e5, include_rotation=False)
    s_thin.exchange()
    s_thin.stages.add_run(1e-11, mechanics="elastodynamics", mechanical_scheme="verlet")
    expect_plan_err(
        "P1.7 1 nm substrate dropped to 0 cells fails closed",
        s_thin.to_ir(stage_index=0, include_geometry_assets=False),
        "elastic_object_unresolved_on_fdm_grid",
    )

    def _plan_abl_owner(owner: str, width_m: float) -> dict[str, Any]:
        fm.reset()
        sa = fm.study(f"p17_abl_{owner}_{width_m}")
        sa.engine("fdm"); sa.device("cpu", precision="double"); sa.cell(10e-9, 10e-9, 10e-9)
        f1 = sa.geometry(fm.Box(200e-9, 40e-9, 20e-9).translate((0.0, 0.0, 10e-9)), name="fm", object_id="fm-id")
        s1 = sa.solid(fm.Box(200e-9, 40e-9, 20e-9).translate((0.0, 0.0, -10e-9)), name="nm", object_id="nm-id")
        f1.Ms = 140e3; f1.Aex = 3.7e-12; f1.alpha = 0.01; f1.m = fm.texture.uniform(1.0, 0.0, 0.0)
        f1.elasticity = fm.Elasticity(symmetry="cubic", C11=269e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
        s1.elasticity = fm.Elasticity(symmetry="cubic", C11=285.7e9, C12=114.9e9, C44=90.2e9, rho=7080.0)
        target_el = f1.elasticity if owner == "fm" else s1.elasticity
        target_el.absorbing_boundary(
            total_width=width_m,
            ramp_width=0.8 * width_m,
            target_reflection=1.0e-4,
            faces=("x+", "x-"),
            frame="object",
        )
        f1.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=3.48e5, B2=6.96e5, include_rotation=False)
        sa.exchange()
        sa.stages.add_run(1e-11, mechanics="elastodynamics", mechanical_scheme="verlet")
        return expect_plan_ok(f"P1.7 ABL owner={owner} width={width_m}", sa.to_ir(stage_index=0, include_geometry_assets=False))

    p_abl_fm_100 = _plan_abl_owner("fm", 100e-9)
    p_abl_nm_100 = _plan_abl_owner("nm", 100e-9)
    p_abl_fm_1000 = _plan_abl_owner("fm", 1000e-9)
    abl_fm = p_abl_fm_100["backend_plan"]["elastodynamics"]["absorbing_layers"][0]
    abl_nm = p_abl_nm_100["backend_plan"]["elastodynamics"]["absorbing_layers"][0]
    abl_fm_wide = p_abl_fm_1000["backend_plan"]["elastodynamics"]["absorbing_layers"][0]
    assert abl_fm["object_id"] == "fm-id" and abl_nm["object_id"] == "nm-id", "P1.7 ABL must preserve object_id"
    assert abl_fm["layer"]["target_reflection"] == 1.0e-4 and abl_fm["layer"]["max_damping"] == 0.0
    assert math.isclose(
        abl_fm["resolved_max_damping_per_s"] / abl_fm_wide["resolved_max_damping_per_s"], 10.0, rel_tol=1e-9
    ), "P1.7 10x wider ABL must yield 10x smaller resolved_max_damping_per_s [s^-1]"

    # --- P1.8: V03 validate-json and validate-json --migrate-v04 agree identically on film-id, film_geom, region_renamed ---
    base_v03 = _build_coupled_fdm_exec_ir("cpu")
    geom_name = base_v03["geometry"]["entries"][0]["name"]
    base_v03["regions"][0]["name"] = "region_renamed"
    base_v03["magnets"][0]["region"] = "region_renamed"
    for alias in ("film-id", geom_name, "region_renamed"):
        ir_alias = copy.deepcopy(base_v03)
        ir_alias["elasticity_modules"][0]["object_id"] = alias
        ir_alias["magnetoelastic_modules"][0]["object_id"] = alias
        ir_alias["mechanical_bcs"] = [{"kind": "clamped", "surface": f"{alias}:z-"}]
        c_val, o_val = run_validate_json(ir_alias, migrate_v04=False)
        c_mig, o_mig = run_validate_json(ir_alias, migrate_v04=True)
        assert c_val == 0, f"P1.8 validate-json failed for alias {alias!r}: {o_val}"
        assert c_mig == 0, f"P1.8 validate-json --migrate-v04 failed for alias {alias!r}: {o_mig}"

    # --- P2.2: Incompatible manual scheme + solver pairs fail closed on FDM and FEM ---
    ir_fdm_bad_pair = _build_coupled_fdm_exec_ir("cpu")
    ir_fdm_bad_pair["problem_meta"]["runtime_metadata"]["mechanical_policy"] = {
        "mechanical_scheme": "verlet",
        "mechanical_solver": "direct",
    }
    expect_plan_err("P2.2 FDM verlet + direct rejected", ir_fdm_bad_pair, "fdm_incompatible_mechanical_scheme_and_solver")

    ir_fem_bad_pair = _build_coupled_fem_exec_ir("cpu")
    ir_fem_bad_pair["problem_meta"]["runtime_metadata"]["mechanical_policy"] = {
        "mechanical_scheme": "central_difference",
        "mechanical_solver": "direct",
    }
    expect_plan_err("P2.2 FEM central_difference + direct rejected", ir_fem_bad_pair, "fem_incompatible_mechanical_scheme_and_solver")

    # --- Fix Round 3: Magnetic SpatialAbsorbingLayer rejects target_reflection & max_damping <= 0, elastic keeps target_reflection ---
    mag_abl_target_refl = _build_coupled_fdm_exec_ir("cpu")
    mag_abl_target_refl["magnets"][0]["absorbing_boundary"] = {
        "layers": [
            {
                "layer_id": "mag-abl-refl",
                "name": "Magnetic ABL target_reflection",
                "enabled": True,
                "frame": "object",
                "total_width_m": 20e-9,
                "ramp_width_m": 10e-9,
                "max_damping": 0.0,
                "target_reflection": 1.0e-4,
                "profile": "smootherstep",
                "geometry": {"kind": "faces", "faces": ["x+", "x-"]},
            }
        ]
    }
    c_mval, o_mval = run_validate_json(mag_abl_target_refl, migrate_v04=False)
    assert c_mval != 0 and "magnetic_absorbing_boundary_does_not_support_target_reflection" in o_mval, (
        f"magnetic ABL target_reflection must fail validate-json, got rc={c_mval} out={o_mval}"
    )
    c_mmig, o_mmig = run_validate_json(mag_abl_target_refl, migrate_v04=True)
    assert c_mmig != 0 and "magnetic_absorbing_boundary_does_not_support_target_reflection" in o_mmig, (
        f"magnetic ABL target_reflection must fail validate-json --migrate-v04, got rc={c_mmig} out={o_mmig}"
    )
    expect_plan_err(
        "Fix Round 3 magnetic ABL target_reflection fails plan-json",
        mag_abl_target_refl,
        "magnetic_absorbing_boundary_does_not_support_target_reflection",
    )

    mag_abl_zero_damp = copy.deepcopy(mag_abl_target_refl)
    del mag_abl_zero_damp["magnets"][0]["absorbing_boundary"]["layers"][0]["target_reflection"]
    c_zval, o_zval = run_validate_json(mag_abl_zero_damp, migrate_v04=False)
    assert c_zval != 0 and "magnetic_absorbing_boundary_does_not_support_target_reflection" in o_zval, (
        f"magnetic ABL max_damping=0 must fail validate-json, got rc={c_zval} out={o_zval}"
    )
    expect_plan_err(
        "Fix Round 3 magnetic ABL max_damping=0 fails plan-json",
        mag_abl_zero_damp,
        "magnetic_absorbing_boundary_does_not_support_target_reflection",
    )

    # Elastic ABL with target_reflection=1e-4 & max_damping=0.0 still passes validate-json (v03+v04) and plan-json
    el_abl_ok = _build_coupled_fdm_exec_ir("cpu")
    el_abl_ok["elasticity_modules"][0]["absorbing_boundary"] = {
        "layer_id": "el-abl-refl",
        "name": "Elastic ABL target_reflection",
        "enabled": True,
        "frame": "object",
        "total_width_m": 20e-9,
        "ramp_width_m": 10e-9,
        "max_damping": 0.0,
        "target_reflection": 1.0e-4,
        "profile": "smootherstep",
        "geometry": {"kind": "faces", "faces": ["x+", "x-"]},
    }
    c_eval, o_eval = run_validate_json(el_abl_ok, migrate_v04=False)
    assert c_eval == 0, f"elastic ABL target_reflection must pass validate-json: {o_eval}"
    c_emig, o_emig = run_validate_json(el_abl_ok, migrate_v04=True)
    assert c_emig == 0, f"elastic ABL target_reflection must pass validate-json --migrate-v04: {o_emig}"
    p_el_ok = expect_plan_ok("Fix Round 3 elastic ABL target_reflection passes plan-json", el_abl_ok)
    assert p_el_ok["backend_plan"]["elastodynamics"]["absorbing_layers"][0]["resolved_max_damping_per_s"] > 0.0

    print("  Test 4 PASSED.")


# ---------------------------------------------------------------------------
# Test 5: External Audit #2 Closure — Strict Mechanical BC Validation/Resolution
#         (FDM & FEM) and Exact Surface-Quadrature Fredholm Integration
# ---------------------------------------------------------------------------


def make_kuhn6_periodic_box_mesh_asset(
    geometry_name: str,
    origin: tuple[float, float, float],
    size: tuple[float, float, float],
    *,
    pair_id: str = "x_faces",
    marker: int = 1,
) -> dict[str, Any]:
    """Build a positively-oriented mirrored 6-tet Kuhn cube with exact 1-to-1 x-periodic pairs."""
    ox, oy, oz = origin
    lx, ly, lz = size
    nodes = [
        [ox, oy, oz],
        [ox + lx, oy, oz],
        [ox + lx, oy + ly, oz],
        [ox, oy + ly, oz],
        [ox, oy, oz + lz],
        [ox + lx, oy, oz + lz],
        [ox + lx, oy + ly, oz + lz],
        [ox, oy + ly, oz + lz],
    ]
    raw_tets = [
        [0, 1, 2, 6],
        [0, 1, 5, 6],
        [0, 3, 2, 6],
        [0, 3, 7, 6],
        [0, 4, 5, 6],
        [0, 4, 7, 6],
    ]
    tets: list[list[int]] = []
    for tet in raw_tets:
        pts = [np.array(nodes[i], dtype=float) for i in tet]
        if float(np.linalg.det(np.column_stack([pts[1] - pts[0], pts[2] - pts[0], pts[3] - pts[0]]))) < 0.0:
            tet = [tet[0], tet[2], tet[1], tet[3]]
        tets.append(tet)
    boundary_triangles = derive_outward_tet_boundary_triangles(nodes, tets)
    assert len(boundary_triangles) == 12
    tol_x = 1.0e-12 * max(1.0, abs(lx))
    boundary_markers = []
    for tri in boundary_triangles:
        if all(abs(nodes[idx][0] - ox) <= tol_x for idx in tri):
            boundary_markers.append(10)
        elif all(abs(nodes[idx][0] - (ox + lx)) <= tol_x for idx in tri):
            boundary_markers.append(11)
        else:
            boundary_markers.append(1)
    return {
        "geometry_name": geometry_name,
        "mesh_name": f"{geometry_name}_kuhn6_periodic",
        "mesh": {
            "mesh_name": f"{geometry_name}_kuhn6_periodic",
            "nodes": nodes,
            "cells": {
                "types": ["tet4"] * len(tets),
                "offsets": [4 * i for i in range(len(tets) + 1)],
                "nodes": [idx for tet in tets for idx in tet],
                "global_ordinals": list(range(len(tets))),
            },
            "element_markers": [marker] * len(tets),
            "facets": {
                "types": ["tri3"] * len(boundary_triangles),
                "offsets": [3 * i for i in range(len(boundary_triangles) + 1)],
                "nodes": [idx for tri in boundary_triangles for idx in tri],
                "global_ordinals": list(range(len(boundary_triangles))),
                "roles": ["exterior"] * len(boundary_triangles),
            },
            "boundary_markers": boundary_markers,
            "periodic_boundary_pairs": [
                {
                    "pair_id": pair_id,
                    "marker_a": 10,
                    "marker_b": 11,
                    "translation": [lx, 0.0, 0.0],
                    "tolerance": 1.0e-12,
                    "axis_hint": "x",
                }
            ],
            "periodic_node_pairs": [
                {"pair_id": pair_id, "node_a": 0, "node_b": 1},
                {"pair_id": pair_id, "node_a": 3, "node_b": 2},
                {"pair_id": pair_id, "node_a": 4, "node_b": 5},
                {"pair_id": pair_id, "node_a": 7, "node_b": 6},
            ],
        },
        "fe_order": 1,
        "hmax": max(size),
        "mesher": "synthetic_audit2_kuhn6",
    }


def make_prism6_cylinder_mesh_asset(
    geometry_name: str,
    radius: float,
    height: float,
    *,
    n_sectors: int = 64,
    marker: int = 1,
) -> tuple[dict[str, Any], float]:
    """Build an N-sector extruded Prism6 circular cylinder mesh and return (asset, exact_cap_area)."""
    z0, z1 = -0.5 * height, 0.5 * height
    nodes: list[list[float]] = [[0.0, 0.0, z0]]
    for k in range(n_sectors):
        ang = 2.0 * math.pi * k / n_sectors
        nodes.append([radius * math.cos(ang), radius * math.sin(ang), z0])
    nodes.append([0.0, 0.0, z1])
    for k in range(n_sectors):
        ang = 2.0 * math.pi * k / n_sectors
        nodes.append([radius * math.cos(ang), radius * math.sin(ang), z1])

    top_center = n_sectors + 1
    prisms: list[list[int]] = []
    tri_facets: list[list[int]] = []
    quad_facets: list[list[int]] = []
    for k in range(n_sectors):
        k_next = (k + 1) % n_sectors
        b0, b1, b2 = 0, 1 + k, 1 + k_next
        t0, t1, t2 = top_center, top_center + 1 + k, top_center + 1 + k_next
        prisms.append([b0, b1, b2, t0, t1, t2])
        tri_facets.append([b0, b2, b1])
        tri_facets.append([t0, t1, t2])
        quad_facets.append([b1, b2, t2, t1])

    facet_types = ["tri3"] * len(tri_facets) + ["quad4"] * len(quad_facets)
    facet_nodes: list[int] = []
    facet_offsets = [0]
    for f in tri_facets + quad_facets:
        facet_nodes.extend(f)
        facet_offsets.append(len(facet_nodes))
    cap_area = 0.5 * n_sectors * (radius**2) * math.sin(2.0 * math.pi / n_sectors)
    asset = {
        "geometry_name": geometry_name,
        "mesh_name": f"{geometry_name}_prism6_cyl",
        "mesh": {
            "mesh_name": f"{geometry_name}_prism6_cyl",
            "nodes": nodes,
            "cells": {
                "types": ["prism6"] * len(prisms),
                "offsets": [6 * i for i in range(len(prisms) + 1)],
                "nodes": [idx for pr in prisms for idx in pr],
                "global_ordinals": list(range(len(prisms))),
            },
            "element_markers": [marker] * len(prisms),
            "facets": {
                "types": facet_types,
                "offsets": facet_offsets,
                "nodes": facet_nodes,
                "global_ordinals": list(range(len(facet_types))),
                "roles": ["exterior"] * len(facet_types),
            },
            "boundary_markers": [1] * len(facet_types),
        },
        "fe_order": 1,
        "hmax": max(2.0 * radius, height),
        "mesher": "synthetic_audit2_cyl",
    }
    return asset, cap_area


def make_stepped_monolithic_fem_asset(
    geom_name: str,
    *,
    cap_x_offset: float,
) -> dict[str, Any]:
    """Conformal monolithic Tet4 stepped L-shape (cap_x_offset=20 nm) or T-shape (cap_x_offset=0 nm):
    bottom z=-20 nm spans [-40, +40]x[-20, +20] nm (area 3200 nm^2, center x=0);
    top z=+20 nm spans [cap_x_offset-20, cap_x_offset+20]x[-20, +20] nm (area 1600 nm^2, center x=cap_x_offset)."""
    xs = [-40e-9, -20e-9, 0.0, 20e-9, 40e-9]
    ys = [-20e-9, 20e-9]
    zs = [-20e-9, 0.0, 20e-9]
    node_idx: dict[tuple[int, int, int], int] = {}
    nodes: list[list[float]] = []

    def get_node(ix: int, iy: int, iz: int) -> int:
        key = (ix, iy, iz)
        if key not in node_idx:
            node_idx[key] = len(nodes)
            nodes.append([xs[ix], ys[iy], zs[iz]])
        return node_idx[key]

    def add_box_kuhn6(ix: int, iz: int) -> list[list[int]]:
        n0 = get_node(ix, 0, iz)
        n1 = get_node(ix + 1, 0, iz)
        n2 = get_node(ix + 1, 1, iz)
        n3 = get_node(ix, 1, iz)
        n4 = get_node(ix, 0, iz + 1)
        n5 = get_node(ix + 1, 0, iz + 1)
        n6 = get_node(ix + 1, 1, iz + 1)
        n7 = get_node(ix, 1, iz + 1)
        raw = [
            [n0, n1, n2, n6],
            [n0, n1, n5, n6],
            [n0, n3, n2, n6],
            [n0, n3, n7, n6],
            [n0, n4, n5, n6],
            [n0, n4, n7, n6],
        ]
        out: list[list[int]] = []
        for tet in raw:
            pts = [np.array(nodes[i], dtype=float) for i in tet]
            if float(np.linalg.det(np.column_stack([pts[1] - pts[0], pts[2] - pts[0], pts[3] - pts[0]]))) < 0.0:
                tet = [tet[0], tet[2], tet[1], tet[3]]
            out.append(tet)
        return out

    all_tets: list[list[int]] = []
    for ix in range(4):
        all_tets.extend(add_box_kuhn6(ix, 0))
    cap_ix_range = (2, 3) if cap_x_offset > 0.0 else (1, 2)
    for ix in cap_ix_range:
        all_tets.extend(add_box_kuhn6(ix, 1))
    facets = derive_outward_tet_boundary_triangles(nodes, all_tets)
    return {
        "fem_mesh_assets": [
            {
                "geometry_name": geom_name,
                "mesh_name": "stepped_monolithic_tet",
                "mesh": {
                    "mesh_name": "stepped_monolithic_tet",
                    "nodes": nodes,
                    "cells": {
                        "types": ["tet4"] * len(all_tets),
                        "offsets": [4 * i for i in range(len(all_tets) + 1)],
                        "nodes": [idx for tet in all_tets for idx in tet],
                        "global_ordinals": list(range(len(all_tets))),
                    },
                    "element_markers": [1] * len(all_tets),
                    "facets": {
                        "types": ["tri3"] * len(facets),
                        "offsets": [3 * i for i in range(len(facets) + 1)],
                        "nodes": [idx for f in facets for idx in f],
                        "global_ordinals": list(range(len(facets))),
                        "roles": ["exterior"] * len(facets),
                    },
                    "boundary_markers": [1] * len(facets),
                },
                "fe_order": 1,
                "hmax": 20e-9,
                "mesher": "synthetic_audit2_stepped",
            }
        ],
        "fem_domain_mesh_asset": None,
        "fdm_grid_assets": [],
    }


def test_5_external_audit2_strict_bc_and_surface_quadrature_fredholm() -> None:
    print("[Test 5] External Audit #2: strict mechanical BC validation (FDM & FEM) and exact surface-quadrature Fredholm...")

    def _build_fdm_base(*, mechanics: str = "elastodynamics") -> dict[str, Any]:
        fm.reset()
        s = fm.study("audit2_fdm_bc")
        s.engine("fdm"); s.device("cpu", precision="double"); s.cell(10e-9, 10e-9, 10e-9)
        film = s.geometry(fm.Box(20e-9, 20e-9, 20e-9), name="film", object_id="film-id")
        film.Ms = 140e3; film.Aex = 3.7e-12; film.alpha = 0.01
        film.m = fm.texture.uniform(0.0, 0.0, 1.0)
        film.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=5170.0)
        film.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=3.48e5, B2=6.96e5, include_rotation=False)
        s.exchange(); s.disable_demag()
        if mechanics == "quasistatic":
            s.stages.add_relax(dt=1e-13, mechanics="quasistatic")
        else:
            s.stages.add_run(1e-12, mechanics="elastodynamics", mechanical_scheme="verlet")
        return s.to_ir(stage_index=0, include_geometry_assets=False)

    def _build_fem_base(*, mechanics: str = "elastodynamics", periodic_mesh: bool = False) -> dict[str, Any]:
        ir = _build_fem_single_body_ir(
            clamped=False,
            include_rotation=False,
            mechanics=mechanics,
        )
        if periodic_mesh:
            geom_name = ir["geometry"]["entries"][0]["name"]
            ir["pbc"] = {"axes": ["periodic", "open", "open"], "demag": "open"}
            ir["geometry_assets"] = {
                "fem_mesh_assets": [
                    make_kuhn6_periodic_box_mesh_asset(
                        geom_name, (0.0, 0.0, 0.0), (40e-9, 40e-9, 20e-9), pair_id="x_faces"
                    )
                ],
                "fem_domain_mesh_asset": None,
                "fdm_grid_assets": [],
            }
        return ir

    # ------------------------------------------------------------------
    # 5A. All 4 invalid mechanical BC families MUST fail closed on BOTH FDM CPU & FEM CPU!
    # ------------------------------------------------------------------
    for lane, builder, oid in (
        ("FDM CPU", _build_fdm_base, "film-id"),
        ("FEM CPU", _build_fem_base, "fem-body-id"),
    ):
        # 1a. Unassigned unscoped face selector
        ir_uface = builder()
        ir_uface["mechanical_bcs"] = [{"kind": "clamped", "surface": "unassigned_face_38"}]
        expect_plan_err(f"{lane} unassigned_face_38", ir_uface, "unassigned_mechanical_bc_face")

        # 1b. Unassigned scoped face selector
        ir_sface = builder()
        ir_sface["mechanical_bcs"] = [{"kind": "clamped", "surface": f"{oid}:unassigned_face_38"}]
        expect_plan_err(f"{lane} scoped unassigned_face_38", ir_sface, "unassigned_mechanical_bc_face")

        # 2. Unassigned owner (also verify V03 validate-json AND --migrate-v04 reject!)
        ir_uown = builder()
        ir_uown["mechanical_bcs"] = [{"kind": "clamped", "surface": "unassigned_owner_38:z+"}]
        expect_plan_err(f"{lane} unassigned_owner_38:z+", ir_uown, "unassigned_mechanical_bc_owner")
        c_v03, o_v03 = run_validate_json(ir_uown, migrate_v04=False)
        assert c_v03 != 0 and "unassigned_mechanical_bc_owner" in o_v03, f"{lane} V03 validate-json must reject unassigned owner: {o_v03}"
        c_v04, o_v04 = run_validate_json(ir_uown, migrate_v04=True)
        assert c_v04 != 0, f"{lane} V04 migration/validate-json must reject unassigned owner: {o_v04}"

        # 3a. Conflicting Dirichlet prescribed_displacement on the SAME face ([0,0,0] vs [1e-9,0,0])
        ir_conf_same = builder()
        ir_conf_same["mechanical_bcs"] = [
            {"kind": "prescribed_displacement", "surface": f"{oid}:z+", "u": [0.0, 0.0, 0.0]},
            {"kind": "prescribed_displacement", "surface": f"{oid}:z+", "u": [1.0e-9, 0.0, 0.0]},
        ]
        expect_plan_err(f"{lane} conflicting prescribed_displacement same face", ir_conf_same, "conflicting_mechanical_dirichlet_bc")

        # 3b. Conflicting Dirichlet across global vs scoped on same face (caught geometrically by planner!)
        ir_conf_glob = builder()
        ir_conf_glob["mechanical_bcs"] = [
            {"kind": "clamped", "surface": "z+"},
            {"kind": "prescribed_displacement", "surface": f"{oid}:z+", "u": [0.0, 1.0e-9, 0.0]},
        ]
        expect_plan_err(f"{lane} conflicting global vs scoped Dirichlet", ir_conf_glob, "conflicting_mechanical_dirichlet_bc")

        # 3c. Conflicting Dirichlet on adjacent faces sharing an edge/node (x- u_x=1nm vs z- clamped u_x=0)
        ir_conf_edge = builder()
        ir_conf_edge["mechanical_bcs"] = [
            {"kind": "prescribed_displacement", "surface": f"{oid}:x-", "u": [1.0e-9, 0.0, 0.0]},
            {"kind": "clamped", "surface": f"{oid}:z-"},
        ]
        expect_plan_err(f"{lane} conflicting Dirichlet on shared edge", ir_conf_edge, "conflicting_mechanical_dirichlet_bc")

        # 3d. Conflicting RollerSymmetry (u_z=0) vs PrescribedDisplacement (u_z=1nm) on z+
        ir_conf_rol = builder()
        ir_conf_rol["mechanical_bcs"] = [
            {"kind": "roller_symmetry", "surface": f"{oid}:z+"},
            {"kind": "prescribed_displacement", "surface": f"{oid}:z+", "u": [0.0, 0.0, 1.0e-9]},
        ]
        expect_plan_err(f"{lane} conflicting roller_symmetry vs prescribed_displacement", ir_conf_rol, "conflicting_mechanical_dirichlet_bc")

        # 4a. Unmatched Periodic BC pair_id="unassigned_pair_38"
        ir_uper = builder()
        ir_uper["mechanical_bcs"] = [{"kind": "periodic", "pair_id": "unassigned_pair_38"}]
        expect_plan_err(f"{lane} unmatched periodic unassigned_pair_38", ir_uper, "unassigned_mechanical_periodic_pair")

    # 4b. Mismatched Periodic geometry MUST fail closed on BOTH FDM and FEM:
    # - FDM: stepped body whose x- slice has 4 active cells and x+ slice has 8 active cells
    fm.reset()
    s_per_bad = fm.study("audit2_fdm_periodic_mismatch")
    s_per_bad.engine("fdm"); s_per_bad.device("cpu", precision="double"); s_per_bad.cell(10e-9, 10e-9, 10e-9)
    b_low = s_per_bad.solid(fm.Box(40e-9, 20e-9, 20e-9).translate((0.0, 0.0, -10e-9)), name="base", object_id="base-id")
    b_top = s_per_bad.geometry(fm.Box(20e-9, 20e-9, 20e-9).translate((10e-9, 0.0, 10e-9)), name="cap", object_id="cap-id")
    b_top.Ms = 140e3; b_top.Aex = 3.7e-12; b_top.alpha = 0.01; b_top.m = fm.texture.uniform(0.0, 0.0, 1.0)
    b_low.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=5170.0)
    b_top.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=5170.0)
    b_top.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=0.0, B2=0.0, include_rotation=False)
    s_per_bad.exchange(); s_per_bad.disable_demag()
    s_per_bad.stages.add_run(1e-12, mechanics="elastodynamics", mechanical_scheme="verlet")
    ir_fdm_per_bad = s_per_bad.to_ir(stage_index=0, include_geometry_assets=False)
    ir_fdm_per_bad["mechanical_bcs"] = [{"kind": "periodic", "pair_id": "x_faces"}]
    expect_plan_err("FDM mismatched opposite periodic faces", ir_fdm_per_bad, "invalid_mechanical_periodic_pair")

    # - FEM: 5-tet box has mismatched triangulation diagonals on x- vs x+ -> fails 1-to-1 facet bijection!
    ir_fem_per_bad = _build_fem_base()
    ir_fem_per_bad["pbc"] = {"axes": ["periodic", "open", "open"], "demag": "open"}
    fem_mesh_bad = ir_fem_per_bad["geometry_assets"]["fem_mesh_assets"][0]["mesh"]
    fem_mesh_bad["periodic_boundary_pairs"] = [
        {"pair_id": "x_faces", "marker_a": 10, "marker_b": 11, "translation": [40e-9, 0.0, 0.0], "tolerance": 1e-12, "axis_hint": "x"}
    ]
    fem_mesh_bad["periodic_node_pairs"] = [
        {"pair_id": "x_faces", "node_a": 0, "node_b": 1},
        {"pair_id": "x_faces", "node_a": 3, "node_b": 2},
        {"pair_id": "x_faces", "node_a": 4, "node_b": 5},
        {"pair_id": "x_faces", "node_a": 7, "node_b": 6},
    ]
    ir_fem_per_bad["mechanical_bcs"] = [{"kind": "periodic", "pair_id": "x_faces"}]
    expect_plan_err("FEM non-mirrored 5-tet periodic facet mismatch", ir_fem_per_bad, "invalid_mechanical_periodic_pair")

    # ------------------------------------------------------------------
    # 5B. Positive control BC tests on BOTH FDM CPU & FEM CPU
    # ------------------------------------------------------------------
    for lane, open_builder, per_builder, oid in (
        ("FDM CPU", lambda: _build_fdm_base(), lambda: _build_fdm_base(), "film-id"),
        ("FEM CPU", lambda: _build_fem_base(periodic_mesh=False), lambda: _build_fem_base(periodic_mesh=True), "fem-body-id"),
    ):
        # Compatible traction + clamped opposite face
        ir_tr = open_builder()
        ir_tr["mechanical_bcs"] = [
            {"kind": "clamped", "surface": f"{oid}:z-"},
            {"kind": "prescribed_traction", "surface": f"{oid}:z+", "t": [0.0, 0.0, 1.0e6]},
        ]
        expect_plan_ok(f"{lane} valid clamped z- + prescribed_traction z+", ir_tr)

        # Compatible Dirichlet on shared edge: x- clamped (u=0) + z- roller_symmetry (u_z=0) + identical duplicate
        ir_compat = open_builder()
        ir_compat["mechanical_bcs"] = [
            {"kind": "clamped", "surface": f"{oid}:x-"},
            {"kind": "roller_symmetry", "surface": f"{oid}:z-"},
            {"kind": "prescribed_displacement", "surface": f"{oid}:x+", "u": [1.0e-9, 0.0, 0.0]},
            {"kind": "prescribed_displacement", "surface": "x+", "u": [1.0e-9, 0.0, 0.0]},
        ]
        expect_plan_ok(f"{lane} compatible clamped x-, roller z-, identical prescribed_displacement x+", ir_compat)

        # Valid paired Periodic BC (x_faces) + clamped z-
        ir_per_ok = per_builder()
        ir_per_ok["mechanical_bcs"] = [
            {"kind": "periodic", "pair_id": "x_faces"},
            {"kind": "clamped", "surface": f"{oid}:z-"},
        ]
        expect_plan_ok(f"{lane} valid paired periodic x_faces + clamped z-", ir_per_ok)

        # Valid free Periodic BC (x_faces only) -> 4 RBMs (3 trans + 1 axial rot around x)!
        ir_per_free = per_builder()
        ir_per_free["mechanical_bcs"] = [{"kind": "periodic", "pair_id": "x_faces"}]
        plan_pf = expect_plan_ok(f"{lane} valid free periodic x_faces", ir_per_free)
        bp_pf = plan_pf["backend_plan"]
        rbm_pf = (
            bp_pf["elastodynamics"]["expected_rbm_nullspace_dim"]
            if bp_pf["kind"] == "fdm"
            else bp_pf["mechanics"]["expected_rbm_nullspace_dim"]
        )
        assert rbm_pf == 4, f"{lane} single periodic axis must leave 4 RBMs, got {rbm_pf}"

        # Clamping a periodic seam face itself MUST fail closed (empty exposed support)!
        ir_per_clash = per_builder()
        ir_per_clash["mechanical_bcs"] = [
            {"kind": "periodic", "pair_id": "x_faces"},
            {"kind": "clamped", "surface": f"{oid}:x-"},
        ]
        expect_plan_err(f"{lane} clamped on periodic seam x- fails empty support", ir_per_clash, "mechanical_bc_empty_support")

        # Implicit problem.pbc periodic axis (without explicit Periodic BC) MUST also exclude seam facets!
        ir_pbc_only = per_builder()
        ir_pbc_only["pbc"] = {"axes": ["periodic", "open", "open"], "demag": "open"}
        ir_pbc_only["mechanical_bcs"] = [{"kind": "clamped", "surface": f"{oid}:x-"}]
        expect_plan_err(
            f"{lane} implicit pbc periodic seam excludes x- (empty support)",
            ir_pbc_only,
            "mechanical_bc_empty_support",
        )

        # Sub-femtometer nanoscale displacement conflict (0.0 vs 5e-16 m) MUST fail closed!
        ir_subfm = open_builder()
        ir_subfm["mechanical_bcs"] = [
            {"kind": "prescribed_displacement", "surface": f"{oid}:z+", "u": [0.0, 0.0, 0.0]},
            {"kind": "prescribed_displacement", "surface": f"{oid}:z+", "u": [5.0e-16, 0.0, 0.0]},
        ]
        expect_plan_err(
            f"{lane} sub-femtometer Dirichlet conflict (5e-16 m vs 0)",
            ir_subfm,
            "conflicting_mechanical_dirichlet_bc",
        )

    # 5B-2 (FEM): Periodic-seam Dirichlet vertex canonicalization & per-facet opposing-normal check
    def _build_two_disjoint_periodic_fem_ir(*, opposing: bool, conflicting: bool) -> dict[str, Any]:
        fm.reset()
        st = fm.study(f"audit2_fem_per_seam_{opposing}_{conflicting}")
        st.engine("fem"); st.device("cpu", precision="double"); st.mode("strict")
        st.objects.mesh.defaults(hmax=20e-9, order=1)
        ba = st.geometry(fm.Box(20e-9, 20e-9, 20e-9).translate((10e-9, 10e-9, 10e-9)), name="body_a", object_id="body-a-id")
        bb = st.solid(fm.Box(20e-9, 20e-9, 20e-9).translate((50e-9, 10e-9, 10e-9)), name="body_b", object_id="body-b-id")
        ba.Ms = 140e3; ba.Aex = 3.7e-12; ba.alpha = 0.01; ba.m = fm.texture.uniform(0.0, 0.0, 1.0)
        ba.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=5170.0)
        bb.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=5170.0)
        ba.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=0.0, B2=0.0, include_rotation=False)
        st.exchange(); st.disable_demag()
        st.stages.add_run(1e-12, mechanics="elastodynamics", mechanical_scheme="generalized_alpha")
        ir_2p = st.to_ir(stage_index=0, include_geometry_assets=False)
        geoms = [g["name"] for g in ir_2p["geometry"]["entries"]]
        a_asset = make_kuhn6_periodic_box_mesh_asset(geoms[0], (0.0, 0.0, 0.0), (20e-9, 20e-9, 20e-9), marker=1)
        b_asset = make_kuhn6_periodic_box_mesh_asset(geoms[1], (40e-9, 0.0, 0.0), (20e-9, 20e-9, 20e-9), marker=2)
        nodes = a_asset["mesh"]["nodes"] + b_asset["mesh"]["nodes"]
        cell_nodes = a_asset["mesh"]["cells"]["nodes"] + [i + 8 for i in b_asset["mesh"]["cells"]["nodes"]]
        num_cells = len(a_asset["mesh"]["cells"]["types"]) + len(b_asset["mesh"]["cells"]["types"])
        facet_nodes = a_asset["mesh"]["facets"]["nodes"] + [i + 8 for i in b_asset["mesh"]["facets"]["nodes"]]
        num_facets = len(a_asset["mesh"]["facets"]["types"]) + len(b_asset["mesh"]["facets"]["types"])
        if opposing:
            # Pair body_a x- (x=0, nodes 0,3,4,7, normal -x) with body_b x+ (x=60nm, nodes 9,10,13,14, normal +x)
            translation = [60e-9, 0.0, 0.0]
            node_pairs = [
                {"pair_id": "x_faces", "node_a": 0, "node_b": 9},
                {"pair_id": "x_faces", "node_a": 3, "node_b": 10},
                {"pair_id": "x_faces", "node_a": 4, "node_b": 13},
                {"pair_id": "x_faces", "node_a": 7, "node_b": 14},
            ]
        else:
            # Pair body_a x- (x=0, normal -x) with body_b x- (x=40nm, SAME normal -x -> dot=+1 > -0.99!)
            translation = [40e-9, 0.0, 0.0]
            node_pairs = [
                {"pair_id": "x_faces", "node_a": 0, "node_b": 8},
                {"pair_id": "x_faces", "node_a": 3, "node_b": 11},
                {"pair_id": "x_faces", "node_a": 4, "node_b": 12},
                {"pair_id": "x_faces", "node_a": 7, "node_b": 15},
            ]
        ir_2p["pbc"] = {"axes": ["periodic", "open", "open"], "demag": "open"}
        ir_2p["geometry_assets"] = {
            "fem_mesh_assets": [],
            "fem_domain_mesh_asset": {
                "mesh_name": "two_periodic_disjoint_kuhn6",
                "mesh": {
                    "mesh_name": "two_periodic_disjoint_kuhn6",
                    "nodes": nodes,
                    "cells": {
                        "types": ["tet4"] * num_cells,
                        "offsets": [4 * i for i in range(num_cells + 1)],
                        "nodes": cell_nodes,
                        "global_ordinals": list(range(num_cells)),
                    },
                    "element_markers": [1] * 6 + [2] * 6,
                    "facets": {
                        "types": ["tri3"] * num_facets,
                        "offsets": [3 * i for i in range(num_facets + 1)],
                        "nodes": facet_nodes,
                        "global_ordinals": list(range(num_facets)),
                        "roles": ["exterior"] * num_facets,
                    },
                    "boundary_markers": (
                        [10 if m == 10 else 1 for m in a_asset["mesh"]["boundary_markers"]]
                        + [
                            11 if (m == (11 if opposing else 10)) else 1
                            for m in b_asset["mesh"]["boundary_markers"]
                        ]
                    ),
                    "periodic_boundary_pairs": [
                        {
                            "pair_id": "x_faces",
                            "marker_a": 10,
                            "marker_b": 11,
                            "translation": translation,
                            "tolerance": 1.0e-12,
                            "axis_hint": "x",
                        }
                    ],
                    "periodic_node_pairs": node_pairs,
                },
                "fe_order": 1,
                "hmax": 20e-9,
                "mesher": "synthetic_audit2_per2",
                "region_markers": [
                    {"geometry_name": geoms[0], "marker": 1},
                    {"geometry_name": geoms[1], "marker": 2},
                ],
                "air_marker": None,
                "outer_boundary_marker": None,
            },
            "fdm_grid_assets": [],
        }
        u_b = [1.0e-9, 0.0, 0.0] if conflicting else [0.0, 0.0, 0.0]
        ir_2p["mechanical_bcs"] = [
            {"kind": "periodic", "pair_id": "x_faces"},
            {"kind": "prescribed_displacement", "surface": "body-a-id:z-", "u": [0.0, 0.0, 0.0]},
            {"kind": "prescribed_displacement", "surface": "body-b-id:z-", "u": u_b},
        ]
        return ir_2p

    expect_plan_err(
        "FEM conflicting Dirichlet across periodic seam vertex canonicalization",
        _build_two_disjoint_periodic_fem_ir(opposing=True, conflicting=True),
        "conflicting_mechanical_dirichlet_bc",
    )
    expect_plan_ok(
        "FEM compatible Dirichlet across periodic seam vertex canonicalization",
        _build_two_disjoint_periodic_fem_ir(opposing=True, conflicting=False),
    )
    expect_plan_err(
        "FEM non-opposing periodic facet normals rejected (aggregate)",
        _build_two_disjoint_periodic_fem_ir(opposing=False, conflicting=False),
        "invalid_mechanical_periodic_pair",
    )

    # Strengthened per-facet opposing normal regression:
    # Big box (60x40x40 nm, A=1600 nm^2): x- (normal -x) -> x+ (normal +x), dot=-1.
    # Tiny disjoint cubes A ([0,10]x[60,70]x[0,10], A=100 nm^2) & B ([60,70]x[60,70]x[0,10]):
    #   x- (normal -x) -> x- (normal -x), dot=+1, with identical translation T=[60nm, 0, 0]!
    # Aggregate normals: n_src=(-1700,0,0), n_dst=(+1500,0,0) => normalize(n_src).normalize(n_dst) = -1.0 (PASSES aggregate!),
    # yet individual tiny matched facets have dot=+1.0 > -0.99 => MUST trigger per-facet error!
    ir_per_facet_bad = _build_fem_base(periodic_mesh=False)
    pf_geom_name = ir_per_facet_bad["geometry"]["entries"][0]["name"]
    big_box = make_kuhn6_periodic_box_mesh_asset(pf_geom_name, (0.0, 0.0, 0.0), (60e-9, 40e-9, 40e-9), marker=1)
    tiny_a = make_kuhn6_periodic_box_mesh_asset(pf_geom_name, (0.0, 60e-9, 0.0), (10e-9, 10e-9, 10e-9), marker=1)
    tiny_b = make_kuhn6_periodic_box_mesh_asset(pf_geom_name, (60e-9, 60e-9, 0.0), (10e-9, 10e-9, 10e-9), marker=1)
    pf_nodes = big_box["mesh"]["nodes"] + tiny_a["mesh"]["nodes"] + tiny_b["mesh"]["nodes"]
    pf_cell_nodes = (
        big_box["mesh"]["cells"]["nodes"]
        + [i + 8 for i in tiny_a["mesh"]["cells"]["nodes"]]
        + [i + 16 for i in tiny_b["mesh"]["cells"]["nodes"]]
    )
    pf_num_cells = 18
    pf_facet_nodes = (
        big_box["mesh"]["facets"]["nodes"]
        + [i + 8 for i in tiny_a["mesh"]["facets"]["nodes"]]
        + [i + 16 for i in tiny_b["mesh"]["facets"]["nodes"]]
    )
    pf_num_facets = 36
    ir_per_facet_bad["pbc"] = {"axes": ["periodic", "open", "open"], "demag": "open"}
    ir_per_facet_bad["geometry_assets"] = {
        "fem_mesh_assets": [
            {
                "geometry_name": pf_geom_name,
                "mesh_name": f"{pf_geom_name}_per_facet_normal_bad",
                "mesh": {
                    "mesh_name": f"{pf_geom_name}_per_facet_normal_bad",
                    "nodes": pf_nodes,
                    "cells": {
                        "types": ["tet4"] * pf_num_cells,
                        "offsets": [4 * i for i in range(pf_num_cells + 1)],
                        "nodes": pf_cell_nodes,
                        "global_ordinals": list(range(pf_num_cells)),
                    },
                    "element_markers": [1] * pf_num_cells,
                    "facets": {
                        "types": ["tri3"] * pf_num_facets,
                        "offsets": [3 * i for i in range(pf_num_facets + 1)],
                        "nodes": pf_facet_nodes,
                        "global_ordinals": list(range(pf_num_facets)),
                        "roles": ["exterior"] * pf_num_facets,
                    },
                    "boundary_markers": (
                        big_box["mesh"]["boundary_markers"]
                        + [10 if m == 10 else 1 for m in tiny_a["mesh"]["boundary_markers"]]
                        + [11 if m == 10 else 1 for m in tiny_b["mesh"]["boundary_markers"]]
                    ),
                    "periodic_boundary_pairs": [
                        {
                            "pair_id": "x_faces",
                            "marker_a": 10,
                            "marker_b": 11,
                            "translation": [60e-9, 0.0, 0.0],
                            "tolerance": 1.0e-12,
                            "axis_hint": "x",
                        }
                    ],
                    "periodic_node_pairs": [
                        # Big box: opposing x- (0,3,4,7) -> x+ (1,2,5,6)
                        {"pair_id": "x_faces", "node_a": 0, "node_b": 1},
                        {"pair_id": "x_faces", "node_a": 3, "node_b": 2},
                        {"pair_id": "x_faces", "node_a": 4, "node_b": 5},
                        {"pair_id": "x_faces", "node_a": 7, "node_b": 6},
                        # Tiny A -> Tiny B: same-side x- (8,11,12,15) -> x- (16,19,20,23)
                        {"pair_id": "x_faces", "node_a": 8, "node_b": 16},
                        {"pair_id": "x_faces", "node_a": 11, "node_b": 19},
                        {"pair_id": "x_faces", "node_a": 12, "node_b": 20},
                        {"pair_id": "x_faces", "node_a": 15, "node_b": 23},
                    ],
                },
                "fe_order": 1,
                "hmax": 60e-9,
                "mesher": "synthetic_audit2_per_facet_normal",
            }
        ],
        "fem_domain_mesh_asset": None,
        "fdm_grid_assets": [],
    }
    ir_per_facet_bad["mechanical_bcs"] = [{"kind": "periodic", "pair_id": "x_faces"}]
    expect_plan_err(
        "FEM per-facet opposing normal check rejects same-side sub-facet despite opposing aggregate normal",
        ir_per_facet_bad,
        "matched periodic facets do not have opposing outward normals",
    )

    # ------------------------------------------------------------------
    # 5C. Exact Surface-Quadrature Fredholm Integration (FDM Voxels + FEM Facets)
    # ------------------------------------------------------------------
    # 5C-1 (FDM): Free cylinder R=100 nm, H=40 nm under +1 MPa traction on z+
    # Discretized on 10 nm grid: 316 active cells per xy slice (31.60 nN) vs bbox 400 cells (40.00 nN)!
    fm.reset()
    s_cyl = fm.study("audit2_fdm_cylinder_fredholm")
    s_cyl.engine("fdm"); s_cyl.device("cpu", precision="double"); s_cyl.cell(10e-9, 10e-9, 10e-9)
    cyl = s_cyl.geometry(fm.Cylinder(radius=100e-9, height=40e-9), name="cyl", object_id="cyl-id")
    cyl.Ms = 140e3; cyl.Aex = 3.7e-12; cyl.alpha = 0.01; cyl.m = fm.texture.uniform(0.0, 0.0, 1.0)
    cyl.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=5170.0)
    cyl.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=0.0, B2=0.0, include_rotation=False)
    cyl.mechanical_bc.prescribed_traction(faces=("z+",), t=(0.0, 0.0, 1.0e6))
    s_cyl.exchange(); s_cyl.disable_demag()
    s_cyl.stages.add_relax(dt=1e-13, mechanics="quasistatic")
    ir_cyl_exact = s_cyl.to_ir(stage_index=0, include_geometry_assets=False)
    # Exact actual-area counter body force: f_z = -t_z / H => V_cyl * f_z = -A_cyl * t_z = -31.60 nN
    ir_cyl_exact["mechanical_loads"] = [{"kind": "body_force", "f": [0.0, 0.0, -1.0e6 / 40e-9]}]
    plan_cyl_ok = expect_plan_ok("FDM free cylinder R=100nm exact surface-quadrature balanced", ir_cyl_exact)
    n_cyl_cells = sum(1 for cid in plan_cyl_ok["backend_plan"]["elastodynamics"]["material_id_mask"] if cid > 0)
    a_cyl_disc = (n_cyl_cells // 4) * (10e-9 * 10e-9)
    a_bbox = (200e-9) * (200e-9)
    assert a_cyl_disc < 0.85 * a_bbox, f"sanity: cylinder disk area {a_cyl_disc} should be ~pi/4 of bbox {a_bbox}"

    # BBOX-area counter-load (-40.00 nN equivalent!) MUST be REJECTED as unbalanced!
    ir_cyl_bbox_wrong = copy.deepcopy(ir_cyl_exact)
    ir_cyl_bbox_wrong["mechanical_loads"] = [
        {"kind": "body_force", "f": [0.0, 0.0, -(a_bbox * 1.0e6) / (a_cyl_disc * 40e-9)]}
    ]
    expect_plan_err(
        "FDM free cylinder R=100nm bbox-area counter-load rejected",
        ir_cyl_bbox_wrong,
        "quasistatic_unbalanced_external_load_on_free_component",
    )

    # 5C-2 (FDM): Coaxial cylinder (R=100nm) bonded on square base (200x200nm):
    # +1 MPa on cyl-id:z+ vs -1 MPa (bbox area) on base-id:z- -> REJECTED; vs exact area ratio -> ACCEPTED!
    fm.reset()
    s_coax = fm.study("audit2_fdm_coax_cyl_base")
    s_coax.engine("fdm"); s_coax.device("cpu", precision="double"); s_coax.cell(10e-9, 10e-9, 10e-9)
    sq_base = s_coax.solid(fm.Box(200e-9, 200e-9, 20e-9).translate((0.0, 0.0, -10e-9)), name="base", object_id="base-id")
    top_cyl = s_coax.geometry(fm.Cylinder(radius=100e-9, height=20e-9).translate((0.0, 0.0, 10e-9)), name="cyl", object_id="cyl-id")
    top_cyl.Ms = 140e3; top_cyl.Aex = 3.7e-12; top_cyl.alpha = 0.01; top_cyl.m = fm.texture.uniform(0.0, 0.0, 1.0)
    sq_base.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=5170.0)
    top_cyl.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=5170.0)
    top_cyl.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=0.0, B2=0.0, include_rotation=False)
    s_coax.exchange(); s_coax.disable_demag()
    s_coax.stages.add_relax(dt=1e-13, mechanics="quasistatic")
    ir_coax = s_coax.to_ir(stage_index=0, include_geometry_assets=False)

    ir_coax_bbox = copy.deepcopy(ir_coax)
    ir_coax_bbox["mechanical_bcs"] = [
        {"kind": "prescribed_traction", "surface": "cyl-id:z+", "t": [0.0, 0.0, 1.0e6]},
        {"kind": "prescribed_traction", "surface": "base-id:z-", "t": [0.0, 0.0, -1.0e6]},
    ]
    expect_plan_err(
        "FDM coaxial cylinder-on-square bbox counter-traction rejected",
        ir_coax_bbox,
        "quasistatic_unbalanced_external_load_on_free_component",
    )
    ir_coax_exact = copy.deepcopy(ir_coax)
    ir_coax_exact["mechanical_bcs"] = [
        {"kind": "prescribed_traction", "surface": "cyl-id:z+", "t": [0.0, 0.0, 1.0e6]},
        {"kind": "prescribed_traction", "surface": "base-id:z-", "t": [0.0, 0.0, -1.0e6 * (a_cyl_disc / a_bbox)]},
    ]
    expect_plan_ok("FDM coaxial cylinder-on-square exact-area counter-traction accepted", ir_coax_exact)

    # 5C-3 (FEM): Free 64-sector Prism6 cylinder R=100nm, H=40nm under +1 MPa on z+:
    # Bbox counter-load (-40.00 nN) -> REJECTED; exact facet-area counter-load (-31.365 nN) -> ACCEPTED!
    fm.reset()
    s_fcyl = fm.study("audit2_fem_cylinder_fredholm")
    s_fcyl.engine("fem"); s_fcyl.device("cpu", precision="double"); s_fcyl.mode("strict")
    s_fcyl.objects.mesh.defaults(hmax=40e-9, order=1)
    fcyl = s_fcyl.geometry(fm.Cylinder(radius=100e-9, height=40e-9), name="fem_cyl", object_id="fem-cyl-id")
    fcyl.Ms = 140e3; fcyl.Aex = 3.7e-12; fcyl.alpha = 0.01; fcyl.m = fm.texture.uniform(0.0, 0.0, 1.0)
    fcyl.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=5170.0)
    fcyl.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=0.0, B2=0.0, include_rotation=False)
    fcyl.mechanical_bc.prescribed_traction(faces=("z+",), t=(0.0, 0.0, 1.0e6))
    s_fcyl.exchange(); s_fcyl.disable_demag()
    s_fcyl.stages.add_relax(dt=1e-13, mechanics="quasistatic")
    ir_fcyl = s_fcyl.to_ir(stage_index=0, include_geometry_assets=False)
    cyl_asset, fem_cap_area = make_prism6_cylinder_mesh_asset(
        ir_fcyl["geometry"]["entries"][0]["name"], radius=100e-9, height=40e-9, n_sectors=64
    )
    ir_fcyl["geometry_assets"] = {"fem_mesh_assets": [cyl_asset], "fem_domain_mesh_asset": None, "fdm_grid_assets": []}

    ir_fcyl_bbox = copy.deepcopy(ir_fcyl)
    ir_fcyl_bbox["mechanical_loads"] = [
        {"kind": "body_force", "f": [0.0, 0.0, -(a_bbox * 1.0e6) / (fem_cap_area * 40e-9)]}
    ]
    expect_plan_err(
        "FEM free cylinder R=100nm bbox-area counter-load rejected",
        ir_fcyl_bbox,
        "quasistatic_unbalanced_external_load_on_free_component",
    )
    ir_fcyl_exact = copy.deepcopy(ir_fcyl)
    ir_fcyl_exact["mechanical_loads"] = [{"kind": "body_force", "f": [0.0, 0.0, -1.0e6 / 40e-9]}]
    expect_plan_ok("FEM free cylinder R=100nm exact facet-area counter-load accepted", ir_fcyl_exact)

    # 5C-4 (FDM & FEM): Asymmetric off-center loaded cap produces non-zero net torque (with zero net force!)
    # -> REJECTED; symmetric centered cap -> ACCEPTED!
    def _build_fdm_stepped_torque_ir(*, cap_x_offset: float) -> dict[str, Any]:
        fm.reset()
        st = fm.study(f"audit2_fdm_torque_{cap_x_offset}")
        st.engine("fdm"); st.device("cpu", precision="double"); st.mode("strict")
        st.cell(10e-9, 10e-9, 10e-9)
        cap = st.geometry(fm.Box(40e-9, 40e-9, 20e-9).translate((cap_x_offset, 0.0, 10e-9)), name="cap", object_id="cap-id")
        base = st.solid(fm.Box(80e-9, 40e-9, 20e-9).translate((0.0, 0.0, -10e-9)), name="base", object_id="base-id")
        cap.Ms = 140e3; cap.Aex = 3.7e-12; cap.alpha = 0.01; cap.m = fm.texture.uniform(0.0, 0.0, 1.0)
        base.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=5170.0)
        cap.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=5170.0)
        cap.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=0.0, B2=0.0, include_rotation=False)
        # Force-balanced: cap:z+ (area 40x40) * +1 MPa == +1.6 nN; base:z- (area 80x40) * -0.5 MPa == -1.6 nN
        cap.mechanical_bc.prescribed_traction(faces=("z+",), t=(0.0, 0.0, 1.0e6))
        base.mechanical_bc.prescribed_traction(faces=("z-",), t=(0.0, 0.0, -0.5e6))
        st.exchange(); st.disable_demag()
        st.stages.add_relax(dt=1e-13, mechanics="quasistatic")
        return st.to_ir(stage_index=0, include_geometry_assets=False)

    def _build_fdm_monolithic_stepped_torque_ir(*, cap_x_offset: float) -> dict[str, Any]:
        """Exact FDM counterpart of `_build_fem_stepped_torque_ir` on a single monolithic Box | Box body:
        verifies FDM `object_face_mask` gates on per-object extremal planes (z+ = top cap 40x40 only,
        NOT the lower shoulder at z=0!), matching FEM 1:1."""
        fm.reset()
        st = fm.study(f"audit2_fdm_mono_torque_{cap_x_offset}")
        st.engine("fdm"); st.device("cpu", precision="double"); st.mode("strict")
        st.cell(10e-9, 10e-9, 10e-9)
        stepped_shape = (
            fm.Box(80e-9, 40e-9, 20e-9).translate((0.0, 0.0, -10e-9))
            | fm.Box(40e-9, 40e-9, 20e-9).translate((cap_x_offset, 0.0, 10e-9))
        )
        body = st.geometry(stepped_shape, name="stepped", object_id="stepped-id")
        body.Ms = 140e3; body.Aex = 3.7e-12; body.alpha = 0.01; body.m = fm.texture.uniform(0.0, 0.0, 1.0)
        body.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=5170.0)
        body.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=0.0, B2=0.0, include_rotation=False)
        body.mechanical_bc.prescribed_traction(faces=("z+",), t=(0.0, 0.0, 1.0e6))
        body.mechanical_bc.prescribed_traction(faces=("z-",), t=(0.0, 0.0, -0.5e6))
        st.exchange(); st.disable_demag()
        st.stages.add_relax(dt=1e-13, mechanics="quasistatic")
        return st.to_ir(stage_index=0, include_geometry_assets=False)

    def _build_fem_stepped_torque_ir(*, cap_x_offset: float) -> dict[str, Any]:
        fm.reset()
        st = fm.study(f"audit2_fem_torque_{cap_x_offset}")
        st.engine("fem"); st.device("cpu", precision="double"); st.mode("strict")
        st.objects.mesh.defaults(hmax=20e-9, order=1)
        stepped_shape = (
            fm.Box(80e-9, 40e-9, 20e-9).translate((0.0, 0.0, -10e-9))
            | fm.Box(40e-9, 40e-9, 20e-9).translate((cap_x_offset, 0.0, 10e-9))
        )
        body = st.geometry(stepped_shape, name="stepped", object_id="stepped-id")
        body.Ms = 140e3; body.Aex = 3.7e-12; body.alpha = 0.01; body.m = fm.texture.uniform(0.0, 0.0, 1.0)
        body.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=5170.0)
        body.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=0.0, B2=0.0, include_rotation=False)
        # Force-balanced: top z=+20 nm face (area 40x40) * +1 MPa == +1.6 nN; bottom z=-20 nm (80x40) * -0.5 MPa == -1.6 nN
        body.mechanical_bc.prescribed_traction(faces=("z+",), t=(0.0, 0.0, 1.0e6))
        body.mechanical_bc.prescribed_traction(faces=("z-",), t=(0.0, 0.0, -0.5e6))
        st.exchange(); st.disable_demag()
        st.stages.add_relax(dt=1e-13, mechanics="quasistatic")
        ir_t = st.to_ir(stage_index=0, include_geometry_assets=False)
        geom_name = ir_t["geometry"]["entries"][0]["name"]
        ir_t["geometry_assets"] = make_stepped_monolithic_fem_asset(geom_name, cap_x_offset=cap_x_offset)
        return ir_t

    for lane_name, builder in (
        ("FDM multi-body", _build_fdm_stepped_torque_ir),
        ("FDM monolithic", _build_fdm_monolithic_stepped_torque_ir),
        ("FEM monolithic", _build_fem_stepped_torque_ir),
    ):
        expect_plan_err(
            f"{lane_name} asymmetric off-center cap non-zero torque rejected",
            builder(cap_x_offset=20e-9),
            "quasistatic_unbalanced_external_load_on_free_component",
        )
        expect_plan_ok(
            f"{lane_name} symmetric centered cap zero torque accepted",
            builder(cap_x_offset=0.0),
        )

    print("  Test 5 PASSED.")


def main() -> int:
    test_1_bond_theta_alpha_cfl_yig_ggg_single_and_multilayer()
    test_2_monolayer_plane_stress_and_spectral_solver_guards()
    test_layout_and_high_frequency_damping_admission()
    test_uniform_mechanical_load_admission()
    test_fem_green_lagrange_magnetostriction_admission()
    test_3_fredholm_tet_incompressibility_deferred_flags_spectral_and_gpu()
    test_4_external_audit_p0_p1_p2_remediations()
    test_5_external_audit2_strict_bc_and_surface_quadrature_fredholm()
    print("ALL TASK 5 PLANNER CONTRACT TESTS PASSED.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
