#!/usr/bin/env python3
"""Task 13 (PR-6 cz. 1) validation suite: Congruently-Scaled FEM (k, omega)
Magnon-Polaron Solver (`modal_eigen` & `driven_response`: 3D Floquet, 2.5D waveguide
along canonical z, lossless HBAR Sylvester inertia on np=1 & np=4, SLEPc EPS_GNHEP,
and complex cuDSS Block-Ritz).

Dual-mode validation script:
  1. Direct execution inside backend-1 (`python3 examples/validation/test_task13_fem_magnon_polaron_spectrum.py`):
     Runs the complete 6-part Task 13 verification suite on FEM CPU (np=1 & np=4) and FEM GPU:
       - Test 1: Single-crystal YIG anticrossing (k || m0 || [001], Ku1=0, f*=5.0 GHz,
                 gamma0=2.211e5 m/(A s)):
                   * Full 3D cubic TA doublet -> 3 modes {-sqrt(2)*g, 0, +sqrt(2)*g}:
                     bright splitting 112.6155 MHz +/- 0.5%, dark mode TA- at 5.000 GHz (chi_ph > 0.999)
                   * Reduced single-TA operator -> 2 modes {-g, +g}:
                     splitting 79.6312 MHz +/- 0.5%
                   * Post-unscaling |chi_ph^(+/-)(k*) - 0.5| <= 5e-3
                   * Post-unscaling original-descriptor residual max(eps_q, eps_phi, eps_u) <= 1e-8
                   * Congruent scaling condition number reduction (raw SI ~1e20 -> scaled O(1..1e3))
                   * Turov-Shavrov frozen-lattice gap (stress_free 36.040 A/m vs clamped 8.535 A/m)
                     and anti-double-counting of H_parallel_mel
                   * CPU (SLEPc EPS_GNHEP) <-> GPU (complex cuDSS Block-Ritz, no CUDA_LAUNCH_BLOCKING) parity
       - Test 2: Lossless YIG/GGG HBAR Sylvester inertia mode counting (alpha=0, D_uu=0, omega_min>0):
                   * Parallel MpiMumpsElasticSolver (ICNTL(13)=1, ICNTL(24)=1, ICNTL(35)=0,
                     inertia_valid=True, INFOG(1)=0, INFOG(28)=0) across np=1 AND np=4
                   * Exact static Hessian kernel verification (including 6->4 easy-axis K_rot reduction)
                   * Exact parity with dense LAPACK reference (0 duplicates, 0 omissions)
                   * GPU cuDSS lossless Hermitian CUDSS_DATA_INERTIA (NPIVOTS=0) parity
                   * Fail-closed rejection of Sylvester inertia on damped systems (alpha>0 or D_uu>0)
       - Test 3: 2.5D cross-section waveguide along canonical z:
                   * Pre-assembled 5 real k_z-independent blocks K_uu^(0,1,2), A_qu^(0,1)
                   * Exact Hermiticity of K_uu(k_z) and A_uq(k_z) = A_qu(k_z)^H (N_i* conjugation)
                   * Opposite chirality under +k_z vs -k_z
                   * Dimensionally homogeneous branch-tracking metric M_track(omega_ref) [J]
       - Test 4: Audit #2 §5 `floquet_airbox` dynamic magnetostatics verification:
                   * Exact thin-film demagnetizing factor N_zz(qd) = (1 - exp(-qd))/(qd):
                     0.951626 at qd=0.1, 0.632121 at qd=1.0
                   * Airbox height truncation law: qL > 3.8007 achieves < 0.1% DtN error,
                     whereas truncated qL = 1.0 exceeds 1% error
       - Test 5: Audit #1 P0.2 E2E regression (driven_response & eigenmodes on FEM CPU & FEM GPU):
                   * Clamped-base coupled Relax publishes a measured displacement at its final positive step.
                   * With three normal symmetry planes, coupled Relax yields the analytic affine u0 and m0=+z.
                   * Purely magnetic FrequencyResponse control at 4 & 5 GHz vs coupled magnetoelastic
                     FrequencyResponse (elasticity, cubic magnetostriction, three normal symmetry planes, 0.1 MPa harmonic
                     tangential traction) on BOTH FEM CPU and FEM GPU -> genuinely shifted complex
                     magnetic response (NOT identical), P_abs >= 0, CPU<->GPU parity
                   * Coupled Eigenmodes E2E on BOTH FEM CPU and FEM GPU -> spectrum.v2.json & dispersion.csv
                     with mode_hybridization_index in [0, 1] and max_block_residual <= 1e-8
                   * Strict fail-closed rejection of missing, nonexistent, wrong-length, or uncertified
                     EquilibriumMechanicalStateIR, AND fdm_coupled_spectral_pending_task14 intact
       - Test 6: OpenMP & ABI hygiene (libgomp.so.1 ONLY, ZERO libiomp5.so)
  2. Batch 4-rank MPI execution via
     `just docker-dev-mpi-script 4 examples/validation/test_task13_fem_magnon_polaron_spectrum.py "$PWD" 3371`:
     Authors a 2-stage coupled FEM CPU study (quasistatic relax -> coupled magnon-polaron eigenmodes)
     executed across 4 OpenMPI ranks with rank-0-only artifacts.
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
    from ._mechanical_equilibrium_snapshot import check_fem_box_handoff, final_displacement
else:
    from _mechanical_equilibrium_snapshot import check_fem_box_handoff, final_displacement



def _find_cli_binary() -> str:
    for candidate in (
        os.environ.get("FULLMAG_CLI_BIN"),
        os.environ.get("FULLMAG_BIN"),
        "/opt/fullmag/package/bin/fullmag-bin",
        "/opt/fullmag/bin/fullmag-bin",
        "/usr/local/bin/fullmag-bin",
        shutil.which("fullmag-bin"),
    ):
        if candidate and Path(candidate).is_file() and os.access(candidate, os.X_OK):
            return str(candidate)
    raise RuntimeError("fullmag-bin binary not found inside container")


def _find_fem_library() -> str:
    override = os.environ.get("FULLMAG_FEM_LIBRARY")
    if override is not None:
        if not Path(override).is_absolute() or not Path(override).is_file():
            raise RuntimeError(f"Invalid FULLMAG_FEM_LIBRARY: {override}")
        return override
    for candidate in (
        "/opt/fullmag/package/lib/libfullmag_fem.so.0",
        "/opt/fullmag/package/lib/libfullmag_fem.so",
    ):
        if Path(candidate).is_file():
            return candidate
    raise RuntimeError("libfullmag_fem.so.0 not found in /opt/fullmag/package/lib")


def _build_mpi_batch_coupled_spectral_study():
    """Author a FEM CPU coupled magnon-polaron eigenmodes study for 4-rank MPI batch execution.

    For a uniformly magnetized cubic YIG box (m0 = +z, sigma^mel = diag(0, 0, B1) spatially
    constant => div sigma^mel = 0 everywhere) with all 6 exterior faces clamped (u = 0 on
    dOmega), the unique exact static mechanical equilibrium displacement is identically u0 = 0
    with exact residual ||K_uu u0 - f_mel|| = 0.0.
    """
    # Force single-threaded Gmsh meshing so all 4 MPI ranks author the exact bit-identical
    # 337-node mesh before distributed SLEPc / MUMPS execution.
    os.environ["FULLMAG_GMSH_THREADS"] = "1"
    u0_path = Path(os.environ.get("TMPDIR", "/tmp")) / "fullmag_t13_mpi_batch_u0_337.json"
    u0_payload = json.dumps({"node_count": 337, "u0_m": [[0.0, 0.0, 0.0]] * 337})
    tmp_u0 = u0_path.with_suffix(f".{os.getpid()}.tmp")
    tmp_u0.write_text(u0_payload, encoding="utf-8")
    os.replace(tmp_u0, u0_path)

    fm.reset()
    s = fm.study("t13_fem_cpu_mpi_4rank_magnon_polaron")
    s.engine("fem")
    s.device("cpu", precision="double")
    s.mode("strict")
    s.objects.mesh.defaults(hmax=20.0e-9, order=1)
    yig = s.geometry(fm.Box(20.0e-9, 20.0e-9, 20.0e-9), name="yig_mpi", object_id="yig-mpi-id")
    yig.Ms = 140.0e3
    yig.Aex = 3.7e-12
    yig.alpha = 0.0
    yig.m = fm.texture.uniform(0.0, 0.0, 1.0)
    yig.elasticity = fm.Elasticity(
        symmetry="cubic",
        C11=269.0e9,
        C12=107.7e9,
        C44=76.4e9,
        rho=5170.0,
    )
    yig.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic",
        B1=0.348e6,
        B2=0.696e6,
        include_rotation=True,
        anisotropy_reference="stress_free",
    )
    yig.mechanical_bc.clamped(faces=("x-", "x+", "y-", "y+", "z-", "z+"))
    s.exchange()
    s.disable_demag()
    s.b_ext(0.0, 0.0, 0.1785)
    s.stages.add_eigenmodes(
        count=4,
        equilibrium_source="provided",
        include_demag=False,
        include_mechanics=True,
        equilibrium_mechanics=fm.EquilibriumMechanicalState(
            u0_tensor_id=str(u0_path),
            elastic_residual_norm=0.0,
        ),
    )
    return s


if __name__ != "__main__":
    _build_mpi_batch_coupled_spectral_study()


def _extract_json(text: str) -> dict[str, Any]:
    start = text.find("{")
    end = text.rfind("}")
    if start < 0 or end < start:
        raise AssertionError(f"Expected JSON payload in output, got:\n{text}")
    return json.loads(text[start : end + 1])


def run_magnon_polaron_probe(
    case: str,
    *,
    mpi_np: int = 1,
    extra_env: dict[str, str] | None = None,
) -> dict[str, Any]:
    cli_bin = _find_cli_binary()
    env = os.environ.copy()
    env.pop("CUDA_LAUNCH_BLOCKING", None)
    if extra_env:
        env.update(extra_env)
    cmd = [cli_bin, "fem-magnon-polaron-probe", "--case", case]
    if mpi_np > 1:
        cmd = ["mpirun", "--allow-run-as-root", "-np", str(mpi_np), *cmd]
    proc = subprocess.run(cmd, capture_output=True, text=True, env=env, check=False)
    if proc.returncode != 0:
        raise AssertionError(
            f"[fem-magnon-polaron-probe:{case}, np={mpi_np}] failed (rc={proc.returncode}):\n"
            f"STDERR:\n{proc.stderr}\nSTDOUT:\n{proc.stdout}"
        )
    return _extract_json(proc.stdout)


def _make_tet4_box_asset(
    geom_name: str,
    dims: tuple[float, float, float],
    divs: tuple[int, int, int] = (2, 2, 2),
) -> dict[str, Any]:
    lx, ly, lz = dims
    nx, ny, nz = divs
    ox, oy, oz = -0.5 * lx, -0.5 * ly, -0.5 * lz

    def nid(ix: int, iy: int, iz: int) -> int:
        return ix + (nx + 1) * (iy + (ny + 1) * iz)

    nodes: list[list[float]] = []
    for iz in range(nz + 1):
        z = oz + lz * iz / nz
        for iy in range(ny + 1):
            y = oy + ly * iy / ny
            for ix in range(nx + 1):
                x = ox + lx * ix / nx
                nodes.append([x, y, z])

    kuhn = (
        (0, 1, 3, 7),
        (0, 1, 7, 5),
        (0, 5, 7, 4),
        (0, 2, 7, 3),
        (0, 2, 6, 7),
        (0, 4, 7, 6),
    )
    tets: list[list[int]] = []
    owners: dict[tuple[int, int, int], list[tuple[list[int], int]]] = {}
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
                    tet = [v[i0], v[i1], v[i2], v[i3]]
                    p0, p1, p2, p3 = (np.array(nodes[k], dtype=float) for k in tet)
                    if float(np.linalg.det(np.column_stack([p1 - p0, p2 - p0, p3 - p0]))) < 0.0:
                        tet = [tet[0], tet[2], tet[1], tet[3]]
                    tets.append(tet)
                    for lf in ((0, 1, 2), (0, 1, 3), (0, 2, 3), (1, 2, 3)):
                        tri = [tet[lf[0]], tet[lf[1]], tet[lf[2]]]
                        opp = [k for k in tet if k not in tri][0]
                        owners.setdefault(tuple(sorted(tri)), []).append((tri, opp))

    bdr_tris: list[list[int]] = []
    for _, lst in sorted(owners.items()):
        if len(lst) != 1:
            continue
        tri, opp = lst[0]
        p0, p1, p2, po = (np.array(nodes[k], dtype=float) for k in (*tri, opp))
        if float(np.dot(np.cross(p1 - p0, p2 - p0), po - p0)) > 0.0:
            tri = [tri[0], tri[2], tri[1]]
        bdr_tris.append(tri)

    return {
        "fem_mesh_assets": [
            {
                "geometry_name": geom_name,
                "mesh_name": f"{geom_name}_tet4",
                "mesh": {
                    "mesh_name": f"{geom_name}_tet4",
                    "nodes": nodes,
                    "cells": {
                        "types": ["tet4"] * len(tets),
                        "offsets": [4 * i for i in range(len(tets) + 1)],
                        "nodes": [k for tet in tets for k in tet],
                        "global_ordinals": list(range(len(tets))),
                    },
                    "element_markers": [1] * len(tets),
                    "facets": {
                        "types": ["tri3"] * len(bdr_tris),
                        "offsets": [3 * i for i in range(len(bdr_tris) + 1)],
                        "nodes": [k for tri in bdr_tris for k in tri],
                        "global_ordinals": list(range(len(bdr_tris))),
                        "roles": ["exterior"] * len(bdr_tris),
                    },
                    "boundary_markers": [1] * len(bdr_tris),
                },
                "fe_order": 1,
                "hmax": max(lx / nx, ly / ny, lz / nz),
                "mesher": "synthetic_task13",
            }
        ],
        "fem_domain_mesh_asset": None,
        "fdm_grid_assets": [],
    }


def run_problem_direct(
    ir: dict[str, Any],
    *,
    until_s: float = 1.0e-12,
    extra_env: dict[str, str] | None = None,
    expect_ok: bool = True,
    mpi_np: int = 1,
) -> tuple[int, dict[str, Any] | None, Path, str]:
    cli_bin = _find_cli_binary()
    tmpdir = Path(tempfile.mkdtemp(prefix="fullmag_task13_"))
    ir_path = tmpdir / "problem.json"
    out_dir = tmpdir / "out"
    ir_path.write_text(json.dumps(ir), encoding="utf-8")
    env = os.environ.copy()
    env.pop("CUDA_LAUNCH_BLOCKING", None)
    if extra_env:
        env.update(extra_env)
    cmd = [
        cli_bin,
        "run-problem-json-direct",
        str(ir_path),
        "--until",
        f"{until_s:.17g}",
        "--output-dir",
        str(out_dir),
    ]
    if mpi_np > 1:
        cmd = ["mpirun", "--allow-run-as-root", "-np", str(mpi_np), *cmd]
    proc = subprocess.run(cmd, capture_output=True, text=True, env=env, check=False)
    combined = proc.stdout + "\n" + proc.stderr
    summary: dict[str, Any] | None = None
    if proc.returncode == 0:
        try:
            summary = _extract_json(proc.stdout)
        except Exception:
            summary = None
    if expect_ok and proc.returncode != 0:
        raise AssertionError(
            f"run-problem-json-direct failed (rc={proc.returncode}):\n{combined}"
        )
    return proc.returncode, summary, out_dir, combined


# =============================================================================
# Test 1: YIG Anticrossing (Full 3D TA Doublet vs Single-TA), Congruent Scaling,
#         Turov-Shavrov Gap & CPU (SLEPc) <-> GPU (cuDSS Ritz) Parity
# =============================================================================


def test_1_yig_anticrossing_congruent_scaling_and_cpu_gpu_parity() -> None:
    print(
        "[1/6] Testing YIG anticrossing (3D TA doublet 112.6155 MHz + dark TA- 5.000 GHz vs "
        "single-TA 79.6312 MHz), congruent scaling, Turov-Shavrov gap & CPU<->GPU parity..."
    )
    cpu = run_magnon_polaron_probe("yig_anticrossing_cpu", mpi_np=1)
    gpu = run_magnon_polaron_probe("yig_anticrossing_gpu", mpi_np=1)

    for label, res in (("FEM CPU SLEPc EPS_GNHEP", cpu), ("FEM GPU cuDSS Block-Ritz", gpu)):
        assert res["ok"] is True, f"{label} failed: {res}"
        # 1a. Full 3D cubic TA doublet: 3 modes {-sqrt(2)*g, 0, +sqrt(2)*g}
        df_doublet_mhz = float(res["doublet_gap_mhz"])
        dark_freq_ghz = float(res["dark_mode_freq_ghz"])
        dark_chi_ph = float(res["dark_mode_chi_ph"])
        chi_minus = float(res["doublet_lower_chi_ph"])
        chi_plus = float(res["doublet_upper_chi_ph"])
        max_res_3d = float(res["doublet_max_unscaled_block_residual"])

        rel_err_doublet = abs(df_doublet_mhz - 112.6155) / 112.6155
        assert rel_err_doublet <= 0.005, (
            f"{label}: 3D TA doublet gap {df_doublet_mhz:.4f} MHz != 112.6155 MHz (+/-0.5%), "
            f"rel_err={rel_err_doublet:.4%}"
        )
        assert abs(dark_freq_ghz - 5.000) <= 0.0025, (
            f"{label}: dark mode TA- freq {dark_freq_ghz:.6f} GHz != 5.000 GHz"
        )
        assert dark_chi_ph >= 0.999, f"{label}: dark mode chi_ph={dark_chi_ph:.6f} < 0.999"
        assert abs(chi_minus - 0.5) <= 5.0e-3, (
            f"{label}: lower bright branch chi_ph={chi_minus:.6f} outside 0.5 +/- 5e-3"
        )
        assert abs(chi_plus - 0.5) <= 5.0e-3, (
            f"{label}: upper bright branch chi_ph={chi_plus:.6f} outside 0.5 +/- 5e-3"
        )
        assert max_res_3d <= 1.0e-8, (
            f"{label}: 3D doublet unscaled block residual {max_res_3d:.3e} > 1e-8"
        )

        # 1b. Reduced single-TA operator: 2 modes {-g, +g}, gap = 79.6312 MHz +/- 0.5%
        df_single_mhz = float(res["single_ta_gap_mhz"])
        chi_1_minus = float(res["single_ta_lower_chi_ph"])
        chi_1_plus = float(res["single_ta_upper_chi_ph"])
        max_res_1ta = float(res["single_ta_max_unscaled_block_residual"])

        rel_err_single = abs(df_single_mhz - 79.6312) / 79.6312
        assert rel_err_single <= 0.005, (
            f"{label}: single-TA gap {df_single_mhz:.4f} MHz != 79.6312 MHz (+/-0.5%), "
            f"rel_err={rel_err_single:.4%}"
        )
        assert abs(chi_1_minus - 0.5) <= 5.0e-3, (
            f"{label}: single-TA lower chi_ph={chi_1_minus:.6f} outside 0.5 +/- 5e-3"
        )
        assert abs(chi_1_plus - 0.5) <= 5.0e-3, (
            f"{label}: single-TA upper chi_ph={chi_1_plus:.6f} outside 0.5 +/- 5e-3"
        )
        assert max_res_1ta <= 1.0e-8, (
            f"{label}: single-TA unscaled block residual {max_res_1ta:.3e} > 1e-8"
        )
        # Verify sqrt(2) ratio between full 3D doublet and isolated 1-TA
        ratio = df_doublet_mhz / df_single_mhz
        assert abs(ratio - math.sqrt(2.0)) <= 1.0e-3, (
            f"{label}: doublet/single ratio {ratio:.6f} != sqrt(2)"
        )

        # 1c. Congruent scaling effectiveness: raw SI ratio ~1e20 -> scaled O(1)
        raw_ratio = float(res["raw_si_block_scale_ratio"])
        scaled_ratio = float(res["congruently_scaled_block_scale_ratio"])
        assert raw_ratio > 1.0e18, f"{label}: unexpected raw SI scale ratio {raw_ratio:.3e}"
        assert scaled_ratio < 1.0e3, f"{label}: congruent scaling failed (ratio={scaled_ratio:.3e})"

        # 1d. Turov-Shavrov frozen-lattice gap & anti-double-counting check
        h_gap_sf = float(res["turov_shavrov_stress_free_001_a_m"])
        h_gap_cl = float(res["turov_shavrov_clamped_001_a_m"])
        anti_dup_diff = float(res["anti_double_counting_rel_diff"])
        assert abs(h_gap_sf - 36.0402) / 36.0402 < 5.0e-4, (
            f"{label}: stress_free TS gap {h_gap_sf:.4f} A/m != 36.0402 A/m"
        )
        assert abs(h_gap_cl - 8.5352) / 8.5352 < 5.0e-4, (
            f"{label}: clamped TS shift {h_gap_cl:.4f} A/m != 8.5352 A/m"
        )
        assert anti_dup_diff < 1.0e-10, (
            f"{label}: H_parallel_mel anti-double-counting mismatch {anti_dup_diff:.3e}"
        )

    # 1e. Verify SLEPc EPS_GNHEP and complex cuDSS metadata & tight CPU <-> GPU parity
    assert cpu["solver_family"] == "slepc_eps_gnhep", cpu
    assert gpu["solver_family"] == "cudss_complex_block_ritz", gpu
    assert int(gpu["cudss_npivots"]) == 0, f"GPU cuDSS perturbed pivots != 0: {gpu}"
    gpu_cpu_doublet_diff = abs(float(gpu["doublet_gap_mhz"]) - float(cpu["doublet_gap_mhz"])) / float(
        cpu["doublet_gap_mhz"]
    )
    gpu_cpu_single_diff = abs(float(gpu["single_ta_gap_mhz"]) - float(cpu["single_ta_gap_mhz"])) / float(
        cpu["single_ta_gap_mhz"]
    )
    assert gpu_cpu_doublet_diff < 1.0e-6, f"CPU vs GPU 3D doublet mismatch: {gpu_cpu_doublet_diff:.3e}"
    assert gpu_cpu_single_diff < 1.0e-6, f"CPU vs GPU single-TA mismatch: {gpu_cpu_single_diff:.3e}"

    print(
        f"  PASS: 3D doublet CPU={cpu['doublet_gap_mhz']:.4f} MHz / GPU={gpu['doublet_gap_mhz']:.4f} MHz "
        f"(ref 112.6155 MHz, dark={cpu['dark_mode_freq_ghz']:.5f} GHz, chi_dark={cpu['dark_mode_chi_ph']:.5f}), "
        f"1-TA CPU={cpu['single_ta_gap_mhz']:.4f} MHz / GPU={gpu['single_ta_gap_mhz']:.4f} MHz "
        f"(ref 79.6312 MHz), chi_ph=({cpu['doublet_lower_chi_ph']:.5f}, {cpu['doublet_upper_chi_ph']:.5f}), "
        f"max_res={cpu['doublet_max_unscaled_block_residual']:.2e} (CPU) / "
        f"{gpu['doublet_max_unscaled_block_residual']:.2e} (GPU)"
    )


# =============================================================================
# Test 2: Lossless YIG/GGG HBAR Sylvester Inertia on np = 1 AND np = 4 MPI
#         vs Dense Reference + K_rot Kernel Check + Damped Fail-Closed Guard
# =============================================================================


def test_2_hbar_sylvester_inertia_mpi_1_and_4_vs_dense() -> None:
    print(
        "[2/6] Testing lossless YIG/GGG HBAR Sylvester inertia (MUMPS ICNTL(13)=1,24=1,35=0) "
        "on np=1 & np=4 vs dense reference, K_rot 6->4 kernel check & damped fail-closed guard..."
    )
    res_np1 = run_magnon_polaron_probe("hbar_sylvester_inertia_mpi", mpi_np=1)
    res_np4 = run_magnon_polaron_probe("hbar_sylvester_inertia_mpi", mpi_np=4)
    res_gpu = run_magnon_polaron_probe("hbar_sylvester_inertia_gpu", mpi_np=1)

    for lane in (res_np1, res_np4, res_gpu):
        assert lane["lowest_max_relative_error"] < 1.0e-7, lane

    for np_val, res in ((1, res_np1), (4, res_np4)):
        assert res["ok"] is True, f"np={np_val} failed: {res}"
        assert int(res["mpi_size"]) == np_val, res
        assert int(res["icntl13"]) == 1, res
        assert int(res["icntl24"]) == 1, res
        assert int(res["icntl35"]) == 0, res
        assert res["inertia_valid"] is True, res
        assert int(res["infog1"]) == 0, res
        assert int(res["infog28"]) == 0, res
        assert res["damped_inertia_rejected_fail_closed"] is True, res
        # Static Hessian kernel verification including 6 -> 4 easy-axis K_rot reduction
        # on BOTH dense reference AND distributed MUMPS (np=1 & np=4 -> NB#1)!
        assert int(res["free_body_null_dim_no_krot"]) == 6, res
        assert int(res["free_body_null_dim_with_krot_easy_axis"]) == 4, res
        assert int(res["mumps_free_body_null_dim_no_krot"]) == 6, (
            f"np={np_val} distributed MUMPS kernel dim (no K_rot) != 6: {res}"
        )
        assert int(res["mumps_free_body_null_dim_with_krot_easy_axis"]) == 4, (
            f"np={np_val} distributed MUMPS kernel dim (with K_rot) != 4: {res}"
        )
        assert int(res["mumps_hbar_static_null_dim"]) == 0, (
            f"np={np_val} distributed MUMPS HBAR static kernel dim != 0: {res}"
        )
        assert res["base_inertia_matches_static_hessian_kernel"] is True, res

        n_dense = int(res["dense_reference_mode_count"])
        n_inertia = int(res["sylvester_inertia_mode_count"])
        n_slepc = int(res["slepc_windowed_mode_count"])
        assert n_dense >= 6, f"Expected >= 6 standing HBAR modes in window, got {n_dense}"
        assert n_inertia == n_dense, (
            f"np={np_val}: inertia count {n_inertia} != dense count {n_dense}"
        )
        assert n_slepc == n_dense, (
            f"np={np_val}: windowed SLEPc found {n_slepc} != dense count {n_dense}"
        )
        assert int(res["duplicate_mode_count"]) == 0, res
        assert int(res["missing_mode_count"]) == 0, res
        assert float(res["max_freq_rel_diff_vs_dense"]) < 1.0e-7, res
        assert float(res["max_unscaled_block_residual"]) <= 1.0e-8, res

    # Cross-check np=1 == np=4 == GPU cuDSS lossless Hermitian inertia + GPU Sylvester window slicing (I3)!
    assert int(res_np4["sylvester_inertia_mode_count"]) == int(
        res_np1["sylvester_inertia_mode_count"]
    )
    assert res_gpu["ok"] is True, res_gpu
    assert int(res_gpu["cudss_npivots"]) == 0, res_gpu
    assert int(res_gpu["cudss_inertia_mode_count"]) == int(
        res_np1["dense_reference_mode_count"]
    ), f"GPU cuDSS inertia {res_gpu['cudss_inertia_mode_count']} != dense {res_np1['dense_reference_mode_count']}"
    assert int(res_gpu["gpu_windowed_mode_count"]) == int(
        res_np1["dense_reference_mode_count"]
    ), f"GPU Sylvester-windowed Block-Ritz found {res_gpu['gpu_windowed_mode_count']} != dense {res_np1['dense_reference_mode_count']}"
    assert int(res_gpu["gpu_window_count"]) >= 1, res_gpu
    assert float(res_gpu["gpu_max_freq_rel_diff_vs_dense"]) < 1.0e-7, res_gpu

    print(
        f"  PASS: YIG/GGG HBAR modes dense={res_np1['dense_reference_mode_count']}, "
        f"MUMPS(np=1)={res_np1['sylvester_inertia_mode_count']}, "
        f"MUMPS(np=4)={res_np4['sylvester_inertia_mode_count']}, "
        f"SLEPc={res_np4['slepc_windowed_mode_count']} (0 dup, 0 miss), "
        f"GPU cuDSS={res_gpu['cudss_inertia_mode_count']}/windowed={res_gpu['gpu_windowed_mode_count']} "
        f"(wins={res_gpu['gpu_window_count']}, NPIVOTS=0, diff={res_gpu['gpu_max_freq_rel_diff_vs_dense']:.2e}), "
        f"K_rot kernel 6->4 verified, max_diff={res_np4['max_freq_rel_diff_vs_dense']:.2e}"
    )


# =============================================================================
# Test 3: 2.5D Cross-Section Waveguide along Canonical z & M_track(omega_ref)
# =============================================================================


def test_3_waveguide_2p5d_and_branch_tracking_metric() -> None:
    print(
        "[3/6] Testing 2.5D cross-section waveguide along canonical z (K_uu(k_z) Hermiticity, "
        "N_i* chirality, dispersion anticrossing) and M_track(omega_ref) [J]..."
    )
    res = run_magnon_polaron_probe("waveguide_2p5d_and_branch_tracking", mpi_np=1)
    assert res["ok"] is True, res
    assert float(res["kuu_hermitian_rel_err"]) < 1.0e-13, res
    assert float(res["aqu_auq_adjoint_rel_err"]) < 1.0e-13, res
    # Verify N_i* conjugation produces exact sign flip of imaginary coupling between +k_z and -k_z
    assert res["chirality_sign_flip_plus_minus_kz_ok"] is True, res
    # Verify 2.5D YIG waveguide anticrossing dispersion matches analytical gap within 1%
    df_wg_mhz = float(res["waveguide_doublet_gap_mhz"])
    assert abs(df_wg_mhz - 112.6155) / 112.6155 <= 0.01, (
        f"2.5D waveguide gap {df_wg_mhz:.4f} MHz != 112.6155 MHz (+/-1%)"
    )
    assert float(res["waveguide_max_unscaled_block_residual"]) <= 1.0e-8, res
    # Verify dimensionally homogeneous M_track(omega_ref) in [J]:
    # at anticrossing, magnon and phonon sector diagonal weights are both O(1) (ratio near 1)
    sector_ratio = float(res["m_track_mag_to_ph_ratio_at_anticrossing"])
    assert 0.5 <= sector_ratio <= 2.0, (
        f"M_track sector ratio {sector_ratio:.4f} indicates dimensional imbalance!"
    )
    assert res["branch_tracking_continuous_ok"] is True, res

    print(
        f"  PASS: 2.5D K_uu Hermiticity={res['kuu_hermitian_rel_err']:.2e}, "
        f"A_uq=A_qu^H={res['aqu_auq_adjoint_rel_err']:.2e}, "
        f"gap={df_wg_mhz:.4f} MHz, M_track mag/ph ratio={sector_ratio:.4f} [J], "
        f"branch tracking continuous"
    )


# =============================================================================
# Test 4: Audit #2 §5 `floquet_airbox` Dynamic Magnetostatics Verification
# =============================================================================


def test_4_floquet_airbox_dynamic_magnetostatics_nzz_and_ql() -> None:
    print(
        "[4/6] Testing Audit #2 §5 floquet_airbox dynamic magnetostatics "
        "(N_zz(qd) at qd=0.1, 1.0 & airbox truncation qL > 3.8007 < 0.1% DtN error)..."
    )
    res = run_magnon_polaron_probe("floquet_airbox_dynamic_demag_audit", mpi_np=1)
    assert res["ok"] is True, res

    nzz_01_exact = (1.0 - math.exp(-0.1)) / 0.1  # 0.95162582
    nzz_10_exact = (1.0 - math.exp(-1.0)) / 1.0  # 0.63212056
    nzz_01_fem = float(res["nzz_qd_0p1_fem"])
    nzz_10_fem = float(res["nzz_qd_1p0_fem"])

    err_01 = abs(nzz_01_fem - nzz_01_exact) / nzz_01_exact
    err_10 = abs(nzz_10_fem - nzz_10_exact) / nzz_10_exact
    assert err_01 < 2.0e-3, (
        f"floquet_airbox N_zz(qd=0.1)={nzz_01_fem:.6f} vs exact {nzz_01_exact:.6f} (err={err_01:.3%})"
    )
    assert err_10 < 2.0e-3, (
        f"floquet_airbox N_zz(qd=1.0)={nzz_10_fem:.6f} vs exact {nzz_10_exact:.6f} (err={err_10:.3%})"
    )

    # Airbox height truncation qL > 3.8007 -> < 0.1% DtN error, while qL = 1.0 -> > 1% error
    dtn_err_ql_1p0 = float(res["dtn_rel_err_ql_1p0"])
    dtn_err_ql_4p0 = float(res["dtn_rel_err_ql_4p0"])
    dtn_err_ql_5p0 = float(res["dtn_rel_err_ql_5p0"])
    assert dtn_err_ql_1p0 > 0.01, f"Expected >1% error at truncated qL=1.0, got {dtn_err_ql_1p0:.4%}"
    assert dtn_err_ql_4p0 < 1.0e-3, (
        f"Expected <0.1% DtN error for qL=4.0 > 3.8007, got {dtn_err_ql_4p0:.4%}"
    )
    assert dtn_err_ql_5p0 < 2.0e-4, (
        f"Expected <0.02% DtN error for qL=5.0, got {dtn_err_ql_5p0:.4%}"
    )
    assert float(res["floquet_airbox_hermitian_rel_err"]) < 1.0e-12, res

    print(
        f"  PASS: N_zz(0.1)={nzz_01_fem:.6f} (exact {nzz_01_exact:.6f}, err={err_01:.3e}), "
        f"N_zz(1.0)={nzz_10_fem:.6f} (exact {nzz_10_exact:.6f}, err={err_10:.3e}), "
        f"DtN err(qL=1.0)={dtn_err_ql_1p0:.3%}, err(qL=4.0)={dtn_err_ql_4p0:.4%}, "
        f"err(qL=5.0)={dtn_err_ql_5p0:.5%}"
    )


# =============================================================================
# Test 5: Audit #1 P0.2 E2E Regression (driven_response & eigenmodes on
#         FEM CPU & FEM GPU) + Strict EquilibriumMechanicalStateIR Rejection
# =============================================================================


def _build_audit_p02_fr_ir(
    *,
    name: str,
    device: str,
    include_mechanics: bool,
    frequencies_hz: list[float],
    equilibrium_mechanics: dict[str, Any] | None = None,
) -> dict[str, Any]:
    fm.reset()
    s = fm.study(name)
    s.engine("fem")
    s.device(device, precision="double")
    s.mode("strict")
    s.objects.mesh.defaults(hmax=10.0e-9, order=1)
    body = s.geometry(fm.Box(20.0e-9, 20.0e-9, 20.0e-9), name="film", object_id="film-id")
    body.Ms = 140.0e3
    body.Aex = 3.7e-12
    body.alpha = 0.01
    body.m = fm.texture.uniform(0.0, 0.0, 1.0)
    if include_mechanics:
        body.elasticity = fm.Elasticity(
            symmetry="cubic", C11=269.0e9, C12=107.7e9, C44=76.4e9, rho=5170.0
        )
        body.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic",
            B1=0.348e6,
            B2=0.696e6,
            include_rotation=True,
            anisotropy_reference="stress_free",
        )
        body.mechanical_bc.roller_symmetry(faces=("x-", "y-", "z-"))
        s.acoustic_drives.add_harmonic_traction(
            drive_id="harm-top",
            target=body,
            surface="z+",
            traction_phasor_pa=[[1.0e5, 0.0], [0.0, 0.0], [0.0, 0.0]],  # 0.1 MPa tangential
        )
    s.exchange()
    s.disable_demag()
    s.b_ext(0.0, 0.0, 0.16)
    s.stages.add_frequency_response(
        frequencies_hz=frequencies_hz,
        excitation_field_au_per_m=(10.0, 0.0, 0.0),
        damping_policy="include",
        include_demag=False,
        include_mechanics=include_mechanics,
        observable="u_complex" if include_mechanics else "m_complex",
    )
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    ir["geometry_assets"] = _make_tet4_box_asset(
        ir["geometry"]["entries"][0]["name"], (20.0e-9, 20.0e-9, 20.0e-9), (2, 2, 2)
    )
    if equilibrium_mechanics is not None:
        ir["study"]["equilibrium_mechanics"] = equilibrium_mechanics
    return ir


def _build_coupled_relax_ir(device: str, *, clamped_base: bool) -> dict[str, Any]:
    fm.reset()
    s = fm.study(f"t13_relax_{device}")
    s.engine("fem")
    s.device(device, precision="double")
    s.mode("strict")
    s.objects.mesh.defaults(hmax=10.0e-9, order=1)
    body = s.geometry(fm.Box(20.0e-9, 20.0e-9, 20.0e-9), name="film", object_id="film-id")
    body.Ms = 140.0e3
    body.Aex = 3.7e-12
    body.alpha = 0.01
    body.m = fm.texture.uniform(0.0, 0.0, 1.0)
    body.elasticity = fm.Elasticity(
        symmetry="cubic", C11=269.0e9, C12=107.7e9, C44=76.4e9, rho=5170.0
    )
    body.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic",
        B1=0.348e6,
        B2=0.696e6,
        include_rotation=True,
        anisotropy_reference="stress_free",
    )
    if clamped_base:
        body.mechanical_bc.clamped(faces=("z-",))
    else:
        body.mechanical_bc.roller_symmetry(faces=("x-", "y-", "z-"))
    s.exchange()
    s.disable_demag()
    s.b_ext(0.0, 0.0, 0.16)
    s.stages.add_relax(
        algorithm="projected_gradient_bb",
        max_steps=50,
        tolT=1e-7,
        mechanics="quasistatic",
        mechanical_solver="direct",
    )
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    ir["geometry_assets"] = _make_tet4_box_asset(
        ir["geometry"]["entries"][0]["name"], (20.0e-9, 20.0e-9, 20.0e-9), (2, 2, 2)
    )
    ir["study"]["sampling"]["outputs"].append(
        {"kind": "field", "name": "u", "every_seconds": 1.0e-9}
    )
    return ir


def _build_coupled_eigen_ir(
    *,
    name: str,
    device: str,
    equilibrium_mechanics: dict[str, Any] | None,
) -> dict[str, Any]:
    fm.reset()
    s = fm.study(name)
    s.engine("fem")
    s.device(device, precision="double")
    s.mode("strict")
    s.objects.mesh.defaults(hmax=10.0e-9, order=1)
    body = s.geometry(fm.Box(20.0e-9, 20.0e-9, 20.0e-9), name="film", object_id="film-id")
    body.Ms = 140.0e3
    body.Aex = 3.7e-12
    body.alpha = 0.0
    body.m = fm.texture.uniform(0.0, 0.0, 1.0)
    body.elasticity = fm.Elasticity(
        symmetry="cubic", C11=269.0e9, C12=107.7e9, C44=76.4e9, rho=5170.0
    )
    body.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic",
        B1=0.348e6,
        B2=0.696e6,
        include_rotation=True,
        anisotropy_reference="stress_free",
    )
    body.mechanical_bc.roller_symmetry(faces=("x-", "y-", "z-"))
    s.exchange()
    s.disable_demag()
    s.b_ext(0.0, 0.0, 0.16)
    s.stages.add_eigenmodes(count=4, include_demag=False, include_mechanics=True)
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    ir["geometry_assets"] = _make_tet4_box_asset(
        ir["geometry"]["entries"][0]["name"], (20.0e-9, 20.0e-9, 20.0e-9), (2, 2, 2)
    )
    if equilibrium_mechanics is not None:
        ir["study"]["equilibrium_mechanics"] = equilibrium_mechanics
    return ir


def _extract_sweep_m_complex(out_dir: Path) -> list[np.ndarray]:
    sweep_path = out_dir / "response" / "magnetic_response_sweep.v1.json"
    assert sweep_path.is_file(), f"Missing {sweep_path}; dir contents: {list(out_dir.rglob('*'))}"
    sweep = json.loads(sweep_path.read_text(encoding="utf-8"))
    points = sweep["points"]
    out: list[np.ndarray] = []
    for pt in points:
        mc = pt["m_complex"]
        if isinstance(mc, dict) and "real" in mc and "imag" in mc:
            arr = np.asarray(mc["real"], dtype=np.float64) + 1j * np.asarray(
                mc["imag"], dtype=np.float64
            )
        else:
            # Handle list of [re, im] pairs or nested [[re, im], ...]
            raw = np.asarray(mc, dtype=np.float64)
            if raw.ndim >= 1 and raw.shape[-1] == 2:
                arr = raw[..., 0] + 1j * raw[..., 1]
            else:
                arr = raw.astype(np.complex128)
        out.append(arr.reshape(-1))
    return out


def _check_planned_anisotropy(certified_eq: dict[str, Any]) -> None:
    inputs = (
        _build_coupled_relax_ir("cpu", clamped_base=False),
        _build_coupled_eigen_ir(name="nodal_eigen", device="cpu", equilibrium_mechanics=certified_eq),
        _build_audit_p02_fr_ir(name="nodal_response", device="cpu", include_mechanics=True,
                               frequencies_hz=[5e9], equilibrium_mechanics=certified_eq),
    )
    delta = (0.696e6)**2 / (2 * 76.4e9) - (0.348e6)**2 / (269e9 - 107.7e9)
    with tempfile.TemporaryDirectory(prefix="fullmag_fem_nodal_plan_") as scratch:
        path = Path(scratch) / "input.json"
        for ir in inputs:
            count = len(ir["geometry_assets"]["fem_mesh_assets"][0]["mesh"]["nodes"])
            fields = {key: (np.arange(count) + j).tolist() for j, key in enumerate(
                ("ku_field", "ku2_field", "kc1_field", "kc2_field", "kc3_field"))}
            ir["materials"][0].update(fields)
            for reference, shift in (("clamped", 0.0), ("stress_free", delta)):
                ir["magnetoelastic_modules"][0]["anisotropy_reference"] = reference
                path.write_text(json.dumps(ir), encoding="utf-8")
                result = subprocess.run([_find_cli_binary(), "plan-json", "--execution-plan", str(path)],
                                        capture_output=True, text=True, check=True)
                material = _extract_json(result.stdout)["backend_plan"]["material"]
                for key, original in fields.items():
                    expected = np.asarray(original) + (shift if key == "kc1_field" else 0.0)
                    np.testing.assert_allclose(material[key], expected, rtol=2e-14, atol=1e-14)
            # With purely nodal cubic coefficients the default magnetic frame remains intrinsic.
            ir["elasticity_modules"][0]["crystal_rotation_so3"] = [[0.6, -0.8, 0], [0.8, 0.6, 0], [0, 0, 1]]
            path.write_text(json.dumps(ir), encoding="utf-8")
            result = subprocess.run([_find_cli_binary(), "plan-json", "--execution-plan", str(path)],
                                    capture_output=True, text=True, check=False)
            assert result.returncode != 0 and "stress_free_crystal_orientation_mismatch" in result.stderr + result.stdout


def _relax_box_and_check_handoff(*, clamped_base: bool) -> tuple[dict, bytes, Path, int]:
    ir = _build_coupled_relax_ir("cpu", clamped_base=clamped_base)
    _, summary, out, _ = run_problem_direct(ir, until_s=1.0e-9)
    certificate, raw = final_displacement(out, summary, "node")
    mesh = ir["geometry_assets"]["fem_mesh_assets"][0]["mesh"]
    b1 = ir["magnetoelastic_modules"][0]["law"]["b1"]
    stiffness = ir["elasticity_modules"][0]["stiffness"]
    # C : eps + B1 (m m^T - I/3) = 0 for uniform +z and three normal rollers.
    free_strain = b1 / (3 * (stiffness["c11_pa"] - stiffness["c12_pa"]))
    check_fem_box_handoff(json.loads((out / "m_initial.json").read_bytes()),
                          json.loads((out / "m_final.json").read_bytes()), json.loads(raw), mesh,
                          free_strain=None if clamped_base else free_strain)
    return certificate, raw, out, len(mesh["nodes"])


def test_5a_clamped_quasistatic_relax_terminal_handoff() -> None:
    print("[5a/6] Checking clamped-base relaxation publishes m and u at its final accepted step...")
    _relax_box_and_check_handoff(clamped_base=True)


def test_5_audit_p02_e2e_driven_response_eigenmodes_and_fail_closed() -> None:
    print(
        "[5/6] Testing Audit #1 P0.2 E2E (coupled vs magnetic FrequencyResponse at 4 & 5 GHz "
        "with 0.1 MPa traction on FEM CPU & FEM GPU), coupled Eigenmodes E2E, and strict "
        "EquilibriumMechanicalStateIR & FDM Task-14 fail-closed guards..."
    )
    certified_eq, u0_bytes, relax_out_dir, n_nodes = _relax_box_and_check_handoff(clamped_base=False)
    eq_u0_path = Path(certified_eq["u0_tensor_id"])
    residual = certified_eq["elastic_residual_norm"]
    u0_raw = json.loads(u0_bytes)
    assert fm.EquilibriumMechanicalState.from_ir(certified_eq).to_ir() == certified_eq
    try:
        fm.EquilibriumMechanicalState(str(eq_u0_path))
    except ValueError as exc:
        assert "elastic_residual_norm" in str(exc)
    else:
        raise AssertionError("independent displacement file accepted without an explicit residual")

    # Change an actual displacement component, preserving both the JSON shape and byte count.
    changed = bytearray(u0_bytes)
    start = changed.index(b"[", changed.index(b'"values"'))
    digit = next(i for i in range(start, len(changed)) if 48 <= changed[i] <= 57)
    changed[digit] = ord("2") if changed[digit] == ord("1") else ord("1")
    assert len(changed) == len(u0_bytes) and json.loads(changed)["values"] != u0_raw["values"]
    replaced = relax_out_dir / "tampered_u0.json"
    replaced.write_bytes(changed)
    bad_pin = _build_coupled_eigen_ir(
        name="t13_replaced_u0", device="cpu",
        equilibrium_mechanics={**certified_eq, "u0_tensor_id": str(replaced)},
    )
    rc, _, _, diagnostics = run_problem_direct(bad_pin, expect_ok=False)
    assert rc != 0 and "u0_sha256 mismatch" in diagnostics, diagnostics

    _check_planned_anisotropy(certified_eq)

    # 5b. Audit #1 P0.2 E2E on BOTH FEM CPU and FEM GPU:
    #     Purely magnetic control vs coupled magnetoelastic with 0.1 MPa harmonic traction at 4 & 5 GHz
    freqs = [4.0e9, 5.0e9]
    coupled_u: dict[str, list[np.ndarray]] = {}
    coupled_responses: dict[str, list[np.ndarray]] = {}
    for device in ("cpu", "gpu"):
        ir_mag = _build_audit_p02_fr_ir(
            name=f"t13_p02_mag_{device}",
            device=device,
            include_mechanics=False,
            frequencies_hz=freqs,
        )
        ir_cpl = _build_audit_p02_fr_ir(
            name=f"t13_p02_cpl_{device}",
            device=device,
            include_mechanics=True,
            frequencies_hz=freqs,
            equilibrium_mechanics=certified_eq,
        )
        ir_cpl["study"]["sampling"]["outputs"].append({"kind": "frequency_response_output", "observable": "susceptibility_tensor"})
        if device == "cpu":
            for unavailable in ("mode_hybridization_index",):
                requested = json.loads(json.dumps(ir_cpl))
                requested["study"]["sampling"]["outputs"].append({"kind": "frequency_response_output", "observable": unavailable})
                rc, _, rejected_dir, log = run_problem_direct(requested, expect_ok=False)
                assert rc != 0 and unavailable in log, log
                assert not (rejected_dir / "response" / "magnetic_response_sweep.v1.json").exists()
        for name in ("strain_complex", "stress_complex"):
            ir_cpl["study"]["sampling"]["outputs"].append({"kind": "frequency_response_output", "observable": name})
        _, _, out_mag, _ = run_problem_direct(ir_mag, until_s=1.0e-12)
        _, _, out_cpl, _ = run_problem_direct(ir_cpl, until_s=1.0e-12)

        manifest = json.loads((out_cpl / "frequency_domain" / "manifest.v1.json").read_text())
        assert {"identity": "susceptibility_tensor", "kind": "susceptibility", "unit": "1"} in manifest["observables"]
        m_mag = _extract_sweep_m_complex(out_mag)
        m_cpl = _extract_sweep_m_complex(out_cpl)
        assert len(m_mag) == 2 and len(m_cpl) == 2

        sweep_cpl = json.loads(
            (out_cpl / "response" / "magnetic_response_sweep.v1.json").read_text(encoding="utf-8")
        )
        pivots = sweep_cpl["cudss_npivots_max"]
        if device == "cpu":
            assert sweep_cpl["cudss_npivots_status"] == "not_applicable" and pivots is None
        elif sweep_cpl["cudss_npivots_status"] == "measured":
            assert isinstance(pivots, int) and pivots >= 0
        else:
            assert sweep_cpl["cudss_npivots_status"] == "unsupported" and pivots is None
        for fi, f_hz in enumerate(freqs):
            diff_norm = float(np.linalg.norm(m_cpl[fi] - m_mag[fi]))
            ref_norm = max(float(np.linalg.norm(m_mag[fi])), 1.0e-30)
            rel_shift = diff_norm / ref_norm
            assert rel_shift > 1.0e-4, (
                f"Audit #1 P0.2 FAILURE on FEM {device.upper()} at {f_hz/1e9:.1f} GHz: "
                f"coupled magnetic response is NOT genuinely shifted vs magnetic control "
                f"(rel_shift={rel_shift:.3e})"
            )
            pt = sweep_cpl["points"][fi]
            values = np.asarray(pt["susceptibility_tensor"])
            assert values.shape == (3, 3, 2)
            chi = values[:, :, 0] + 1j * values[:, :, 1]
            assert min(abs(chi[0, 0]), abs(chi[1, 1]), abs(chi[0, 1]), abs(chi[1, 0])) > 1e-3
            # The authored shear traction drives m.  A longitudinal differential
            # H_z is exactly torque-free even in its presence.
            np.testing.assert_allclose(chi[:, 2], 0, atol=1e-12)
            np.testing.assert_allclose(chi[2, :], 0, atol=1e-12)
            meta = pt["susceptibility_tensor_provenance"]
            assert max(meta["column_max_block_residual"]) <= 1e-8
            np.testing.assert_allclose(meta["magnetic_volume_m3"], (20e-9)**3, rtol=2e-7, atol=0)
            components = np.asarray(pt["m_complex"])
            phasors = components[:, 0] + 1j * components[:, 1]
            peak = int(np.argmax(np.abs(phasors)))
            assert pt["response_component_index"] == peak
            assert np.isclose(pt["response_phase"], np.angle(phasors[peak]), atol=1e-12)

            assert float(pt["max_block_residual"]) <= 1.0e-8, (
                f"FEM {device.upper()} driven response residual {pt['max_block_residual']} > 1e-8"
            )
            assert float(pt["absorbed_power_w"]) >= -1.0e-30, (
                f"FEM {device.upper()} negative absorbed power: {pt['absorbed_power_w']}"
            )
            assert float(pt["displacement_amplitude_m"]) > 1.0e-18, (
                f"FEM {device.upper()} zero mechanical displacement under 0.1 MPa traction!"
            )

            assert pt["m_complex_metadata"]["component_basis"] == "local_tangent_frame"
            dm = out_cpl / pt["delta_m_complex"]["zarr_array_path"]
            assert json.loads((dm / ".zattrs").read_text())["component_basis"] == "global_xyz"
            pairs_xyz = np.fromfile(dm / "0.0.0", dtype="<f8").reshape(n_nodes, 3, 2)
            # At m0=+z native e1=+x and e2=+y. This checks both complex components and every node.
            np.testing.assert_array_equal(pairs_xyz[:, :2], components.reshape(n_nodes, 2, 2))
            np.testing.assert_array_equal(pairs_xyz[:, 2], 0.0)

            array = out_cpl / pt["u_complex"]["zarr_array_path"]
            attrs = json.loads((array / ".zattrs").read_text())
            meta = json.loads((array / ".zarray").read_text())
            assert attrs["unit"] == "m" and attrs["component_basis"] == "global_xyz", attrs
            assert attrs["representation"] == "periodic_bloch_envelope", attrs
            assert attrs["complex_order"] == ["real", "imag"], attrs
            assert meta["shape"] == [n_nodes, 3, 2] and meta["dtype"] == "<f8", meta
            pairs = np.fromfile(array / "0.0.0", dtype="<f8").reshape(n_nodes, 3, 2)
            displacement = pairs[:, :, 0] + 1j * pairs[:, :, 1]
            nodes = np.asarray(ir_cpl["geometry_assets"]["fem_mesh_assets"][0]["mesh"]["nodes"])
            mesh = ir_cpl["geometry_assets"]["fem_mesh_assets"][0]["mesh"]
            tetrahedra = np.asarray(mesh["cells"]["nodes"]).reshape(-1, 4)
            pos = nodes[tetrahedra]
            local_u = displacement[tetrahedra]
            # Independent affine gradient from 3 physical edge vectors, for every Tet4.
            grad = np.linalg.solve(pos[:, 1:] - pos[:, :1], local_u[:, 1:] - local_u[:, :1])
            strain = (grad + np.swapaxes(grad, 1, 2)) / 2.0
            axes = ([0, 1, 2, 1, 0, 0], [0, 1, 2, 2, 2, 1])
            eps_expected = strain[:, axes[0], axes[1]]
            sigma = 2.0 * 76.4e9 * eps_expected
            sigma[:, :3] = (269.0e9 - 107.7e9) * eps_expected[:, :3] + 107.7e9 * np.sum(eps_expected[:, :3], axis=1, keepdims=True)
            # Uniform m0=+z implies d sigma_yz = B2 delta_my, d sigma_xz = B2 delta_mx.
            delta_m = pairs_xyz[:, :, 0] + 1j * pairs_xyz[:, :, 1]
            magnetic_mean = np.mean(delta_m[tetrahedra], axis=1)
            sigma[:, 3] += 0.696e6 * magnetic_mean[:, 1]
            sigma[:, 4] += 0.696e6 * magnetic_mean[:, 0]
            for field, unit, reference in (("strain_complex", "1", eps_expected), ("stress_complex", "Pa", sigma)):
                group = out_cpl / pt[field]["zarr_array_path"]
                observed = np.fromfile(group / "0.0.0", dtype="<f8").reshape(len(tetrahedra), 6, 2)
                attrs = json.loads((group / ".zattrs").read_text())
                assert attrs["location"] == "parent_mesh_element" and attrs["unit"] == unit
                actual = observed[..., 0] + 1j * observed[..., 1]
                np.testing.assert_allclose(actual, reference, rtol=2e-8, atol=2e-12 * max(np.max(np.abs(reference)), 1e-25))
            for axis in range(3):
                face = nodes[:, axis] == nodes[:, axis].min()
                np.testing.assert_array_equal(displacement[face, axis], 0.0)
            expected_mean = np.asarray(pt["mean_delta_u_real_m"]) + 1j * np.asarray(pt["mean_delta_u_imag_m"])
            np.testing.assert_allclose(displacement.mean(axis=0), expected_mean, rtol=2e-12, atol=1e-27)
            np.testing.assert_allclose(np.linalg.norm(displacement, axis=1).max(), pt["displacement_amplitude_m"], rtol=2e-12, atol=0.)
            coupled_u.setdefault(device, []).append(displacement)

        coupled_responses[device] = m_cpl

    # Tight CPU <-> GPU parity on coupled driven response!
    for fi, f_hz in enumerate(freqs):
        u_cpu, u_gpu = coupled_u["cpu"][fi], coupled_u["gpu"][fi]
        assert np.linalg.norm(u_cpu - u_gpu) / np.linalg.norm(u_cpu) < 1e-7
        cpu_gpu_diff = float(
            np.linalg.norm(coupled_responses["gpu"][fi] - coupled_responses["cpu"][fi])
        ) / max(float(np.linalg.norm(coupled_responses["cpu"][fi])), 1.0e-30)
        assert cpu_gpu_diff < 1.0e-7, (
            f"FEM CPU vs GPU coupled FrequencyResponse mismatch at {f_hz/1e9:.1f} GHz: "
            f"{cpu_gpu_diff:.3e}"
        )

    # 5c. Coupled FEM Eigenmodes E2E on BOTH FEM CPU and FEM GPU
    eig_freqs: dict[str, list[float]] = {}
    for device in ("cpu", "gpu"):
        ir_eig = _build_coupled_eigen_ir(
            name=f"t13_eig_{device}",
            device=device,
            equilibrium_mechanics=certified_eq,
        )
        ir_eig["study"]["sampling"]["outputs"].append(fm.SaveMode(indices=[1]).to_ir())
        _, _, out_eig, _ = run_problem_direct(ir_eig, until_s=1.0e-12)
        gen_ptr = out_eig / "frequency_domain" / "generation.v2.json"
        if gen_ptr.is_file():
            gen_meta = json.loads(gen_ptr.read_text(encoding="utf-8"))
            gen_root = out_eig / gen_meta.get("generation_dir", "")
            if not (gen_root / "eigen" / "spectrum.v2.json").is_file():
                matches = sorted(out_eig.rglob("eigen/spectrum.v2.json"))
                gen_root = matches[-1].parents[1] if matches else out_eig
        else:
            gen_root = out_eig
        spec_path = gen_root / "eigen" / "spectrum.v2.json"
        disp_path = gen_root / "eigen" / "dispersion.csv"
        assert spec_path.is_file(), f"Missing {spec_path} (tree: {list(out_eig.rglob('*'))})"
        assert disp_path.is_file(), f"Missing {disp_path}"
        spec = json.loads(spec_path.read_text(encoding="utf-8"))
        proof = spec["equilibrium_mechanics"]
        assert proof["residual_source"] == "author-supplied" and proof["producer"] is None
        assert proof["elastic_residual_norm"] == residual and proof["u0_sha256"] == certified_eq["u0_sha256"]
        assert proof["pin_supplied"]
        modes = spec.get("modes") or spec.get("samples", [{}])[0].get("modes", [])
        assert len(modes) >= 4, f"Expected >= 4 coupled modes on {device}, got {len(modes)}"
        assert [m["raw_mode_index"] for m in modes if "mode_fields" in m] == [1]
        from _coupled_mode_payload import field
        saved = next(m for m in modes if m["raw_mode_index"] == 1)
        n_parent = len(ir_eig["geometry_assets"]["fem_mesh_assets"][0]["mesh"]["nodes"])
        tangent = field(gen_root, saved, "q", (n_parent, 2, 2))
        displacement = field(gen_root, saved, "u", (n_parent, 3, 2))
        assert any(tangent) or any(displacement)

        for mode in modes:
            chi = float(mode["mode_hybridization_index"])
            res_norm = float(mode["max_block_residual"])
            freq_hz = float(mode["frequency_hz"])
            assert freq_hz > 0.0 and math.isfinite(freq_hz), mode
            assert 0.0 <= chi <= 1.0, f"Invalid chi_ph={chi}"
            assert res_norm <= 1.0e-8, f"Unscaled block residual {res_norm:.3e} > 1e-8"
        eig_freqs[device] = sorted(float(m["frequency_hz"]) for m in modes[:4])

    for i in range(4):
        rel = abs(eig_freqs["gpu"][i] - eig_freqs["cpu"][i]) / max(eig_freqs["cpu"][i], 1.0)
        assert rel < 1.0e-6, (
            f"Coupled Eigenmodes E2E CPU vs GPU mode {i} mismatch: "
            f"CPU={eig_freqs['cpu'][i]:.6e} vs GPU={eig_freqs['gpu'][i]:.6e} (rel={rel:.3e})"
        )

    # 5d. Strict fail-closed rejection of invalid/missing/absent EquilibriumMechanicalStateIR
    for device in ("cpu", "gpu"):
        # Absent u0_tensor_id on FrequencyResponse
        ir_fr_absent = _build_audit_p02_fr_ir(
            name=f"t13_absent_fr_{device}",
            device=device,
            include_mechanics=True,
            frequencies_hz=[4.0e9],
            equilibrium_mechanics={
                "u0_tensor_id": "absent",
                "eps0_tensor_id": "absent",
                "elastic_residual_norm": 1.0e-12,
            },
        )
        rc, _, _, comb = run_problem_direct(ir_fr_absent, expect_ok=False)
        assert rc != 0 and (
            "equilibrium" in comb.lower() or "u0_tensor_id" in comb.lower()
        ), f"Expected strict equilibrium rejection on FR {device}, got: {comb}"

        # Missing equilibrium_mechanics on FrequencyResponse
        ir_fr_none = _build_audit_p02_fr_ir(
            name=f"t13_none_fr_{device}",
            device=device,
            include_mechanics=True,
            frequencies_hz=[4.0e9],
            equilibrium_mechanics=None,
        )
        rc, _, _, comb = run_problem_direct(ir_fr_none, expect_ok=False)
        assert rc != 0 and "equilibrium" in comb.lower(), (
            f"Expected missing equilibrium rejection on FR {device}, got: {comb}"
        )

        # Nonexistent path on Eigenmodes
        ir_eig_missing = _build_coupled_eigen_ir(
            name=f"t13_missing_eig_{device}",
            device=device,
            equilibrium_mechanics={
                "u0_tensor_id": "/nonexistent/path/to/u0.json",
                "elastic_residual_norm": 1.0e-12,
            },
        )
        rc, _, _, comb = run_problem_direct(ir_eig_missing, expect_ok=False)
        assert rc != 0 and (
            "equilibrium" in comb.lower() or "u0_tensor_id" in comb.lower()
        ), f"Expected nonexistent u0 rejection on Eigen {device}, got: {comb}"

    # Wrong-length u0 file rejected fail-closed
    bad_u0 = relax_out_dir / "mechanics" / "bad_len_u0.json"
    bad_u0.parent.mkdir(parents=True, exist_ok=True)
    bad_u0.write_text(json.dumps({"node_count": 2, "u0_m": [[0.0, 0.0, 0.0], [0.0, 0.0, 0.0]]}))
    ir_bad_len = _build_audit_p02_fr_ir(
        name="t13_bad_len_fr",
        device="cpu",
        include_mechanics=True,
        frequencies_hz=[4.0e9],
        equilibrium_mechanics={"u0_tensor_id": str(bad_u0), "elastic_residual_norm": 1.0e-12},
    )
    rc, _, _, comb = run_problem_direct(ir_bad_len, expect_ok=False)
    assert rc != 0 and ("mismatch" in comb.lower() or "length" in comb.lower() or "node" in comb.lower()), comb

    # 5e. FDM coupled spectral MUST enforce strict EquilibriumMechanicalStateIR validation
    #     (FEM 27-node u0 passed to 8-cell FDM grid MUST fail closed on length mismatch,
    #     and single precision MUST fail closed — Task 14 implemented FDM spectral in FP64)!
    fm.reset()
    s_fdm = fm.study("t13_fdm_spectral_strict_equilibrium_guard")
    s_fdm.engine("fdm")
    s_fdm.device("cpu", precision="double")
    s_fdm.cell(10.0e-9, 10.0e-9, 10.0e-9)
    fb = s_fdm.geometry(fm.Box(20.0e-9, 20.0e-9, 20.0e-9), name="fdm_film", object_id="fdm-id")
    fb.Ms = 140.0e3
    fb.Aex = 3.7e-12
    fb.alpha = 0.01
    fb.m = fm.texture.uniform(0.0, 0.0, 1.0)
    fb.elasticity = fm.Elasticity(symmetry="cubic", C11=269.0e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
    fb.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=0.348e6, B2=0.696e6)
    fb.mechanical_bc.clamped(faces=("z-",))
    s_fdm.exchange()
    s_fdm.b_ext(0.0, 0.0, 0.16)
    s_fdm.stages.add_eigenmodes(count=4, include_mechanics=True)
    ir_fdm = s_fdm.to_ir(stage_index=0, include_geometry_assets=False)
    ir_fdm["study"]["equilibrium_mechanics"] = certified_eq
    rc_fdm, _, _, comb_fdm = run_problem_direct(ir_fdm, expect_ok=False)
    assert rc_fdm != 0 and (
        "length mismatch" in comb_fdm.lower() or "invalidequilibriummechanicalstate" in comb_fdm.lower()
    ), comb_fdm

    # 5f. Fix Round 1 Targeted Audit Checks (C1 demag=True E2E, C2 weak-block residual unmasking,
    #     C3 non-uniform helical curvature & fail-closed guards, I6 multi-k branch_id)!
    element_probe = run_magnon_polaron_probe("driven_harmonic_element_tensors", mpi_np=1)
    assert 0.0 <= element_probe["scaled_strain_error"] < 3e-12, element_probe
    assert 0.0 <= element_probe["scaled_stress_error"] < 3e-12, element_probe
    fr1 = run_magnon_polaron_probe("fix_round1_audit_checks", mpi_np=1)
    assert fr1["ok"] is True, fr1
    assert fr1["periodic_displacement_envelope_roundtrip"], fr1
    assert 0.0 <= float(fr1["spatial_ms_magnetic_volume_moment_error"]) < 1e-12, fr1
    assert 0.0 <= float(fr1["cubic_magnetic_and_rotational_derivative_error"]) < 2e-6, fr1
    assert 0.0 <= float(fr1["assembled_nodal_anisotropy_curvature_error_j_m3"]) < 1e-8, fr1
    # C2: corrupting a weak mechanical block by 50% MUST report O(1) eps_u (> 0.1) and FAIL <= 1e-8!
    assert float(fr1["c2_clean_eps_u"]) <= 1.0e-8, fr1
    assert float(fr1["c2_corrupted_weak_block_eps_u"]) > 0.1, (
        f"C2 FAILURE: weak-block 50% error masked by denominator floor: {fr1}"
    )
    # C3: non-uniform helical equilibrium Goldstone mode must cancel gradient energy via -2*A_ex*|grad m0|^2!
    assert float(fr1["c3_helical_goldstone_cancellation_ratio"]) < 0.02, (
        f"C3 FAILURE: missing -2*A_ex*|grad m0|^2 unit-sphere exchange curvature: {fr1}"
    )
    # NB#3: Spherical-shell airbox outer boundary_marker=99 + 3D-periodic 0x7 k=0 gauge pin!
    assert int(fr1["nb3_sphere_outer_facets"]) > int(fr1["nb3_sphere_bbox_fallback_facets"]), fr1
    assert int(fr1["nb3_sphere_outer_facets"]) >= 100, fr1
    assert fr1["nb3_sphere_gauge_pin_applied"] is False, fr1
    assert float(fr1["nb3_sphere_mode0_res"]) <= 1.0e-8, fr1
    assert fr1["nb3_sphere_unmatched_rejected_fail_closed"] is True, fr1
    assert int(fr1["nb3_periodic3d_outer_facets"]) == 0, fr1
    assert fr1["nb3_periodic3d_gauge_pin_applied"] is True, fr1
    assert float(fr1["nb3_periodic3d_mode0_res"]) <= 1.0e-8, fr1

    # C1 compares the demagnetizing operators linearized about a prescribed perpendicular
    # magnetization. The finite slab can have local transverse demagnetizing fields.
    print("  C1 demag operator check at imposed uniform +z (magnetic torque unmeasured)")
    def _make_airbox_tet4_asset(fm_geom_name: str) -> tuple[dict[str, Any], int]:
        # Thin FM slab [20..40, 20..40, 10..15] nm inside [0..60, 0..60, 0..25] nm airbox
        xs = [0.0, 20.0e-9, 40.0e-9, 60.0e-9]
        ys = [0.0, 20.0e-9, 40.0e-9, 60.0e-9]
        zs = [0.0, 10.0e-9, 15.0e-9, 25.0e-9]
        nx, ny, nz = 3, 3, 3
        nodes_ab = []
        for k in range(nz + 1):
            for j in range(ny + 1):
                for i in range(nx + 1):
                    nodes_ab.append([xs[i], ys[j], zs[k]])
        def nid(i: int, j: int, k: int) -> int:
            return k * (ny + 1) * (nx + 1) + j * (nx + 1) + i
        tets_ab = []
        markers_ab = []
        for k in range(nz):
            for j in range(ny):
                for i in range(nx):
                    mk = 1 if (i == 1 and j == 1 and k == 1) else 0
                    v000 = nid(i, j, k); v100 = nid(i + 1, j, k)
                    v010 = nid(i, j + 1, k); v110 = nid(i + 1, j + 1, k)
                    v001 = nid(i, j, k + 1); v101 = nid(i + 1, j, k + 1)
                    v011 = nid(i, j + 1, k + 1); v111 = nid(i + 1, j + 1, k + 1)
                    for t in (
                        [v000, v100, v110, v111],
                        [v000, v110, v010, v111],
                        [v000, v010, v011, v111],
                        [v000, v011, v001, v111],
                        [v000, v001, v101, v111],
                        [v000, v101, v100, v111],
                    ):
                        tets_ab.append(t)
                        markers_ab.append(mk)
        face_map: dict[tuple[int, int, int], list[tuple[list[int], int, int]]] = {}
        for ti, t in enumerate(tets_ab):
            mk = markers_ab[ti]
            for f, opp in (
                ([t[0], t[1], t[2]], t[3]),
                ([t[0], t[1], t[3]], t[2]),
                ([t[1], t[2], t[3]], t[0]),
                ([t[2], t[0], t[3]], t[1]),
            ):
                face_map.setdefault(tuple(sorted(f)), []).append((f, opp, mk))
        ftypes, fnodes, foffs, froles, fmarks = [], [], [0], [], []
        for lst in face_map.values():
            if len(lst) == 1:
                tri, opp, _ = lst[0]
                p0, p1, p2, po = (np.array(nodes_ab[idx], dtype=float) for idx in (*tri, opp))
                if float(np.dot(np.cross(p1 - p0, p2 - p0), po - p0)) > 0.0:
                    tri = [tri[0], tri[2], tri[1]]
                ftypes.append("tri3")
                fnodes.extend(tri)
                foffs.append(len(fnodes))
                froles.append("exterior")
                fmarks.append(99)
            elif len(lst) == 2 and lst[0][2] != lst[1][2]:
                tri = lst[0][0]
                ftypes.append("tri3")
                fnodes.extend(tri)
                foffs.append(len(fnodes))
                froles.append("material_interface")
                fmarks.append(1)
        asset = {
            "fem_mesh_assets": [],
            "fem_domain_mesh_asset": {
                "mesh_name": "t13_yig_airbox_tet4",
                "mesh": {
                    "mesh_name": "t13_yig_airbox_tet4",
                    "nodes": nodes_ab,
                    "cells": {
                        "types": ["tet4"] * len(tets_ab),
                        "offsets": [4 * i for i in range(len(tets_ab) + 1)],
                        "nodes": [idx for t in tets_ab for idx in t],
                        "global_ordinals": list(range(len(tets_ab))),
                    },
                    "element_markers": markers_ab,
                    "facets": {
                        "types": ftypes,
                        "offsets": foffs,
                        "nodes": fnodes,
                        "global_ordinals": list(range(len(ftypes))),
                        "roles": froles,
                    },
                    "boundary_markers": fmarks,
                },
                "fe_order": 1,
                "hmax": 20.0e-9,
                "mesher": "synthetic_task13_airbox",
                "region_markers": [{"geometry_name": fm_geom_name, "marker": 1}],
                "air_marker": 0,
                "outer_boundary_marker": 99,
            },
            "fdm_grid_assets": [],
        }
        return asset, len(nodes_ab)

    def _build_demag_airbox_eigen_ir(include_demag: bool, device: str, u0_path_ab: Path) -> dict[str, Any]:
        fm.reset()
        s = fm.study(f"t13_c1_demag_{int(include_demag)}_{device}")
        s.engine("fem")
        s.device(device, precision="double")
        s.mode("strict")
        s.objects.mesh.defaults(hmax=20.0e-9, order=1)
        slab = s.geometry(
            fm.Box(20.0e-9, 20.0e-9, 5.0e-9).translate((30.0e-9, 30.0e-9, 12.5e-9)),
            name="slab_fm",
            object_id="slab-fm-id",
        )
        slab.Ms = 140.0e3
        slab.Aex = 3.7e-12
        slab.alpha = 0.0
        slab.m = fm.texture.uniform(0.0, 0.0, 1.0)
        slab.elasticity = fm.Elasticity(
            symmetry="cubic", C11=269.0e9, C12=107.7e9, C44=76.4e9, rho=5170.0
        )
        slab.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=0.0, B2=0.696e6, include_rotation=True, anisotropy_reference="stress_free"
        )
        slab.mechanical_bc.clamped(faces=("z-",))
        s.exchange()
        if include_demag:
            s.demag(model="airbox", variant="robin")
        else:
            s.disable_demag()
        # The perpendicular bias exceeds mu0*Ms and keeps the reference longitudinal field positive.
        s.b_ext(0.0, 0.0, 0.35)
        s.stages.add_eigenmodes(
            count=2,
            equilibrium_source="provided",
            include_demag=include_demag,
            include_mechanics=True,
        )
        ir = s.to_ir(stage_index=0, include_geometry_assets=False)
        ab_asset, n_ab = _make_airbox_tet4_asset(ir["geometry"]["entries"][0]["name"])
        # u0=0 solves the static mechanical equation if the full initial stress vanishes.
        law = ir["magnetoelastic_modules"][0]["law"]
        m0 = np.asarray(ir["magnets"][0]["initial_magnetization"]["preset_params"]["direction"])
        np.testing.assert_array_equal(m0, [0., 0., 1.])

        def stress(m):
            mx, my, mz = m
            return np.r_[law["b1"] * (m*m - 1/3), law["b2"] * np.array([my*mz, mx*mz, mx*my])]

        np.testing.assert_array_equal(stress(m0), np.zeros(6))
        # For this quadratic stress the difference at +/-45 degrees is exactly
        # the shear tangent at +z, d(sigma_xz)/d(mx) or d(sigma_yz)/d(my).
        for tangent, shear in ((np.array([1., 0., 0.]), 4), (np.array([0., 1., 0.]), 3)):
            difference = stress((m0 + tangent) / np.sqrt(2.)) - stress((m0 - tangent) / np.sqrt(2.))
            expected = np.zeros(6)
            expected[shear] = 0.696e6
            np.testing.assert_allclose(difference, expected, rtol=1e-14, atol=0.)
        u0_path_ab.write_text(json.dumps({"node_count": n_ab, "u0_m": [[0.0, 0.0, 0.0]] * n_ab}))
        ir["geometry_assets"] = ab_asset
        ir["study"]["equilibrium_mechanics"] = {
            "u0_tensor_id": str(u0_path_ab),
            "elastic_residual_norm": 0.0,
        }
        return ir

    ab_u0_path = relax_out_dir / "mechanics" / "airbox_u0.json"
    ab_u0_path.parent.mkdir(parents=True, exist_ok=True)
    f0_nodemag_cpu = None
    f0_demag_cpu = None
    for dev in ("cpu", "gpu"):
        ir_nd = _build_demag_airbox_eigen_ir(False, dev, ab_u0_path)
        ir_dm = _build_demag_airbox_eigen_ir(True, dev, ab_u0_path)
        _, _, out_nd, _ = run_problem_direct(ir_nd, until_s=1.0e-12)
        _, _, out_dm, _ = run_problem_direct(ir_dm, until_s=1.0e-12)
        spec_nd = json.loads(sorted(out_nd.rglob("eigen/spectrum.v2.json"))[-1].read_text())
        spec_dm = json.loads(sorted(out_dm.rglob("eigen/spectrum.v2.json"))[-1].read_text())
        f_nd = float(spec_nd["modes"][0]["frequency_hz"])
        f_dm = float(spec_dm["modes"][0]["frequency_hz"])
        res_dm = float(spec_dm["modes"][0]["max_block_residual"])
        assert res_dm <= 1.0e-8, f"C1 {dev} demag residual {res_dm:.3e} > 1e-8"
        # Measure the frequency shift of the pencil at the same imposed reference state.
        shift_ghz = (f_nd - f_dm) * 1.0e-9
        assert shift_ghz > 0.5, (
            f"C1 FAILURE on FEM {dev.upper()}: demagnetizing operator did not shift the perpendicular reference mode "
            f"(no_demag={f_nd/1e9:.4f} GHz, demag={f_dm/1e9:.4f} GHz, shift={shift_ghz:.4f} GHz)"
        )
        if dev == "cpu":
            f0_nodemag_cpu, f0_demag_cpu = f_nd, f_dm
        else:
            assert abs(f_dm - f0_demag_cpu) / f0_demag_cpu < 1.0e-6, (
                f"C1 CPU vs GPU demag mismatch: CPU={f0_demag_cpu:.6e}, GPU={f_dm:.6e}"
            )

    # I6 E2E multi-k Eigenmodes with branch_id emission in spectrum.v2.json and dispersion.csv!
    ir_mk = _build_coupled_eigen_ir(
        name="t13_i6_multik_branch_id",
        device="cpu",
        equilibrium_mechanics=certified_eq,
    )
    ir_mk["study"]["k_sampling"] = {
        "kind": "path",
        "points": [
            {"label": "G", "k_vector": [0.0, 0.0, 0.0]},
            {"label": "Z", "k_vector": [0.0, 0.0, 2.0e6]},
        ],
        "samples_per_segment": [2],
        "closed": False,
    }
    ir_mk["study"]["sampling"]["outputs"].extend([
        fm.SaveMode(indices=[1], branches=[0], sample_indices=[1], sample_labels=["Z"]).to_ir(),
        fm.SaveMode(all_modes=True, sample_labels=["G"]).to_ir(),
    ])
    _, _, out_mk, _ = run_problem_direct(ir_mk, until_s=1.0e-12)
    spec_mk = json.loads(sorted(out_mk.rglob("eigen/spectrum.v2.json"))[-1].read_text())
    from _coupled_mode_payload import check_selected_modes, field
    gen_root = sorted(out_mk.rglob("eigen/spectrum.v2.json"))[-1].parents[1]
    expected_nodes = len(ir_mk["geometry_assets"]["fem_mesh_assets"][0]["mesh"]["nodes"])
    selected = check_selected_modes(gen_root, spec_mk, samples={1, 2}, all_at={0})
    for mode in selected:
        assert mode["source_mesh_identity"]["node_count"] == expected_nodes
        assert mode["spatial_representation"] == "periodic_bloch_envelope"
        q = np.array(field(gen_root, mode, "q", (expected_nodes, 2, 2))).reshape(expected_nodes, 2, 2)
        u = field(gen_root, mode, "u", (expected_nodes, 3, 2))
        xyz = np.array(field(gen_root, mode, "delta_m", (expected_nodes, 3, 2))).reshape(expected_nodes, 3, 2)
        np.testing.assert_array_equal(xyz[:, :2], q)
        assert not xyz[:, 2].any()
        assert np.any(q) or any(u), "Empty parent-node eigenvector"
    csv_mk = sorted(out_mk.rglob("eigen/dispersion.csv"))[-1].read_text()
    diagnostics = json.loads(sorted(out_mk.rglob("eigen/diagnostics/solver.v1.json"))[-1].read_text())
    assert diagnostics["branch_tracking_metric"] == "assembled_magnetic_and_mechanical_mass", diagnostics
    assert diagnostics["branch_tracking_omega_ref_rad_s"] > 0.0, diagnostics
    assert "branch_id" in csv_mk.splitlines()[0], f"Missing branch_id CSV column: {csv_mk.splitlines()[0]}"
    assert len(spec_mk["samples"]) == 3, f"Expected 3 k-samples, got {len(spec_mk['samples'])}"
    for smp in spec_mk["samples"]:
        assert len(smp["modes"]) >= 4, smp
        for m in smp["modes"]:
            assert "branch_id" in m and isinstance(m["branch_id"], int), m

    # C3 fail-closed checks: P2 (fe_order=2), non-zero DMI, multi-k FrequencyResponse, ambiguous periodic BC
    ir_p2 = copy.deepcopy(ir_mk)
    ir_p2["backend_policy"]["discretization_hints"]["fem"]["order"] = 2
    rc_p2, _, _, comb_p2 = run_problem_direct(ir_p2, expect_ok=False)
    assert rc_p2 != 0 and ("order" in comb_p2.lower() or "p1" in comb_p2.lower()), (
        f"C3 FAILURE: P2 fe_order=2 did not fail closed!\n{comb_p2}"
    )

    ir_dmi = _build_coupled_eigen_ir(name="t13_c3_dmi_fail", device="cpu", equilibrium_mechanics=certified_eq)
    ir_dmi["energy_terms"].append({"kind": "bulk_dmi", "D": 1.0e-3})
    rc_dmi, _, _, comb_dmi = run_problem_direct(ir_dmi, expect_ok=False)
    assert rc_dmi != 0 and "dmi" in comb_dmi.lower(), f"C3 FAILURE: bulk DMI not rejected fail-closed:\n{comb_dmi}"

    ir_pbc_ambig = _build_coupled_eigen_ir(name="t13_c3_pbc_ambig", device="cpu", equilibrium_mechanics=certified_eq)
    ir_pbc_ambig["study"]["spin_wave_bc"] = "periodic"
    rc_pbc, _, _, comb_pbc = run_problem_direct(ir_pbc_ambig, expect_ok=False)
    assert rc_pbc != 0 and "periodic" in comb_pbc.lower(), (
        f"C3 FAILURE: periodic BC without periodic_boundary_pairs not rejected:\n{comb_pbc}"
    )

    ir_fr_mk = _build_audit_p02_fr_ir(
        name="t13_c3_fr_multik_fail",
        device="cpu",
        include_mechanics=True,
        frequencies_hz=[4.0e9],
        equilibrium_mechanics=certified_eq,
    )
    ir_fr_mk["study"]["k_sampling"] = {
        "kind": "path",
        "points": [
            {"label": "G", "k_vector": [0.0, 0.0, 0.0]},
            {"label": "Z", "k_vector": [0.0, 0.0, 1.0e6]},
        ],
        "samples_per_segment": [2],
        "closed": False,
    }
    rc_frmk, _, _, comb_frmk = run_problem_direct(ir_fr_mk, expect_ok=False)
    assert rc_frmk != 0 and (
        "single k-vector" in comb_frmk.lower() or "floquet" in comb_frmk.lower()
    ), (
        f"C3 FAILURE: multi-k FrequencyResponse not rejected fail-closed:\n{comb_frmk}"
    )

    # C1 fail-closed check: Fredkin-Koehler FEM-BEM without airbox rejected cleanly!
    ir_fk = _build_coupled_eigen_ir(name="t13_c1_fk_fail", device="cpu", equilibrium_mechanics=certified_eq)
    ir_fk["energy_terms"].append({"kind": "demag", "realization": "fredkin_koehler"})
    ir_fk["study"]["operator"]["include_demag"] = True
    rc_fk, _, _, comb_fk = run_problem_direct(ir_fk, expect_ok=False)
    assert rc_fk != 0 and ("airbox" in comb_fk.lower() or "fredkin" in comb_fk.lower() or "demag" in comb_fk.lower()), (
        f"C1 FAILURE: Fredkin-Koehler without airbox not rejected fail-closed:\n{comb_fk}"
    )

    # C3: IdtSurfaceTraction (drive_kind=1) drives non-zero mechanical response E2E, while
    # PicosecondLaserStrain fails closed cleanly!
    ir_idt = _build_audit_p02_fr_ir(
        name="t13_c3_idt_drive",
        device="cpu",
        include_mechanics=True,
        frequencies_hz=[4.0e9],
        equilibrium_mechanics=certified_eq,
    )
    ir_idt["acoustic_drives"] = [
        {
            "kind": "idt_surface_traction",
            "drive_id": "idt_top",
            "object_id": "film-id",
            "surface": "z+",
            "center_m": [0.0, 0.0, 10.0e-9],
            "direction": [1.0, 0.0, 0.0],
            "pitch_m": 40.0e-9,
            "finger_pairs": 4,
            "metallization_ratio": 0.5,
            "aperture_m": 40.0e-9,
            "traction_amplitude_pa": [0.1e6, 0.0, 0.0],
            "frequency_hz": 4.0e9,
            "phase_rad": 0.0,
        }
    ]
    _, _, out_idt, _ = run_problem_direct(ir_idt, until_s=1.0e-12)
    sweep_idt = json.loads((out_idt / "response" / "magnetic_response_sweep.v1.json").read_text())
    assert float(sweep_idt["points"][0]["displacement_amplitude_m"]) > 1.0e-18, sweep_idt["points"][0]
    assert float(sweep_idt["points"][0]["max_block_residual"]) <= 1.0e-8, sweep_idt["points"][0]

    ir_laser = copy.deepcopy(ir_idt)
    ir_laser["acoustic_drives"] = [
        {
            "kind": "picosecond_laser_strain",
            "drive_id": "laser_top",
            "object_id": "film-id",
            "surface": "z+",
            "sigma_peak_pa": 1.0e6,
            "absorption_depth_m": 10.0e-9,
            "t0_s": 0.0,
            "tau_rise_s": 1.0e-12,
            "tau_cool_s": 50.0e-12,
        }
    ]
    rc_las, _, _, comb_las = run_problem_direct(ir_laser, expect_ok=False)
    assert rc_las != 0 and "laser" in comb_las.lower(), (
        f"C3 FAILURE: PicosecondLaserStrain not rejected fail-closed:\n{comb_las}"
    )

    # NB#2 E2E: Independent magnetic vs mechanical damping policies (uniform AND spatial alpha_field)!
    # Build a coupled body with BOTH large alpha=0.05 (or spatial linear alpha_field) AND eta_m=5e8 s^-1:
    #   - (Include, Ignore) -> magnon mode strongly damped, phonon modes near-lossless!
    #   - (Ignore, Include) -> magnon mode near-lossless (even with non-zero spatial alpha_field!), phonon modes strongly damped!
    def _build_mixed_damp_eigen_ir(
        mag_pol: str, mech_pol: str, *, spatial_alpha: bool = False
    ) -> dict[str, Any]:
        fm.reset()
        tag = "spatial" if spatial_alpha else "uniform"
        s = fm.study(f"t13_nb2_damp_{tag}_{mag_pol}_{mech_pol}")
        s.engine("fem")
        s.device("cpu", precision="double")
        s.mode("strict")
        s.objects.mesh.defaults(hmax=10.0e-9, order=1)
        body = s.geometry(fm.Box(20.0e-9, 20.0e-9, 20.0e-9), name="film", object_id="film-id")
        body.Ms = 140.0e3
        body.Aex = 3.7e-12
        body.alpha = 0.05
        body.m = fm.texture.uniform(0.0, 0.0, 1.0)
        body.elasticity = fm.Elasticity(
            symmetry="cubic",
            C11=269.0e9,
            C12=107.7e9,
            C44=76.4e9,
            rho=5170.0,
            damping=fm.MassProportionalDamping(eta_m_per_s=5.0e8),
        )
        body.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic",
            B1=0.348e6,
            B2=0.696e6,
            include_rotation=True,
            anisotropy_reference="stress_free",
        )
        body.mechanical_bc.roller_symmetry(faces=("x-", "y-", "z-"))
        s.exchange()
        s.disable_demag()
        s.b_ext(0.0, 0.0, 0.16)
        # Roller symmetry places the lowest phonon doublet (~73.3 GHz) right above the
        # uniform Kittel mode (4.47 GHz) and the 3 first standing spin-wave modes (~46.9 GHz).
        s.stages.add_eigenmodes(
            count=6,
            equilibrium_source="provided",
            include_demag=False,
            include_mechanics=True,
        )
        ir = s.to_ir(stage_index=0, include_geometry_assets=False)
        if spatial_alpha:
            ir["materials"][0]["alpha_field"] = [0.05 + 0.03 * (i % 2) for i in range(27)]
        ir["geometry_assets"] = _make_tet4_box_asset(
            ir["geometry"]["entries"][0]["name"], (20.0e-9, 20.0e-9, 20.0e-9), (2, 2, 2)
        )
        ir["study"]["damping_policy"] = mag_pol
        ir["study"]["mechanical_damping_policy"] = mech_pol
        ir["study"]["equilibrium_mechanics"] = certified_eq
        return ir

    _, _, out_mag_only, _ = run_problem_direct(_build_mixed_damp_eigen_ir("include", "ignore"), until_s=1.0e-12)
    _, _, out_mech_only, _ = run_problem_direct(_build_mixed_damp_eigen_ir("ignore", "include"), until_s=1.0e-12)
    _, _, out_spatial_mech_only, _ = run_problem_direct(
        _build_mixed_damp_eigen_ir("ignore", "include", spatial_alpha=True), until_s=1.0e-12
    )
    spec_mag_only = json.loads(sorted(out_mag_only.rglob("eigen/spectrum.v2.json"))[-1].read_text())
    spec_mech_only = json.loads(sorted(out_mech_only.rglob("eigen/spectrum.v2.json"))[-1].read_text())
    spec_spatial_mech_only = json.loads(
        sorted(out_spatial_mech_only.rglob("eigen/spectrum.v2.json"))[-1].read_text()
    )
    modes_mag_only = spec_mag_only["modes"]
    modes_mech_only = spec_mech_only["modes"]
    modes_spatial_mech_only = spec_spatial_mech_only["modes"]
    assert len(modes_mag_only) >= 6 and len(modes_mech_only) >= 6 and len(modes_spatial_mech_only) >= 6
    mag_mode_A = min(modes_mag_only, key=lambda m: float(m["chi_ph"]))
    ph_mode_A = max(modes_mag_only, key=lambda m: float(m["chi_ph"]))
    mag_mode_B = min(modes_mech_only, key=lambda m: float(m["chi_ph"]))
    ph_mode_B = max(modes_mech_only, key=lambda m: float(m["chi_ph"]))
    mag_mode_C = min(modes_spatial_mech_only, key=lambda m: float(m["chi_ph"]))
    ph_mode_C = max(modes_spatial_mech_only, key=lambda m: float(m["chi_ph"]))
    assert float(mag_mode_A["chi_ph"]) < 0.05 and float(ph_mode_A["chi_ph"]) > 0.95, (mag_mode_A, ph_mode_A)
    assert float(mag_mode_B["chi_ph"]) < 0.05 and float(ph_mode_B["chi_ph"]) > 0.95, (mag_mode_B, ph_mode_B)
    assert float(mag_mode_C["chi_ph"]) < 0.05 and float(ph_mode_C["chi_ph"]) > 0.95, (mag_mode_C, ph_mode_C)
    # Case A (mag=include, mech=ignore): magnon linewidth >> phonon linewidth!
    assert abs(float(mag_mode_A["omega_im_rad_s"])) > 5.0e8, mag_mode_A
    assert abs(float(ph_mode_A["omega_im_rad_s"])) < 1.0e7, ph_mode_A
    # Case B (mag=ignore, mech=include, uniform alpha): phonon linewidth >> magnon linewidth!
    assert abs(float(ph_mode_B["omega_im_rad_s"])) > 1.0e8, ph_mode_B
    assert abs(float(mag_mode_B["omega_im_rad_s"])) < 1.0e7, mag_mode_B
    # Case C (mag=ignore, mech=include, spatial alpha_field): spatial alpha_field MUST be strictly cleared!
    assert abs(float(ph_mode_C["omega_im_rad_s"])) > 1.0e8, ph_mode_C
    assert abs(float(mag_mode_C["omega_im_rad_s"])) < 1.0e7, (
        f"NB#2 FAILURE: spatial alpha_field leaked into ignored magnetic sector: {mag_mode_C}"
    )

    # NB#4 fail-closed checks:
    #   (a) MechanicalBoundaryConditionIR::Periodic disagrees with spin_wave_bc=free / missing pairs
    ir_mper = _build_coupled_eigen_ir(name="t13_nb4_mech_periodic_fail", device="cpu", equilibrium_mechanics=certified_eq)
    ir_mper["mechanical_bcs"].append({"kind": "periodic", "pair_id": "x_pair"})
    rc_mper, _, _, comb_mper = run_problem_direct(ir_mper, expect_ok=False)
    assert rc_mper != 0 and "periodic" in comb_mper.lower(), (
        f"NB#4 FAILURE: mechanical Periodic BC on non-periodic mesh did not fail closed:\n{comb_mper}"
    )

    #   (b) PeriodicAirboxK0 / FloquetAirbox with empty periodic_boundary_pairs fails closed!
    ir_fl_empty = _build_coupled_eigen_ir(name="t13_nb4_floquet_airbox_empty_fail", device="cpu", equilibrium_mechanics=certified_eq)
    ir_fl_empty["study"]["magnetostatic_bc"] = "floquet_airbox"
    rc_fle, _, _, comb_fle = run_problem_direct(ir_fl_empty, expect_ok=False)
    assert rc_fle != 0 and ("periodic" in comb_fle.lower() or "floquet" in comb_fle.lower() or "airbox" in comb_fle.lower()), (
        f"NB#4 FAILURE: FloquetAirbox with empty periodic pairs did not fail closed:\n{comb_fle}"
    )

    print(
        f"  PASS: Audit #1 P0.2 driven_response genuinely shifted on FEM CPU & FEM GPU "
        f"(CPU<->GPU parity OK), coupled Eigenmodes E2E CPU<->GPU OK, "
        f"C1 airbox demag shift={(f0_nodemag_cpu - f0_demag_cpu)/1e9:.3f} GHz (CPU=GPU), "
        f"C2 weak-block corrupt eps_u={fr1['c2_corrupted_weak_block_eps_u']:.3f}, "
        f"C3 helical Goldstone ratio={fr1['c3_helical_goldstone_cancellation_ratio']:.4f}, "
        f"NB#2 mixed damp (mag={abs(float(mag_mode_A['omega_im_rad_s'])):.2e}/{abs(float(ph_mode_A['omega_im_rad_s'])):.2e}, "
        f"mech={abs(float(mag_mode_B['omega_im_rad_s'])):.2e}/{abs(float(ph_mode_B['omega_im_rad_s'])):.2e}, "
        f"spatial_ign={abs(float(mag_mode_C['omega_im_rad_s'])):.2e}/{abs(float(ph_mode_C['omega_im_rad_s'])):.2e}), "
        f"NB#3 sphere facets={fr1['nb3_sphere_outer_facets']} & 3D-pbc gauge pin OK, "
        f"NB#4 mech-periodic & empty-airbox fail closed, I6 multi-k branch_id OK"
    )


# =============================================================================
# Test 6: OpenMP & ABI Hygiene Check
# =============================================================================


def test_6_openmp_hygiene() -> None:
    print("[6/6] Checking OpenMP hygiene (libgomp.so.1 ONLY, ZERO libiomp5.so)...")
    for path in (_find_fem_library(), _find_cli_binary()):
        proc = subprocess.run(["ldd", path], capture_output=True, text=True, check=True)
        out = proc.stdout
        assert "libiomp5" not in out, f"Forbidden Intel OpenMP libiomp5 found in {path}:\n{out}"
        assert "libmkl_intel_thread" not in out, f"Forbidden MKL intel thread in {path}:\n{out}"
        if path.endswith(".so.0") or path.endswith(".so"):
            assert "libgomp.so.1" in out, f"Expected GNU OpenMP libgomp.so.1 in {path}:\n{out}"
    print("  PASS: OpenMP hygiene verified (libgomp.so.1 present, ZERO libiomp5.so)")


def main() -> int:
    test_1_yig_anticrossing_congruent_scaling_and_cpu_gpu_parity()
    test_2_hbar_sylvester_inertia_mpi_1_and_4_vs_dense()
    test_3_waveguide_2p5d_and_branch_tracking_metric()
    test_4_floquet_airbox_dynamic_magnetostatics_nzz_and_ql()
    test_5a_clamped_quasistatic_relax_terminal_handoff()
    test_5_audit_p02_e2e_driven_response_eigenmodes_and_fail_closed()
    test_6_openmp_hygiene()
    print("\nALL TASK 13 FEM MAGNON-POLARON VALIDATION TESTS (6/6) PASSED.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
