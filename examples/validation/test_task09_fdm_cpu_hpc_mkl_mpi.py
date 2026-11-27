#!/usr/bin/env python3
"""Task 9 validation suite: Explicit ADR-0032 `fdm_cpu_native_hpc` Engine
(AVX-512 64x8x8 + OpenMP NUMA + Intel oneMKL PARDISO + OpenMPI (Px x Py x 1) column halo).

Dual-mode validation script:
  1. Direct execution (`python3 examples/validation/test_task09_fdm_cpu_hpc_mkl_mpi.py`):
     Runs the full single-node + MPI verification suite inside `backend-1`:
       - Group 1: Direct C ABI check, MKL PARDISO (`mtype=2` SPD In-Core `iparm[23]=1,iparm[24]=2`,
                  `mtype=13` complex general `iparm[23]=10`, `mtype=-2` symmetric indefinite,
                  forced NVMe OOC `iparm[59]=2` with `iparm[23]=0,iparm[24]=0` & 2-body 12 RBM /
                  clamped+free 6 RBM / roller 3 RBM), parity < 1e-12 vs `fdm_cpu_reference` AND
                  GPU `cuDSS`, live `/proc/self/maps` check (`libgomp.so` present, `libiomp5.so`
                  absent), provenance (`resolved_realization == "fdm_cpu_native_hpc"`,
                  `resolved_linear_solver in {"mkl_pardiso_incore", "mkl_pardiso_ooc"}`),
                  ADR-0032 default `device="cpu"` non-rewrite guard, and Audit P0.1 save-list
                  invariance.
       - Group 2: Deterministic OpenMP thread scaling (`OMP_NUM_THREADS=1` vs `OMP_NUM_THREADS=4`,
                  < 1e-15 agreement on `E_el`, `E_mel`, `E_kin_el`, `u`, `m`) and Verlet / IMEX-z
                  HPC kernel parity vs `fdm_cpu_reference` (< 1e-12).
       - Group 3: 4-rank OpenMPI column halo (`np=4`, 2x2x1, halo width `g=2`, simultaneous
                  8-neighbor non-blocking exchange overlapped with interior `[2g, n_loc - 2g)`)
                  on heterogeneous rotated-crystal interface with shear corners `eps_xy` and
                  localized `theta_c`: `np=4` vs `np=1` parity < 1e-13, exact global DOF count
                  and partitioning, matching residual norm, and matching total force balance.
  2. Batch MPI script execution via `just docker-dev-mpi-script 4 examples/validation/test_task09_fdm_cpu_hpc_mkl_mpi.py "$PWD" 3371`:
     Exports a 3D heterogeneous two-material rotated-crystal interface elastodynamics study
     (20x20x4 cells -> 10x10x4 per rank on 2x2x1, non-empty overlapped interior `[2g, n_loc-2g)`,
     shear corners `eps_xy`, localized `theta_c`) executed across all 4 MPI ranks on
     `fdm_cpu_native_hpc` with built-in 4-rank vs 1-rank parity enforcement (< 1e-13).
"""

from __future__ import annotations

import ctypes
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
        "fullmag-bin binary not found; run inside the managed Docker DEV backend container"
    )


def _find_fdm_library() -> str:
    for candidate in (
        "/opt/fullmag/package/lib/libfullmag_fdm.so",
        "/opt/fullmag/package/lib/libfullmag_fdm.so.0",
    ):
        if Path(candidate).is_file():
            return candidate
    raise RuntimeError("libfullmag_fdm.so not found in /opt/fullmag/package/lib")


def _rotation_z_crystal_axes(angle_deg: float) -> fm.CrystalOrientation:
    rad = math.radians(angle_deg)
    c = math.cos(rad)
    s = math.sin(rad)
    return fm.CrystalOrientation(
        matrix=(
            (c, -s, 0.0),
            (s, c, 0.0),
            (0.0, 0.0, 1.0),
        )
    )


def _build_mpi_heterogeneous_study() -> None:
    """Author a 20x20x4 heterogeneous rotated-crystal interface study for 4-rank (2x2x1) MPI."""
    fm.reset()
    s = fm.study("t9_mpi_column_halo_g2_heterogeneous")
    s.engine("fdm")
    s.device("cpu", precision="double")
    s.mode("strict")
    s.cell(10.0e-9, 10.0e-9, 10.0e-9)
    # 20 x 20 x 4 = 1600 cells split 2x2x1 -> 10x10x4 per rank so interior [2g, 10-2g) is non-empty for g=2!
    left_half = s.geometry(
        fm.Box(100.0e-9, 200.0e-9, 40.0e-9).translate((-50.0e-9, 0.0, 0.0)),
        name="fm_left_rot",
        object_id="fm-left-id",
    )
    right_half = s.geometry(
        fm.Box(100.0e-9, 200.0e-9, 40.0e-9).translate((50.0e-9, 0.0, 0.0)),
        name="fm_right_stiff",
        object_id="fm-right-id",
    )
    m0 = np.array([0.75, 0.55, 0.36742346], dtype=float)
    m0 /= np.linalg.norm(m0)

    # Strong stiffness contrast + 30 deg rotated crystal -> triggers localized theta_c < 1 and shear corners eps_xy!
    c_rot_a = fm.Elasticity(
        symmetry="cubic",
        C11=280.0e9,
        C12=110.0e9,
        C44=42.0e9,
        rho=5200.0,
        crystal_axes=_rotation_z_crystal_axes(30.0),
    )
    c_rot_b = fm.Elasticity(
        symmetry="cubic",
        C11=140.0e9,
        C12=65.0e9,
        C44=95.0e9,
        rho=8400.0,
        crystal_axes=_rotation_z_crystal_axes(-22.5),
    )
    for obj, el, b1, b2 in (
        (left_half, c_rot_a, 1.0e7, 7.5e6),
        (right_half, c_rot_b, -6.0e6, 5.0e6),
    ):
        obj.Ms = 1.4e5
        obj.Aex = 3.7e-12
        obj.alpha = 0.05
        obj.m = fm.texture.uniform(float(m0[0]), float(m0[1]), float(m0[2]))
        obj.elasticity = el
        obj.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic",
            B1=b1,
            B2=b2,
            include_rotation=False,
            anisotropy_reference="clamped",
        )
    left_half.mechanical_bc.clamped(faces=("z-",))
    right_half.mechanical_bc.clamped(faces=("z-",))
    s.exchange()
    s.disable_demag()
    s.b_ext(0.06, 0.03, 0.0)
    s.solver(integrator="rk4", fix_dt=1.0e-13)
    s.stages.add_run(
        3.0e-13,
        mechanics="elastodynamics",
        mechanical_scheme="verlet",
        mechanical_dt=1.0e-13,
    )


# When loaded by `fullmag-bin --headless` (e.g. via `just docker-dev-mpi-script 4 ...`),
# __name__ != "__main__", so author the distributed MPI validation study at module load!
if __name__ != "__main__":
    DEFAULT_UNTIL = 3.0e-13
    _build_mpi_heterogeneous_study()


def run_problem_direct(
    ir: dict[str, Any],
    *,
    until: float = 1.0e-12,
    extra_env: dict[str, str] | None = None,
    keep_dir: Path | None = None,
) -> tuple[int, dict[str, Any] | None, Path, str]:
    cli_bin = _find_cli_binary()
    if keep_dir is None:
        tmpdir = Path(tempfile.mkdtemp(prefix="fullmag_task09_"))
    else:
        tmpdir = keep_dir
        tmpdir.mkdir(parents=True, exist_ok=True)
    ir_path = tmpdir / "problem.json"
    out_dir = tmpdir / "out"
    ir_path.write_text(json.dumps(ir), encoding="utf-8")
    env = os.environ.copy()
    if extra_env:
        env.update(extra_env)
    proc = subprocess.run(
        [
            cli_bin,
            "run-problem-json-direct",
            str(ir_path),
            "--until",
            f"{until:.12e}",
            "--output-dir",
            str(out_dir),
        ],
        capture_output=True,
        text=True,
        env=env,
        check=False,
    )
    stdout = proc.stdout.strip()
    stderr = proc.stderr.strip()
    parsed: dict[str, Any] | None = None
    if proc.returncode == 0:
        idx = stdout.find("{")
        if idx >= 0:
            parsed = json.loads(stdout[idx:])
    combined = "\n".join(p for p in (stderr, stdout) if p)
    return proc.returncode, parsed, out_dir, combined


def expect_run_ok(
    label: str,
    ir: dict[str, Any],
    *,
    until: float = 1.0e-12,
    extra_env: dict[str, str] | None = None,
) -> tuple[dict[str, Any], Path]:
    rc, parsed, out_dir, combined = run_problem_direct(
        ir, until=until, extra_env=extra_env
    )
    if rc != 0 or parsed is None:
        raise AssertionError(f"[{label}] expected run SUCCESS, got exit={rc}:\n{combined}")
    return parsed, out_dir


def run_cpu_hpc_probe(
    case: str,
    *,
    mpi_np: int = 1,
    extra_env: dict[str, str] | None = None,
) -> dict[str, Any]:
    cli_bin = _find_cli_binary()
    env = os.environ.copy()
    if extra_env:
        env.update(extra_env)
    cmd = [cli_bin, "fdm-cpu-hpc-probe", "--case", case]
    if mpi_np > 1:
        cmd = ["mpirun", "--allow-run-as-root", "-np", str(mpi_np), *cmd]
    proc = subprocess.run(cmd, capture_output=True, text=True, env=env, check=False)
    stdout = proc.stdout.strip()
    stderr = proc.stderr.strip()
    if proc.returncode != 0:
        raise AssertionError(
            f"[cpu-hpc-probe:{case}, np={mpi_np}] failed with exit={proc.returncode}:\n{stderr}\n{stdout}"
        )
    idx = stdout.find("{")
    if idx < 0:
        raise AssertionError(
            f"[cpu-hpc-probe:{case}, np={mpi_np}] missing JSON output:\n{stdout}\n{stderr}"
        )
    return json.loads(stdout[idx:])


def load_metadata(out_dir: Path) -> dict[str, Any]:
    meta_path = out_dir / "metadata.json"
    if not meta_path.is_file():
        raise AssertionError(f"Expected metadata.json at {meta_path}")
    return json.loads(meta_path.read_text(encoding="utf-8"))


def load_latest_field(out_dir: Path, name: str) -> dict[str, Any]:
    field_dir = out_dir / "fields" / name
    if field_dir.is_dir():
        files = sorted(field_dir.glob("step_*.json"))
        if files:
            return json.loads(files[-1].read_text(encoding="utf-8"))
    if name == "m":
        m_final = out_dir / "m_final.json"
        if m_final.is_file():
            data = json.loads(m_final.read_text(encoding="utf-8"))
            if "component_count" not in data:
                data["component_count"] = 3
            return data
    raise AssertionError(f"Expected field directory {field_dir} to exist")


def field_array(snap: dict[str, Any]) -> np.ndarray:
    cc = int(snap["component_count"])
    arr = np.asarray(snap["values"], dtype=float)
    return arr.reshape(-1) if cc == 1 else arr.reshape(-1, cc)


def rel_l2_diff(a: np.ndarray, b: np.ndarray) -> float:
    num = float(np.linalg.norm(a - b))
    den = max(float(np.linalg.norm(b)), 1.0e-30)
    return num / den


def mat6_to_upper21(c: np.ndarray) -> list[float]:
    return [float(c[i, j]) for i in range(6) for j in range(i, 6)]


# ===========================================================================
# GROUP 0: Direct C ABI v1 Smoke (fails with ERR_UNSUPPORTED before Task 9!)
# ===========================================================================


def test_group0_c_abi_cpu_hpc_lifecycle() -> None:
    print("[Group 0] Direct C ABI v1 `fullmag_fdm_cpu_hpc_*_v1` lifecycle check...")
    lib = ctypes.CDLL(_find_fdm_library())

    class GridDesc(ctypes.Structure):
        _fields_ = [
            ("nx", ctypes.c_uint32),
            ("ny", ctypes.c_uint32),
            ("nz", ctypes.c_uint32),
            ("pad0", ctypes.c_uint32),
            ("dx", ctypes.c_double),
            ("dy", ctypes.c_double),
            ("dz", ctypes.c_double),
        ]

    class ElasticMatV1(ctypes.Structure):
        _fields_ = [
            ("density_kg_m3", ctypes.c_double),
            ("c_voigt_upper_pa", ctypes.c_double * 21),
            ("eta_voigt_upper_pas", ctypes.c_double * 21),
            ("rayleigh_gamma_inv_s", ctypes.c_double),
            ("b_mel_sym_pa", ctypes.c_double * 6),
            ("crystal_rot_row_major", ctypes.c_double * 9),
            ("symmetry_class", ctypes.c_uint32),
            ("reserved0", ctypes.c_uint32),
        ]

    class ElastoDescV1(ctypes.Structure):
        _fields_ = [
            ("abi_version", ctypes.c_uint32),
            ("struct_size", ctypes.c_uint32),
            ("mode", ctypes.c_int32),
            ("layout", ctypes.c_int32),
            ("linear_solver", ctypes.c_int32),
            ("pad_grid", ctypes.c_uint32),
            ("mech_grid", GridDesc),
            ("mag_subgrid_offset", ctypes.c_uint32 * 3),
            ("include_rotational_mel", ctypes.c_uint32),
            ("hht_alpha", ctypes.c_double),
            ("cfl_safety", ctypes.c_double),
            ("linear_tol", ctypes.c_double),
            ("adaptive_u_atol_m", ctypes.c_double),
            ("adaptive_u_rtol", ctypes.c_double),
            ("thermal_temperature_k", ctypes.c_double),
            ("thermal_rng_seed", ctypes.c_uint64),
            ("linear_max_iter", ctypes.c_uint32),
            ("material_count", ctypes.c_uint32),
            ("materials", ctypes.POINTER(ElasticMatV1)),
            ("domain_mask", ctypes.POINTER(ctypes.c_uint8)),
            ("material_id", ctypes.POINTER(ctypes.c_uint8)),
            ("cell_count", ctypes.c_uint64),
            ("boundary_conditions", ctypes.c_void_p),
            ("boundary_condition_count", ctypes.c_uint32),
            ("acoustic_drive_count", ctypes.c_uint32),
            ("acoustic_drives", ctypes.c_void_p),
        ]

    assert ctypes.sizeof(ElasticMatV1) == 480
    assert ctypes.sizeof(ElastoDescV1) == 200

    mat = ElasticMatV1()
    mat.density_kg_m3 = 5170.0
    c = np.zeros((6, 6), dtype=float)
    c[0, 0] = c[1, 1] = c[2, 2] = 269.0e9
    c[0, 1] = c[1, 0] = c[0, 2] = c[2, 0] = c[1, 2] = c[2, 1] = 107.7e9
    c[3, 3] = c[4, 4] = c[5, 5] = 76.4e9
    for idx, val in enumerate(mat6_to_upper21(c)):
        mat.c_voigt_upper_pa[idx] = val
    mat.b_mel_sym_pa[0] = -4.839e6
    mat.b_mel_sym_pa[1] = -3.438e6
    for idx, val in enumerate((1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0)):
        mat.crystal_rot_row_major[idx] = val

    n_cells = 8
    dmask = (ctypes.c_uint8 * n_cells)(*([1] * n_cells))
    mid = (ctypes.c_uint8 * n_cells)(*([1] * n_cells))

    desc = ElastoDescV1()
    desc.abi_version = 1
    desc.struct_size = ctypes.sizeof(ElastoDescV1)
    desc.mode = 2  # QUASISTATIC
    desc.layout = 1  # VIRIEUX_SPLIT_ANIS
    desc.linear_solver = 1  # DIRECT_CUDSS_MKL
    desc.mech_grid = GridDesc(2, 2, 2, 0, 10.0e-9, 10.0e-9, 10.0e-9)
    desc.cfl_safety = 0.85
    desc.linear_tol = 1.0e-13
    desc.linear_max_iter = 500
    desc.material_count = 1
    desc.materials = ctypes.pointer(mat)
    desc.domain_mask = dmask
    desc.material_id = mid
    desc.cell_count = n_cells

    create_fn = lib.fullmag_fdm_cpu_hpc_backend_create_v1
    create_fn.argtypes = [ctypes.POINTER(ElastoDescV1), ctypes.POINTER(ctypes.c_void_p)]
    create_fn.restype = ctypes.c_int

    solve_fn = lib.fullmag_fdm_cpu_hpc_solve_quasistatic_v1
    solve_fn.argtypes = [
        ctypes.c_void_p,
        ctypes.POINTER(ctypes.c_double),
        ctypes.POINTER(ctypes.c_double),
        ctypes.POINTER(ctypes.c_double),
    ]
    solve_fn.restype = ctypes.c_int

    destroy_fn = lib.fullmag_fdm_cpu_hpc_backend_destroy_v1
    destroy_fn.argtypes = [ctypes.c_void_p]
    destroy_fn.restype = None

    handle = ctypes.c_void_p()
    rc = create_fn(ctypes.byref(desc), ctypes.byref(handle))
    assert rc == 0 and handle.value, (
        f"fullmag_fdm_cpu_hpc_backend_create_v1 failed with rc={rc} (expected 0 / FULLMAG_FDM_OK)"
    )

    m_soa = (ctypes.c_double * (3 * n_cells))(*([1.0] * n_cells + [0.0] * (2 * n_cells)))
    u_soa = (ctypes.c_double * (3 * n_cells))()
    rel_res = ctypes.c_double(1.0)
    rc_s = solve_fn(handle, m_soa, u_soa, ctypes.byref(rel_res))
    destroy_fn(handle)
    assert rc_s == 0, f"fullmag_fdm_cpu_hpc_solve_quasistatic_v1 failed with rc={rc_s}"
    assert rel_res.value < 1.0e-12, f"C ABI quasistatic rel_residual={rel_res.value:.3e} >= 1e-12"
    print(f"  [PASS] Group 0: C ABI create/solve/destroy OK, rel_residual={rel_res.value:.3e}")


# ===========================================================================
# GROUP 1: MKL PARDISO (mtype=2, 13, -2, OOC), Parity vs Reference & cuDSS,
#          /proc/self/maps Hygiene, ADR-0032 Provenance & Audit P0.1
# ===========================================================================


def _build_free_cube_relax_ir(
    *,
    device: str,
    m0: tuple[float, float, float],
    mech_solver: str = "direct",
) -> dict[str, Any]:
    c11, c12, c44 = 269.0e9, 107.7e9, 76.4e9
    lam100, lam111 = 20.0e-6, 15.0e-6
    b1 = -1.5 * lam100 * (c11 - c12)
    b2 = -3.0 * lam111 * c44
    m_vec = np.asarray(m0, dtype=float)
    m_vec /= np.linalg.norm(m_vec)
    fm.reset()
    s = fm.study(f"t9_free_cube_{device}_{mech_solver}")
    s.engine("fdm")
    s.device(device, precision="double")
    s.mode("strict")
    s.cell(10.0e-9, 10.0e-9, 10.0e-9)
    cube = s.geometry(fm.Box(40.0e-9, 40.0e-9, 40.0e-9), name="cube", object_id="cube-id")
    cube.Ms = 140.0e3
    cube.Aex = 3.7e-12
    cube.alpha = 0.05
    cube.m = fm.texture.uniform(float(m_vec[0]), float(m_vec[1]), float(m_vec[2]))
    cube.elasticity = fm.Elasticity(symmetry="cubic", C11=c11, C12=c12, C44=c44, rho=5170.0)
    cube.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=b1, B2=b2, include_rotation=False, anisotropy_reference="clamped"
    )
    s.exchange()
    s.disable_demag()
    s.stages.add_relax(
        algorithm="projected_gradient_bb",
        mechanics="quasistatic",
        mechanical_solver=mech_solver,
        elastic_rtol=1.0e-13,
        max_steps=50,
    )
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    ir["study"]["sampling"]["outputs"] = [
        {"kind": "field", "name": "m", "every_seconds": 1.0e-12},
        {"kind": "field", "name": "u", "every_seconds": 1.0e-12},
        {"kind": "field", "name": "eps", "every_seconds": 1.0e-12},
    ]
    return ir


def _build_two_body_relax_ir(*, clamp_left: bool) -> dict[str, Any]:
    c11, c12, c44 = 269.0e9, 107.7e9, 76.4e9
    lam100, lam111 = 20.0e-6, 15.0e-6
    b1 = -1.5 * lam100 * (c11 - c12)
    b2 = -3.0 * lam111 * c44
    fm.reset()
    s = fm.study(f"t9_two_body_{'clamped_free' if clamp_left else 'free_free'}")
    s.engine("fdm")
    s.device("cpu", precision="double")
    s.mode("strict")
    s.cell(10.0e-9, 10.0e-9, 10.0e-9)
    left = s.geometry(
        fm.Box(30.0e-9, 30.0e-9, 30.0e-9).translate((-25.0e-9, 0.0, 0.0)),
        name="body_left",
        object_id="body-left-id",
    )
    right = s.geometry(
        fm.Box(30.0e-9, 30.0e-9, 30.0e-9).translate((25.0e-9, 0.0, 0.0)),
        name="body_right",
        object_id="body-right-id",
    )
    for body, m0 in ((left, (1.0, 0.0, 0.0)), (right, (0.0, 1.0, 0.0))):
        body.Ms = 140.0e3
        body.Aex = 3.7e-12
        body.alpha = 0.05
        body.m = fm.texture.uniform(*m0)
        body.elasticity = fm.Elasticity(symmetry="cubic", C11=c11, C12=c12, C44=c44, rho=5170.0)
        body.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=b1, B2=b2, include_rotation=False, anisotropy_reference="clamped"
        )
    if clamp_left:
        left.mechanical_bc.clamped(faces=("z-",))
    s.exchange()
    s.disable_demag()
    s.solver(fix_dt=1.0e-13)
    s.stages.add_run(
        1.0e-13,
        mechanics="quasistatic",
        mechanical_solver="direct",
        elastic_rtol=1.0e-13,
    )
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    ir["study"]["sampling"]["outputs"] = [
        {"kind": "field", "name": "u", "every_seconds": 1.0e-13},
        {"kind": "field", "name": "eps", "every_seconds": 1.0e-13},
    ]
    return ir


def test_group1_mkl_pardiso_parity_maps_provenance_p01() -> None:
    print("[Group 1] MKL PARDISO (mtype=2/13/-2/OOC), Ref & cuDSS parity, /proc/self/maps, P0.1...")

    # 1A: Kernel-level MKL PARDISO matrix-type & /proc/self/maps probes
    p_spd = run_cpu_hpc_probe("mkl_mtype2_spd")
    assert p_spd["mtype"] == 2
    assert p_spd["csr_format"] == "upper_triangle_csr_with_diagonal"
    assert p_spd["iparm_1"] == 3
    assert p_spd["iparm_10"] == 0 and p_spd["iparm_12"] == 0
    assert p_spd["iparm_23"] == 1 and p_spd["iparm_24"] == 2
    assert p_spd["iparm_34"] == 1 and p_spd["iparm_59"] == 0
    assert p_spd["resolved_linear_solver"] == "mkl_pardiso_incore"
    assert float(p_spd["rel_error"]) < 1.0e-12, f"mtype=2 rel_error={p_spd['rel_error']}"
    assert p_spd["maps_has_libgomp"] is True, f"libgomp.so missing in /proc/self/maps: {p_spd}"
    assert p_spd["maps_has_libiomp5"] is False, f"libiomp5.so MUST NOT be loaded: {p_spd}"

    p_cplx = run_cpu_hpc_probe("mkl_mtype13_complex")
    assert p_cplx["mtype"] == 13
    assert p_cplx["csr_format"] == "full_csr_with_diagonal"
    assert p_cplx["iparm_23"] == 10 and p_cplx["iparm_34"] == 1 and p_cplx["iparm_59"] == 0
    assert float(p_cplx["rel_error"]) < 1.0e-12, f"mtype=13 rel_error={p_cplx['rel_error']}"
    assert p_cplx["maps_has_libgomp"] is True and p_cplx["maps_has_libiomp5"] is False

    p_indef = run_cpu_hpc_probe("mkl_mtype_neg2_indef")
    assert p_indef["mtype"] == -2
    assert p_indef["csr_format"] == "upper_triangle_csr_with_diagonal"
    assert p_indef["iparm_23"] == 0 and p_indef["iparm_10"] == 1 and p_indef["iparm_12"] == 1
    assert float(p_indef["rel_error"]) < 1.0e-12, f"mtype=-2 rel_error={p_indef['rel_error']}"
    assert p_indef["maps_has_libgomp"] is True and p_indef["maps_has_libiomp5"] is False

    p_ooc = run_cpu_hpc_probe("mkl_ooc_two_body_rbm")
    assert p_ooc["iparm_59"] == 2
    assert p_ooc["iparm_23"] == 0 and p_ooc["iparm_24"] == 0
    assert p_ooc["resolved_linear_solver"] == "mkl_pardiso_ooc"
    assert p_ooc["free_free_rbm_modes"] == 12, f"Expected 12 RBMs for 2 free bodies: {p_ooc}"
    assert p_ooc["clamped_free_rbm_modes"] == 6, f"Expected 6 RBMs for clamped+free: {p_ooc}"
    assert p_ooc["roller_rbm_modes"] == 3, f"Expected 3 RBMs for roller z-: {p_ooc}"
    assert float(p_ooc["free_free_incore_vs_ooc_diff"]) < 1.0e-12, f"OOC vs In-Core mismatch: {p_ooc}"
    assert float(p_ooc["clamped_free_incore_vs_ooc_diff"]) < 1.0e-12, f"Clamped+free OOC mismatch: {p_ooc}"
    assert float(p_ooc["roller_incore_vs_ooc_diff"]) < 1.0e-12, f"Roller OOC mismatch: {p_ooc}"
    assert p_ooc["maps_has_libgomp"] is True and p_ooc["maps_has_libiomp5"] is False

    # 1B: E2E Free magnetostrictive cube ([100] & [111]) — fdm_cpu_native_hpc (In-Core & OOC)
    #     vs fdm_cpu_reference AND GPU cuDSS (< 1e-12) + ADR-0032 provenance check!
    hpc_env = {"FULLMAG_FDM_EXECUTION": "fdm_cpu_native_hpc"}
    ooc_env = {"FULLMAG_FDM_EXECUTION": "fdm_cpu_native_hpc", "FULLMAG_FDM_CPU_HPC_MKL_OOC": "2"}

    for tag, m_dir in (("100", (1.0, 0.0, 0.0)), ("111", (1.0, 1.0, 1.0))):
        ir_cpu = _build_free_cube_relax_ir(device="cpu", m0=m_dir, mech_solver="direct")
        ir_gpu = _build_free_cube_relax_ir(device="gpu", m0=m_dir, mech_solver="direct")

        _, out_ref = expect_run_ok(f"cube_{tag}_ref", ir_cpu)
        _, out_hpc = expect_run_ok(f"cube_{tag}_hpc", ir_cpu, extra_env=hpc_env)
        _, out_ooc = expect_run_ok(f"cube_{tag}_ooc", ir_cpu, extra_env=ooc_env)
        _, out_gpu = expect_run_ok(f"cube_{tag}_gpu", ir_gpu)

        # ADR-0032 non-rewrite check: default device="cpu" MUST stay fdm_cpu_reference!
        meta_ref = load_metadata(out_ref)
        assert meta_ref["execution_provenance"]["execution_engine"] in (
            "cpu_reference",
            "fdm_cpu_reference",
        ), f"ADR-0032 violation: default cpu rewrote engine to {meta_ref['execution_provenance']['execution_engine']}"

        # Explicit fdm_cpu_native_hpc provenance check
        meta_hpc = load_metadata(out_hpc)
        prov_hpc = meta_hpc["execution_provenance"]
        assert prov_hpc["execution_engine"] == "fdm_cpu_native_hpc", prov_hpc
        assert prov_hpc["resolved_realization"] == "fdm_cpu_native_hpc", prov_hpc
        assert prov_hpc["resolved_linear_solver"] == "mkl_pardiso_incore", prov_hpc

        meta_ooc = load_metadata(out_ooc)
        prov_ooc = meta_ooc["execution_provenance"]
        assert prov_ooc["resolved_realization"] == "fdm_cpu_native_hpc", prov_ooc
        assert prov_ooc["resolved_linear_solver"] == "mkl_pardiso_ooc", prov_ooc

        eps_ref = field_array(load_latest_field(out_ref, "eps"))
        eps_hpc = field_array(load_latest_field(out_hpc, "eps"))
        eps_ooc = field_array(load_latest_field(out_ooc, "eps"))
        eps_gpu = field_array(load_latest_field(out_gpu, "eps"))

        d_ref = rel_l2_diff(eps_hpc, eps_ref)
        d_gpu = rel_l2_diff(eps_hpc, eps_gpu)
        d_ooc = rel_l2_diff(eps_ooc, eps_ref)
        assert d_ref < 1.0e-12, f"cube [{tag}] HPC vs CPU ref eps diff={d_ref:.3e} >= 1e-12"
        assert d_gpu < 1.0e-12, f"cube [{tag}] HPC vs GPU cuDSS eps diff={d_gpu:.3e} >= 1e-12"
        assert d_ooc < 1.0e-12, f"cube [{tag}] HPC OOC vs CPU ref eps diff={d_ooc:.3e} >= 1e-12"

    # 1C: E2E Two-body multi-component RBM (12 RBMs free+free, 6 RBMs clamped+free)
    for clamp_left, lbl in ((False, "free_free_12rbm"), (True, "clamped_free_6rbm")):
        ir_2b = _build_two_body_relax_ir(clamp_left=clamp_left)
        _, out_ref = expect_run_ok(f"2b_{lbl}_ref", ir_2b, until=1.0e-13)
        _, out_hpc = expect_run_ok(f"2b_{lbl}_hpc", ir_2b, until=1.0e-13, extra_env=hpc_env)
        _, out_ooc = expect_run_ok(f"2b_{lbl}_ooc", ir_2b, until=1.0e-13, extra_env=ooc_env)

        eps_ref = field_array(load_latest_field(out_ref, "eps"))
        eps_hpc = field_array(load_latest_field(out_hpc, "eps"))
        eps_ooc = field_array(load_latest_field(out_ooc, "eps"))
        assert rel_l2_diff(eps_hpc, eps_ref) < 1.0e-12
        assert rel_l2_diff(eps_ooc, eps_ref) < 1.0e-12
        assert load_metadata(out_ooc)["execution_provenance"]["resolved_linear_solver"] == "mkl_pardiso_ooc"

    # 1D: Audit P0.1 save-list invariance & momentum balance on fdm_cpu_native_hpc
    def _run_p01_hpc(fields: list[str], tag: str) -> tuple[dict[str, Any], Path]:
        fm.reset()
        si = fm.study(f"t9_p01_hpc_{tag}")
        si.engine("fdm")
        si.device("cpu", precision="double")
        si.mode("strict")
        si.cell(1.0e-8, 1.0e-8, 1.0e-8)
        bi = si.geometry(fm.Box(4.0e-8, 4.0e-8, 4.0e-8), name="film", object_id="film-id")
        bi.Ms = 1.4e5
        bi.Aex = 3.7e-12
        bi.alpha = 0.01
        bi.m = fm.texture.uniform(0.0, 0.0, 1.0)
        bi.elasticity = fm.Elasticity(symmetry="isotropic", E=200.0e9, nu=0.3, rho=5000.0)
        bi.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=1.0e5, B2=1.0e5, include_rotation=False, anisotropy_reference="clamped"
        )
        bi.mechanical_bc.prescribed_traction(faces=("z+",), t=(0.0, 0.0, 1.0e6))
        si.exchange()
        si.disable_demag()
        si.solver(fix_dt=1.0e-13)
        si.stages.add_run(
            2.0e-13,
            mechanics="elastodynamics",
            mechanical_scheme="verlet",
            mechanical_dt=1.0e-13,
        )
        ir_i = si.to_ir(stage_index=0, include_geometry_assets=False)
        ir_i["study"]["sampling"]["outputs"] = [
            {"kind": "field", "name": q, "every_seconds": 1.0e-13} for q in fields
        ]
        return expect_run_ok(f"p01_hpc_{tag}", ir_i, until=2.0e-13, extra_env=hpc_env)

    sum_m, out_m = _run_p01_hpc(["m"], "m_only")
    sum_all, out_all = _run_p01_hpc(["m", "u", "u_dot", "eps", "sigma"], "m_u_eps")
    sum_none, _ = _run_p01_hpc([], "empty")

    for key in ("final_total_energy", "final_e_el", "final_e_mel", "final_e_kin_el"):
        v_m, v_all, v_none = float(sum_m[key]), float(sum_all[key]), float(sum_none[key])
        assert v_m == v_all == v_none, (
            f"P0.1 HPC save-list invariance violated for {key}: m={v_m:.17e}, all={v_all:.17e}, empty={v_none:.17e}"
        )
    assert np.array_equal(
        field_array(load_latest_field(out_m, "m")),
        field_array(load_latest_field(out_all, "m")),
    ), "P0.1 HPC m field not bitwise identical across save lists"
    u_cm = float(np.mean(field_array(load_latest_field(out_all, "u"))[:, 2]))
    v_cm = float(np.mean(field_array(load_latest_field(out_all, "u_dot"))[:, 2]))
    assert math.isclose(v_cm, 1.0e-3, rel_tol=1.0e-2), f"P0.1 HPC vz_cm={v_cm:.6e}"
    assert math.isclose(u_cm, 1.0e-16, rel_tol=5.0e-2), f"P0.1 HPC uz_cm={u_cm:.6e}"

    print(
        f"  [PASS] Group 1: MKL mtype=2 err={p_spd['rel_error']:.2e}, mtype=13 err={p_cplx['rel_error']:.2e}, "
        f"OOC 12-RBM diff={p_ooc['free_free_incore_vs_ooc_diff']:.2e}, "
        f"maps(libgomp={p_spd['maps_has_libgomp']}, libiomp5={p_spd['maps_has_libiomp5']}), "
        f"P0.1 vz={v_cm:.4e}, uz={u_cm:.4e}"
    )


# ===========================================================================
# GROUP 2: Deterministic OpenMP Thread Scaling (OMP 1 vs 4 < 1e-15) &
#          Verlet / IMEX-z Parity vs fdm_cpu_reference (< 1e-12)
# ===========================================================================


def _build_verlet_omp_ir() -> dict[str, Any]:
    fm.reset()
    s = fm.study("t9_verlet_omp")
    s.engine("fdm")
    s.device("cpu", precision="double")
    s.mode("strict")
    s.cell(10.0e-9, 10.0e-9, 10.0e-9)
    cube = s.geometry(fm.Box(80.0e-9, 60.0e-9, 40.0e-9), name="cube", object_id="cube-id")
    cube.Ms = 8.0e5
    cube.Aex = 1.3e-11
    cube.alpha = 0.05
    m0 = np.array([0.8, 0.5, 0.3], dtype=float)
    m0 /= np.linalg.norm(m0)
    cube.m = fm.texture.uniform(float(m0[0]), float(m0[1]), float(m0[2]))
    cube.elasticity = fm.Elasticity(
        symmetry="cubic",
        C11=240.0e9,
        C12=100.0e9,
        C44=70.0e9,
        rho=8000.0,
        crystal_axes=_rotation_z_crystal_axes(25.0),
    )
    cube.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=1.2e7, B2=0.8e7, include_rotation=False, anisotropy_reference="clamped"
    )
    cube.mechanical_bc.clamped(faces=("z-",))
    s.exchange()
    s.disable_demag()
    s.b_ext(0.08, 0.02, 0.0)
    s.solver(integrator="rk4", fix_dt=2.0e-13)
    s.stages.add_run(1.0e-12, mechanics="elastodynamics", mechanical_scheme="verlet")
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    ir["study"]["sampling"]["outputs"] = [
        {"kind": "field", "name": "m", "every_seconds": 1.0e-12},
        {"kind": "field", "name": "u", "every_seconds": 1.0e-12},
    ]
    return ir


def _build_imex_z_omp_ir() -> dict[str, Any]:
    # 25:1 thin-film aspect ratio (25 nm x 25 nm x 1 nm) with stiff Kelvin-Voigt viscosity:
    # fix_dt = 1.0e-13 s exceeds explicit vertical viscous CFL (~5.1e-14 s) while staying
    # strictly within explicit RK4 LLG exchange stability (~1.5e-13 s).
    eta_yig = np.zeros((6, 6), dtype=float)
    eta_yig[0, 0] = eta_yig[1, 1] = eta_yig[2, 2] = 0.05
    eta_yig[3, 3] = eta_yig[4, 4] = eta_yig[5, 5] = 0.025
    eta_yig[0, 1] = eta_yig[1, 0] = 0.02

    fm.reset()
    s = fm.study("t9_imex_z_omp")
    s.engine("fdm")
    s.device("cpu", precision="double")
    s.mode("strict")
    s.cell(25.0e-9, 25.0e-9, 1.0e-9)
    film = s.geometry(fm.Box(200.0e-9, 100.0e-9, 4.0e-9), name="film", object_id="film-id")
    film.Ms = 140.0e3
    film.Aex = 3.7e-12
    film.alpha = 0.01
    m0 = np.array([math.cos(0.3), math.sin(0.3), 0.1], dtype=float)
    m0 /= np.linalg.norm(m0)
    film.m = fm.texture.uniform(float(m0[0]), float(m0[1]), float(m0[2]))
    film.elasticity = fm.Elasticity(
        symmetry="cubic",
        C11=269.0e9,
        C12=107.7e9,
        C44=76.4e9,
        rho=5170.0,
        damping=fm.KelvinVoigtDamping(viscosity_voigt_pa_s=mat6_to_upper21(eta_yig)),
    )
    film.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=3.48e5, B2=6.96e5, include_rotation=False, anisotropy_reference="clamped"
    )
    film.mechanical_bc.clamped(faces=("z-",))
    s.exchange()
    s.disable_demag()
    s.b_ext(0.05, 0.0, 0.0)
    s.solver(integrator="rk4", fix_dt=1.0e-13)
    s.stages.add_run(5.0e-13, mechanics="elastodynamics", mechanical_scheme="imex_z")
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    ir["study"]["sampling"]["outputs"] = [
        {"kind": "field", "name": "m", "every_seconds": 5.0e-13},
        {"kind": "field", "name": "u", "every_seconds": 5.0e-13},
    ]
    return ir


def test_group2_omp_determinism_and_verlet_imex_parity() -> None:
    print("[Group 2] OpenMP OMP_NUM_THREADS=1 vs 4 (< 1e-15) & Verlet/IMEX-z parity (< 1e-12)...")
    env_t1 = {"FULLMAG_FDM_EXECUTION": "fdm_cpu_native_hpc", "OMP_NUM_THREADS": "1"}
    env_t4 = {"FULLMAG_FDM_EXECUTION": "fdm_cpu_native_hpc", "OMP_NUM_THREADS": "4"}

    for label, ir, until_s in (
        ("verlet", _build_verlet_omp_ir(), 1.0e-12),
        ("imex_z", _build_imex_z_omp_ir(), 5.0e-13),
    ):
        sum_ref, out_ref = expect_run_ok(f"{label}_ref", ir, until=until_s)
        sum_t1, out_t1 = expect_run_ok(f"{label}_hpc_t1", ir, until=until_s, extra_env=env_t1)
        sum_t4, out_t4 = expect_run_ok(f"{label}_hpc_t4", ir, until=until_s, extra_env=env_t4)

        for key in ("final_e_el", "final_e_mel", "final_e_kin_el", "final_total_energy"):
            v1, v4 = float(sum_t1[key]), float(sum_t4[key])
            rel = abs(v1 - v4) / max(abs(v1), 1.0e-30)
            assert rel < 1.0e-15, (
                f"[{label}] OMP 1 vs 4 determinism violated for {key}: "
                f"t1={v1:.17e}, t4={v4:.17e}, rel={rel:.3e}"
            )

        u_ref = field_array(load_latest_field(out_ref, "u"))
        u_t1 = field_array(load_latest_field(out_t1, "u"))
        u_t4 = field_array(load_latest_field(out_t4, "u"))
        m_ref = field_array(load_latest_field(out_ref, "m"))
        m_t1 = field_array(load_latest_field(out_t1, "m"))
        m_t4 = field_array(load_latest_field(out_t4, "m"))

        u_omp_diff = rel_l2_diff(u_t1, u_t4)
        m_omp_diff = rel_l2_diff(m_t1, m_t4)
        assert u_omp_diff < 1.0e-15, f"[{label}] OMP 1 vs 4 u diff={u_omp_diff:.3e} >= 1e-15"
        assert m_omp_diff < 1.0e-15, f"[{label}] OMP 1 vs 4 m diff={m_omp_diff:.3e} >= 1e-15"

        u_ref_diff = rel_l2_diff(u_t4, u_ref)
        m_ref_diff = rel_l2_diff(m_t4, m_ref)
        assert u_ref_diff < 1.0e-12, f"[{label}] HPC vs CPU ref u diff={u_ref_diff:.3e} >= 1e-12"
        assert m_ref_diff < 1.0e-12, f"[{label}] HPC vs CPU ref m diff={m_ref_diff:.3e} >= 1e-12"

        print(
            f"  [PASS] Group 2 ({label}): OMP(1 vs 4) u={u_omp_diff:.2e}, m={m_omp_diff:.2e}; "
            f"HPC vs ref u={u_ref_diff:.2e}, m={m_ref_diff:.2e}"
        )


# ===========================================================================
# GROUP 3: 4-Rank OpenMPI Column Halo (2x2x1, g=2) vs 1-Rank Parity (< 1e-13)
# ===========================================================================


def test_group3_mpi_4rank_column_halo_parity() -> None:
    print("[Group 3] 4-rank OpenMPI (2x2x1) column halo g=2 vs 1-rank parity (< 1e-13)...")
    probe = run_cpu_hpc_probe("mpi_column_halo_g2", mpi_np=4)
    assert int(probe["mpi_ranks"]) == 4, f"Expected 4 MPI ranks: {probe}"
    assert probe["mpi_grid"] == [2, 2, 1], f"Expected 2x2x1 column grid: {probe}"
    assert int(probe["halo_width"]) == 2, f"Expected halo width g=2: {probe}"
    assert int(probe["min_interior_cells_per_rank"]) > 0, (
        f"Expected non-empty overlapped interior [2g, n_loc - 2g) on all ranks: {probe}"
    )
    assert float(probe["min_theta_c_interface"]) < 1.0, (
        f"Expected active localized interface stabilizer theta_c < 1: {probe}"
    )
    assert int(probe["sum_owned_dofs"]) == int(probe["global_n_dof"]), (
        f"DOF partitioning mismatch: {probe}"
    )
    assert int(probe["sum_owned_cells"]) == int(probe["global_active_cells"]), (
        f"Cell partitioning mismatch: {probe}"
    )
    assert float(probe["rel_u_diff"]) < 1.0e-13, f"np=4 vs np=1 u diff >= 1e-13: {probe}"
    assert float(probe["rel_v_diff"]) < 1.0e-13, f"np=4 vs np=1 v diff >= 1e-13: {probe}"
    assert float(probe["rel_e_el_diff"]) < 1.0e-13, f"np=4 vs np=1 E_el diff >= 1e-13: {probe}"
    assert float(probe["rel_e_kin_diff"]) < 1.0e-13, f"np=4 vs np=1 E_kin diff >= 1e-13: {probe}"
    assert float(probe["rel_residual_diff"]) < 1.0e-13, f"np=4 vs np=1 residual diff >= 1e-13: {probe}"
    assert float(probe["rel_force_balance_diff"]) < 1.0e-13, (
        f"np=4 vs np=1 force balance diff >= 1e-13: {probe}"
    )
    print(
        f"  [PASS] Group 3: MPI {probe['mpi_grid']} g={probe['halo_width']} "
        f"(DOFs={probe['sum_owned_dofs']}/{probe['global_n_dof']}, "
        f"min_theta_c={probe['min_theta_c_interface']:.4f}), "
        f"u_diff={probe['rel_u_diff']:.2e}, v_diff={probe['rel_v_diff']:.2e}, "
        f"E_el_diff={probe['rel_e_el_diff']:.2e}, force_diff={probe['rel_force_balance_diff']:.2e}"
    )


def main() -> None:
    test_group0_c_abi_cpu_hpc_lifecycle()
    test_group1_mkl_pardiso_parity_maps_provenance_p01()
    test_group2_omp_determinism_and_verlet_imex_parity()
    test_group3_mpi_4rank_column_halo_parity()
    print("\nALL TASK 9 FDM CPU NATIVE HPC (AVX-512 / MKL PARDISO / OpenMP / OpenMPI) CHECKS PASSED!")


if __name__ == "__main__":
    main()
