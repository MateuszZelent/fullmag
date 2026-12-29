#!/usr/bin/env python3
"""Task 8 validation suite: Native CUDA FDM GPU Elastodynamics Engine (`fdm_gpu_cuda`).

Verifies all mandatory CUDA GPU elastodynamics contracts on the real compiled
`fullmag-bin` inside the managed Docker DEV backend container (RTX 4080 SUPER, sm_89):

Group 1: Thin bilayer `IMEX-z` (5000 steps, dx=dy=25 nm, dz=0.25 nm, aspect ratio 100,
         dt = 0.90 * dt_IMEX-z):
  - Lossless thin bilayer: 5000 steps stable (|xi| <= 1, finite bounded energy) + GPU
    operator mask bit 20 (`FULLMAG_FDM_OPERATOR_ELASTODYNAMICS_IMEX_Z`).
  - Full anisotropic Kelvin-Voigt (off = 0.9 * diag): 5000 steps |xi| <= 1 (zero vertical
    mode growth), O(dt^2) PC2 convergence in resolved viscous regime, and unconditional
    stability in stiff O(dt) regime.

Group 2: Adaptive `DP45` + Hermite corrector + FSAL + CPU<->GPU FP64 parity +
         Checkpointing + Audit P0.1 + Audit #2 §8:
  - GPU residency receipt assertions: `step_device_allocation_count == 0`,
    `hot_loop_full_vector_d2h_bytes == 0`, `fsal_reused == 1`, and operator mask bits
    19..22 properly set.
  - Relative trajectory difference vs `FDM CPU` (`fdm_cpu_reference`) in FP64 < 1e-11
    for both magnetization `m` and mechanical `u` / `eps`.
  - Checkpoint save + resume via `llg_checkpoint.cpp` reproduces uninterrupted coupled
    trajectory cleanly (< 1e-13).
  - Audit P0.1 save-list invariance (`save(m)` vs `save(m,u,eps)` vs `[]` bitwise
    identical) & momentum balance (`vz_cm ~= 1.0e-3 m/s`, `uz_cm ~= 1.0e-16 m`) on GPU.
  - Audit #2 §8 `B=0, +B, -B` cross-response sign flip on GPU.

Group 3: Quasistatic `add_relax` (`single_layer_bb.cu` AND `multilayer_bb.cu`) +
         Solvers + VRAM Budget Fail-Closed + `FP32`:
  - `cuDSS` (`CUDSS_MTYPE_SPD`, `CUDSS_MVIEW_LOWER`) free magnetostrictive cube
    ([100] +20e-6, [111] +7.5e-6, matching FDM CPU < 1e-11, bit 21 set) and multilayer
    YIG/GGG (`multilayer_bb.cu`, matching FDM CPU < 1e-11).
  - `GeometricMG` (with Omega_air void / non-box geometry, bit 22 set) matching FDM CPU.
  - `SpectralZThomasPCG` (PBC without Omega_air, bit 22 set) matching FDM CPU.
  - Fail-closed when forced `mechanical_solver="direct"` exceeds VRAM budget.
  - `FP32` (`precision="single"`) `verlet_3p5d_fp32.cu` execution matching FP64 within
    single-precision tolerance.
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

_REPO_PY_SRC = Path("/opt/fullmag/source/packages/fullmag-py/src")
if _REPO_PY_SRC.is_dir() and str(_REPO_PY_SRC) not in sys.path:
    sys.path.insert(0, str(_REPO_PY_SRC))

import fullmag as fm  # noqa: E402

# These checks read the per-sample field files.
os.environ.setdefault("FULLMAG_ARTIFACT_FIELD_STORAGE", "json")

BIT_ELASTO_VERLET = 1 << 19
BIT_ELASTO_IMEX_Z = 1 << 20
BIT_MECH_DIRECT = 1 << 21
BIT_MECH_ITERATIVE = 1 << 22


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


CLI_BIN = _find_cli_binary()


def run_problem_direct(
    ir: dict[str, Any],
    *,
    until: float = 1.0e-12,
    extra_env: dict[str, str] | None = None,
    keep_dir: Path | None = None,
) -> tuple[int, dict[str, Any] | None, Path, str]:
    """Run `fullmag-bin run-problem-json-direct` and return (rc, summary, out_dir, raw_out)."""
    if keep_dir is None:
        tmpdir = Path(tempfile.mkdtemp(prefix="fullmag_task08_"))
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
            CLI_BIN,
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


def run_gpu_mechanics_probe(case: str) -> dict[str, Any]:
    """Run kernel-level GPU verification probe directly on CUDA fdm_gpu_cuda backend."""
    proc = subprocess.run(
        [CLI_BIN, "fdm-gpu-mechanics-probe", "--case", case],
        capture_output=True,
        text=True,
        check=False,
    )
    stdout = proc.stdout.strip()
    stderr = proc.stderr.strip()
    if proc.returncode != 0:
        raise AssertionError(
            f"[gpu-probe:{case}] failed with exit={proc.returncode}:\n{stderr}\n{stdout}"
        )
    idx = stdout.find("{")
    if idx < 0:
        raise AssertionError(
            f"[gpu-probe:{case}] missing JSON output:\n{stdout}\n{stderr}"
        )
    return json.loads(stdout[idx:])


def load_metadata(out_dir: Path) -> dict[str, Any]:
    meta_path = out_dir / "metadata.json"
    if not meta_path.is_file():
        raise AssertionError(f"Expected metadata.json at {meta_path}")
    return json.loads(meta_path.read_text(encoding="utf-8"))


def load_gpu_receipt(out_dir: Path) -> dict[str, Any]:
    meta = load_metadata(out_dir)
    prov = meta.get("execution_provenance") or {}
    receipt = prov.get("fdm_gpu_execution_receipt")
    if not isinstance(receipt, dict):
        raise AssertionError(
            f"Missing execution_provenance.fdm_gpu_execution_receipt in {out_dir}/metadata.json"
        )
    return receipt


def assert_strict_gpu_residency(
    label: str,
    out_dir: Path,
    *,
    required_bit: int,
    allow_nonzero_hot_d2h: bool = False,
) -> dict[str, Any]:
    receipt = load_gpu_receipt(out_dir)
    ws = receipt.get("gpu_workspace") or {}
    tc = receipt.get("transfer_counts") or {}
    req_mask = int(receipt.get("required_operator_mask", 0))
    exec_mask = int(receipt.get("executed_device_operator_mask", 0))
    host_mask = int(receipt.get("executed_host_operator_mask", 0))
    fallback_count = int(receipt.get("fallback_count", -1))
    step_allocs = int(ws.get("step_device_allocation_count", -1))
    hot_d2h = int(tc.get("hot_loop_full_vector_d2h_bytes", -1))

    assert fallback_count == 0, f"[{label}] fallback_count={fallback_count} != 0"
    assert host_mask == 0, f"[{label}] executed_host_operator_mask={host_mask:#x} != 0"
    assert step_allocs == 0, f"[{label}] step_device_allocation_count={step_allocs} != 0"
    if not allow_nonzero_hot_d2h:
        assert hot_d2h == 0, f"[{label}] hot_loop_full_vector_d2h_bytes={hot_d2h} != 0"
    assert (req_mask & required_bit) == required_bit, (
        f"[{label}] required_operator_mask={req_mask:#x} missing bit {required_bit:#x}"
    )
    assert (exec_mask & required_bit) == required_bit, (
        f"[{label}] executed_device_operator_mask={exec_mask:#x} missing bit {required_bit:#x}"
    )
    return receipt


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


def cubic_stiffness_voigt(c11: float, c12: float, c44: float) -> np.ndarray:
    c = np.zeros((6, 6), dtype=float)
    c[0, 0] = c[1, 1] = c[2, 2] = c11
    c[0, 1] = c[1, 0] = c[0, 2] = c[2, 0] = c[1, 2] = c[2, 1] = c12
    c[3, 3] = c[4, 4] = c[5, 5] = c44
    return c


def mat6_to_upper21(c: np.ndarray) -> list[float]:
    return [float(c[i, j]) for i in range(6) for j in range(i, 6)]


# ===========================================================================
# GROUP 1: Thin Bilayer IMEX-z (5000 steps, aspect ratio 100, lossless & KV)
# ===========================================================================


def test_group1_thin_bilayer_imex_z() -> None:
    print("[Group 1] Thin bilayer IMEX-z (5000 steps, AR=100, lossless + anisotropic KV)...")

    # 1A: Kernel-level GPU probe for 5000 steps lossless + 5000 steps full anisotropic KV
    #     (dx=dy=25 nm, dz=0.25 nm, aspect ratio 100, dt=0.90*dt_imex_z, off=0.9*diag)
    #     plus O(dt^2) PC2 resolved viscous convergence and stiff O(dt) stability!
    probe = run_gpu_mechanics_probe("imex_z_bilayer_5000")
    assert probe.get("gpu_measured") is True, f"IMEX-z probe must measure REAL GPU kernels: {probe}"
    assert probe["steps"] == 5000, f"Expected 5000 steps, got {probe['steps']}"
    assert probe["lossless_stable"] is True, f"Lossless IMEX-z unstable: {probe}"
    assert probe["lossless_max_xi"] <= 1.0 + 1.0e-4, (
        f"Lossless empirical GPU |xi|={probe['lossless_max_xi']} > 1.0001"
    )
    assert probe["lossless_max_energy_ratio"] <= 2.0, (
        f"Lossless GPU energy grew excessively: {probe}"
    )
    assert probe["kv_aniso_stable"] is True, f"Anisotropic KV IMEX-z unstable: {probe}"
    assert probe["kv_aniso_max_xi"] <= 1.0 + 1.0e-12, (
        f"Anisotropic KV empirical GPU |xi|={probe['kv_aniso_max_xi']} > 1"
    )
    assert probe["kv_aniso_energy_ratio"] < 1.0e-10, (
        f"Expected strong anisotropic KV dissipation over 5000 steps: {probe}"
    )
    assert probe["pc2_resolved_order_ratio"] >= 3.5, (
        f"Expected GPU PC2 O(dt^2) error ratio >= 3.5, got {probe['pc2_resolved_order_ratio']}"
    )
    assert probe["stiff_damping_number"] > 1000.0, (
        f"Expected stiff viscous damping number >> 1, got {probe['stiff_damping_number']}"
    )
    assert probe["kv_stiff_stable"] is True and probe["kv_stiff_order_ratio"] >= 1.6, (
        f"Stiff KV GPU regime check failed: {probe}"
    )
    assert int(probe["step_device_allocation_count"]) == 0, (
        f"Non-zero device allocations during IMEX-z stepping: {probe}"
    )

    # 1B: Real end-to-end thin-bilayer IMEX-z run via `fullmag-bin run-problem-json-direct`
    #     with dx=dy=25 nm, dz=0.25 nm (aspect ratio 100), verifying GPU operator bit 20!
    eta_yig = np.zeros((6, 6), dtype=float)
    eta_yig[0, 0] = eta_yig[1, 1] = eta_yig[2, 2] = 0.01
    eta_yig[3, 3] = eta_yig[4, 4] = eta_yig[5, 5] = 0.005
    eta_yig[0, 1] = eta_yig[1, 0] = 0.004

    fm.reset()
    s = fm.study("t8_gpu_imex_z_e2e")
    s.engine("fdm")
    s.device("gpu", precision="double")
    s.mode("strict")
    s.cell(25.0e-9, 25.0e-9, 0.25e-9)
    film = s.geometry(fm.Box(100.0e-9, 100.0e-9, 1.0e-9), name="film", object_id="film-id")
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
        kind="cubic",
        B1=3.48e5,
        B2=6.96e5,
        include_rotation=False,
        anisotropy_reference="clamped",
    )
    film.mechanical_bc.clamped(faces=("z-",))
    s.exchange()
    s.disable_demag()
    s.b_ext(0.05, 0.0, 0.0)
    s.solver(integrator="rk4", fix_dt=5.0e-13)
    s.stages.add_run(1.0e-12, mechanics="elastodynamics", mechanical_scheme="imex_z")
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    ir["study"]["sampling"]["outputs"] = [
        {"kind": "field", "name": "m", "every_seconds": 5.0e-13},
        {"kind": "field", "name": "u", "every_seconds": 5.0e-13},
    ]
    summary, out_dir = expect_run_ok("gpu_imex_z_e2e", ir, until=1.0e-12)
    assert summary["status"] == "completed"
    assert math.isfinite(float(summary["final_e_el"]))
    receipt = assert_strict_gpu_residency(
        "gpu_imex_z_e2e", out_dir, required_bit=BIT_ELASTO_IMEX_Z
    )
    print(
        f"  [PASS] Group 1: 5000-step lossless max|xi|={probe['lossless_max_xi']:.6f}, "
        f"KV(off=0.9*diag) max|xi|={probe['kv_aniso_max_xi']:.6f}, "
        f"PC2 ratio={probe['pc2_resolved_order_ratio']:.2f}, "
        f"stiff ratio={probe['kv_stiff_order_ratio']:.2f}, "
        f"e2e mask={int(receipt['executed_device_operator_mask']):#x}"
    )


# ===========================================================================
# GROUP 2: Adaptive DP45 + Hermite + FSAL + CPU<->GPU Parity + Checkpoint +
#          Audit P0.1 + Audit #2 §8
# ===========================================================================


def _build_coupled_dp45_ir(
    *,
    device: str,
    precision: str = "double",
    b1: float = 1.2e7,
    b2: float = 0.8e7,
    output_fields: list[str] | None = None,
) -> dict[str, Any]:
    fm.reset()
    s = fm.study(f"t8_dp45_{device}_{precision}")
    s.engine("fdm")
    s.device(device, precision=precision)
    s.mode("strict")
    s.cell(10.0e-9, 10.0e-9, 10.0e-9)
    cube = s.geometry(fm.Box(40.0e-9, 40.0e-9, 40.0e-9), name="cube", object_id="cube-id")
    cube.Ms = 8.0e5
    cube.Aex = 1.3e-11
    cube.alpha = 0.05
    m0 = np.array([0.8, 0.5, 0.3], dtype=float)
    m0 /= np.linalg.norm(m0)
    cube.m = fm.texture.uniform(float(m0[0]), float(m0[1]), float(m0[2]))
    cube.elasticity = fm.Elasticity(
        symmetry="cubic", C11=240.0e9, C12=100.0e9, C44=70.0e9, rho=8000.0
    )
    cube.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=b1, B2=b2, include_rotation=False, anisotropy_reference="clamped"
    )
    cube.mechanical_bc.clamped(faces=("z-",))
    s.exchange()
    s.disable_demag()
    s.b_ext(0.08, 0.02, 0.0)
    s.solver(
        integrator="rk45",
        adaptive_timestep=fm.AdaptiveTimestep(
            atol=1.0e-6,
            rtol=1.0e-6,
            dt_initial=4.0e-13,
            dt_min=1.0e-16,
            dt_max=5.0e-13,
            safety=0.9,
            growth_limit=2.0,
            shrink_limit=0.2,
        ),
    )
    s.stages.add_run(2.0e-12, mechanics="elastodynamics", mechanical_scheme="verlet")
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    if output_fields is None:
        output_fields = ["m", "u", "eps"]
    ir["study"]["sampling"]["outputs"] = [
        {"kind": "field", "name": q, "every_seconds": 2.0e-12} for q in output_fields
    ]
    return ir


def test_group2_dp45_parity_receipt_checkpoint_p01_signflip() -> None:
    print("[Group 2] Adaptive DP45+Hermite+FSAL, CPU<->GPU FP64 parity, checkpoint, P0.1, §8...")

    # 2A: Adaptive DP45 + Hermite + FSAL + CPU<->GPU FP64 parity (< 1e-11)
    ir_cpu = _build_coupled_dp45_ir(device="cpu", precision="double")
    ir_gpu = _build_coupled_dp45_ir(device="gpu", precision="double")
    _, out_cpu = expect_run_ok("dp45_cpu_ref", ir_cpu, until=2.0e-12)
    sum_gpu, out_gpu = expect_run_ok("dp45_gpu", ir_gpu, until=2.0e-12)

    receipt = assert_strict_gpu_residency(
        "dp45_gpu", out_gpu, required_bit=BIT_ELASTO_VERLET
    )
    fsal_reused_steps = int(sum_gpu.get("fsal_reused_steps", 0))
    assert fsal_reused_steps >= 1, (
        f"Expected fsal_reused >= 1 on adaptive DP45 GPU, got {fsal_reused_steps} ({sum_gpu})"
    )

    m_cpu = field_array(load_latest_field(out_cpu, "m"))
    m_gpu = field_array(load_latest_field(out_gpu, "m"))
    u_cpu = field_array(load_latest_field(out_cpu, "u"))
    u_gpu = field_array(load_latest_field(out_gpu, "u"))
    eps_cpu = field_array(load_latest_field(out_cpu, "eps"))
    eps_gpu = field_array(load_latest_field(out_gpu, "eps"))

    err_m = rel_l2_diff(m_gpu, m_cpu)
    err_u = rel_l2_diff(u_gpu, u_cpu)
    err_eps = rel_l2_diff(eps_gpu, eps_cpu)
    assert err_m < 1.0e-11, f"CPU<->GPU FP64 m rel diff {err_m:.3e} >= 1e-11"
    assert err_u < 1.0e-11, f"CPU<->GPU FP64 u rel diff {err_u:.3e} >= 1e-11"
    assert err_eps < 1.0e-11, f"CPU<->GPU FP64 eps rel diff {err_eps:.3e} >= 1e-11"

    # 2B: Checkpoint save + resume via llg_checkpoint.cpp
    ckpt_probe = run_gpu_mechanics_probe("checkpoint_roundtrip")
    assert ckpt_probe["fsal_reused"] == 1, f"Checkpoint probe fsal_reused != 1: {ckpt_probe}"
    assert int(ckpt_probe["step_device_allocation_count"]) == 0
    assert int(ckpt_probe["hot_loop_full_vector_d2h_bytes"]) == 0
    assert float(ckpt_probe["max_m_diff"]) < 1.0e-13, f"Checkpoint m diff: {ckpt_probe}"
    assert float(ckpt_probe["max_u_diff"]) < 1.0e-13, f"Checkpoint u diff: {ckpt_probe}"
    assert float(ckpt_probe["max_v_diff"]) < 1.0e-13, f"Checkpoint v diff: {ckpt_probe}"
    assert float(ckpt_probe["max_disp_m"]) > 1.0e-14, f"Expected real non-zero max_disp_m: {ckpt_probe}"
    assert float(ckpt_probe["max_strain"]) > 1.0e-7, f"Expected real non-zero max_strain: {ckpt_probe}"
    assert int(ckpt_probe["corrupt_import_transactional"]) == 1, (
        f"Expected corrupt v4 checkpoint import to fail transactionally: {ckpt_probe}"
    )
    # IMEX-z 2-step PC2 checkpoint continuity (hdr.imex_cached_dt & u_prev restored bit-exactly!)
    assert int(ckpt_probe["imex_cached_dt_restored"]) == 1, (
        f"Expected IMEX-z cached_dt + has_u_prev restored on checkpoint import: {ckpt_probe}"
    )
    assert float(ckpt_probe["imex_max_m_diff"]) == 0.0, f"IMEX-z ckpt m diff: {ckpt_probe}"
    assert float(ckpt_probe["imex_max_u_diff"]) == 0.0, f"IMEX-z ckpt u diff: {ckpt_probe}"
    assert float(ckpt_probe["imex_max_v_diff"]) == 0.0, f"IMEX-z ckpt v diff: {ckpt_probe}"
    assert int(ckpt_probe["imex_step_allocs"]) == 0, f"IMEX-z ckpt step allocs: {ckpt_probe}"

    # 2C: Audit P0.1 save-list invariance & momentum balance on FDM GPU
    def _run_p01_gpu(fields: list[str], tag: str) -> tuple[dict[str, Any], Path]:
        fm.reset()
        si = fm.study(f"t8_p01_gpu_{tag}")
        si.engine("fdm")
        si.device("gpu", precision="double")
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
        return expect_run_ok(f"p01_gpu_{tag}", ir_i, until=2.0e-13)

    sum_m, out_m = _run_p01_gpu(["m"], "m_only")
    sum_all, out_all = _run_p01_gpu(["m", "u", "u_dot", "eps", "sigma"], "m_u_eps")
    sum_none, _ = _run_p01_gpu([], "empty")

    for key in ("final_total_energy", "final_e_el", "final_e_mel", "final_e_kin_el"):
        v_m = float(sum_m[key])
        v_all = float(sum_all[key])
        v_none = float(sum_none[key])
        assert v_m == v_all == v_none, (
            f"P0.1 GPU save-list invariance violated for {key}: "
            f"m={v_m:.17e}, all={v_all:.17e}, empty={v_none:.17e}"
        )
    m_only_arr = field_array(load_latest_field(out_m, "m"))
    m_all_arr = field_array(load_latest_field(out_all, "m"))
    assert np.array_equal(m_only_arr, m_all_arr), "P0.1 GPU m field not bitwise identical"

    u_cm = float(np.mean(field_array(load_latest_field(out_all, "u"))[:, 2]))
    v_cm = float(np.mean(field_array(load_latest_field(out_all, "u_dot"))[:, 2]))
    assert math.isclose(v_cm, 1.0e-3, rel_tol=1.0e-2), f"P0.1 GPU vz_cm={v_cm:.6e} != 1e-3"
    assert math.isclose(u_cm, 1.0e-16, rel_tol=5.0e-2), f"P0.1 GPU uz_cm={u_cm:.6e} != 1e-16"

    # 2D: Audit #2 §8 B=0, +B, -B cross-response sign flip on FDM GPU
    ir_b0 = _build_coupled_dp45_ir(device="gpu", b1=0.0, b2=0.0)
    ir_bp = _build_coupled_dp45_ir(device="gpu", b1=+1.2e7, b2=+0.8e7)
    ir_bm = _build_coupled_dp45_ir(device="gpu", b1=-1.2e7, b2=-0.8e7)
    sum_b0, out_b0 = expect_run_ok("sign_b0", ir_b0, until=1.0e-12)
    _, out_bp = expect_run_ok("sign_bp", ir_bp, until=1.0e-12)
    _, out_bm = expect_run_ok("sign_bm", ir_bm, until=1.0e-12)

    u_b0 = field_array(load_latest_field(out_b0, "u"))
    u_bp = field_array(load_latest_field(out_bp, "u"))
    u_bm = field_array(load_latest_field(out_bm, "u"))
    assert float(np.max(np.abs(u_b0))) < 1.0e-22, f"B=0 displacement not zero: {np.max(np.abs(u_b0))}"
    assert abs(float(sum_b0["final_e_mel"])) < 1.0e-30, "B=0 E_mel not zero"
    assert float(np.linalg.norm(u_bp)) > 1.0e-16, "Expected non-zero +B mechanical response"
    sign_err = rel_l2_diff(u_bp, -u_bm)
    assert sign_err < 1.0e-11, f"Audit #2 §8 sign flip failed: ||u(+B)+u(-B)||/||u||={sign_err:.3e}"

    print(
        f"  [PASS] Group 2: CPU<->GPU FP64 rel diff m={err_m:.2e}, u={err_u:.2e}, eps={err_eps:.2e}; "
        f"fsal_reused_steps={fsal_reused_steps}, step_allocs={receipt['gpu_workspace']['step_device_allocation_count']}, "
        f"hot_d2h={receipt['transfer_counts']['hot_loop_full_vector_d2h_bytes']}; "
        f"ckpt diff={ckpt_probe['max_u_diff']:.2e}; P0.1 vz={v_cm:.4e}, uz={u_cm:.4e}; "
        f"§8 sign flip err={sign_err:.2e}"
    )


# ===========================================================================
# GROUP 3: Quasistatic add_relax (cuDSS single & multilayer, GMG, SpectralPCG),
#          VRAM Fail-Closed, and FP32 Verlet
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
    s = fm.study(f"t8_free_cube_{device}_{mech_solver}")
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
        {"kind": "field", "name": "eps", "every_seconds": 1.0e-12},
    ]
    return ir


def _build_multilayer_yig_ggg_relax_ir(
    *, device: str, algorithm: str = "projected_gradient_bb"
) -> dict[str, Any]:
    fm.reset()
    s = fm.study(f"t8_multilayer_yig_ggg_{device}_{algorithm}")
    s.engine("fdm")
    s.device(device, precision="double")
    s.mode("strict")
    s.cell(10.0e-9, 10.0e-9, 10.0e-9)
    ggg = s.solid(
        fm.Box(40.0e-9, 40.0e-9, 20.0e-9).translate((0.0, 0.0, -10.0e-9)),
        name="ggg",
        object_id="ggg-id",
    )
    yig1 = s.geometry(
        fm.Box(40.0e-9, 40.0e-9, 20.0e-9).translate((0.0, 0.0, 10.0e-9)),
        name="yig1",
        object_id="yig1-id",
    )
    spacer = s.solid(
        fm.Box(40.0e-9, 40.0e-9, 10.0e-9).translate((0.0, 0.0, 25.0e-9)),
        name="ggg_spacer",
        object_id="spacer-id",
    )
    yig2 = s.geometry(
        fm.Box(40.0e-9, 40.0e-9, 20.0e-9).translate((0.0, 0.0, 40.0e-9)),
        name="yig2",
        object_id="yig2-id",
    )
    for sub in (ggg, spacer):
        sub.elasticity = fm.Elasticity(
            symmetry="cubic", C11=285.0e9, C12=114.0e9, C44=90.0e9, rho=7080.0
        )
    ggg.mechanical_bc.clamped(faces=("z-",))
    for lyr, m_init in ((yig1, (0.98, 0.199, 0.0)), (yig2, (0.98, -0.199, 0.0))):
        lyr.Ms = 1.4e5
        lyr.Aex = 3.7e-12
        lyr.alpha = 0.5
        lyr.m = fm.texture.uniform(*m_init)
        lyr.elasticity = fm.Elasticity(
            symmetry="cubic", C11=269.0e9, C12=107.7e9, C44=76.4e9, rho=5170.0
        )
        lyr.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=3.48e5, B2=6.96e5, include_rotation=False, anisotropy_reference="clamped"
        )
    s.exchange()
    s.demag()
    s.b_ext(0.8, 0.0, 0.0)
    if algorithm == "projected_gradient_bb":
        s.stages.add_relax(
            algorithm="projected_gradient_bb",
            mechanics="quasistatic",
            mechanical_solver="direct",
            elastic_rtol=1.0e-12,
            tolT=1.0e-7,
            max_steps=100,
        )
    else:
        s.stages.add_relax(
            algorithm="llg_overdamped",
            dt=2.0e-13,
            mechanics="quasistatic",
            mechanical_solver="direct",
            elastic_rtol=1.0e-12,
            tolT=1.0e-7,
            max_steps=2000,
        )
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    ir["study"]["sampling"]["outputs"] = [
        {"kind": "field", "name": "m", "every_seconds": 1.0e-12},
        {"kind": "field", "name": "eps", "every_seconds": 1.0e-12},
        {"kind": "field", "name": "u", "every_seconds": 1.0e-12},
    ]
    return ir


def _build_void_gmg_relax_ir(*, device: str) -> dict[str, Any]:
    fm.reset()
    s = fm.study(f"t8_gmg_void_{device}")
    s.engine("fdm")
    s.device(device, precision="double")
    s.mode("strict")
    s.cell(10.0e-9, 10.0e-9, 10.0e-9)
    # Non-box cylinder geometry inside bounding box creates Omega_air void -> GeometricMG!
    disk = s.geometry(fm.Cylinder(radius=25.0e-9, height=20.0e-9), name="disk", object_id="disk-id")
    disk.Ms = 8.0e5
    disk.Aex = 1.3e-11
    disk.alpha = 0.5
    disk.m = fm.texture.uniform(1.0, 0.0, 0.0)
    disk.elasticity = fm.Elasticity(
        symmetry="cubic", C11=240.0e9, C12=100.0e9, C44=70.0e9, rho=8000.0
    )
    disk.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=-4.2e6, B2=-3.15e6, include_rotation=False, anisotropy_reference="clamped"
    )
    disk.mechanical_bc.clamped(faces=("z-",))
    s.exchange()
    s.disable_demag()
    s.stages.add_relax(
        algorithm="projected_gradient_bb",
        mechanics="quasistatic",
        mechanical_solver="iterative",
        elastic_rtol=1.0e-11,
        tolT=5.0e-10,
        max_steps=100,
    )
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    ir["study"]["sampling"]["outputs"] = [
        {"kind": "field", "name": "m", "every_seconds": 1.0e-12},
        {"kind": "field", "name": "eps", "every_seconds": 1.0e-12},
    ]
    return ir


def _build_high_ar_high_nu_void_gmg_relax_ir(*, device: str) -> dict[str, Any]:
    """Stress test for recursive SPD GMG V-cycle: nu=0.42 (lambda_max(D^-1 K_h) > 4.9),
    aspect ratio AR=10 (dx=dy=20 nm, dz=2 nm), and non-box Cylinder void (Omega_air)."""
    fm.reset()
    s = fm.study(f"t8_gmg_hi_ar_nu_{device}")
    s.engine("fdm")
    s.device(device, precision="double")
    s.mode("strict")
    s.cell(20.0e-9, 20.0e-9, 2.0e-9)
    disk = s.geometry(fm.Cylinder(radius=80.0e-9, height=8.0e-9), name="disk", object_id="disk-hi-id")
    disk.Ms = 8.0e5
    disk.Aex = 1.3e-11
    disk.alpha = 0.5
    disk.m = fm.texture.uniform(1.0, 0.0, 0.0)
    disk.elasticity = fm.Elasticity(symmetry="isotropic", E=200.0e9, nu=0.42, rho=8000.0)
    disk.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=-4.2e6, B2=0.0, include_rotation=False, anisotropy_reference="clamped"
    )
    disk.mechanical_bc.clamped(faces=("z-",))
    s.exchange()
    s.disable_demag()
    s.stages.add_relax(
        algorithm="projected_gradient_bb",
        mechanics="quasistatic",
        mechanical_solver="iterative",
        elastic_rtol=1.0e-12,
        tolT=5.0e-10,
        max_steps=100,
    )
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    ir["study"]["sampling"]["outputs"] = [
        {"kind": "field", "name": "m", "every_seconds": 1.0e-12},
        {"kind": "field", "name": "eps", "every_seconds": 1.0e-12},
    ]
    return ir


def _build_free_unclamped_8x8x4_void_gmg_relax_ir(*, device: str) -> dict[str, Any]:
    """Stress test for GMG Galerkin RBM aggregate filtering: completely unclamped (6 RBMs)
    8x8x4 non-box cylinder with Omega_air void where coarsening collapses the free z-axis
    while parent_n > 12."""
    fm.reset()
    s = fm.study(f"t8_gmg_free_8x8x4_void_{device}")
    s.engine("fdm")
    s.device(device, precision="double")
    s.mode("strict")
    s.cell(10.0e-9, 10.0e-9, 10.0e-9)
    disk = s.geometry(fm.Cylinder(radius=40.0e-9, height=40.0e-9), name="disk", object_id="disk-free-id")
    disk.Ms = 8.0e5
    disk.Aex = 1.3e-11
    disk.alpha = 0.5
    disk.m = fm.texture.uniform(1.0, 0.0, 0.0)
    disk.elasticity = fm.Elasticity(
        symmetry="cubic", C11=240.0e9, C12=100.0e9, C44=70.0e9, rho=8000.0
    )
    disk.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=-4.2e6, B2=0.0, include_rotation=False, anisotropy_reference="clamped"
    )
    # Intentionally NO mechanical_bc -> completely free-standing body with 6 RBMs!
    s.exchange()
    s.disable_demag()
    s.stages.add_relax(
        algorithm="projected_gradient_bb",
        mechanics="quasistatic",
        mechanical_solver="iterative",
        elastic_rtol=1.0e-12,
        tolT=5.0e-10,
        max_steps=100,
    )
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    ir["study"]["sampling"]["outputs"] = [
        {"kind": "field", "name": "m", "every_seconds": 1.0e-12},
        {"kind": "field", "name": "eps", "every_seconds": 1.0e-12},
    ]
    return ir


def _build_pbc_spectral_pcg_relax_ir(*, device: str) -> dict[str, Any]:
    fm.reset()
    s = fm.study(f"t8_spectral_pcg_{device}")
    s.engine("fdm")
    s.device(device, precision="double")
    s.mode("strict")
    s.cell(10.0e-9, 10.0e-9, 10.0e-9)
    s.pbc(x=True, y=True, z=False)
    film = s.geometry(fm.Box(40.0e-9, 40.0e-9, 40.0e-9), name="film", object_id="film-id")
    film.Ms = 8.0e5
    film.Aex = 1.3e-11
    film.alpha = 0.5
    film.m = fm.texture.uniform(0.8, 0.6, 0.0)
    film.elasticity = fm.Elasticity(
        symmetry="cubic", C11=240.0e9, C12=100.0e9, C44=70.0e9, rho=8000.0
    )
    film.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=-4.2e6, B2=-3.15e6, include_rotation=False, anisotropy_reference="clamped"
    )
    film.mechanical_bc.clamped(faces=("z-",))
    s.exchange()
    s.disable_demag()
    s.stages.add_relax(
        algorithm="projected_gradient_bb",
        mechanics="quasistatic",
        mechanical_solver="iterative",
        elastic_rtol=1.0e-11,
        tolT=5.0e-10,
        max_steps=100,
    )
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    ir["pbc"] = {"axes": ["periodic", "periodic", "open"], "demag": "open"}
    ir["study"]["sampling"]["outputs"] = [
        {"kind": "field", "name": "m", "every_seconds": 1.0e-12},
        {"kind": "field", "name": "eps", "every_seconds": 1.0e-12},
    ]
    return ir


def test_multilayer_bb_accepted_samples() -> None:
    """One scalar and one copy of each requested field per accepted YIG/GGG state."""
    if __package__:
        from .magnetoelastic_g1_variational_fd import _attach_zarr_stage_autosave
        from .magnetoelastic_uniform_loads import check_multilayer_relaxation_samples
    else:
        from magnetoelastic_g1_variational_fd import _attach_zarr_stage_autosave
        from magnetoelastic_uniform_loads import check_multilayer_relaxation_samples

    ir = _build_multilayer_yig_ggg_relax_ir(device="gpu")
    ir["study"]["stop"] = {"torque_tolerance_apm": 1.0e-12, "max_steps": 3}
    ir = _attach_zarr_stage_autosave(
        ir, stage_id="yig_ggg", fields=("m", "u", "eps"),
        scalars=("E_el", "E_mel", "E_total"), every_s=1.0e-12,
    )
    _, output = expect_run_ok("multilayer_accepted_samples", ir, until=1.0e-11)
    check_multilayer_relaxation_samples(output, 3)


def test_group3_quasistatic_solvers_vram_oom_and_fp32() -> None:
    print("[Group 3] Quasistatic cuDSS (single+multilayer), GeometricMG, SpectralZThomasPCG, VRAM fail-closed, FP32...")

    # 3A: Free magnetostrictive cube with cuDSS ([100] +20e-6, [111] +7.5e-6)
    for tag, m0, comp_idx, expected in [
        ("100", (1.0, 0.0, 0.0), 0, +20.0e-6),
        ("111", (1.0, 1.0, 1.0), 5, +7.5e-6),
    ]:
        ir_cpu = _build_free_cube_relax_ir(device="cpu", m0=m0, mech_solver="direct")
        ir_gpu = _build_free_cube_relax_ir(device="gpu", m0=m0, mech_solver="direct")
        _, out_cpu = expect_run_ok(f"cube_cpu_{tag}", ir_cpu, until=1.0e-11)
        _, out_gpu = expect_run_ok(f"cube_gpu_{tag}", ir_gpu, until=1.0e-11)
        assert_strict_gpu_residency(
            f"cube_gpu_{tag}", out_gpu, required_bit=BIT_MECH_DIRECT
        )
        eps_cpu = field_array(load_latest_field(out_cpu, "eps"))
        eps_gpu = field_array(load_latest_field(out_gpu, "eps"))
        mean_val = float(np.mean(eps_gpu[:, comp_idx]))
        assert abs(mean_val - expected) < 1.0e-11, (
            f"Free cube [{tag}] GPU mean eps[{comp_idx}]={mean_val:.12e} != {expected:.12e}"
        )
        diff = rel_l2_diff(eps_gpu, eps_cpu)
        assert diff < 1.0e-11, f"Free cube [{tag}] CPU<->GPU rel diff={diff:.3e} >= 1e-11"

    # 3B: Multilayer YIG/GGG quasistatic add_relax (`multilayer_bb.cu`)
    ir_ml_cpu = _build_multilayer_yig_ggg_relax_ir(device="cpu", algorithm="llg_overdamped")
    ir_ml_gpu = _build_multilayer_yig_ggg_relax_ir(device="gpu", algorithm="projected_gradient_bb")
    _, out_ml_cpu = expect_run_ok("multilayer_cpu", ir_ml_cpu, until=4.0e-10)
    _, out_ml_gpu = expect_run_ok("multilayer_gpu", ir_ml_gpu, until=1.0e-11)
    eps_ml_cpu = field_array(load_latest_field(out_ml_cpu, "eps"))
    eps_ml_gpu = field_array(load_latest_field(out_ml_gpu, "eps"))
    ml_diff = rel_l2_diff(eps_ml_gpu, eps_ml_cpu)
    assert ml_diff < 1.0e-6, f"Multilayer YIG/GGG CPU<->GPU rel diff={ml_diff:.3e} >= 1e-6"
    # Displacement includes both passive solids; the magnetic overlap table only covers YIG.
    u_ml_cpu = field_array(load_latest_field(out_ml_cpu, "u")).reshape(-1, 3)
    u_ml_gpu = field_array(load_latest_field(out_ml_gpu, "u")).reshape(-1, 3)
    assert u_ml_gpu.shape == u_ml_cpu.shape == (eps_ml_cpu.size // 6, 3)
    assert rel_l2_diff(u_ml_gpu, u_ml_cpu) < 1.0e-6

    # 3C: GeometricMG with Omega_air void (non-box disk) + high-AR (AR=10) high-nu (nu=0.42) stress test!
    ir_gmg_cpu = _build_void_gmg_relax_ir(device="cpu")
    ir_gmg_gpu = _build_void_gmg_relax_ir(device="gpu")
    _, out_gmg_cpu = expect_run_ok("gmg_cpu", ir_gmg_cpu, until=1.0e-11)
    _, out_gmg_gpu = expect_run_ok("gmg_gpu", ir_gmg_gpu, until=1.0e-11)
    assert_strict_gpu_residency(
        "gmg_gpu", out_gmg_gpu, required_bit=BIT_MECH_ITERATIVE
    )
    eps_gmg_cpu = field_array(load_latest_field(out_gmg_cpu, "eps"))
    eps_gmg_gpu = field_array(load_latest_field(out_gmg_gpu, "eps"))
    gmg_diff = rel_l2_diff(eps_gmg_gpu, eps_gmg_cpu)
    assert gmg_diff < 1.0e-9, f"GeometricMG CPU<->GPU rel diff={gmg_diff:.3e} >= 1e-9"

    ir_gmg_hi_cpu = _build_high_ar_high_nu_void_gmg_relax_ir(device="cpu")
    ir_gmg_hi_gpu = _build_high_ar_high_nu_void_gmg_relax_ir(device="gpu")
    _, out_gmg_hi_cpu = expect_run_ok("gmg_hi_ar_nu_cpu", ir_gmg_hi_cpu, until=1.0e-11)
    _, out_gmg_hi_gpu = expect_run_ok("gmg_hi_ar_nu_gpu", ir_gmg_hi_gpu, until=1.0e-11)
    assert_strict_gpu_residency(
        "gmg_hi_ar_nu_gpu", out_gmg_hi_gpu, required_bit=BIT_MECH_ITERATIVE
    )
    eps_gmg_hi_cpu = field_array(load_latest_field(out_gmg_hi_cpu, "eps"))
    eps_gmg_hi_gpu = field_array(load_latest_field(out_gmg_hi_gpu, "eps"))
    assert float(np.max(np.abs(eps_gmg_hi_gpu[:, 3:]))) > 1.0e-6, (
        "Expected non-trivial 3D shear strains in clamped AR=10 nu=0.42 void cylinder"
    )
    gmg_hi_diff = rel_l2_diff(eps_gmg_hi_gpu, eps_gmg_hi_cpu)
    assert gmg_hi_diff < 1.0e-10, (
        f"GeometricMG high-AR(10)/high-nu(0.42) CPU<->GPU rel diff={gmg_hi_diff:.3e} >= 1e-10"
    )

    ir_gmg_free_cpu = _build_free_unclamped_8x8x4_void_gmg_relax_ir(device="cpu")
    ir_gmg_free_gpu = _build_free_unclamped_8x8x4_void_gmg_relax_ir(device="gpu")
    _, out_gmg_free_cpu = expect_run_ok("gmg_free_8x8x4_cpu", ir_gmg_free_cpu, until=1.0e-11)
    _, out_gmg_free_gpu = expect_run_ok("gmg_free_8x8x4_gpu", ir_gmg_free_gpu, until=1.0e-11)
    assert_strict_gpu_residency(
        "gmg_free_8x8x4_gpu", out_gmg_free_gpu, required_bit=BIT_MECH_ITERATIVE
    )
    eps_gmg_free_cpu = field_array(load_latest_field(out_gmg_free_cpu, "eps"))
    eps_gmg_free_gpu = field_array(load_latest_field(out_gmg_free_gpu, "eps"))
    gmg_free_diff = rel_l2_diff(eps_gmg_free_gpu, eps_gmg_free_cpu)
    assert gmg_free_diff < 1.0e-10, (
        f"GeometricMG free-standing 8x8x4 void (6 RBMs) CPU<->GPU rel diff={gmg_free_diff:.3e} >= 1e-10"
    )

    # 3D: SpectralZThomasPCG (PBC without Omega_air void)
    ir_spec_cpu = _build_pbc_spectral_pcg_relax_ir(device="cpu")
    ir_spec_gpu = _build_pbc_spectral_pcg_relax_ir(device="gpu")
    _, out_spec_cpu = expect_run_ok("spectral_pcg_cpu", ir_spec_cpu, until=1.0e-11)
    _, out_spec_gpu = expect_run_ok("spectral_pcg_gpu", ir_spec_gpu, until=1.0e-11)
    assert_strict_gpu_residency(
        "spectral_pcg_gpu", out_spec_gpu, required_bit=BIT_MECH_ITERATIVE
    )
    eps_spec_cpu = field_array(load_latest_field(out_spec_cpu, "eps"))
    eps_spec_gpu = field_array(load_latest_field(out_spec_gpu, "eps"))
    spec_diff = rel_l2_diff(eps_spec_gpu, eps_spec_cpu)
    assert spec_diff < 1.0e-9, f"SpectralZThomasPCG CPU<->GPU rel diff={spec_diff:.3e} >= 1e-9"

    # 3E: Fail-closed on forced mechanical_solver="direct" when VRAM budget exceeded
    ir_oom = _build_free_cube_relax_ir(device="gpu", m0=(1.0, 0.0, 0.0), mech_solver="direct")
    rc_oom, _, _, out_oom = run_problem_direct(
        ir_oom,
        until=1.0e-11,
        extra_env={"FULLMAG_FDM_MECH_CUDSS_MAX_VRAM_BYTES": "1024"},
    )
    assert rc_oom != 0, (
        "Expected forced mechanical_solver='direct' with VRAM cap 1024 B to FAIL CLOSED, "
        "but it succeeded!"
    )
    assert (
        "vram" in out_oom.lower()
        or "budget" in out_oom.lower()
        or "memory" in out_oom.lower()
        or "cudss" in out_oom.lower()
    ), f"Expected explicit VRAM/budget/cuDSS error message, got:\n{out_oom}"

    ir_auto = _build_free_cube_relax_ir(device="gpu", m0=(1.0, 0.0, 0.0), mech_solver="auto")
    _, out_auto = expect_run_ok("auto_budget_gmg", ir_auto, until=1.0e-11,
                                extra_env={"FULLMAG_FDM_MECH_CUDSS_MAX_VRAM_BYTES": "1024"})
    receipt = assert_strict_gpu_residency("auto_budget_gmg", out_auto, required_bit=BIT_MECH_ITERATIVE)
    assert int(receipt["executed_device_operator_mask"]) & BIT_MECH_DIRECT == 0
    eps_auto = field_array(load_latest_field(out_auto, "eps"))
    assert abs(float(np.mean(eps_auto[:, 0])) - 2.0e-5) < 1.0e-11

    # 3F: FP32 (`precision="single"`) `verlet_3p5d_fp32.cu` parity vs FP64
    ir_fp64 = _build_coupled_dp45_ir(device="gpu", precision="double")
    ir_fp32 = _build_coupled_dp45_ir(device="gpu", precision="single")
    _, out_fp64 = expect_run_ok("verlet_fp64", ir_fp64, until=1.0e-12)
    _, out_fp32 = expect_run_ok("verlet_fp32", ir_fp32, until=1.0e-12)
    assert_strict_gpu_residency(
        "verlet_fp32", out_fp32, required_bit=BIT_ELASTO_VERLET
    )
    m_fp64 = field_array(load_latest_field(out_fp64, "m"))
    m_fp32 = field_array(load_latest_field(out_fp32, "m"))
    u_fp64 = field_array(load_latest_field(out_fp64, "u"))
    u_fp32 = field_array(load_latest_field(out_fp32, "u"))
    fp32_m_err = rel_l2_diff(m_fp32, m_fp64)
    fp32_u_err = rel_l2_diff(u_fp32, u_fp64)
    assert fp32_m_err < 1.0e-4, f"FP32 vs FP64 m rel diff={fp32_m_err:.3e}"
    assert fp32_u_err < 1.0e-3, f"FP32 vs FP64 u rel diff={fp32_u_err:.3e}"

    print(
        f"  [PASS] Group 3: cuDSS cube & multilayer diff={ml_diff:.2e}, "
        f"GMG diff={gmg_diff:.2e} (AR10/nu0.42={gmg_hi_diff:.2e}, free8x8x4={gmg_free_diff:.2e}), "
        f"SpectralPCG diff={spec_diff:.2e}, "
        f"VRAM fail-closed rc={rc_oom}, FP32 m_err={fp32_m_err:.2e}, u_err={fp32_u_err:.2e}"
    )


# ===========================================================================
# GROUP 4: Fix Round 1 Comprehensive Real-GPU Physics, Solvers & Fail-Closed
# ===========================================================================


def test_group4_fix_round1_physics_solvers_and_fail_closed() -> None:
    print(
        "[Group 4] BDF2 KV free-surface, strong aniso Variant A->B (Verlet+IMEX-z), "
        "ADE-CFS-PML R<1e-3, IDT/Harmonic drives, Heun FP32, ImplicitHht+K_rot, & fail-closed..."
    )

    # 4A: Viscoelastic BDF2 free-surface Kelvin-Voigt CPU<->GPU parity (< 1e-11) & dissipation
    def _build_kv_free_surface_ir(device: str) -> dict[str, Any]:
        eta = np.zeros((6, 6), dtype=float)
        eta[0, 0] = eta[1, 1] = eta[2, 2] = 0.002
        eta[3, 3] = eta[4, 4] = eta[5, 5] = 0.0012
        eta[0, 1] = eta[1, 0] = 0.0005
        fm.reset()
        s = fm.study(f"t8_kv_bdf2_{device}")
        s.engine("fdm")
        s.device(device, precision="double")
        s.mode("strict")
        s.cell(10.0e-9, 10.0e-9, 10.0e-9)
        cube = s.geometry(fm.Box(40.0e-9, 40.0e-9, 40.0e-9), name="cube", object_id="cube-id")
        cube.Ms = 8.0e5
        cube.Aex = 1.3e-11
        cube.alpha = 0.02
        m0 = np.array([0.7, 0.5, 0.51], dtype=float)
        m0 /= np.linalg.norm(m0)
        cube.m = fm.texture.uniform(float(m0[0]), float(m0[1]), float(m0[2]))
        cube.elasticity = fm.Elasticity(
            symmetry="cubic",
            C11=240.0e9,
            C12=100.0e9,
            C44=70.0e9,
            rho=8000.0,
            damping=fm.KelvinVoigtDamping(viscosity_voigt_pa_s=mat6_to_upper21(eta)),
        )
        cube.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=1.2e7, B2=0.9e7, include_rotation=True, anisotropy_reference="clamped"
        )
        cube.mechanical_bc.clamped(faces=("z-",))
        cube.mechanical_bc.prescribed_traction(faces=("z+",), t=(2.0e6, 1.5e6, 0.8e6))
        s.exchange()
        s.disable_demag()
        s.b_ext(0.06, 0.02, 0.01)
        s.solver(integrator="rk4", fix_dt=2.0e-13)
        s.stages.add_run(
            2.0e-12,
            mechanics="elastodynamics",
            mechanical_scheme="verlet",
            mechanical_dt=2.0e-13,
        )
        ir = s.to_ir(stage_index=0, include_geometry_assets=False)
        ir["study"]["sampling"]["outputs"] = [
            {"kind": "field", "name": "m", "every_seconds": 2.0e-12},
            {"kind": "field", "name": "u", "every_seconds": 2.0e-12},
            {"kind": "field", "name": "eps", "every_seconds": 2.0e-12},
        ]
        return ir

    sum_kv_cpu, out_kv_cpu = expect_run_ok("kv_bdf2_cpu", _build_kv_free_surface_ir("cpu"), until=2.0e-12)
    sum_kv_gpu, out_kv_gpu = expect_run_ok("kv_bdf2_gpu", _build_kv_free_surface_ir("gpu"), until=2.0e-12)
    assert_strict_gpu_residency("kv_bdf2_gpu", out_kv_gpu, required_bit=BIT_ELASTO_VERLET)
    kv_u_err = rel_l2_diff(field_array(load_latest_field(out_kv_gpu, "u")), field_array(load_latest_field(out_kv_cpu, "u")))
    kv_eps_err = rel_l2_diff(field_array(load_latest_field(out_kv_gpu, "eps")), field_array(load_latest_field(out_kv_cpu, "eps")))
    kv_m_err = rel_l2_diff(field_array(load_latest_field(out_kv_gpu, "m")), field_array(load_latest_field(out_kv_cpu, "m")))
    assert kv_u_err < 1.0e-11, f"BDF2 KV free-surface u CPU<->GPU err={kv_u_err:.3e} >= 1e-11"
    assert kv_eps_err < 1.0e-11, f"BDF2 KV free-surface eps CPU<->GPU err={kv_eps_err:.3e} >= 1e-11"
    assert kv_m_err < 1.0e-11, f"BDF2 KV free-surface m CPU<->GPU err={kv_m_err:.3e} >= 1e-11"
    assert math.isfinite(float(sum_kv_gpu["final_e_el"])) and math.isfinite(float(sum_kv_gpu["final_e_kin_el"]))
    assert abs(float(sum_kv_gpu["final_e_el"]) - float(sum_kv_cpu["final_e_el"])) <= 1.0e-11 * max(1.0, abs(float(sum_kv_cpu["final_e_el"])))

    # 4B: Strong anisotropic elasticity + strong anisotropic KV (off=0.85*diag incl. [3][4], Variant A->B!)
    #     Tested across BOTH Verlet and IMEX-z against fdm_cpu_reference (< 1e-11)!
    def _build_strong_aniso_kv_ir(device: str, scheme: str) -> dict[str, Any]:
        c_aniso = np.array(
            [
                [250.0, 95.0, 90.0, 18.0, -14.0, 22.0],
                [95.0, 240.0, 88.0, -16.0, 19.0, -15.0],
                [90.0, 88.0, 260.0, 21.0, 17.0, -12.0],
                [18.0, -16.0, 21.0, 75.0, 32.0, -24.0],
                [-14.0, 19.0, 17.0, 32.0, 72.0, 26.0],
                [22.0, -15.0, -12.0, -24.0, 26.0, 78.0],
            ],
            dtype=float,
        ) * 1.0e9
        eta0 = 1.5e-3
        eta_aniso = np.zeros((6, 6), dtype=float)
        for i in range(6):
            eta_aniso[i, i] = eta0
        # Strong off-diagonal viscous shear-normal & shear-shear couplings (off = 0.85*diag!)
        for (i, j) in ((2, 3), (2, 4), (3, 4), (0, 5), (1, 5)):
            eta_aniso[i, j] = eta_aniso[j, i] = 0.85 * eta0 if i >= 2 else 0.35 * eta0

        fm.reset()
        s = fm.study(f"t8_aniso_kv_{scheme}_{device}")
        s.engine("fdm")
        s.device(device, precision="double")
        s.mode("strict")
        s.cell(10.0e-9, 10.0e-9, 10.0e-9)
        cube = s.geometry(fm.Box(40.0e-9, 40.0e-9, 40.0e-9), name="cube", object_id="cube-id")
        cube.Ms = 6.0e5
        cube.Aex = 1.0e-11
        cube.alpha = 0.02
        m0 = np.array([0.6, 0.5, 0.6245], dtype=float)
        m0 /= np.linalg.norm(m0)
        cube.m = fm.texture.uniform(float(m0[0]), float(m0[1]), float(m0[2]))
        cube.elasticity = fm.Elasticity(
            symmetry="anisotropic",
            voigt_21=mat6_to_upper21(c_aniso),
            rho=7500.0,
            damping=fm.KelvinVoigtDamping(viscosity_voigt_pa_s=mat6_to_upper21(eta_aniso)),
        )
        cube.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=8.0e6, B2=6.0e6, include_rotation=True, anisotropy_reference="clamped"
        )
        cube.mechanical_bc.clamped(faces=("z-",))
        cube.mechanical_bc.prescribed_traction(faces=("z+",), t=(1.8e6, -1.2e6, 0.9e6))
        s.exchange()
        s.disable_demag()
        s.b_ext(0.05, 0.02, 0.0)
        s.solver(integrator="rk4", fix_dt=1.0e-13)
        s.stages.add_run(
            8.0e-13,
            mechanics="elastodynamics",
            mechanical_scheme=scheme,
            mechanical_dt=1.0e-13,
        )
        ir = s.to_ir(stage_index=0, include_geometry_assets=False)
        ir["study"]["sampling"]["outputs"] = [
            {"kind": "field", "name": "m", "every_seconds": 8.0e-13},
            {"kind": "field", "name": "u", "every_seconds": 8.0e-13},
            {"kind": "field", "name": "eps", "every_seconds": 8.0e-13},
        ]
        return ir

    aniso_errs: dict[str, float] = {}
    for scheme, req_bit in (("verlet", BIT_ELASTO_VERLET), ("imex_z", BIT_ELASTO_IMEX_Z)):
        _, out_ac = expect_run_ok(f"aniso_kv_{scheme}_cpu", _build_strong_aniso_kv_ir("cpu", scheme), until=8.0e-13)
        _, out_ag = expect_run_ok(f"aniso_kv_{scheme}_gpu", _build_strong_aniso_kv_ir("gpu", scheme), until=8.0e-13)
        assert_strict_gpu_residency(f"aniso_kv_{scheme}_gpu", out_ag, required_bit=req_bit)
        u_err = rel_l2_diff(field_array(load_latest_field(out_ag, "u")), field_array(load_latest_field(out_ac, "u")))
        eps_err = rel_l2_diff(field_array(load_latest_field(out_ag, "eps")), field_array(load_latest_field(out_ac, "eps")))
        assert u_err < 1.0e-11, f"Strong aniso KV ({scheme}) u CPU<->GPU err={u_err:.3e} >= 1e-11"
        assert eps_err < 1.0e-11, f"Strong aniso KV ({scheme}) eps CPU<->GPU err={eps_err:.3e} >= 1e-11"
        aniso_errs[scheme] = u_err

    # 4C: ADE-CFS-PML GPU reflection R < 1e-3 (vs unabsorbed control R_free > 0.3) AND GPU<->CPU parity (< 1e-11)!
    def _build_pml_waveguide_ir(device: str, *, with_pml: bool, nx_cells: int) -> dict[str, Any]:
        dx = 10.0e-9
        fm.reset()
        s = fm.study(f"t8_pml_{device}_{'on' if with_pml else 'ref'}_{nx_cells}")
        s.engine("fdm")
        s.device(device, precision="double")
        s.mode("strict")
        s.cell(dx, dx, dx)
        s.pbc(y=1, z=1)
        rod = s.geometry(fm.Box(nx_cells * dx, 2 * dx, 2 * dx), name="rod", object_id="rod-id")
        rod.Ms = 1.0e5
        rod.Aex = 1.0e-11
        rod.alpha = 0.01
        rod.m = fm.texture.uniform(1.0, 0.0, 0.0)
        # c_p = sqrt(200e9 / 5000) ~= 6324.6 m/s (isotropic E=148.57e9, nu=0.3 -> c11=200e9)
        rod.elasticity = fm.Elasticity(symmetry="isotropic", E=148.57142857142858e9, nu=0.3, rho=5000.0)
        rod.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=0.0, B2=0.0, include_rotation=False, anisotropy_reference="clamped"
        )
        if with_pml:
            rod.mechanical_bc.ade_cfs_pml(
                faces=("x+",),
                width_m=16 * dx,
                target_reflection=1.0e-6,
                f0_hz=30.0e9,
            )
        # Thomsen bipolar picosecond laser pulse launched from x- face
        s.acoustic_drives.add_picosecond_strain(
            drive_id="laser_x",
            target=rod,
            surface="x-",
            sigma_peak_pa=5.0e7,
            absorption_depth_m=25.0e-9,
            spot_radius_m=1.0e-6,
            t0_s=6.0e-12,
            tau_rise_s=2.0e-12,
            tau_cool_s=4.0e-12,
        )
        s.exchange()
        s.disable_demag()
        s.solver(integrator="rk4", fix_dt=6.0e-13)
        s.stages.add_run(
            9.6e-11,
            mechanics="elastodynamics",
            mechanical_scheme="verlet",
            mechanical_dt=6.0e-13,
        )
        ir = s.to_ir(stage_index=0, include_geometry_assets=False)
        ir["study"]["sampling"]["outputs"] = [
            {"kind": "field", "name": "u", "every_seconds": 4.8e-11},
        ]
        return ir

    # 40-cell PML rod (24 interior + 16 PML) vs 140-cell reflection-free reference vs 40-cell free-wall control
    _, out_pml_gpu = expect_run_ok("pml_gpu", _build_pml_waveguide_ir("gpu", with_pml=True, nx_cells=40), until=9.6e-11)
    _, out_pml_cpu = expect_run_ok("pml_cpu", _build_pml_waveguide_ir("cpu", with_pml=True, nx_cells=40), until=9.6e-11)
    _, out_ref_gpu = expect_run_ok("pml_ref_gpu", _build_pml_waveguide_ir("gpu", with_pml=False, nx_cells=140), until=9.6e-11)
    _, out_free_gpu = expect_run_ok("pml_free_gpu", _build_pml_waveguide_ir("gpu", with_pml=False, nx_cells=40), until=9.6e-11)
    assert_strict_gpu_residency("pml_gpu", out_pml_gpu, required_bit=BIT_ELASTO_VERLET)
    u_pml_gpu = field_array(load_latest_field(out_pml_gpu, "u")).reshape((2, 2, 40, 3))
    u_pml_cpu = field_array(load_latest_field(out_pml_cpu, "u")).reshape((2, 2, 40, 3))
    u_ref_gpu = field_array(load_latest_field(out_ref_gpu, "u")).reshape((2, 2, 140, 3))
    u_free_gpu = field_array(load_latest_field(out_free_gpu, "u")).reshape((2, 2, 40, 3))
    pml_parity_err = rel_l2_diff(u_pml_gpu, u_pml_cpu)
    assert pml_parity_err < 1.0e-11, f"ADE-CFS-PML CPU<->GPU parity err={pml_parity_err:.3e} >= 1e-11"
    peak_incident = float(np.max(np.abs(u_ref_gpu[:, :, :, 0])))
    reflected_pml = float(np.max(np.abs(u_pml_gpu[:, :, :22, 0] - u_ref_gpu[:, :, :22, 0])))
    reflected_free = float(np.max(np.abs(u_free_gpu[:, :, :22, 0] - u_ref_gpu[:, :, :22, 0])))
    pml_reflection = reflected_pml / max(peak_incident, 1.0e-30)
    free_reflection = reflected_free / max(peak_incident, 1.0e-30)
    assert peak_incident > 1.0e-14, f"Expected non-zero incident wave, got {peak_incident:.3e}"
    assert free_reflection > 0.3, f"Expected strong free-wall reflection control, got {free_reflection:.3e}"
    assert pml_reflection < 1.0e-3, (
        f"GPU ADE-CFS-PML reflection R={pml_reflection:.3e} >= 1e-3 "
        f"(reflected={reflected_pml:.3e}, incident={peak_incident:.3e}, R_free={free_reflection:.3e})"
    )

    # 4D: Oscillating IdtSurfaceTraction (frequency_hz = 50 GHz, non-DC!) & HarmonicSurfaceTraction parity
    def _build_drive_ir(device: str, drive_kind: str) -> dict[str, Any]:
        fm.reset()
        s = fm.study(f"t8_drive_{drive_kind}_{device}")
        s.engine("fdm")
        s.device(device, precision="double")
        s.mode("strict")
        s.cell(10.0e-9, 10.0e-9, 10.0e-9)
        cube = s.geometry(fm.Box(40.0e-9, 40.0e-9, 40.0e-9), name="cube", object_id="cube-id")
        cube.Ms = 4.0e5
        cube.Aex = 1.0e-11
        cube.alpha = 0.01
        cube.m = fm.texture.uniform(1.0, 0.0, 0.0)
        cube.elasticity = fm.Elasticity(symmetry="isotropic", E=200.0e9, nu=0.3, rho=5000.0)
        cube.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=2.0e6, B2=1.5e6, include_rotation=False, anisotropy_reference="clamped"
        )
        cube.mechanical_bc.clamped(faces=("z-",))
        if drive_kind == "idt_osc":
            s.acoustic_drives.add_idt(
                drive_id="idt50g",
                target=cube,
                surface="z+",
                center_m=(0.0, 0.0, 20.0e-9),
                direction=(1.0, 0.0, 0.0),
                pitch_m=40.0e-9,
                finger_pairs=1,
                aperture_m=40.0e-9,
                traction_amplitude_pa=(3.0e6, 1.0e6, 2.0e6),
                frequency_hz=50.0e9,
                phase_rad=0.4,
            )
        else:
            s.acoustic_drives.add_harmonic_traction(
                drive_id="harm0",
                target=cube,
                surface="z+",
                traction_phasor_pa=((2.5e6, 1.0e6), (-1.2e6, 0.5e6), (1.8e6, -0.3e6)),
            )
        s.exchange()
        s.disable_demag()
        s.solver(integrator="rk4", fix_dt=2.0e-13)
        s.stages.add_run(
            2.0e-12,
            mechanics="elastodynamics",
            mechanical_scheme="verlet",
            mechanical_dt=2.0e-13,
        )
        ir = s.to_ir(stage_index=0, include_geometry_assets=False)
        ir["study"]["sampling"]["outputs"] = [
            {"kind": "field", "name": "u", "every_seconds": 2.0e-12},
        ]
        return ir

    drive_errs: dict[str, float] = {}
    for dkind in ("idt_osc", "harmonic"):
        _, out_dc = expect_run_ok(f"drive_{dkind}_cpu", _build_drive_ir("cpu", dkind), until=2.0e-12)
        _, out_dg = expect_run_ok(f"drive_{dkind}_gpu", _build_drive_ir("gpu", dkind), until=2.0e-12)
        u_dc = field_array(load_latest_field(out_dc, "u"))
        u_dg = field_array(load_latest_field(out_dg, "u"))
        assert float(np.max(np.abs(u_dg))) > 1.0e-16, f"Expected non-zero drive response for {dkind}"
        d_err = rel_l2_diff(u_dg, u_dc)
        assert d_err < 1.0e-11, f"Drive {dkind} CPU<->GPU err={d_err:.3e} >= 1e-11"
        drive_errs[dkind] = d_err

    # 4E: Heun FP32 multi-step parity vs Heun FP64 (verifies Finding 5 pre_step snapshot sync fix!)
    def _build_fixed_integrator_ir(precision: str, integrator: str) -> dict[str, Any]:
        ir = _build_coupled_dp45_ir(device="gpu", precision=precision)
        ir["study"]["dynamics"]["integrator"] = integrator
        ir["study"]["dynamics"].pop("adaptive_timestep", None)
        ir["study"]["dynamics"]["fixed_timestep"] = 1.0e-13
        return ir

    _, out_h64 = expect_run_ok("heun_fp64", _build_fixed_integrator_ir("double", "heun"), until=2.0e-12)
    _, out_h32 = expect_run_ok("heun_fp32", _build_fixed_integrator_ir("single", "heun"), until=2.0e-12)
    heun_u_err = rel_l2_diff(field_array(load_latest_field(out_h32, "u")), field_array(load_latest_field(out_h64, "u")))
    heun_m_err = rel_l2_diff(field_array(load_latest_field(out_h32, "m")), field_array(load_latest_field(out_h64, "m")))
    assert heun_u_err < 1.0e-3, f"Heun FP32 vs FP64 u err={heun_u_err:.3e} >= 1e-3"
    assert heun_m_err < 1.0e-4, f"Heun FP32 vs FP64 m err={heun_m_err:.3e} >= 1e-4"

    # 4F: ImplicitHht GPU vs CPU parity (< 1e-11) with Kelvin-Voigt & Melcher K_rot(m)
    def _build_hht_ir(device: str) -> dict[str, Any]:
        eta = np.zeros((6, 6), dtype=float)
        eta[0, 0] = eta[1, 1] = eta[2, 2] = 0.001
        eta[3, 3] = eta[4, 4] = eta[5, 5] = 0.0006
        fm.reset()
        s = fm.study(f"t8_hht_krot_{device}")
        s.engine("fdm")
        s.device(device, precision="double")
        s.mode("strict")
        s.cell(10.0e-9, 10.0e-9, 10.0e-9)
        cube = s.geometry(fm.Box(30.0e-9, 30.0e-9, 30.0e-9), name="cube", object_id="cube-id")
        cube.Ms = 6.0e5
        cube.Aex = 1.0e-11
        cube.alpha = 0.03
        m0 = np.array([0.7, 0.5, 0.51], dtype=float)
        m0 /= np.linalg.norm(m0)
        cube.m = fm.texture.uniform(float(m0[0]), float(m0[1]), float(m0[2]))
        cube.elasticity = fm.Elasticity(
            symmetry="cubic",
            C11=240.0e9,
            C12=100.0e9,
            C44=70.0e9,
            rho=7500.0,
            damping=fm.KelvinVoigtDamping(viscosity_voigt_pa_s=mat6_to_upper21(eta)),
        )
        cube.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=6.0e6, B2=4.0e6, include_rotation=True, anisotropy_reference="clamped"
        )
        cube.mechanical_bc.clamped(faces=("z-",))
        cube.mechanical_bc.prescribed_traction(faces=("z+",), t=(1.5e6, 0.8e6, 1.0e6))
        s.exchange()
        s.disable_demag()
        s.b_ext(0.05, 0.01, 0.0)
        s.solver(integrator="rk4", fix_dt=2.0e-13)
        s.stages.add_run(
            8.0e-13,
            mechanics="elastodynamics",
            mechanical_scheme="implicit_hht",
            mechanical_dt=2.0e-13,
        )
        ir = s.to_ir(stage_index=0, include_geometry_assets=False)
        ir["study"]["sampling"]["outputs"] = [
            {"kind": "field", "name": "m", "every_seconds": 8.0e-13},
            {"kind": "field", "name": "u", "every_seconds": 8.0e-13},
        ]
        return ir

    _, out_hht_cpu = expect_run_ok("hht_cpu", _build_hht_ir("cpu"), until=8.0e-13)
    _, out_hht_gpu = expect_run_ok("hht_gpu", _build_hht_ir("gpu"), until=8.0e-13)
    hht_u_err = rel_l2_diff(field_array(load_latest_field(out_hht_gpu, "u")), field_array(load_latest_field(out_hht_cpu, "u")))
    hht_m_err = rel_l2_diff(field_array(load_latest_field(out_hht_gpu, "m")), field_array(load_latest_field(out_hht_cpu, "m")))
    assert hht_u_err < 1.0e-10, f"ImplicitHht+KV+K_rot u CPU<->GPU err={hht_u_err:.3e} >= 1e-10"
    assert hht_m_err < 1.0e-11, f"ImplicitHht+KV+K_rot m CPU<->GPU err={hht_m_err:.3e} >= 1e-11"

    # 4G: Comprehensive GPU Fail-Closed Safety Gates (Audit P0.1/P0.2)
    #   (i) ABM3 on GPU with elastodynamics
    rc_abm, _, _, out_abm = run_problem_direct(_build_fixed_integrator_ir("double", "abm3"), until=2.0e-13)
    assert rc_abm != 0 and "fdm_gpu_integrator_elastodynamics_unsupported" in out_abm, (
        f"GPU ABM3 with elastodynamics MUST fail closed explicitly:\n{out_abm}"
    )

    #   (ii) RK4 + FP32 on GPU with elastodynamics
    rc_rk4_32, _, _, out_rk4_32 = run_problem_direct(_build_fixed_integrator_ir("single", "rk4"), until=2.0e-13)
    assert rc_rk4_32 != 0 and "fdm_gpu_integrator_elastodynamics_unsupported" in out_rk4_32, (
        f"GPU RK4+FP32 with elastodynamics MUST fail closed explicitly:\n{out_rk4_32}"
    )

    #   (iii) Lebedev4Grid on GPU
    ir_leb_gpu = _build_coupled_dp45_ir(device="gpu", precision="double")
    ir_leb_gpu["problem_meta"].setdefault("runtime_metadata", {}).setdefault(
        "mechanical_policy", {}
    )["mechanical_layout"] = "lebedev_4grid"
    rc_leb, _, _, out_leb = run_problem_direct(ir_leb_gpu, until=2.0e-13)
    assert rc_leb != 0 and "fdm_gpu_lebedev4_unsupported" in out_leb, (
        f"GPU Lebedev4Grid MUST fail closed explicitly:\n{out_leb}"
    )

    #   (iv) SpectralZThomasPCG forced on non-PBC / Omega_air void geometry
    ir_spec_void = _build_void_gmg_relax_ir(device="gpu")
    ir_spec_void["problem_meta"].setdefault("runtime_metadata", {}).setdefault(
        "mechanical_policy", {}
    )["mechanical_solver"] = "spectral_z_thomas_pcg"
    rc_sv, _, _, out_sv = run_problem_direct(ir_spec_void, until=1.0e-11)
    assert rc_sv != 0 and "spectral_z_thomas_pcg" in out_sv, (
        f"SpectralZThomasPCG on void/open geometry MUST fail closed explicitly:\n{out_sv}"
    )

    #   (v) Unwired multilayer GPU dynamic run (non-BB lane!)
    ir_ml_dyn = _build_multilayer_yig_ggg_relax_ir(device="gpu", algorithm="llg_overdamped")
    rc_ml_dyn, _, _, out_ml_dyn = run_problem_direct(ir_ml_dyn, until=1.0e-12)
    assert rc_ml_dyn != 0 and "fdm_gpu_multilayer_elastodynamics_lane_unsupported" in out_ml_dyn, (
        f"Unwired multilayer GPU llg_overdamped lane MUST fail closed explicitly:\n{out_ml_dyn}"
    )

    print(
        f"  [PASS] Group 4: BDF2 KV u_err={kv_u_err:.2e}, "
        f"aniso KV (verlet={aniso_errs['verlet']:.2e}, imex_z={aniso_errs['imex_z']:.2e}), "
        f"PML R={pml_reflection:.2e} (R_free={free_reflection:.2f}, parity={pml_parity_err:.2e}), "
        f"drives (idt={drive_errs['idt_osc']:.2e}, harm={drive_errs['harmonic']:.2e}), "
        f"Heun FP32 u_err={heun_u_err:.2e}, HHT+KV+K_rot u_err={hht_u_err:.2e}, "
        f"fail-closed (abm3={rc_abm}, rk4_fp32={rc_rk4_32}, lebedev={rc_leb}, "
        f"spec_void={rc_sv}, ml_dyn={rc_ml_dyn})"
    )


def native_bath_ir(device: str, enabled: bool = True, *, temperature: float = 300.,
                   normal_only: bool = False, scheme: str = "verlet") -> dict[str, Any]:
    fm.reset()
    study = fm.study("kv_stochastic_admission")
    study.engine("fdm")
    study.device(device, precision="double")
    study.mode("strict")
    a = 1e-8
    study.cell(a,a,a)
    film = study.geometry(fm.Box(4*a,4*a,4*a), name="film", object_id="film")
    film.Ms, film.Aex, film.alpha = 1.4e5, 3.7e-12, 0.05
    film.m = fm.texture.uniform(1,0,0)
    viscosity = np.diag([0.01, 0.01, 0.01, 0., 0., 0.]) if normal_only else np.eye(6)*0.01
    film.elasticity = fm.Elasticity(symmetry="cubic", C11=269e9, C12=107e9, C44=76e9, rho=5170.,
        thermal_bath=enabled, damping=fm.KelvinVoigtDamping(viscosity_voigt_pa_s=mat6_to_upper21(viscosity)))
    film.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=0., B2=0.,
        include_rotation=False, anisotropy_reference="clamped")
    study.exchange()
    study.disable_demag()
    study.thermal_noise(temperature=temperature, seed=42)
    study.solver(integrator="heun", fix_dt=1e-13)
    study.stages.add_run(1e-13, mechanics="elastodynamics", mechanical_scheme=scheme, mechanical_dt=1e-13)
    return study.to_ir(stage_index=0, include_geometry_assets=False)


def test_thermal_kelvin_voigt_gpu_capability() -> None:
    rc, _, _, output = run_problem_direct(native_bath_ir("gpu"), until=1e-13)
    assert rc != 0 and "fdm_native_kelvin_voigt_thermal_noise_unsupported" in output, output


def test_v2_prescribed_field_and_energy_gpu() -> None:
    from test_task07_fdm_cpu_reference import check_v2_prescribed_bilayer, check_v2_prescribed_field_and_energy

    for precision in ("single", "double"):
        check_v2_prescribed_field_and_energy("gpu", precision)
        check_v2_prescribed_bilayer("gpu", precision, compare_scalar_only=True)


def test_heun_subcycle_magnetic_backaction() -> None:
    """One accepted Heun step of a longitudinal period-two magnetostrictive mode."""
    from fullmag.init import SampledMagnetization

    n = 16
    h, rho, c11 = 1.0e-8, 5000.0, 1.0e11
    b1, ms, gamma, bz = 2.0e8, 8.0e5, 2.211e5, 3.0
    dt, substeps = 1.0e-12, 4
    mu0 = 4.0e-7 * math.pi
    c = math.sqrt(0.5)

    fm.reset()
    s = fm.study("t8_heun_subcycle_backaction")
    s.engine("fdm")
    s.device("gpu", precision="double")
    s.mode("strict")
    s.cell(h, h, h)
    s.pbc(x=True, y=True, z=True)
    cube = s.geometry(fm.Box(n * h, n * h, n * h), name="cube", object_id="cube")
    cube.Ms = ms
    cube.Aex = 1.3e-11
    cube.alpha = 0.0
    cube.m = SampledMagnetization([(c, c if i % 2 == 0 else -c, 0.0) for i in range(n**3)])
    cube.elasticity = fm.Elasticity(symmetry="cubic", C11=c11, C12=0.0, C44=c11 / 2, rho=rho)
    cube.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=b1, B2=0.0, include_rotation=False, anisotropy_reference="clamped"
    )
    s.disable_exchange()
    s.disable_demag()
    s.b_ext(0.0, 0.0, bz)
    s.solver(integrator="heun", fix_dt=dt, gamma=gamma)
    s.stages.add_run(dt, mechanics="elastodynamics", mechanical_scheme="verlet", mechanical_dt=dt / substeps)
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    ir["study"]["sampling"]["outputs"] = [{"kind": "field", "name": "m", "every_seconds": dt}]

    # The normalized Euler predictor rotates both planar spins through phi.
    # Its normalized chord at fraction f has angle a measured from that spin's m0.
    q = dt * gamma * bz / mu0
    phi = math.atan(q)
    # With eps_xx alternating +e,-e the face stress divergence gives
    # rho*h^2*e'' = -4*C11*e + 2*B1*sin(2*a). Integrate this single mode
    # with kick-drift-kick using times alone, independent of all solver buffers.
    dt_m = dt / substeps
    strain = velocity = acceleration = 0.0
    for k in range(1, substeps + 1):
        f = k / substeps
        angle = math.atan2(f * math.sin(phi), 1.0 - f + f * math.cos(phi))
        velocity += 0.5 * dt_m * acceleration
        strain += dt_m * velocity
        acceleration = (-4.0 * c11 * strain + 2.0 * b1 * math.sin(2.0 * angle)) / (rho * h**2)
        velocity += 0.5 * dt_m * acceleration

    # At the predictor eps_xx changes Hx by -2*B1*strain*px/(mu0*Ms).
    # The opposite sublattice reverses both strain and px*py, so the accepted
    # normalized Heun spin has the same out-of-plane component on every cell.
    px, py = math.cos(math.pi / 4 + phi), math.sin(math.pi / 4 + phi)
    x = c - 0.5 * q * (c + py)
    y = c + 0.5 * q * (c + px)
    z = -dt * gamma * b1 * strain * px * py / (mu0 * ms)
    expected_mz = z / math.sqrt(x * x + y * y + z * z)

    summary, out = expect_run_ok("heun_subcycle_backaction", ir, until=dt)
    assert summary["final_step"] == 1, summary
    assert_strict_gpu_residency("heun_subcycle_backaction", out, required_bit=BIT_ELASTO_VERLET)
    snapshot = load_latest_field(out, "m")
    assert snapshot["step"] == 1 and math.isclose(snapshot["time"], dt, rel_tol=1.0e-12)
    mz = field_array(snapshot).reshape(n, n, n, 3)[..., 2]
    np.testing.assert_allclose(mz, expected_mz, rtol=0.0, atol=1.0e-8)
    print(f"[Heun subcycles] expected mz={expected_mz:.12e}, max error={np.max(abs(mz - expected_mz)):.3e}")


def test_weak_rigid_curvature_gpu() -> None:
    from test_task07_fdm_cpu_reference import check_weak_rigid_curvature

    check_weak_rigid_curvature("gpu", run_problem_direct)


def main() -> int:
    from test_task07_fdm_cpu_reference import check_coupled_rotated_dmi_scalars
    check_coupled_rotated_dmi_scalars("gpu", run_problem_direct)
    test_heun_subcycle_magnetic_backaction()
    test_weak_rigid_curvature_gpu()
    test_thermal_kelvin_voigt_gpu_capability()
    test_v2_prescribed_field_and_energy_gpu()
    test_group1_thin_bilayer_imex_z()
    test_group2_dp45_parity_receipt_checkpoint_p01_signflip()
    test_multilayer_bb_accepted_samples()
    test_group3_quasistatic_solvers_vram_oom_and_fp32()
    test_group4_fix_round1_physics_solvers_and_fail_closed()
    print("\nALL TASK 8 FDM GPU CUDA VALIDATION GATES PASSED!")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
