#!/usr/bin/env python3
"""Task 12 (PR-5 cz. 3) validation suite: FEM CPU HPC
(`CpuMklPardisoSolver` with upper CSR, NVMe OOC, Frozen-Factor PCG & `mkl_sparse_d_mv`
Inspector-Executor, 3-constraint `ParMETIS` `ncon = 3` + `mfem::ParSubMesh::CreateFromDomain`,
distributed `MpiMumpsElasticSolver` BLR & exact Sylvester inertia, and `MpiHypreElasticAmgSolver`).

Dual-mode validation script:
  1. Direct execution (`python3 examples/validation/test_task12_fem_cpu_mkl_parmetis_mumps.py`):
     Runs the complete single-node + multi-rank MPI (`N = 1, 2, 4`) verification suite inside `backend-1`:
       - Test 1: `CpuMklPardisoSolver` contracts (`mtype = 2` SPD In-Core `iparm[23]=1, iparm[24]=2`,
                 `mtype = 13` complex general `iparm[23]=10, full_csr_with_diagonal`,
                 `mtype = -2` symmetric indefinite `iparm[23]=0, iparm[10]=1, iparm[12]=1`,
                 Forced NVMe OOC `iparm[59]=2` with `iparm[23]=0, iparm[24]=0` & Auto OOC `iparm[59]=1`,
                 multi-body 12/6/3/4 RBMs + `K_rot(m)` + non-zero Dirichlet + oblique RollerSymmetry,
                 parity <= 1e-11 vs `FEM GPU cuDSS`, live `/proc/self/maps` & `ldd` OpenMP hygiene).
       - Test 2: Frozen-Factor PCG + `mkl_sparse_d_mv` Inspector-Executor + NUMA First-Touch:
                 explicit Euclidean residual acceptance, `06` Appendix B counterexample,
                 `dt` jumps `0.80/1.25` (0 refactors, <= 12 iters), `0.50/2.00` (0 refactors, <= 24 iters),
                 budget-exhaustion auto-refactor, and zero RBM pinning in elastodynamics (`cM > 0`).
       - Test 3: Real E2E `FEM CPU` runs (`run-problem-json-direct`) with `mechanical_solver="direct"`
                 (In-Core `mkl_pardiso_incore` & Forced OOC `mkl_pardiso_ooc`) vs `FEM GPU cuDSS`
                 (`<= 1e-11` parity), Audit P0.1 save-list invariance, Quasistatic PGBB,
                 and Adaptive RK45 Frozen-Factor PCG telemetry.
       - Test 4: 4-rank MPI (`np = 4`): 3-constraint `ParMETIS (ncon = 3)` + `mfem::ParSubMesh::CreateFromDomain`
                 on asymmetric `YIG(50 nm) / GGG(4 um)` inside a large airbox:
                 every rank gets `1/4 +/- 5%` of Omega_FM and `1/4 +/- 5%` of Omega_mech,
                 0 Pyramid5, 0 air-only vertices, exact distributed FaceKey reconstruction.
       - Test 5: Distributed `MpiMumpsElasticSolver` (BLR `ICNTL(35)=1, CNTL(7)=1e-9` +
                 Exact Sylvester Inertia `ICNTL(13)=1, ICNTL(24)=1, ICNTL(35)=0`) and
                 `MpiHypreElasticAmgSolver` (`SetElasticityOptions(&par_fespace_mech)`) across
                 `N = 1, 2, 4` MPI ranks (`<= 1e-9` parity, global DOF count, residual, force balance).
       - Test 6: Fail-closed guards (`TangentPlaneImex`, coupled FEM Eigenmodes & FrequencyResponse).
  2. Batch 4-rank MPI script execution via
     `just docker-dev-mpi-script 4 examples/validation/test_task12_fem_cpu_mkl_parmetis_mumps.py "$PWD" 3371`:
     Authors a FEM CPU coupled magnetoelastic elastodynamics study with `mechanical_solver="direct"`
     executed across 4 OpenMPI ranks via distributed `MpiMumpsElasticSolver` BLR with rank-0-only artifacts.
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
for _p in (
    Path("/opt/fullmag/source/packages/fullmag-py/src"),
    REPO_ROOT / "packages" / "fullmag-py" / "src",
    REPO_ROOT / "python",
):
    if _p.is_dir() and str(_p) not in sys.path:
        sys.path.insert(0, str(_p))

import fullmag as fm  # noqa: E402

# These checks read the per-sample field files.
os.environ.setdefault("FULLMAG_ARTIFACT_FIELD_STORAGE", "json")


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
    for candidate in (
        "/opt/fullmag/package/lib/libfullmag_fem.so.0",
        "/opt/fullmag/package/lib/libfullmag_fem.so",
    ):
        if Path(candidate).is_file():
            return candidate
    raise RuntimeError("libfullmag_fem.so.0 not found in /opt/fullmag/package/lib")


def _build_mpi_batch_fem_study():
    """Author a 3D FEM CPU coupled magnetoelastic study for 4-rank MPI batch execution."""
    fm.reset()
    s = fm.study("t12_fem_cpu_mpi_4rank_mumps_blr")
    s.engine("fem")
    s.device("cpu", precision="double")
    s.mode("strict")
    s.objects.mesh.defaults(hmax=20.0e-9, order=1)
    bar = s.geometry(fm.Box(40.0e-9, 20.0e-9, 20.0e-9), name="yig_bar", object_id="yig-bar-id")
    bar.Ms = 1.4e5
    bar.Aex = 3.7e-12
    bar.alpha = 0.02
    bar.m = fm.texture.uniform(math.cos(0.4), math.sin(0.4), 0.0)
    bar.elasticity = fm.Elasticity(
        symmetry="cubic",
        C11=269.0e9,
        C12=107.7e9,
        C44=76.4e9,
        rho=5170.0,
    )
    bar.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic",
        B1=0.348e6,
        B2=0.696e6,
        include_rotation=False,
    )
    bar.mechanical_bc.clamped(faces=("x-",))
    s.exchange()
    s.disable_demag()
    s.b_ext(0.0, 0.1, 0.0)
    s.solver(integrator="rk4", fix_dt=2.0e-14)
    s.stages.add_run(
        6.0e-14,
        mechanics="elastodynamics",
        mechanical_scheme="generalized_alpha",
        mechanical_solver="direct",
    )
    return s


# When imported by `fullmag-bin --headless` (e.g. via `just docker-dev-mpi-script 4 ...`),
# __name__ != "__main__", so author the distributed 4-rank FEM CPU MPI study at module load!
if __name__ != "__main__":
    DEFAULT_UNTIL = 6.0e-14
    _build_mpi_batch_fem_study()


def _extract_json(text: str) -> dict[str, Any]:
    start = text.find("{")
    end = text.rfind("}")
    if start < 0 or end < start:
        raise AssertionError(f"Expected JSON payload in output, got:\n{text}")
    return json.loads(text[start : end + 1])


def run_fem_cpu_hpc_probe(
    case: str,
    *,
    mpi_np: int = 1,
    extra_env: dict[str, str] | None = None,
) -> dict[str, Any]:
    cli_bin = _find_cli_binary()
    env = os.environ.copy()
    if extra_env:
        env.update(extra_env)
    cmd = [cli_bin, "fem-cpu-hpc-probe", "--case", case]
    if mpi_np > 1:
        cmd = ["mpirun", "--allow-run-as-root", "-np", str(mpi_np), *cmd]
    proc = subprocess.run(cmd, capture_output=True, text=True, env=env, check=False)
    if proc.returncode != 0:
        raise AssertionError(
            f"[fem-cpu-hpc-probe:{case}, np={mpi_np}] failed (rc={proc.returncode}):\n"
            f"STDERR:\n{proc.stderr}\nSTDOUT:\n{proc.stdout}"
        )
    return _extract_json(proc.stdout)


def run_problem_direct(
    ir: dict[str, Any],
    *,
    until_s: float = 2.0e-12,
    extra_env: dict[str, str] | None = None,
    expect_ok: bool = True,
    mpi_np: int = 1,
) -> tuple[int, dict[str, Any] | None, Path, str]:
    cli_bin = _find_cli_binary()
    tmpdir = Path(tempfile.mkdtemp(prefix="fullmag_task12_"))
    ir_path = tmpdir / "problem.json"
    out_dir = tmpdir / "out"
    ir_path.write_text(json.dumps(ir), encoding="utf-8")
    env = os.environ.copy()
    if extra_env:
        env.update(extra_env)
    cmd = [
        cli_bin,
        "run-problem-json-direct",
        str(ir_path),
        "--until",
        f"{until_s:.18e}",
        "--output-dir",
        str(out_dir),
    ]
    if mpi_np > 1:
        cmd = ["mpirun", "--allow-run-as-root", "-np", str(mpi_np), *cmd]
    proc = subprocess.run(cmd, capture_output=True, text=True, env=env, check=False)
    combined = "\n".join(s for s in (proc.stderr.strip(), proc.stdout.strip()) if s)
    payload: dict[str, Any] | None = None
    if proc.returncode == 0 and proc.stdout.strip():
        idx = proc.stdout.find("{")
        if idx >= 0:
            decoder = json.JSONDecoder()
            try:
                payload, _ = decoder.raw_decode(proc.stdout[idx:])
            except json.JSONDecodeError:
                payload = None
    if expect_ok and (proc.returncode != 0 or payload is None):
        raise AssertionError(
            f"run-problem-json-direct failed (rc={proc.returncode}):\n{combined}"
        )
    if not expect_ok and proc.returncode == 0:
        raise AssertionError(
            f"run-problem-json-direct unexpectedly succeeded:\n{combined}"
        )
    return proc.returncode, payload, out_dir, combined


def _make_tet4_box_asset(
    geometry_name: str,
    size: tuple[float, float, float],
    grid: tuple[int, int, int] = (3, 2, 1),
    origin: tuple[float, float, float] | None = None,
    marker: int = 1,
) -> dict[str, Any]:
    nx, ny, nz = grid
    lx, ly, lz = size
    ox, oy, oz = origin if origin is not None else (-0.5 * lx, -0.5 * ly, -0.5 * lz)
    nodes: list[list[float]] = []

    def nid(ix: int, iy: int, iz: int) -> int:
        return ix + (nx + 1) * (iy + (ny + 1) * iz)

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
                "geometry_name": geometry_name,
                "mesh_name": f"{geometry_name}_tet4",
                "mesh": {
                    "mesh_name": f"{geometry_name}_tet4",
                    "nodes": nodes,
                    "cells": {
                        "types": ["tet4"] * len(tets),
                        "offsets": [4 * i for i in range(len(tets) + 1)],
                        "nodes": [k for tet in tets for k in tet],
                        "global_ordinals": list(range(len(tets))),
                    },
                    "element_markers": [marker] * len(tets),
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
                "mesher": "synthetic_task12",
            }
        ],
        "fem_domain_mesh_asset": None,
        "fdm_grid_assets": [],
    }


def _build_fem_e2e_ir(
    *,
    name: str,
    device: str = "cpu",
    size: tuple[float, float, float] = (30e-9, 20e-9, 10e-9),
    grid: tuple[int, int, int] = (3, 2, 1),
    b1: float = -7.0e6,
    b2: float = -7.0e6,
    include_rotation: bool = True,
    initial_m: tuple[float, float, float] = (0.7071067811865475, 0.7071067811865475, 0.0),
    clamped_faces: tuple[str, ...] = ("x-",),
    external_field_t: tuple[float, float, float] = (0.05, 0.0, 0.0),
    mechanics: str = "elastodynamics",
    mechanical_scheme: str = "generalized_alpha",
    mechanical_solver: str = "direct",
    integrator: str = "rk4",
    adaptive: bool = False,
    fixed_dt: float = 2.5e-13,
    until_s: float = 1.5e-12,
    outputs: list[dict[str, Any]] | None = None,
) -> dict[str, Any]:
    fm.reset()
    s = fm.study(name)
    s.engine("fem")
    s.device(device, precision="double")
    s.mode("strict")
    s.objects.mesh.defaults(hmax=max(size), order=1)
    body = s.geometry(fm.Box(*size), name="film", object_id="film-id")
    body.Ms = 8.0e5
    body.Aex = 1.3e-11
    body.alpha = 0.05
    body.m = fm.texture.uniform(*initial_m)
    body.Ku1 = 1.5e5
    body.anisU = (0.0, 0.0, 1.0)
    body.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=7800.0)
    body.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=b1, B2=b2, include_rotation=include_rotation
    )
    if clamped_faces:
        body.mechanical_bc.clamped(faces=clamped_faces)
    s.exchange()
    s.disable_demag()
    if any(abs(v) > 0.0 for v in external_field_t):
        s.b_ext(*external_field_t)
    if adaptive:
        s.solver(
            integrator="rk45",
            dt_initial=fixed_dt,
            dt_min=1e-16,
            dt_max=2.0e-12,
            max_err=1e-5,
        )
    else:
        s.solver(integrator=integrator, fix_dt=fixed_dt)
    if mechanics == "quasistatic":
        s.stages.add_relax(
            algorithm="projected_gradient_bb",
            max_steps=300,
            tolT=1e-7,
            mechanics="quasistatic",
            mechanical_solver=mechanical_solver,
        )
    else:
        s.stages.add_run(
            until_s,
            mechanics="elastodynamics",
            mechanical_scheme=mechanical_scheme,
            mechanical_solver=mechanical_solver,
        )
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    geom_name = ir["geometry"]["entries"][0]["name"]
    ir["geometry_assets"] = _make_tet4_box_asset(geom_name, size, grid)
    ir["study"]["sampling"]["outputs"] = outputs if outputs is not None else []
    return ir


def _load_latest_mech_field(out_dir: Path, name: str) -> np.ndarray:
    field_dir = out_dir / "fields" / name
    files = sorted(field_dir.glob("step_*.json"))
    assert files, f"Missing mechanical snapshots in {field_dir}"
    data = json.loads(files[-1].read_text(encoding="utf-8"))
    return np.asarray(data["values"], dtype=float)


def test_1_mkl_pardiso_contracts_ooc_rbms_maps_and_cudss_parity() -> None:
    print("[1/6] CpuMklPardisoSolver (mtype=2/13/-2, Forced/Auto OOC, 12/6/3/4 RBMs, /proc/self/maps, ldd & GPU cuDSS parity <= 1e-11)...")
    # Static ldd hygiene check on libfullmag_fem.so.0 and fullmag-bin
    for binary in (_find_fem_library(), _find_cli_binary()):
        proc = subprocess.run(["ldd", binary], capture_output=True, text=True, check=False)
        assert proc.returncode == 0, f"ldd failed on {binary}: {proc.stderr}"
        assert "not found" not in proc.stdout, f"Missing shared lib in {binary}:\n{proc.stdout}"
        assert "libiomp5" not in proc.stdout, f"FORBIDDEN libiomp5 in {binary}:\n{proc.stdout}"
        assert "libmkl_intel_thread" not in proc.stdout, f"FORBIDDEN mkl_intel_thread in {binary}:\n{proc.stdout}"
        if binary.endswith(".so.0") or binary.endswith(".so"):
            assert "libgomp.so.1" in proc.stdout, f"Expected libgomp.so.1 in {binary}:\n{proc.stdout}"

    res = run_fem_cpu_hpc_probe("mkl_pardiso_contracts_and_parity")
    assert res["ok"] is True, res

    # Exact iparm contracts for SPD mtype=2 In-Core (04 §5.1: iparm[7]=0!)
    assert res["mtype2_incore_mtype"] == 2, res
    assert res["mtype2_incore_iparm1"] == 3, res
    assert res["mtype2_incore_iparm7"] == 0, res
    assert res["mtype2_incore_iparm10"] == 0, res
    assert res["mtype2_incore_iparm12"] == 0, res
    assert res["mtype2_incore_iparm23"] == 1, res
    assert res["mtype2_incore_iparm24"] == 2, res
    assert res["mtype2_incore_iparm34"] == 1, res
    assert res["mtype2_incore_iparm59"] == 0, res
    assert res["mtype2_incore_storage"] == "upper_triangle_csr_with_diagonal", res
    assert res["mtype2_incore_resolved_solver"] == "mkl_pardiso_incore", res

    # Complex general mtype=13 In-Core (full CSR + iparm[23]=10)
    assert res["mtype13_complex_mtype"] == 13, res
    assert res["mtype13_complex_iparm23"] == 10, res
    assert res["mtype13_complex_storage"] == "full_csr_with_diagonal", res
    assert res["mtype13_complex_rel_err"] < 1e-12, res

    # Symmetric indefinite mtype=-2 (upper CSR + iparm[23]=0, iparm[10]=1, iparm[12]=1)
    assert res["mtype_neg2_mtype"] == -2, res
    assert res["mtype_neg2_iparm23"] == 0, res
    assert res["mtype_neg2_iparm10"] == 1, res
    assert res["mtype_neg2_iparm12"] == 1, res
    assert res["mtype_neg2_storage"] == "upper_triangle_csr_with_diagonal", res
    assert res["mtype_neg2_rel_err"] < 1e-12, res

    # Forced NVMe OOC iparm[59]=2 (MUST zero iparm[23]=0, iparm[24]=0!)
    assert res["ooc_forced_iparm59"] == 2, res
    assert res["ooc_forced_iparm23"] == 0, res
    assert res["ooc_forced_iparm24"] == 0, res
    assert res["ooc_forced_resolved_solver"] == "mkl_pardiso_ooc", res
    assert res["ooc_scratch_cleaned"] is True, res

    # Auto OOC iparm[59]=1 (MUST zero iparm[23]=0, iparm[24]=0 and NOT force 16MB cap!)
    assert res["auto_ooc_iparm59"] == 1, res
    assert res["auto_ooc_iparm23"] == 0, res
    assert res["auto_ooc_iparm24"] == 0, res
    assert res["auto_ooc_no_16mb_cap"] is True, res

    # Multi-body RBMs (12/6/3/4), K_rot(m), non-zero Dirichlet, oblique RollerSymmetry
    # Parity vs In-Core AND vs GPU cuDSS <= 1e-11!
    for key in (
        "free_1body_6rbm_ooc_vs_incore",
        "two_free_bodies_12rbm_ooc_vs_incore",
        "clamped_plus_free_6rbm_ooc_vs_incore",
        "roller_3rbm_ooc_vs_incore",
        "oblique_roller_ooc_vs_incore",
        "krot_easy_axis_4rbm_ooc_vs_incore",
        "nonzero_dirichlet_ooc_vs_incore",
    ):
        assert res[key] <= 1e-11, (key, res[key])

    assert res["cudss_parity_executed"] is True, res
    for key in (
        "free_1body_6rbm_vs_cudss",
        "two_free_bodies_12rbm_vs_cudss",
        "clamped_plus_free_6rbm_vs_cudss",
        "oblique_roller_vs_cudss",
        "krot_easy_axis_4rbm_vs_cudss",
        "nonzero_dirichlet_vs_cudss",
        "ooc_two_free_bodies_12rbm_vs_cudss",
    ):
        assert res[key] <= 1e-11, (key, res[key])

    # Live /proc/self/maps check inside running MKL PARDISO process
    assert res["proc_maps_has_libgomp"] is True, res
    assert res["proc_maps_has_libiomp5"] is False, res
    assert res["proc_maps_has_mkl_gnu_thread"] is True, res
    assert res["proc_maps_has_mkl_intel_thread"] is False, res

    print(
        f"  PASS: mtype2(ip23={res['mtype2_incore_iparm23']},ip24={res['mtype2_incore_iparm24']}), "
        f"mtype13(ip23={res['mtype13_complex_iparm23']},err={res['mtype13_complex_rel_err']:.2e}), "
        f"OOC(ip59=2,ip23=0,ip24=0,12RBM_vs_cuDSS={res['ooc_two_free_bodies_12rbm_vs_cudss']:.2e}), "
        f"/proc/self/maps(libgomp=True,libiomp5=False)"
    )


def test_2_mkl_frozen_pcg_and_inspector_executor_spmv() -> None:
    print("[2/6] CpuMklPardisoSolver Frozen-Factor PCG + mkl_sparse_d_mv Inspector-Executor + NUMA First-Touch...")
    res = run_fem_cpu_hpc_probe("mkl_frozen_pcg_and_spmv")
    assert res["ok"] is True, res
    assert res["spmv_inspector_executor_ok"] is True, res
    assert res["spmv_rel_err"] <= 1e-14, res
    assert 1.8e-10 < res["audit_b_counterexample_6iter_res"] < 1.9e-10, res
    assert res["audit_b_counterexample_converged_res"] <= 1e-11, res

    assert res["jump_080_refactors"] == 0 and 1 <= res["jump_080_iters"] <= 12, res
    assert res["jump_080_true_rel_res"] <= 1e-11, res
    assert res["jump_125_refactors"] == 0 and 1 <= res["jump_125_iters"] <= 12, res
    assert res["jump_125_true_rel_res"] <= 1e-11, res

    assert res["jump_050_refactors"] == 0 and 1 <= res["jump_050_iters"] <= 24, res
    assert res["jump_050_true_rel_res"] <= 1e-11, res
    assert res["jump_200_refactors"] == 0 and 1 <= res["jump_200_iters"] <= 24, res
    assert res["jump_200_true_rel_res"] <= 1e-11, res

    assert res["budget_exhaustion_triggered_refactor"] is True, res
    assert res["budget_exhaustion_true_rel_res"] <= 1e-11, res

    # Femtosecond dt_ref = 10 fs (1e-14 s) jumps: cK ~ 1.7e-29 << 1e-15;
    # verifies K_tilde(dt) & spmv_ genuinely rebuild (pcg_iters >= 2, NOT stale 1-iter!)
    # and match independent fresh direct solves to <= 1e-11!
    assert res["fs10_jump_125_refactors"] == 0 and 2 <= res["fs10_jump_125_iters"] <= 12, res
    assert res["fs10_jump_125_vs_exact"] <= 1e-11, res
    assert res["fs10_jump_050_refactors"] == 0 and 2 <= res["fs10_jump_050_iters"] <= 24, res
    assert res["fs10_jump_050_vs_exact"] <= 1e-11, res
    assert res["fs10_jump_200_refactors"] == 0 and 2 <= res["fs10_jump_200_iters"] <= 24, res
    assert res["fs10_jump_200_vs_exact"] <= 1e-11, res
    assert res["fs10_budget_exhaustion_triggered_refactor"] is True, res
    assert res["fs10_budget_exhaustion_vs_exact"] <= 1e-11, res

    assert res["elastodynamics_free_body_no_rbm_pin_ok"] is True, res
    print(
        f"  PASS: SpMV_err={res['spmv_rel_err']:.2e}, "
        f"PCG_iters(0.80={res['jump_080_iters']},1.25={res['jump_125_iters']},"
        f"0.50={res['jump_050_iters']},2.00={res['jump_200_iters']}), "
        f"10fs_iters(12.5fs={res['fs10_jump_125_iters']},5fs={res['fs10_jump_050_iters']},20fs={res['fs10_jump_200_iters']},"
        f"vs_exact={res['fs10_jump_200_vs_exact']:.2e}), "
        f"auto_refactor=True, free_body_dyn_no_pin=True"
    )


def test_3_e2e_fem_cpu_direct_incore_and_ooc_vs_gpu_cudss() -> None:
    print("[3/6] Real E2E FEM CPU mechanical_solver='direct' (In-Core & Forced OOC) vs FEM GPU cuDSS (<= 1e-11) & Audit P0.1...")
    until_s = 1.5e-12
    dt = 2.5e-13
    outs = [{"kind": "field", "name": "u", "every_seconds": until_s}]

    ir_cpu = _build_fem_e2e_ir(
        name="t12_e2e_cpu_mkl", device="cpu", mechanical_solver="direct",
        until_s=until_s, fixed_dt=dt, outputs=outs,
    )
    ir_gpu = _build_fem_e2e_ir(
        name="t12_e2e_gpu_cudss", device="gpu", mechanical_solver="direct",
        until_s=until_s, fixed_dt=dt, outputs=outs,
    )

    _, pay_incore, out_incore, _ = run_problem_direct(
        ir_cpu, until_s=until_s, extra_env={"FULLMAG_FEM_MKL_PARDISO_OOC_MODE": "0"}
    )
    _, pay_ooc, out_ooc, _ = run_problem_direct(
        ir_cpu, until_s=until_s, extra_env={"FULLMAG_FEM_MKL_PARDISO_OOC_MODE": "2"}
    )
    _, pay_gpu, out_gpu, _ = run_problem_direct(ir_gpu, until_s=until_s)
    assert pay_incore is not None and pay_ooc is not None and pay_gpu is not None

    meta_incore = json.loads((out_incore / "metadata.json").read_text(encoding="utf-8"))
    meta_ooc = json.loads((out_ooc / "metadata.json").read_text(encoding="utf-8"))
    assert meta_incore["execution_provenance"]["resolved_linear_solver"] == "mkl_pardiso_incore", meta_incore["execution_provenance"]
    assert meta_ooc["execution_provenance"]["resolved_linear_solver"] == "mkl_pardiso_ooc", meta_ooc["execution_provenance"]

    u_incore = _load_latest_mech_field(out_incore, "u")
    u_ooc = _load_latest_mech_field(out_ooc, "u")
    u_gpu = _load_latest_mech_field(out_gpu, "u")
    assert np.linalg.norm(u_gpu) > 0.0
    rel_u_incore_gpu = float(np.linalg.norm(u_incore - u_gpu) / np.linalg.norm(u_gpu))
    rel_u_ooc_gpu = float(np.linalg.norm(u_ooc - u_gpu) / np.linalg.norm(u_gpu))
    assert rel_u_incore_gpu <= 1e-11, rel_u_incore_gpu
    assert rel_u_ooc_gpu <= 1e-11, rel_u_ooc_gpu

    for key in ("final_mx", "final_my", "final_mz", "final_e_el", "final_e_kin_el", "final_e_mel"):
        vg = float(pay_gpu[key])
        vi = float(pay_incore[key])
        vo = float(pay_ooc[key])
        scale = max(1e-30, abs(vg))
        assert abs(vi - vg) / scale <= 1e-11, (key, vi, vg)
        assert abs(vo - vg) / scale <= 1e-11, (key, vo, vg)

    # Audit P0.1 save-list invariance on FEM CPU mkl_pardiso_incore
    ir_none = _build_fem_e2e_ir(
        name="t12_p01_none", device="cpu", mechanical_solver="direct",
        until_s=until_s, fixed_dt=dt, outputs=[],
    )
    ir_all = _build_fem_e2e_ir(
        name="t12_p01_all", device="cpu", mechanical_solver="direct",
        until_s=until_s, fixed_dt=dt,
        outputs=[
            {"kind": "field", "name": q, "every_seconds": dt}
            for q in ("m", "u", "u_dot", "eps", "sigma", "eden_el", "eden_mel", "eden_kin_el", "omega_rot", "sigma_rot")
        ],
    )
    _, pay_none, _, _ = run_problem_direct(ir_none, until_s=until_s)
    _, pay_all, _, _ = run_problem_direct(ir_all, until_s=until_s)
    assert pay_none is not None and pay_all is not None
    for key in ("final_mx", "final_my", "final_mz", "final_e_el", "final_e_kin_el", "final_e_mel"):
        v0 = float(pay_none[key])
        va = float(pay_all[key])
        assert abs(v0 - va) <= 1e-14 * max(1.0, abs(v0)), (key, v0, va)

    # Quasistatic PGBB with mechanical_solver="direct" (In-Core & Forced OOC vs GPU cuDSS)
    # Start off the mz=0 hard-plane saddle with oblique B_ext so PGBB converges cleanly
    # to the unique global energy minimum on both CPU MKL PARDISO and GPU cuDSS.
    qs_init_m = (0.6, 0.5, math.sqrt(1.0 - 0.36 - 0.25))
    qs_b_ext = (0.15, 0.05, 0.10)
    ir_qs_cpu = _build_fem_e2e_ir(
        name="t12_qs_cpu", device="cpu", mechanics="quasistatic", mechanical_solver="direct",
        initial_m=qs_init_m, external_field_t=qs_b_ext, include_rotation=True,
    )
    ir_qs_gpu = _build_fem_e2e_ir(
        name="t12_qs_gpu", device="gpu", mechanics="quasistatic", mechanical_solver="direct",
        initial_m=qs_init_m, external_field_t=qs_b_ext, include_rotation=True,
    )
    _, pay_qs_cpu, out_qs_cpu, _ = run_problem_direct(ir_qs_cpu, until_s=1e-9)
    _, pay_qs_ooc, out_qs_ooc, _ = run_problem_direct(
        ir_qs_cpu, until_s=1e-9, extra_env={"FULLMAG_FEM_MKL_PARDISO_OOC_MODE": "2"}
    )
    _, pay_qs_gpu, _, _ = run_problem_direct(ir_qs_gpu, until_s=1e-9)
    assert pay_qs_cpu is not None and pay_qs_ooc is not None and pay_qs_gpu is not None
    meta_qs_ooc = json.loads((out_qs_ooc / "metadata.json").read_text(encoding="utf-8"))
    assert meta_qs_ooc["execution_provenance"]["resolved_linear_solver"] == "mkl_pardiso_ooc"
    for key in ("final_mx", "final_my", "final_mz", "final_e_el", "final_e_mel"):
        v_c = float(pay_qs_cpu[key])
        v_o = float(pay_qs_ooc[key])
        v_g = float(pay_qs_gpu[key])
        assert abs(v_c - v_o) <= 1e-11 * max(1.0, abs(v_c)), (key, v_c, v_o)
        assert abs(v_c - v_g) <= 1e-6 * max(1.0, abs(v_g)), (key, v_c, v_g)

    # Adaptive RK45 + Generalized-alpha exercising real Frozen-Factor PCG on FEM CPU MKL PARDISO!
    ir_rk45 = _build_fem_e2e_ir(
        name="t12_rk45_cpu_mkl", device="cpu", mechanical_solver="direct",
        adaptive=True, fixed_dt=2.0e-13, until_s=2.0e-12, include_rotation=False,
    )
    _, pay_rk45, _, _ = run_problem_direct(ir_rk45, until_s=2.0e-12)
    assert pay_rk45 is not None
    assert float(pay_rk45["final_e_el"]) > 0.0
    rk45_res = float(pay_rk45["final_elastic_residual_norm"])
    assert rk45_res <= 1e-11, f"Adaptive RK45 Frozen-Factor PCG residual {rk45_res:.3e} > 1e-11"
    assert int(pay_rk45["mech_max_pcg_iters"]) >= 2, pay_rk45
    assert int(pay_rk45["mech_dt_refactor_count"]) >= 1, pay_rk45

    # E2E nanometer HyprePCG (mechanical_solver="iterative") with mech_abs_tol=1e-30:
    # must match FEM GPU cuDSS to <= 1e-11 (proving atol=1e-18 overwrite is eliminated!)
    ir_hypre = _build_fem_e2e_ir(
        name="t12_e2e_cpu_hypre", device="cpu", mechanical_solver="iterative",
        until_s=until_s, fixed_dt=dt, outputs=outs,
    )
    _, pay_hypre, out_hypre, _ = run_problem_direct(ir_hypre, until_s=until_s)
    assert pay_hypre is not None
    meta_hypre = json.loads((out_hypre / "metadata.json").read_text(encoding="utf-8"))
    assert meta_hypre["execution_provenance"]["resolved_linear_solver"] == "hypre_boomeramg", meta_hypre["execution_provenance"]
    u_hypre = _load_latest_mech_field(out_hypre, "u")
    rel_u_hypre_mkl = float(np.linalg.norm(u_hypre - u_incore) / np.linalg.norm(u_incore))
    rel_u_hypre_gpu = float(np.linalg.norm(u_hypre - u_gpu) / np.linalg.norm(u_gpu))
    hypre_res = float(pay_hypre["final_elastic_residual_norm"])
    assert hypre_res <= 1e-11, f"Nanometer E2E HyprePCG residual {hypre_res:.3e} > 1e-11"
    assert rel_u_hypre_mkl <= 1e-11, f"Nanometer E2E HyprePCG vs MKL rel diff {rel_u_hypre_mkl:.3e} > 1e-11"
    assert rel_u_hypre_gpu <= 2e-11, f"Nanometer E2E HyprePCG vs cuDSS rel diff {rel_u_hypre_gpu:.3e} > 2e-11"

    # Under mpirun -np 2, setting FULLMAG_FEM_MKL_PARDISO_OOC_MODE=0 MUST NOT bypass MpiMumpsDirect!
    _, pay_mpi_ooc0, out_mpi_ooc0, _ = run_problem_direct(
        ir_cpu,
        until_s=until_s,
        extra_env={"FULLMAG_MPI_BATCH": "1", "FULLMAG_FEM_MKL_PARDISO_OOC_MODE": "0"},
        mpi_np=2,
    )
    assert pay_mpi_ooc0 is not None
    meta_mpi_ooc0 = json.loads((out_mpi_ooc0 / "metadata.json").read_text(encoding="utf-8"))
    assert meta_mpi_ooc0["execution_provenance"]["resolved_linear_solver"] == "mumps_blr", (
        f"FULLMAG_FEM_MKL_PARDISO_OOC_MODE=0 under MPI bypassed mumps_blr: "
        f"{meta_mpi_ooc0['execution_provenance']}"
    )

    print(
        f"  PASS: E2E rel_u(InCore vs cuDSS)={rel_u_incore_gpu:.2e}, "
        f"rel_u(OOC vs cuDSS)={rel_u_ooc_gpu:.2e}, "
        f"Hypre(res={hypre_res:.2e}, vs_MKL={rel_u_hypre_mkl:.2e}, vs_cuDSS={rel_u_hypre_gpu:.2e}), "
        f"MPI(OOC_MODE=0)->mumps_blr OK, P0.1 exact, PGBB OOC OK, "
        f"RK45(res={rk45_res:.2e}, max_pcg={pay_rk45['mech_max_pcg_iters']}, refactors={pay_rk45['mech_dt_refactor_count']})"
    )


def test_4_mpi_4rank_parmetis_ncon3_yig_ggg_airbox() -> None:
    print("[4/6] 4-Rank MPI (np=4): 3-constraint ParMETIS (ncon=3) + ParSubMesh on YIG(50 nm)/GGG(4 um) + airbox...")
    res = run_fem_cpu_hpc_probe("parmetis_ncon3_yig_ggg_airbox", mpi_np=4)
    assert res["ok"] is True, res
    assert res["mpi_size"] == 4, res
    assert res["ncon"] == 3, res
    assert res["interface_adjwgt"] == 50, res
    ub = res["ubvec"]
    assert abs(ub[0] - 1.03) < 1e-5 and abs(ub[1] - 1.03) < 1e-5 and abs(ub[2] - 1.05) < 1e-5, ub

    fm_counts = res["rank_fm_elems"]
    mech_counts = res["rank_mech_elems"]
    total_counts = res["rank_total_elems"]
    assert len(fm_counts) == 4 and len(mech_counts) == 4 and len(total_counts) == 4, res
    tot_fm = sum(fm_counts)
    tot_mech = sum(mech_counts)
    assert tot_fm > 0 and tot_mech > tot_fm, res
    for r in range(4):
        fm_frac = fm_counts[r] / tot_fm
        mech_frac = mech_counts[r] / tot_mech
        assert abs(fm_frac - 0.25) / 0.25 <= 0.05, f"Rank {r} FM fraction {fm_frac:.4f} outside 1/4 +/- 5%: {fm_counts}"
        assert abs(mech_frac - 0.25) / 0.25 <= 0.05, f"Rank {r} mech fraction {mech_frac:.4f} outside 1/4 +/- 5%: {mech_counts}"

    assert res["par_submesh_pyramid5_count"] == 0, res
    assert res["par_submesh_air_only_vertex_count"] == 0, res
    assert res["facekey_mismatch_count"] == 0, res
    assert res["interface_cut_ratio"] < 0.10, res

    print(
        f"  PASS: YIG/GGG/airbox np=4: FM={fm_counts} (max_dev={res['fm_max_rel_dev']*100:.2f}%), "
        f"Mech={mech_counts} (max_dev={res['mech_max_rel_dev']*100:.2f}%), "
        f"Total={total_counts}, iface_cut={res['interface_faces_cut']}/{res['interface_faces_total']}, "
        f"Pyramid5=0, air_verts=0, FaceKey_mismatches=0"
    )


def test_5_mpi_mumps_blr_inertia_and_hypre_amg_parity() -> None:
    print("[5/6] Distributed MpiMumpsElasticSolver (BLR + Exact Sylvester Inertia) & MpiHypreElasticAmgSolver across N = 1, 2, 4 ranks...")
    results: dict[int, dict[str, Any]] = {}
    for np_ranks in (1, 2, 4):
        res = run_fem_cpu_hpc_probe("mpi_mumps_blr_and_inertia_and_hypre_amg", mpi_np=np_ranks)
        assert res["ok"] is True, (np_ranks, res)
        assert res["mpi_size"] == np_ranks, (np_ranks, res)
        assert res["mumps_blr_icntl28"] == 2, (np_ranks, res)
        assert res["mumps_blr_icntl29"] == 2, (np_ranks, res)
        assert res["mumps_blr_icntl35"] == 1, (np_ranks, res)
        assert abs(res["mumps_blr_cntl7"] - 1e-9) <= 1e-15, (np_ranks, res)
        assert res["mumps_blr_rel_residual"] <= 1e-9, (np_ranks, res)
        assert res["mumps_blr_force_balance_rel"] <= 1e-9, (np_ranks, res)

        # Exact Sylvester inertia check (ICNTL(13)=1, ICNTL(24)=1, ICNTL(35)=0)
        assert res["inertia_icntl13"] == 1, (np_ranks, res)
        assert res["inertia_icntl24"] == 1, (np_ranks, res)
        assert res["inertia_icntl35"] == 0, (np_ranks, res)
        assert res["inertia_valid"] is True, (np_ranks, res)
        assert res["blr_indef_inertia_valid"] is False, (np_ranks, res)
        assert res["inertia_n_neg"] == res["inertia_expected_n_neg"], (np_ranks, res)
        assert res["inertia_n_zero"] == res["inertia_expected_n_zero"], (np_ranks, res)
        assert res["inertia_n_pos"] == res["inertia_expected_n_pos"], (np_ranks, res)

        # MpiHypreElasticAmgSolver (SetElasticityOptions) parity vs MUMPS BLR <= 1e-9
        assert res["hypre_used_elasticity_options"] is True, (np_ranks, res)
        assert res["hypre_dyn_vs_mumps_rel_diff"] <= 1e-9, (np_ranks, res)
        assert res["hypre_qs_free_vs_mumps_rel_diff"] <= 1e-9, (np_ranks, res)
        assert res["hypre_qs_free_rbm_orth"] <= 1e-12, (np_ranks, res)

        # Nanometer-scale (100 nm x 100 nm x 50 nm) free-body 6-RBM MpiHypreElasticAmgSolver
        assert res["nano_hypre_num_rbms"] == 6, (np_ranks, res)
        assert res["nano_torque_fredholm_rejected"] is True, (np_ranks, res)
        assert res["nano_hypre_rbm_orth"] <= 1e-12, (np_ranks, res)
        assert res["nano_hypre_vs_mumps_rel_diff"] <= 1e-9, (np_ranks, res)
        results[np_ranks] = res

    ref = results[1]
    for np_ranks in (2, 4):
        cur = results[np_ranks]
        assert cur["global_ndofs"] == ref["global_ndofs"], (np_ranks, cur["global_ndofs"], ref["global_ndofs"])
        for key in ("mumps_blr_u_l2_norm", "mumps_blr_elastic_energy_j", "mumps_blr_dyn_u_l2_norm", "hypre_dyn_u_l2_norm"):
            vr = float(ref[key])
            vc = float(cur[key])
            rel = abs(vc - vr) / max(1e-30, abs(vr))
            assert rel <= 1e-9, (np_ranks, key, vc, vr, rel)
        s_ref = np.asarray(ref["mumps_blr_probe_u"], dtype=float)
        s_cur = np.asarray(cur["mumps_blr_probe_u"], dtype=float)
        probe_rel = float(np.linalg.norm(s_cur - s_ref) / max(1e-30, np.linalg.norm(s_ref)))
        assert probe_rel <= 1e-9, (np_ranks, probe_rel)

    print(
        f"  PASS: N=1,2,4 global_ndofs={ref['global_ndofs']}, "
        f"MUMPS_BLR(res={results[4]['mumps_blr_rel_residual']:.2e}, "
        f"force_bal={results[4]['mumps_blr_force_balance_rel']:.2e}), "
        f"Inertia(exact={results[4]['inertia_n_neg']}/{results[4]['inertia_n_zero']}/{results[4]['inertia_n_pos']}, "
        f"blr_valid={results[4]['blr_indef_inertia_valid']}), "
        f"HypreAMG_vs_MUMPS(np=4,dyn={results[4]['hypre_dyn_vs_mumps_rel_diff']:.2e},"
        f"free_qs={results[4]['hypre_qs_free_vs_mumps_rel_diff']:.2e},"
        f"nano_6rbm={results[4]['nano_hypre_vs_mumps_rel_diff']:.2e})"
    )


def test_6_fail_closed_guards() -> None:
    print("[6/6] Verifying fail-closed guards (TangentPlaneImex, coupled FEM FrequencyResponse & Eigenmodes) remain strictly intact...")
    ir_imex = _build_fem_e2e_ir(name="t12_imex_fail", device="cpu", mechanical_solver="direct")
    ir_imex["problem_meta"].setdefault("runtime_metadata", {})["mechanical_policy"] = {
        "mechanical_scheme": "tangent_plane_imex",
    }
    rc, _, _, combined = run_problem_direct(ir_imex, until_s=1.0e-12, expect_ok=False)
    assert rc != 0 and ("tangent_plane_imex" in combined.lower() or "unsupported" in combined.lower()), combined

    # Coupled FEM CPU FrequencyResponse -> must remain fail-closed until Task 13
    fm.reset()
    s_fr = fm.study("t12_coupled_fr_cpu_fail")
    s_fr.engine("fem")
    s_fr.device("cpu", precision="double")
    s_fr.mode("strict")
    s_fr.objects.mesh.defaults(hmax=20e-9, order=1)
    body_fr = s_fr.geometry(fm.Box(20e-9, 20e-9, 20e-9), name="film", object_id="film-id")
    body_fr.Ms = 140e3
    body_fr.Aex = 3.7e-12
    body_fr.alpha = 2e-4
    body_fr.m = fm.texture.uniform(0.0, 0.0, 1.0)
    body_fr.elasticity = fm.Elasticity(symmetry="cubic", C11=269e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
    body_fr.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=3.48e5, B2=6.96e5)
    body_fr.mechanical_bc.clamped(faces=("z-",))
    s_fr.acoustic_drives.add_harmonic_traction(
        drive_id="harm-top",
        target=body_fr,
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
    ir_fr["geometry_assets"] = _make_tet4_box_asset(
        ir_fr["geometry"]["entries"][0]["name"], (20e-9, 20e-9, 20e-9), (1, 1, 1)
    )
    ir_fr["study"]["equilibrium_mechanics"] = {
        "u0_tensor_id": "absent",
        "eps0_tensor_id": "absent",
        "elastic_residual_norm": 1.0e-12,
    }
    rc_fr, _, _, comb_fr = run_problem_direct(ir_fr, until_s=1e-12, expect_ok=False)
    assert rc_fr != 0 and (
        "invalidequilibriummechanicalstate" in comb_fr.lower()
        or "u0_tensor_id" in comb_fr.lower()
        or "fem_coupled_spectral_pending_task13" in comb_fr.lower()
    ), comb_fr

    # Coupled FEM CPU Eigenmodes -> must remain fail-closed until Task 13
    fm.reset()
    s_eig = fm.study("t12_coupled_eigen_cpu_fail")
    s_eig.engine("fem")
    s_eig.device("cpu", precision="double")
    s_eig.mode("strict")
    s_eig.objects.mesh.defaults(hmax=20e-9, order=1)
    body_eig = s_eig.geometry(fm.Box(20e-9, 20e-9, 20e-9), name="film", object_id="film-id")
    body_eig.Ms = 140e3
    body_eig.Aex = 3.7e-12
    body_eig.alpha = 2e-4
    body_eig.m = fm.texture.uniform(0.0, 0.0, 1.0)
    body_eig.elasticity = fm.Elasticity(symmetry="cubic", C11=269e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
    body_eig.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=3.48e5, B2=6.96e5)
    body_eig.mechanical_bc.clamped(faces=("z-",))
    s_eig.exchange()
    s_eig.disable_demag()
    s_eig.b_ext(0.0, 0.0, 0.2)
    s_eig.stages.add_eigenmodes(count=4, include_demag=False, include_mechanics=True)
    ir_eig = s_eig.to_ir(stage_index=0, include_geometry_assets=False)
    ir_eig["geometry_assets"] = _make_tet4_box_asset(
        ir_eig["geometry"]["entries"][0]["name"], (20e-9, 20e-9, 20e-9), (1, 1, 1)
    )
    ir_eig["study"]["equilibrium_mechanics"] = {
        "u0_tensor_id": "absent",
        "eps0_tensor_id": "absent",
        "elastic_residual_norm": 1.0e-12,
    }
    rc_eig, _, _, comb_eig = run_problem_direct(ir_eig, until_s=1e-12, expect_ok=False)
    assert rc_eig != 0 and (
        "invalidequilibriummechanicalstate" in comb_eig.lower()
        or "u0_tensor_id" in comb_eig.lower()
        or "fem_coupled_spectral_pending_task13" in comb_eig.lower()
    ), comb_eig

    # Explicit HypreBoomerAMG ("iterative") under multi-rank MPI E2E -> must fail closed
    # instead of silently executing redundant MPI_COMM_SELF solves on every rank!
    ir_mpi_hypre = _build_fem_e2e_ir(
        name="t12_mpi_hypre_fail", device="cpu", mechanical_solver="iterative"
    )
    rc_mh, _, _, comb_mh = run_problem_direct(
        ir_mpi_hypre,
        until_s=1.0e-12,
        extra_env={"FULLMAG_MPI_BATCH": "1"},
        expect_ok=False,
        mpi_np=2,
    )
    assert rc_mh != 0 and "fem_mpi_hypre_e2e_requires_distributed_parmesh" in comb_mh.lower(), comb_mh

    print(
        "  PASS: TangentPlaneImex, MPI E2E HypreBoomerAMG, coupled FEM FrequencyResponse "
        "& coupled FEM Eigenmodes strictly fail-closed"
    )


def main() -> int:
    test_1_mkl_pardiso_contracts_ooc_rbms_maps_and_cudss_parity()
    test_2_mkl_frozen_pcg_and_inspector_executor_spmv()
    test_3_e2e_fem_cpu_direct_incore_and_ooc_vs_gpu_cudss()
    test_4_mpi_4rank_parmetis_ncon3_yig_ggg_airbox()
    test_5_mpi_mumps_blr_inertia_and_hypre_amg_parity()
    test_6_fail_closed_guards()
    print("\nALL TASK 12 FEM CPU HPC VALIDATION TESTS (6/6) PASSED.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
