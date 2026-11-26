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
     Tet4/Tet10 incompressibility policy (06 §3.3), deferred v2.1 flags
     (Barnett & shape rotation), coupled eigenmodes without certified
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


def make_tet_box_mesh_asset(
    geometry_name: str,
    origin: tuple[float, float, float],
    size: tuple[float, float, float],
    marker: int = 1,
) -> dict[str, Any]:
    """Build a valid positively-oriented 5-tet mesh of one Box for FEM planning."""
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
    boundary_triangles = [
        [0, 2, 1], [0, 3, 2],
        [4, 5, 6], [4, 6, 7],
        [0, 1, 5], [0, 5, 4],
        [2, 3, 7], [2, 7, 6],
        [1, 2, 6], [1, 6, 5],
        [3, 0, 4], [3, 4, 7],
    ]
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
    b_hom.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=1e5, B2=1e5, include_rotation=False)
    s_hom.exchange()
    s_hom.stages.add_run(1e-11, mechanics="elastodynamics", mechanical_scheme="verlet")
    plan_hom = expect_plan_ok("Homogeneous SPD C16=0.99", s_hom.to_ir(stage_index=0, include_geometry_assets=False))
    m_hom = plan_hom["backend_plan"]["elastodynamics"]["materials_voigt_lab"][0]
    assert m_hom["theta_c"] == 1.0, (
        f"06 §1.1 violation: homogeneous SPD C16=0.99 MUST keep theta_c == 1.0, got {m_hom['theta_c']}"
    )
    assert m_hom["interface_stabilizer_active"] is False

    # 1d. Sharp heterogeneous A/B interface (06 §1.1):
    # A: C11=1, C22=C33=1, C44=C55=1, C66=100, C16=9 (x 1e9 Pa); B: C_V = I (x 1e9 Pa)
    c_a = np.eye(6, dtype=float)
    c_a[5, 5] = 100.0
    c_a[0, 5] = c_a[5, 0] = 9.0
    c_b = np.eye(6, dtype=float)
    fm.reset()
    s_ab = fm.study("sharp_ab_interface")
    s_ab.engine("fdm")
    s_ab.device("cpu", precision="double")
    s_ab.cell(10e-9, 10e-9, 10e-9)
    layer_a = s_ab.geometry(fm.Box(40e-9, 40e-9, 20e-9).translate((0.0, 0.0, 10e-9)), name="layerA", object_id="mat-a")
    layer_b = s_ab.solid(fm.Box(40e-9, 40e-9, 20e-9).translate((0.0, 0.0, -10e-9)), name="layerB", object_id="mat-b")
    layer_a.Ms = 140e3; layer_a.Aex = 3.7e-12; layer_a.alpha = 0.01
    layer_a.m = fm.texture.uniform(1.0, 0.0, 0.0)
    layer_a.elasticity = fm.Elasticity(symmetry="anisotropic", voigt_21=mat6_to_upper21(c_a * 1e9), rho=5000.0)
    layer_b.elasticity = fm.Elasticity(symmetry="anisotropic", voigt_21=mat6_to_upper21(c_b * 1e9), rho=5000.0)
    layer_a.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=1e5, B2=1e5, include_rotation=False)
    s_ab.exchange()
    s_ab.stages.add_run(1e-11, mechanics="elastodynamics", mechanical_scheme="verlet")
    plan_ab = expect_plan_ok("Sharp A/B interface stabilizer", s_ab.to_ir(stage_index=0, include_geometry_assets=False))
    mats_ab = {m["object_id"]: m for m in plan_ab["backend_plan"]["elastodynamics"]["materials_voigt_lab"]}
    edge_harm = 200.0 / 101.0
    expected_theta_a = math.sqrt((1.0 - 0.05) * (edge_harm - 0.05)) / 9.0  # 0.15046028...
    assert math.isclose(mats_ab["mat-a"]["theta_c"], expected_theta_a, rel_tol=1e-5), (
        f"A/B interface theta_A={mats_ab['mat-a']['theta_c']} vs expected {expected_theta_a}"
    )
    assert mats_ab["mat-a"]["interface_stabilizer_active"] is True
    assert mats_ab["mat-b"]["theta_c"] == 1.0, (
        f"soft layer B must keep theta_B == 1.0, got {mats_ab['mat-b']['theta_c']}"
    )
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
    b_kv.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=1e5, B2=1e5, include_rotation=False)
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
    bs.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=1e5, B2=1e5, include_rotation=False)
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

    # - Tet10 fail-closed incompressible_taylor_hood_deferred_to_v2_1 for nu_eff >= 0.499
    ir_tet10_extreme = _build_fem_single_body_ir(cell_kind="tet4", fe_order=2, nu=0.4995)
    expect_plan_err(
        "Tet10 nu=0.4995 fail-closed",
        ir_tet10_extreme,
        "incompressible_taylor_hood_deferred_to_v2_1",
    )

    # - Prism6 enables MITC6/ANS + EAS-1
    ir_prism6 = _build_fem_single_body_ir(cell_kind="prism6", fe_order=1, nu=0.30, mechanics="elastodynamics")
    plan_prism6 = expect_plan_ok("Prism6 MITC6/ANS + EAS-1", ir_prism6)
    assert plan_prism6["backend_plan"]["mechanics"]["use_mitc6_ans_eas"] is True
    assert plan_prism6["backend_plan"]["mechanics"]["exclude_air_elements"] is True

    # 3(c). Deferred v2.1 flags
    ir_barnett = _build_fem_single_body_ir(include_barnett=True)
    expect_plan_err("Barnett deferred to v2.1", ir_barnett, "barnett_gyromagnetic_deferred_to_v2_1")

    ir_shape = _build_fem_single_body_ir(include_shape=True)
    expect_plan_err("Shape rotation deferred to v2.1", ir_shape, "shape_rotation_deferred_to_v2_1")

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
        # 5-tet decomposition of [n0..n7]
        def box_tets(base: list[int]) -> list[list[int]]:
            b0, b1, b2, b3, b4, b5, b6, b7 = base
            return [
                [b0, b1, b2, b5],
                [b0, b2, b3, b7],
                [b0, b4, b5, b7],
                [b2, b5, b6, b7],
                [b0, b2, b7, b5],
            ]
        fm_tets = box_tets([4, 5, 6, 7, 8, 9, 10, 11])
        nm_tets = box_tets([0, 1, 2, 3, 4, 5, 6, 7]) if include_nm_cells else []
        air_tets = [[8, 9, 10, 12]]
        all_tets = fm_tets + nm_tets + air_tets
        markers = [1] * len(fm_tets) + [2] * len(nm_tets) + [0] * len(air_tets)
        facets = [[0, 2, 1], [0, 3, 2], [8, 9, 10], [8, 10, 11]]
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


def main() -> int:
    test_1_bond_theta_alpha_cfl_yig_ggg_single_and_multilayer()
    test_2_monolayer_plane_stress_and_spectral_solver_guards()
    test_3_fredholm_tet_incompressibility_deferred_flags_spectral_and_gpu()
    print("ALL TASK 5 PLANNER CONTRACT TESTS PASSED.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
