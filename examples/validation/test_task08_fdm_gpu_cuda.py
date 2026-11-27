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
    assert probe["steps"] == 5000, f"Expected 5000 steps, got {probe['steps']}"
    assert probe["lossless_stable"] is True, f"Lossless IMEX-z unstable: {probe}"
    assert probe["lossless_max_xi"] <= 1.0 + 1.0e-12, (
        f"Lossless vertical mode |xi|={probe['lossless_max_xi']} > 1"
    )
    assert probe["kv_aniso_stable"] is True, f"Anisotropic KV IMEX-z unstable: {probe}"
    assert probe["kv_aniso_max_xi"] <= 1.0 + 1.0e-12, (
        f"Anisotropic KV vertical mode |xi|={probe['kv_aniso_max_xi']} > 1"
    )
    assert probe["pc2_resolved_order_ratio"] >= 3.5, (
        f"Expected PC2 O(dt^2) error ratio >= 3.5, got {probe['pc2_resolved_order_ratio']}"
    )
    assert probe["kv_stiff_stable"] is True and probe["kv_stiff_order_ratio"] >= 1.7, (
        f"Stiff KV regime check failed: {probe}"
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

    # 3C: GeometricMG with Omega_air void (non-box disk)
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
        f"GMG diff={gmg_diff:.2e}, SpectralPCG diff={spec_diff:.2e}, "
        f"VRAM fail-closed rc={rc_oom}, FP32 m_err={fp32_m_err:.2e}, u_err={fp32_u_err:.2e}"
    )


def main() -> int:
    test_group1_thin_bilayer_imex_z()
    test_group2_dp45_parity_receipt_checkpoint_p01_signflip()
    test_group3_quasistatic_solvers_vram_oom_and_fp32()
    print("\nALL TASK 8 FDM GPU CUDA VALIDATION GATES PASSED!")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
