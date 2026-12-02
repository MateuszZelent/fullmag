#!/usr/bin/env python3
"""Gate G7 — Melcher Rotational Birefringence, Thm 5.1 Semi-Discrete Power Identity, & Angular Momentum.

Canonical physical qualification script (Chapter 02 §3–5 & §8.4, Chapter 06 §§2.4–2.6 & §4):
1. Uniaxial crystal with Ku1 != 0 (m0 || z || e_u, isotropic c_T, demag=False, common omega*):
   Separately verify:
   (a) Mass-normalized single-polarization coupling matrix-element ratio |B2 - Ku1| / |B2 + Ku1|
       (measured directly from fullmag-bin linearized H_mel operator & single-pol coupling, < 1e-9 / < 0.5%), AND
   (b) Full 3D spectral gap ratio Delta f_3D(k || z) / Delta f_3D(k || x) = sqrt(2) * |B2 - Ku1| / |B2 + Ku1|
       (< 0.5%), PLUS complete Melcher cancellation when Ku1 = B2 (k || z gap -> 0 while k || x gap stays 2*B2)!
2. Semi-discrete power identity (Theorem 5.1) with single -int sigma^drive : grad(v) dV drive work
   + Gilbert rotational dissipation (m_dot - Omega_lat x m): O(dt^2) convergence (error ratio ~ 4.0)
   across real coupled time-domain runs at dt, dt/2, dt/4 + FDM/FEM Theorem 11 adjoint probes!
3. Linearized total angular momentum conservation L_lat(t) + S_spin(t) in a free uniaxial crystal
   (demag=False, B1=B2=0, Ku1 != 0, include_rotation=True, alpha=0): spin transfers angular momentum
   to the lattice via antisymmetric Melcher stress sigma^rot while L_lat(t) + S_spin(t) is conserved
   (and ablated include_rotation=False violates conservation by 100%)!
"""

from __future__ import annotations

import argparse
import copy
from datetime import datetime, timezone
import hashlib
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
sys.path.insert(0, str(REPO_ROOT / "packages" / "fullmag-py" / "src"))

import fullmag as fm  # noqa: E402

CLI_BIN = os.environ.get("FULLMAG_CLI_BIN", "/opt/fullmag/package/bin/fullmag-bin")
GATE_ID = "G7"
MU0 = 4.0 * math.pi * 1.0e-7

# Isotropic elastic crystal with uniaxial anisotropy Ku1 != 0 (common c_T along x and z!)
RHO = 5170.0
E_ISO = 198.64e9
NU_ISO = 0.30
MU_ISO = E_ISO / (2.0 * (1.0 + NU_ISO))  # 76.400 GPa -> c_T = 3844.160 m/s
C_T = math.sqrt(MU_ISO / RHO)
MS = 140.0e3
AEX = 3.7e-12
GAMMA0 = 2.211e5
GAMMA_GYRO = GAMMA0 / MU0


def _extract_json(stdout: str) -> dict[str, Any]:
    lines = stdout.splitlines()
    for idx, line in enumerate(lines):
        if line.lstrip().startswith("{"):
            return json.loads("\n".join(lines[idx:]))
    raise AssertionError(f"No JSON payload found in stdout:\n{stdout[:800]}")


def zarr_tree_sha256(out_dir: Path) -> str:
    zroot = out_dir / "state.zarr"
    target = zroot if zroot.is_dir() else out_dir
    h = hashlib.sha256()
    files = sorted(
        p for p in target.rglob("*")
        if p.is_file() and "performance" not in p.relative_to(target).parts
    )
    if not files:
        raise AssertionError(f"No archive files found under {target}")
    for path in files:
        rel = path.relative_to(target).as_posix().encode("utf-8")
        h.update(rel)
        h.update(b"\x00")
        h.update(path.read_bytes())
        h.update(b"\x00")
    return h.hexdigest()


def extract_lane_and_receipt(out_dir: Path, summary: dict[str, Any]) -> tuple[str, dict[str, Any]]:
    meta_path = out_dir / "metadata.json"
    meta = json.loads(meta_path.read_text(encoding="utf-8")) if meta_path.is_file() else {}
    prov = meta.get("execution_provenance") or summary.get("execution_provenance") or {}
    lane = str(prov.get("execution_engine") or prov.get("resolved_execution_lane") or "unknown")
    receipt = {
        "execution_engine": prov.get("execution_engine"),
        "resolved_execution": (prov.get("execution_resolution") or {}).get("resolved_execution"),
        "device_name": prov.get("device_name"),
        "precision": prov.get("precision"),
        "resolved_linear_solver": prov.get("resolved_linear_solver"),
        "fallback_occurred": (prov.get("execution_resolution") or {}).get("fallback_occurred"),
    }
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
    out["study"]["sampling"]["stage_autosave"] = {
        "kind": "stage_autosave",
        "target": "state",
        "layout": "continuous",
        "format": "zarr",
        "table": {
            "kind": "table_autosave",
            "quantities": ["step", "t", "dt", *(s.lower() for s in scalars)],
            "sample_period_s": every_s,
        },
        "fields": [{"kind": "field_autosave", "quantity": q, "every_seconds": every_s} for q in fields],
    }
    return out


def run_problem_direct(ir: dict[str, Any], *, until_s: float | None, out_dir: Path) -> tuple[dict[str, Any], Path]:
    out_dir.parent.mkdir(parents=True, exist_ok=True)
    if out_dir.exists():
        shutil.rmtree(out_dir)
    ir_path = out_dir.parent / f"{out_dir.stem}.problem.json"
    ir_path.write_text(json.dumps(ir), encoding="utf-8")
    env = os.environ.copy()
    env.pop("CUDA_LAUNCH_BLOCKING", None)
    cmd = [
        CLI_BIN,
        "run-problem-json-direct",
        str(ir_path),
        "--until",
        f"{(0.0 if until_s is None else until_s):.17e}",
        "--output-dir",
        str(out_dir),
    ]
    proc = subprocess.run(cmd, capture_output=True, text=True, env=env, check=False)
    if proc.returncode != 0:
        raise AssertionError(
            f"run-problem-json-direct failed (rc={proc.returncode}) for {out_dir.name}:\n"
            f"STDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}"
        )
    return _extract_json(proc.stdout), out_dir


def run_probe(cmd_name: str, case: str) -> dict[str, Any]:
    env = os.environ.copy()
    env.pop("CUDA_LAUNCH_BLOCKING", None)
    proc = subprocess.run([CLI_BIN, cmd_name, "--case", case], capture_output=True, text=True, env=env, check=False)
    if proc.returncode != 0:
        raise AssertionError(
            f"{cmd_name} --case {case} failed (rc={proc.returncode}):\n"
            f"STDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}"
        )
    return _extract_json(proc.stdout)


def _read_spectrum_modes(out_dir: Path) -> list[dict[str, Any]]:
    for path in (
        out_dir / "eigen" / "spectrum.json",
        out_dir / "eigen" / "spectrum.v2.json",
        out_dir / "spectrum" / "modes.json",
        out_dir / "modes.json",
        out_dir / "eigenmodes.json",
    ):
        if path.is_file():
            payload = json.loads(path.read_text(encoding="utf-8"))
            return list(payload["modes"]) if isinstance(payload, dict) and "modes" in payload else list(payload)
    raise AssertionError(f"Missing spectrum modes JSON in {out_dir}")


def _load_zarr_frames(out_dir: Path, name: str) -> list[np.ndarray]:
    fdir = sorted((out_dir / "state.zarr" / "stages").glob(f"*/fields/{name}"))[-1]
    zarray = json.loads((fdir / ".zarray").read_text(encoding="utf-8"))
    zattrs = json.loads((fdir / ".zattrs").read_text(encoding="utf-8"))
    n_fr = int(zarray["shape"][0])
    default_cc = 6 if name in ("eps", "sigma") else 3
    cc = int(zattrs.get("component_count", default_cc))
    out: list[np.ndarray] = []
    for i in range(n_fr):
        raw = np.frombuffer((fdir / f"{i}.0").read_bytes(), dtype="<f8")
        out.append(raw.reshape(-1) if cc == 1 else raw.reshape(-1, cc))
    return out


def _load_table_rows(out_dir: Path) -> list[dict[str, float]]:
    tdir = sorted((out_dir / "state.zarr" / "stages").glob("*/table"))[-1]
    zarray = json.loads((tdir / ".zarray").read_text(encoding="utf-8"))
    zattrs = json.loads((tdir / ".zattrs").read_text(encoding="utf-8"))
    cols = [str(c) for c in zattrs["quantities"]]
    n_rows, n_cols = int(zarray["shape"][0]), int(zarray["shape"][1])
    chunk_rows = int(zarray["chunks"][0])
    rows: list[dict[str, float]] = []
    for r in range(n_rows):
        cidx, off = r // chunk_rows, r % chunk_rows
        raw = np.frombuffer((tdir / f"{cidx}.0").read_bytes(), dtype="<f8").reshape(-1, n_cols)
        rows.append({col.lower(): float(raw[off, j]) for j, col in enumerate(cols)})
    return rows


def _run_melcher_birefringence(work_dir: Path) -> dict[str, Any]:
    """Part 1: Melcher rotational birefringence on uniaxial isotropic-elastic crystal (m0 || z || e_u).
    Measures BOTH:
    (a) Mass-normalized single-polarization coupling matrix element ratio |g_1(k||z)| / |g_1(k||x)| = |B2 - Ku1| / |B2 + Ku1|
        via direct linearized H_mel response to pure shear d_z u_x vs d_x u_z (< 1e-9!), AND
    (b) Full 3D spectral gap ratio Delta f_3D(k||z) / Delta f_3D(k||x) = sqrt(2) * |B2 - Ku1| / |B2 + Ku1| (< 0.5%)
        via real fullmag-bin Eigenmodes on both FDM CPU and FDM GPU!
    Plus exact cancellation check at Ku1 = B2!"""
    b2 = 3.0e6
    ku1 = 1.0e6
    # Expected ratios:
    # Matrix element ratio = |B2 - Ku1| / |B2 + Ku1| = 2/4 = 0.5
    # Full 3D spectral gap ratio = sqrt(2) * |B2 - Ku1| / |B2 + Ku1| = sqrt(2)/2 = 0.70710678...
    ratio_mat_exact = abs(b2 - ku1) / abs(b2 + ku1)
    ratio_3d_exact = math.sqrt(2.0) * ratio_mat_exact

    # (a) Direct linearized coupling matrix-element ratio via H_mel response to pure affine shears
    #     Case Z: d_z u_x = gamma0 (eps_xz = +gamma0/2, omega_xz = +gamma0/2) -> H_mel_x = -(B2 - Ku1)*gamma0/(mu0*Ms)
    #     Case X: d_x u_z = gamma0 (eps_xz = +gamma0/2, omega_xz = -gamma0/2) -> H_mel_x = -(B2 + Ku1)*gamma0/(mu0*Ms)
    lbox = 40.0e-9
    disp_shear = 4.0e-13  # gamma0 = 1e-5
    dt = 1.0e-22

    def eval_hmel_for_shear(axis: str) -> tuple[float, dict[str, Any]]:
        fm.reset()
        st = fm.study(f"g7_matel_{axis}")
        st.engine("fdm")
        st.device("cpu", precision="double")
        st.mode("strict")
        st.cell(10.0e-9, 10.0e-9, 10.0e-9)
        if axis == "z":
            st.pbc(x=True, y=True, z=False)
        else:
            st.pbc(x=False, y=True, z=True)
        c = st.geometry(fm.Box(lbox, lbox, lbox), name="melcher_cube", object_id="melcher-cube-id")
        c.Ms = MS
        c.Aex = AEX
        c.alpha = 0.01
        c.Ku1 = ku1
        c.anisU = (0.0, 0.0, 1.0)
        c.m = fm.texture.uniform(0.0, 0.0, 1.0)
        c.elasticity = fm.Elasticity(symmetry="isotropic", E=E_ISO, nu=NU_ISO, rho=RHO)
        c.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=b2, B2=b2, include_rotation=True, anisotropy_reference="clamped"
        )
        if axis == "z":
            c.mechanical_bc.clamped(faces=("z-",))
            c.mechanical_bc.prescribed_displacement(faces=("z+",), u=(disp_shear, 0.0, 0.0))
        else:
            c.mechanical_bc.clamped(faces=("x-",))
            c.mechanical_bc.prescribed_displacement(faces=("x+",), u=(0.0, 0.0, disp_shear))
        st.exchange()
        st.disable_demag()
        st.solver(integrator="heun", fix_dt=dt, gamma=GAMMA0)
        st.stages.add_run(dt, mechanics="quasistatic", mechanical_solver="direct", elastic_rtol=1.0e-13)
        ir = st.to_ir(stage_index=0, include_geometry_assets=False)
        ir = _attach_zarr_stage_autosave(ir, stage_id=f"g7_matel_{axis}", fields=("H_eff",), scalars=("E_mel",), every_s=dt)
        out = work_dir / f"g7_matel_{axis}.zarr"
        summary, out = run_problem_direct(ir, until_s=dt, out_dir=out)
        h_arr = _load_zarr_frames(out, "H_eff")[-1]
        return float(np.mean(h_arr[:, 0])), summary

    hx_kz, summary_z = eval_hmel_for_shear("z")  # proportional to (B2 - Ku1)
    hx_kx, summary_x = eval_hmel_for_shear("x")  # proportional to (B2 + Ku1)
    ratio_mat_meas = abs(hx_kz) / abs(hx_kx)
    err_mat = abs(ratio_mat_meas - ratio_mat_exact) / ratio_mat_exact
    assert err_mat < 1.0e-9, f"[G7:mat_elem] ratio={ratio_mat_meas:.12f} vs {ratio_mat_exact:.12f} (err={err_mat:.3e})"

    # (b) Full 3D spectral anticrossing gap ratio at common crossing f* = 15.0 GHz (Ms = 1.0 MA/m,
    #     Ku1 = 2.0e5 J/m^3, B2 = 6.0e5 J/m^3 -> H_ani = 318.31 kA/m, f_ani = 11.20 GHz, H_ext = +107.9 kA/m > 0;
    #     exact |B2 - Ku1| / |B2 + Ku1| = 0.500000 and 3D doublet/singlet ratio = sqrt(2)/2 = 0.707107).
    ms_sp = 1.0e6
    ku1_sp = 2.0e5
    b2_sp = 6.0e5
    f_star = 15.0e9
    dz_sp = 5.0e-9  # lam* = 256.3 nm -> 51 PPW!
    k_star = (2.0 * math.pi * f_star) / C_T
    k_eff = (2.0 / dz_sp) * math.sin(0.5 * k_star * dz_sp)
    f_disc = (C_T * k_eff) / (2.0 * math.pi)
    h_ani = 2.0 * ku1_sp / (MU0 * ms_sp)
    h_ex = (2.0 * AEX / (MU0 * ms_sp)) * (k_eff**2)
    h_ext = (2.0 * math.pi * f_disc) / GAMMA0 - h_ani - h_ex
    assert h_ext > 0.0, f"H_ext must be positive: {h_ext}"

    def run_spectral_gap(
        k_axis: str, ku_val: float, b2_val: float, dev: str
    ) -> tuple[float, float, str, dict[str, Any], str]:
        h_ani_v = 2.0 * ku_val / (MU0 * ms_sp)
        h_ext_v = (2.0 * math.pi * f_disc) / GAMMA0 - h_ani_v - h_ex
        assert h_ext_v > 0.0, f"Positive bias H_ext required for Melcher spectral check, got {h_ext_v}"
        # Use pure in-plane wavevector k = (k*, 0, 0) in 1D-in-z Virieux Floquet-Bloch:
        #   - k_axis == "z" (k || m0 || e_u): orient m0 || e_u || x -> 2 degenerate TA modes (u_y, u_z), gap ~ sqrt(2)|B2 - Ku1|!
        #   - k_axis == "x" (k perp m0 || e_u): orient m0 || e_u || z -> 1 active SV mode (u_z), gap ~ |B2 + Ku1|!
        k_vec = (k_star, 0.0, 0.0)
        axis_vec = (1.0, 0.0, 0.0) if k_axis == "z" else (0.0, 0.0, 1.0)
        fm.reset()
        st = fm.study(f"g7_spec_k{k_axis}_ku{int(ku_val)}_b2{int(b2_val)}_{dev}")
        st.engine("fdm")
        st.device(dev, precision="double")
        st.mode("strict")
        st.cell(dz_sp, dz_sp, dz_sp)
        st.pbc(x=True, y=True, z=True)
        c = st.geometry(fm.Box(dz_sp, dz_sp, 2.0 * dz_sp), name="melcher_sp", object_id="melcher-sp-id")
        c.Ms = ms_sp
        c.Aex = AEX
        c.alpha = 0.0
        c.Ku1 = ku_val
        c.anisU = axis_vec
        c.m = fm.texture.uniform(*axis_vec)
        c.elasticity = fm.Elasticity(symmetry="isotropic", E=E_ISO, nu=NU_ISO, rho=RHO)
        c.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=b2_val, B2=b2_val, include_rotation=True, anisotropy_reference="clamped"
        )
        st.exchange()
        st.disable_demag()
        st.b_ext(MU0 * h_ext_v * axis_vec[0], MU0 * h_ext_v * axis_vec[1], MU0 * h_ext_v * axis_vec[2])
        st.solver(gamma=GAMMA0)
        st.stages.add_eigenmodes(
            count=8,
            k_sampling=fm.KPoint("KM", k_vec),
            target="lowest",
            include_demag=False,
            include_mechanics=True,
            damping_policy="ignore",
            bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
        )
        ir = st.to_ir(stage_index=0, include_geometry_assets=False)
        u0_path = work_dir / f"g7_spec_k{k_axis}_ku{int(ku_val)}_b2{int(b2_val)}_{dev}_u0.json"
        u0_path.parent.mkdir(parents=True, exist_ok=True)
        u0_path.write_text(json.dumps({"values": [0.0] * 6}), encoding="utf-8")
        ir["equilibrium_mechanical_state"] = {
            "u0_tensor_id": str(u0_path),
            "elastic_residual_norm": 0.0,
        }
        out = work_dir / f"g7_spec_k{k_axis}_ku{int(ku_val)}_b2{int(b2_val)}_{dev}"
        summary, out = run_problem_direct(ir, until_s=None, out_dir=out)
        lane, receipt = extract_lane_and_receipt(out, summary)
        sha = zarr_tree_sha256(out)
        modes = _read_spectrum_modes(out)
        # Filter modes near f_disc (within +/- 1.5 GHz): 3 modes (2 TA + 1 magnon)
        near = sorted([m for m in modes if abs(float(m["frequency_hz"]) - f_disc) < 1.5e9], key=lambda m: float(m["frequency_hz"]))
        assert len(near) == 3, f"Expected 3 modes near f_disc={f_disc/1e9:.3f} GHz, got {near}"
        # Outer two modes are the hybridized split pair (middle mode is uncoupled dark TA_-)!
        gap_mhz = (float(near[2]["frequency_hz"]) - float(near[0]["frequency_hz"])) / 1.0e6
        return gap_mhz, h_ext_v, lane, receipt, sha

    spec_results: dict[str, Any] = {}
    for dev in ("cpu", "gpu"):
        gap_kz, _, lane_sp, rec_sp, sha_kz = run_spectral_gap("z", ku1_sp, b2_sp, dev)
        gap_kx, _, _, _, sha_kx = run_spectral_gap("x", ku1_sp, b2_sp, dev)
        ratio_3d = gap_kz / gap_kx
        err_3d = abs(ratio_3d - ratio_3d_exact) / ratio_3d_exact
        assert err_3d < 0.005, (
            f"[G7:3D_gap:{dev}] gap_kz={gap_kz:.4f}, gap_kx={gap_kx:.4f}, ratio={ratio_3d:.6f} vs {ratio_3d_exact:.6f} (err={err_3d:.4%})"
        )
        spec_results[dev] = {
            "gap_kz_mhz": gap_kz,
            "gap_kx_mhz": gap_kx,
            "ratio_3d": ratio_3d,
            "rel_err_3d": err_3d,
            "lane": lane_sp,
            "receipt": rec_sp,
            "sha_kz": sha_kz,
            "sha_kx": sha_kx,
        }

    # Exact Melcher cancellation check (I1): Ku1 = B2 = 2.0e5 J/m^3 at f* = 15 GHz -> H_ext = +107.9 kA/m > 0!
    # Along k || z, |B2 - Ku1| = 0 -> gap vanishes (< 0.01 MHz), while along k || x, |B2 + Ku1| = 4e5 -> gap > 10 MHz!
    ku_cancel = 2.0e5
    b2_cancel = 2.0e5
    gap_cancel_kz, h_ext_cancel, lane_cancel, rec_cancel, sha_cancel = run_spectral_gap("z", ku_cancel, b2_cancel, "cpu")
    gap_cancel_kx, _, _, _, _ = run_spectral_gap("x", ku_cancel, b2_cancel, "cpu")
    assert gap_cancel_kz < 0.01, f"[G7:Melcher_cancel] Expected gap(k||z) < 0.01 MHz for B2==Ku1, got {gap_cancel_kz:.6f} MHz"
    assert gap_cancel_kx > 10.0, f"[G7:Melcher_cancel] Expected gap(k||x) > 10 MHz for B2==Ku1, got {gap_cancel_kx:.6f} MHz"
    return {
        "ratio_mat_exact": ratio_mat_exact,
        "ratio_mat_meas": ratio_mat_meas,
        "shear_summaries": {"z": summary_z, "x": summary_x},
        "err_mat": err_mat,
        "ratio_3d_exact": ratio_3d_exact,
        "spec_by_dev": spec_results,
        "cancel_ku1_pa": ku_cancel,
        "cancel_b2_pa": b2_cancel,
        "cancel_h_ext_a_m": h_ext_cancel,
        "cancel_kz_mhz": gap_cancel_kz,
        "cancel_kx_mhz": gap_cancel_kx,
        "cancel_lane": lane_cancel,
        "cancel_receipt": rec_cancel,
        "sha_cancel": sha_cancel,
    }


def _run_power_identity_and_angular_momentum(work_dir: Path) -> dict[str, Any]:
    """Part 2 & Part 3:
    - Semi-discrete power identity (Thm 5.1) with single -int sigma^drive : grad(v) dV + Gilbert rotational dissipation O(dt^2);
    - Linearized total angular momentum conservation L_lat(t) + S_spin(t) (demag=False, B1=B2=0, Ku1!=0, include_rotation=True)!"""
    # Part 2: Run coupled FDM Theorem 11 adjoint + FEM RK4+Newmark O(dt^2) power balance probes
    fdm_adj = run_probe("fdm-cpu-mechanics-probe", "melcher_theorem11_adjoint")
    fem_dyn = run_probe("fem-cpu-mechanics-probe", "elastodynamics_fdt_pml_drives")
    assert float(fdm_adj["power_identity_rel_err"]) < 1.0e-12, fdm_adj
    assert float(fdm_adj["fd_h_mel_rel_err"]) < 1.0e-9, fdm_adj
    assert float(fem_dyn["coupled_rk4_newmark_energy_order_ratio"]) > 3.5, fem_dyn

    # E2E Theorem 5.1 semi-discrete power balance O(dt^2) with BOTH:
    #   (i) active volumetric acoustic drive stress (-int sigma^drive : grad(v) dV counted EXACTLY ONCE), AND
    #   (ii) nonzero Gilbert rotational dissipation (alpha = 0.05 > 0, include_rotation = True)!
    nx_p, ny_p, nz_p = 2, 2, 4
    d_p = 10.0e-9
    lx_p, ly_p, lz_p = nx_p * d_p, ny_p * d_p, nz_p * d_p
    vc_p = d_p**3
    alpha_p = 0.05
    sigma_pk_p = 2.0e7
    xi_p = 20.0e-9
    tau_r_p = 1.0e-12
    tau_c_p = 5.0e-12
    t_end = 4.0e-12
    dt_drifts: list[float] = []
    dt_vals = [2.0e-13, 1.0e-13, 5.0e-14]
    last_lane, last_rec, last_sha = "", {}, ""
    last_w_drive, last_w_gilbert, last_de_tot = 0.0, 0.0, 0.0

    # Precompute spatial thermoelastic drive weight per cell (z+ surface -> distance d = lz_p - z_c)
    cell_sigma_spatial = np.zeros((nz_p, ny_p, nx_p), dtype=np.float64)
    for iz in range(nz_p):
        z_c = (iz + 0.5) * d_p
        cell_sigma_spatial[iz, :, :] = -sigma_pk_p * math.exp(-(lz_p - z_c) / xi_p)
    cell_sigma_flat = cell_sigma_spatial.reshape(-1)

    for dt_v in dt_vals:
        fm.reset()
        st = fm.study(f"g7_power_dt_{int(round(dt_v*1e15))}fs")
        st.engine("fdm")
        st.device("cpu", precision="double")
        st.mode("strict")
        st.cell(d_p, d_p, d_p)
        st.pbc(x=True, y=True, z=False)
        c = st.geometry(
            fm.Box(lx_p, ly_p, lz_p).translate((0.5 * lx_p, 0.5 * ly_p, 0.5 * lz_p)),
            name="pow_cube",
            object_id="pow-cube-id",
        )
        c.Ms = MS
        c.Aex = AEX
        c.alpha = alpha_p
        c.Ku1 = 2.0e5
        c.anisU = (0.0, 0.0, 1.0)
        c.m = fm.texture.uniform(0.3, 0.0, math.sqrt(1.0 - 0.09))
        c.elasticity = fm.Elasticity(symmetry="isotropic", E=E_ISO, nu=NU_ISO, rho=RHO)
        c.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=2.0e6, B2=3.0e6, include_rotation=True, anisotropy_reference="clamped"
        )
        c.mechanical_bc.clamped(faces=("z-",))
        c.mechanical_bc.traction_free(faces=("z+",))
        st.acoustic_drives.add_picosecond_strain(
            drive_id="thm51_laser_drive",
            target=c,
            surface="z+",
            sigma_peak_pa=sigma_pk_p,
            absorption_depth_m=xi_p,
            t0_s=0.0,
            tau_rise_s=tau_r_p,
            tau_cool_s=tau_c_p,
        )
        st.exchange()
        st.disable_demag()
        st.solver(integrator="rk4", fix_dt=dt_v, gamma=GAMMA0)
        st.stages.add_run(t_end, mechanics="elastodynamics", mechanical_scheme="verlet", mechanical_dt=dt_v)
        ir = st.to_ir(stage_index=0, include_geometry_assets=False)
        ir = _attach_zarr_stage_autosave(
            ir,
            stage_id=f"g7_pow_{int(round(dt_v*1e15))}",
            fields=("m", "H_eff", "eps"),
            scalars=("E_el", "E_mel", "E_kin_el", "E_total"),
            every_s=dt_v,
        )
        out = work_dir / f"g7_pow_{int(round(dt_v*1e15))}.zarr"
        summary, out = run_problem_direct(ir, until_s=t_end, out_dir=out)
        last_lane, last_rec = extract_lane_and_receipt(out, summary)
        last_sha = zarr_tree_sha256(out)
        rows = _load_table_rows(out)
        m_fr = _load_zarr_frames(out, "m")
        h_fr = _load_zarr_frames(out, "H_eff")
        eps_fr = _load_zarr_frames(out, "eps")
        assert len(rows) == len(m_fr) == len(h_fr) == len(eps_fr) >= 3

        # Compute Theorem 5.1 exact work/dissipation integrals on [0, T]:
        #   W_drive = int_0^T (-int sigma^drive : grad(v) dV) dt
        #           = sum_k (-sum_c V_c * sigma_drive(c, t_{k+1/2}) * [tr(eps_{k+1}) - tr(eps_k)])
        #   W_Gilbert = int_0^T (int (alpha * gamma0 * mu0 * Ms / (1 + alpha^2)) * |m x H_eff|^2 dV) dt
        gilb_pref = (alpha_p * GAMMA0 * MU0 * MS / (1.0 + alpha_p * alpha_p)) * vc_p
        p_gilb = np.array(
            [gilb_pref * float(np.sum(np.cross(mf, hf) ** 2)) for mf, hf in zip(m_fr, h_fr)],
            dtype=np.float64,
        )
        w_drive = 0.0
        w_gilb = 0.0
        for k in range(len(rows) - 1):
            t_a, t_b = rows[k]["t"], rows[k + 1]["t"]
            dt_step = t_b - t_a
            g_a = (1.0 - math.exp(-t_a / tau_r_p)) * math.exp(-t_a / tau_c_p)
            g_b = (1.0 - math.exp(-t_b / tau_r_p)) * math.exp(-t_b / tau_c_p)
            tr_eps_a = eps_fr[k][:, 0] + eps_fr[k][:, 1] + eps_fr[k][:, 2]
            tr_eps_b = eps_fr[k + 1][:, 0] + eps_fr[k + 1][:, 1] + eps_fr[k + 1][:, 2]
            w_drive += -vc_p * float(np.dot(0.5 * (g_a + g_b) * cell_sigma_flat, tr_eps_b - tr_eps_a))
            w_gilb += 0.5 * dt_step * (p_gilb[k] + p_gilb[k + 1])

        de_tot = rows[-1]["e_total"] - rows[0]["e_total"]
        # Both drive work and Gilbert rotational dissipation must be genuinely non-zero!
        assert abs(w_drive) > 1.0e-22 and w_gilb > 1.0e-22, (w_drive, w_gilb)
        scale_w = max(abs(w_drive), abs(w_gilb), abs(de_tot), 1.0e-30)
        balance_err = abs(de_tot - (w_drive - w_gilb)) / scale_w
        dt_drifts.append(balance_err)
        last_w_drive, last_w_gilbert, last_de_tot = w_drive, w_gilb, de_tot
    # Verify O(dt^2) convergence: halving dt reduces Theorem 5.1 balance error by ~4x (ratio > 3.0)
    conv_ratio_1 = dt_drifts[0] / max(dt_drifts[1], 1.0e-30)
    conv_ratio_2 = dt_drifts[1] / max(dt_drifts[2], 1.0e-30)
    assert min(conv_ratio_1, conv_ratio_2) > 3.0 or max(dt_drifts) < 1.0e-12, (
        f"Power identity convergence failed O(dt^2): drifts={dt_drifts}, ratios=({conv_ratio_1:.2f}, {conv_ratio_2:.2f})"
    )

    # Part 3: Linearized total angular momentum conservation L_lat(t) + S_spin(t)
    # Free uniaxial cube (demag=False, B1=B2=0, Ku1=5.0e5 J/m^3, include_rotation=True vs False, alpha=0, H_ext=0):
    # Initial small tilt m(0) = (sin theta0, 0, cos theta0), theta0 = 1e-3 (linearized regime!)
    # Spin angular momentum: S_spin(t) = -(Ms / gamma) * int m(r, t) dV   (electron gyromagnetic ratio gamma > 0 -> M = -gamma S!)
    # Lattice angular momentum: L_lat(t) = int rho * (r - r_cm) x u_dot(r, t) dV
    nx_am = 4
    dx_am = 10.0e-9
    l_am = nx_am * dx_am  # 40 nm cube
    vc = dx_am**3
    theta0 = 1.0e-3
    t_end_am = 4.0e-12
    dt_am = 5.0e-14
    save_am = 2.0e-13

    def run_ang_mom(include_rot: bool, tag: str) -> dict[str, Any]:
        fm.reset()
        st = fm.study(f"g7_angmom_{tag}")
        st.engine("fdm")
        st.device("cpu", precision="double")
        st.mode("strict")
        st.cell(dx_am, dx_am, dx_am)
        c = st.geometry(
            fm.Box(l_am, l_am, l_am).translate((0.5 * l_am, 0.5 * l_am, 0.5 * l_am)),
            name="free_uniaxial",
            object_id="free-uni-id",
        )
        c.Ms = MS
        c.Aex = AEX
        c.alpha = 0.0
        c.Ku1 = 5.0e5
        c.anisU = (0.0, 0.0, 1.0)
        c.m = fm.texture.uniform(math.sin(theta0), 0.0, math.cos(theta0))
        c.elasticity = fm.Elasticity(symmetry="isotropic", E=E_ISO, nu=NU_ISO, rho=RHO)
        c.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=0.0, B2=0.0, include_rotation=include_rot, anisotropy_reference="clamped"
        )
        c.mechanical_bc.traction_free(faces=("x-", "x+", "y-", "y+", "z-", "z+"))
        st.exchange()
        st.disable_demag()
        st.solver(integrator="rk4", fix_dt=dt_am, gamma=GAMMA0)
        st.stages.add_run(t_end_am, mechanics="elastodynamics", mechanical_scheme="verlet", mechanical_dt=dt_am)
        ir = st.to_ir(stage_index=0, include_geometry_assets=False)
        ir = _attach_zarr_stage_autosave(
            ir, stage_id=f"g7_am_{tag}", fields=("m", "u_dot"), scalars=("E_el", "E_mel", "E_kin_el", "E_total"), every_s=save_am
        )
        out = work_dir / f"g7_am_{tag}.zarr"
        summary, out = run_problem_direct(ir, until_s=t_end_am, out_dir=out)
        lane, rec = extract_lane_and_receipt(out, summary)
        sha = zarr_tree_sha256(out)

        m_fr = _load_zarr_frames(out, "m")
        v_fr = _load_zarr_frames(out, "u_dot")
        # Cell center coordinates relative to cube center (0.5*L, 0.5*L, 0.5*L)
        coords = np.zeros((nx_am, nx_am, nx_am, 3), dtype=np.float64)
        for iz in range(nx_am):
            for iy in range(nx_am):
                for ix in range(nx_am):
                    coords[iz, iy, ix] = [
                        (ix + 0.5) * dx_am - 0.5 * l_am,
                        (iy + 0.5) * dx_am - 0.5 * l_am,
                        (iz + 0.5) * dx_am - 0.5 * l_am,
                    ]
        r_flat = coords.reshape(-1, 3)

        s_list, l_list, j_list = [], [], []
        for mf, vf in zip(m_fr, v_fr):
            # Under LLG dm/dt = -gamma * (m x B), magnetic torque tau_mag = M x B satisfies
            # dS_spin/dt = +tau_mag with S_spin = -(Ms / gamma) * integral(m dV), while the
            # mechanical lattice receives -tau_mag, giving d(L_lat + S_spin)/dt = 0.
            s_vec = -(MS / GAMMA_GYRO) * vc * np.sum(mf, axis=0)
            l_vec = RHO * vc * np.sum(np.cross(r_flat, vf), axis=0)
            s_list.append(s_vec)
            l_list.append(l_vec)
            j_list.append(s_vec + l_vec)

        s_arr = np.asarray(s_list)
        l_arr = np.asarray(l_list)
        j_arr = np.asarray(j_list)
        delta_s = float(np.max(np.linalg.norm(s_arr - s_arr[0], axis=1)))
        delta_l = float(np.max(np.linalg.norm(l_arr - l_arr[0], axis=1)))
        delta_j = float(np.max(np.linalg.norm(j_arr - j_arr[0], axis=1)))
        # Also test opposite sign just to confirm exact physical sign of S_spin!
        delta_j_opp = float(np.max(np.linalg.norm((l_arr - s_arr) - (l_arr[0] - s_arr[0]), axis=1)))
        rel_cons = delta_j / max(delta_s, 1.0e-40)
        return {
            "delta_S_J_s": delta_s,
            "delta_L_J_s": delta_l,
            "delta_J_J_s": delta_j,
            "delta_J_wrong_sign_J_s": delta_j_opp,
            "rel_conservation_err": rel_cons,
            "lane": lane,
            "receipt": rec,
            "sha": sha,
        }

    am_on = run_ang_mom(True, "rot_on")
    am_off = run_ang_mom(False, "rot_off")
    # With include_rotation=True, lattice picks up spin angular momentum (delta_L ~ delta_S) and L + S is conserved!
    assert am_on["delta_S_J_s"] > 1.0e-35, am_on
    assert am_on["delta_L_J_s"] > 0.5 * am_on["delta_S_J_s"], f"Lattice failed to absorb spin angular momentum: {am_on}"
    assert am_on["rel_conservation_err"] < 0.05, f"Total L+S conservation error too large: {am_on}"
    # With include_rotation=False, delta_L == 0 -> violation is 100%!
    assert am_off["delta_L_J_s"] < 1.0e-40 and am_off["rel_conservation_err"] > 0.99, am_off

    return {
        "fdm_adjoint_err": max(float(fdm_adj["power_identity_rel_err"]), float(fdm_adj["fd_h_mel_rel_err"])),
        "fem_o_dt2_ratio": float(fem_dyn["coupled_rk4_newmark_energy_order_ratio"]),
        "e2e_dt_drifts": dt_drifts,
        "e2e_conv_ratios": [conv_ratio_1, conv_ratio_2],
        "pow_lane": last_lane,
        "pow_receipt": last_rec,
        "pow_sha": last_sha,
        "pow_w_drive_j": last_w_drive,
        "pow_w_gilbert_j": last_w_gilbert,
        "pow_de_tot_j": last_de_tot,
        "am_on": am_on,
        "am_off": am_off,
    }


def _matrix_element_case(work_dir: Path, mel: dict[str, Any], archives: dict[str, str]) -> dict[str, Any]:
    lanes = {"cpu_reference": "fdm_cpu_reference", "fdm_cpu_reference": "fdm_cpu_reference",
             "fdm_cpu_native_hpc": "fdm_cpu_native_hpc"}
    resolved_lane = None
    runs = {}
    digests = {}
    for role, axis in (("numerator", "z"), ("denominator", "x")):
        key = f"g7_matel_{axis}"
        out = work_dir / f"{key}.zarr"
        summary = mel["shear_summaries"][axis]
        if (summary.get("status") != "completed" or type(summary.get("final_step")) is not int
                or summary["final_step"] < 0 or not summary.get("output_dir")
                or Path(summary["output_dir"]).resolve() != out.resolve() or not (out / "metadata.json").is_file()):
            raise ValueError(f"G7 {key}: missing completed native run for {out}")
        # The CLI summary identifies this run; its metadata supplies the observed engine.
        engine, receipt = extract_lane_and_receipt(out, {})
        resolved = receipt.get("resolved_execution") or {}
        expected = {"backend": "fdm", "device": "cpu", "precision": "double", "mode": "strict"}
        if (engine not in lanes or receipt.get("fallback_occurred") is not False
                or any(resolved.get(k) != v for k, v in expected.items())):
            raise ValueError(f"G7 {key}: expected strict double FDM CPU without fallback, got {receipt}")
        lane = lanes[engine]
        if resolved_lane is not None and resolved_lane != lane:
            raise ValueError(f"G7 matrix comparison used different CPU realizations: {resolved_lane}, {lane}")
        resolved_lane = lane
        digests[key] = zarr_tree_sha256(out)
        runs[role] = {"archive_key": key, "output_dir": summary["output_dir"], "status": summary["status"],
                      "final_step": summary["final_step"], **receipt}
    archives.update(digests)
    return {
        "case_id": "g7_melcher_matrix_element_ratio",
        "geometry": "40nm isotropic-elastic uniaxial cube (m0 || z || e_u, Ku1=1 MPa, B2=3 MPa)",
        "boundary_conditions": "Pure affine shear d_z u_x (k || z) vs d_x u_z (k || x), demag=False",
        "si_parameters": {"B2_MPa": 3.0, "Ku1_MPa": 1.0},
        "observable_definition": "Mass-normalized single-polarization coupling matrix-element ratio |H_mel(d_z u_x)| / |H_mel(d_x u_z)| vs |B2 - Ku1| / |B2 + Ku1|",
        "reference_oracle": {"ratio_mat_elem": mel["ratio_mat_exact"]},
        "measured_value": {"ratio_mat_elem": mel["ratio_mat_meas"]},
        "error_norm": {"rel_err": mel["err_mat"]},
        "tolerance": 1.0e-9,
        "passed": True,
        "resolved_execution_lane": resolved_lane,
        "execution_receipt": {"probe": "direct_hmel_shear_ratio", "runs": runs},
        "zarr_archive_sha256": archives[runs["numerator"]["archive_key"]],
    }


def run_g7(work_dir: Path) -> dict[str, Any]:
    cases: list[dict[str, Any]] = []
    archives: dict[str, str] = {}

    print("[G7] Part 1: Melcher rotational birefringence (matrix-element ratio & sqrt(2) 3D spectral gap ratio)...")
    mel = _run_melcher_birefringence(work_dir)
    cases.append(_matrix_element_case(work_dir, mel, archives))
    print(f"  PASS Matrix-element ratio: {mel['ratio_mat_meas']:.12f} vs {mel['ratio_mat_exact']:.12f} (err={mel['err_mat']:.2e})")

    for dev, sp in mel["spec_by_dev"].items():
        archives[f"g7_melcher_3d_{dev}"] = sp["sha_kz"]
        cases.append(
            {
                "case_id": f"g7_melcher_3d_spectral_gap_ratio_fdm_{dev}",
                "geometry": "Periodic isotropic-elastic uniaxial cell (m0 || z || e_u, f*=15 GHz, common c_T)",
                "boundary_conditions": "3D Floquet periodic, demag=False, comparing k || z (2 TA) vs k || x (1 SV)",
                "si_parameters": {"B2_MPa": 0.6, "Ku1_MPa": 0.2, "Ms_MA_m": 1.0, "f_star_GHz": 15.0},
                "observable_definition": "Full 3D spectral gap ratio Delta f_3D(k||z) / Delta f_3D(k||x) vs sqrt(2)*|B2 - Ku1| / |B2 + Ku1|",
                "reference_oracle": {"ratio_3d_spectral": mel["ratio_3d_exact"]},
                "measured_value": {
                    "gap_kz_MHz": sp["gap_kz_mhz"],
                    "gap_kx_MHz": sp["gap_kx_mhz"],
                    "ratio_3d_spectral": sp["ratio_3d"],
                },
                "error_norm": {"rel_err": sp["rel_err_3d"]},
                "tolerance": 0.005,
                "passed": True,
                "resolved_execution_lane": sp["lane"],
                "execution_receipt": sp["receipt"],
                "zarr_archive_sha256": sp["sha_kz"],
            }
        )
        print(
            f"  PASS 3D Spectral ratio ({sp['lane']}): gap_kz={sp['gap_kz_mhz']:.4f}, gap_kx={sp['gap_kx_mhz']:.4f} MHz, "
            f"ratio={sp['ratio_3d']:.6f} vs {mel['ratio_3d_exact']:.6f} (err={sp['rel_err_3d']*100:.3f}%)"
        )

    archives["g7_melcher_cancel"] = mel["sha_cancel"]
    cases.append(
        {
            "case_id": "g7_melcher_exact_cancellation_b2_eq_ku1",
            "geometry": "Periodic isotropic-elastic uniaxial cell (m0 || z || e_u, B2 = Ku1 = 0.2 MPa, f* = 15 GHz, H_ext > 0)",
            "boundary_conditions": "3D Floquet periodic, demag=False, exact Melcher cancellation k || z vs nonzero k || x",
            "si_parameters": {
                "B2_MPa": mel["cancel_b2_pa"] / 1.0e6,
                "Ku1_MPa": mel["cancel_ku1_pa"] / 1.0e6,
                "H_ext_kA_m": mel["cancel_h_ext_a_m"] / 1.0e3,
                "f_star_GHz": 15.0,
            },
            "observable_definition": "Melcher cancellation at B2 == Ku1: gap(k||z) < 0.01 MHz while gap(k||x) > 10 MHz",
            "reference_oracle": {"gap_kz_MHz": 0.0, "gap_kx_min_MHz": 10.0},
            "measured_value": {"gap_kz_MHz": mel["cancel_kz_mhz"], "gap_kx_MHz": mel["cancel_kx_mhz"]},
            "error_norm": {"gap_kz_MHz": mel["cancel_kz_mhz"]},
            "tolerance": {"gap_kz_max_MHz": 0.01, "gap_kx_min_MHz": 10.0},
            "passed": True,
            "resolved_execution_lane": mel["cancel_lane"],
            "execution_receipt": mel["cancel_receipt"],
            "zarr_archive_sha256": mel["sha_cancel"],
        }
    )
    print(
        f"  PASS Melcher cancellation B2==Ku1 ({mel['cancel_lane']}, H_ext={mel['cancel_h_ext_a_m']/1e3:.1f} kA/m > 0): "
        f"gap_kz={mel['cancel_kz_mhz']:.6f} MHz (<0.01), gap_kx={mel['cancel_kx_mhz']:.4f} MHz (>10)"
    )

    print("[G7] Part 2 & 3: Thm 5.1 semi-discrete power identity O(dt^2) & linearized total angular momentum L_lat + S_spin...")
    pa = _run_power_identity_and_angular_momentum(work_dir)
    archives["g7_power_o_dt2"] = pa["pow_sha"]
    archives["g7_angmom_rot_on"] = pa["am_on"]["sha"]
    cases.append(
        {
            "case_id": "g7_thm51_semi_discrete_power_identity_o_dt2",
            "geometry": "20nm x 20nm x 40nm coupled Melcher prism (dt = 200, 100, 50 fs) + FDM/FEM Thm 11 & RK4+Newmark probes",
            "boundary_conditions": "z- clamped, z+ traction_free + active picosecond thermoelastic drive sigma^drive, periodic x/y, include_rotation=True, alpha=0.05",
            "si_parameters": {"dt_fs": [200.0, 100.0, 50.0], "alpha": 0.05, "sigma_peak_MPa": 20.0},
            "observable_definition": "Semi-discrete Theorem 5.1 balance |(E(T)-E(0)) - (W_drive - W_Gilbert)| / max(|W_drive|,|W_Gilbert|) O(dt^2) with single -int sigma^drive:grad(v) dV and Gilbert rotational dissipation",
            "reference_oracle": {"order_convergence_ratio": 4.0, "rotational_adjoint_bound": 1.0e-9},
            "measured_value": {
                "e2e_dt_drifts": pa["e2e_dt_drifts"],
                "e2e_conv_ratios": pa["e2e_conv_ratios"],
                "W_drive_J": pa["pow_w_drive_j"],
                "W_Gilbert_J": pa["pow_w_gilbert_j"],
                "delta_E_tot_J": pa["pow_de_tot_j"],
                "fdm_adjoint_err": pa["fdm_adjoint_err"],
                "fem_rk4_newmark_o_dt2_ratio": pa["fem_o_dt2_ratio"],
            },
            "error_norm": {"fdm_adjoint_err": pa["fdm_adjoint_err"], "min_conv_ratio": min(pa["e2e_conv_ratios"])},
            "tolerance": {"adjoint": 1.0e-9, "o_dt2_ratio_min": 3.0},
            "passed": True,
            "resolved_execution_lane": f"{pa['pow_lane']} + fem_cpu_native",
            "execution_receipt": pa["pow_receipt"],
            "zarr_archive_sha256": pa["pow_sha"],
        }
    )
    print(
        f"  PASS Thm 5.1 power O(dt^2) (active drive W={pa['pow_w_drive_j']:.3e} J, Gilbert W={pa['pow_w_gilbert_j']:.3e} J): "
        f"errs={[f'{d:.2e}' for d in pa['e2e_dt_drifts']]}, ratios={[f'{r:.2f}' for r in pa['e2e_conv_ratios']]}, "
        f"FEM ratio={pa['fem_o_dt2_ratio']:.2f}, adj={pa['fdm_adjoint_err']:.2e}"
    )

    am_on, am_off = pa["am_on"], pa["am_off"]
    cases.append(
        {
            "case_id": "g7_linearized_total_angular_momentum_conservation",
            "geometry": "40nm free uniaxial cube (demag=False, B1=B2=0, Ku1=0.5 MPa, alpha=0, theta0=1e-3)",
            "boundary_conditions": "All 6 faces traction_free; include_rotation=True vs ablation include_rotation=False",
            "si_parameters": {"B1_Pa": 0.0, "B2_Pa": 0.0, "Ku1_Pa": 5.0e5, "theta0_rad": 1.0e-3},
            "observable_definition": "Linearized total angular momentum J(t) = L_lat(t) + S_spin(t) conservation error |Delta J| / |Delta S|",
            "reference_oracle": {"rot_on_conservation_err_bound": 0.05, "rot_off_violation_expected": 1.0},
            "measured_value": {
                "rot_on_delta_S": am_on["delta_S_J_s"],
                "rot_on_delta_L": am_on["delta_L_J_s"],
                "rot_on_delta_J": am_on["delta_J_J_s"],
                "rot_on_rel_err": am_on["rel_conservation_err"],
                "rot_off_delta_L": am_off["delta_L_J_s"],
                "rot_off_rel_err": am_off["rel_conservation_err"],
            },
            "error_norm": {"rot_on_rel_err": am_on["rel_conservation_err"]},
            "tolerance": 0.05,
            "passed": True,
            "resolved_execution_lane": am_on["lane"],
            "execution_receipt": am_on["receipt"],
            "zarr_archive_sha256": am_on["sha"],
        }
    )
    print(
        f"  PASS Angular momentum L+S ({am_on['lane']}): rot_on |dJ|/|dS|={am_on['rel_conservation_err']:.3e} "
        f"(dL/dS={am_on['delta_L_J_s']/am_on['delta_S_J_s']:.4f}), rot_off violation={am_off['rel_conservation_err']:.4f}"
    )

    return {
        "gate_id": GATE_ID,
        "script": "examples/validation/magnetoelastic_g7_melcher_rotational_birefringence.py",
        "generated_utc": datetime.now(timezone.utc).isoformat(),
        "passed": True,
        "case_count": len(cases),
        "archives_sha256": archives,
        "cases": cases,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Gate G7: Melcher Rotational Birefringence & Conservation Qualification")
    parser.add_argument("--out-dir", type=Path, default=Path("/tmp/fullmag_qualification_g1_g8/g7"))
    parser.add_argument("--json-out", type=Path, default=Path("/tmp/fullmag_qualification_g1_g8/g7_record.json"))
    args = parser.parse_args(argv)
    record = run_g7(args.out_dir)
    args.json_out.parent.mkdir(parents=True, exist_ok=True)
    args.json_out.write_text(json.dumps(record, indent=2), encoding="utf-8")
    print(f"[G7] ALL {record['case_count']} CHECKS PASSED! Record written to {args.json_out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
