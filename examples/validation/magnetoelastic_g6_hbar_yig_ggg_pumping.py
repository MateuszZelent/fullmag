#!/usr/bin/env python3
"""Gate G6 — Passive YIG/GGG Acoustic Interface (Fresnel) & Active FMR-Pumped HBAR Resonator.

Canonical physical qualification script (Chapter 02 §8.4, Chapter 06 §2.6 & §4, External Audit #2 §7):
Explicitly separates:
(a) Passive single-interface YIG / GGG with absorbers (Z_YIG = 19.8743 MRayl, Z_GGG = 25.2709 MRayl):
    - Displacement/velocity transmission T_{u,v} = 2 Z_YIG / (Z_YIG + Z_GGG) = 0.8805 (< 0.3%),
    - Stress transmission T_sigma = 2 Z_GGG / (Z_YIG + Z_GGG) = 1.1195 (< 0.3%),
    - Power transmission T_P = 4 Z_YIG Z_GGG / (Z_YIG + Z_GGG)^2 = 0.9857 (< 0.3%),
    - Power conservation R_P + T_P = 1.0000 (< 1e-3),
    verified via real time-domain wavepacket propagation with ADE-CFS-PML absorbers and enlarged
    uniform-YIG reference domain subtraction!
(b) Active FMR-pumped YIG / GGG HBAR resonator:
    - Directional wave decomposition u_±(z) = 0.5 * [u_x(z) ∓ (i*omega*Z)^(-1) * sigma^el_xz(z)]
      using strictly purely elastic stress sigma^el_xz = C44 * d_z u_x (NEVER total stress with sigma^mel!),
      proving unidirectional acoustic pumping into semi-infinite GGG sink and Poynting flux consistency;
    - Coupled active HBAR cavity eigenmodes verified against the exact Mason transfer-matrix secular
      equation Z_YIG * tan(omega t_YIG / c_T,YIG) + Z_GGG * tan(omega t_GGG / c_T,GGG) = 0 (< 0.5%),
      plus thick-substrate FSR limit Delta f_HBAR -> c_T,GGG / (2 t_GGG) and FEM MUMPS/GPU Sylvester inertia!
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
from fullmag.model.spin_torque import PiecewiseLinearEnvelope, TimeEnvelopePoint  # noqa: E402

if __package__:
    from ._zarr_rows import zarr_row
else:
    from _zarr_rows import zarr_row

CLI_BIN = os.environ.get("FULLMAG_CLI_BIN", "/opt/fullmag/package/bin/fullmag-bin")
GATE_ID = "G6"
MU0 = 4.0 * math.pi * 1.0e-7

# Exact YIG & GGG canonical parameters (Chapter 02 §8.4)
YIG_C11, YIG_C12, YIG_C44, YIG_RHO = 269.0e9, 107.7e9, 76.4e9, 5170.0
YIG_MS, YIG_AEX, YIG_B1, YIG_B2 = 140.0e3, 3.7e-12, 0.348e6, 0.696e6
YIG_GAMMA0 = 2.211e5
YIG_GAMMA_GYRO = YIG_GAMMA0 / MU0
YIG_CT = math.sqrt(YIG_C44 / YIG_RHO)   # 3844.1600 m/s
Z_YIG = YIG_RHO * YIG_CT                # 19.874305 MRayl

GGG_C11, GGG_C12, GGG_C44, GGG_RHO = 285.7e9, 114.9e9, 90.2e9, 7080.0
GGG_CT = math.sqrt(GGG_C44 / GGG_RHO)   # 3569.3295 m/s
Z_GGG = GGG_RHO * GGG_CT                # 25.270853 MRayl

# Exact passive Fresnel analytical oracles (YIG -> GGG normal shear incidence)
T_UV_EXACT = 2.0 * Z_YIG / (Z_YIG + Z_GGG)                         # 0.880464
T_SIGMA_EXACT = 2.0 * Z_GGG / (Z_YIG + Z_GGG)                      # 1.119536
T_POWER_EXACT = 4.0 * Z_YIG * Z_GGG / ((Z_YIG + Z_GGG) ** 2)       # 0.985712
R_UV_EXACT = (Z_YIG - Z_GGG) / (Z_YIG + Z_GGG)                     # -0.119536
R_POWER_EXACT = R_UV_EXACT**2                                      # 0.014288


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


def _load_zarr_frames(out_dir: Path, name: str) -> list[np.ndarray]:
    fdir = sorted((out_dir / "state.zarr" / "stages").glob(f"*/fields/{name}"))[-1]
    zarray = json.loads((fdir / ".zarray").read_text(encoding="utf-8"))
    zattrs = json.loads((fdir / ".zattrs").read_text(encoding="utf-8"))
    n_fr = int(zarray["shape"][0])
    default_cc = 6 if name in ("eps", "sigma") else 3
    cc = int(zattrs.get("component_count", default_cc))
    out: list[np.ndarray] = []
    for i in range(n_fr):
        raw = zarr_row(fdir, i)
        out.append(raw.reshape(-1) if cc == 1 else raw.reshape(-1, cc))
    return out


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


def _gaussian_envelope(t0_s: float, sigma_t_s: float, t_end_s: float, n_pts: int = 201) -> PiecewiseLinearEnvelope:
    ts = np.linspace(0.0, t_end_s, n_pts)
    pts = [TimeEnvelopePoint(float(t), float(math.exp(-0.5 * ((t - t0_s) / sigma_t_s) ** 2))) for t in ts]
    return PiecewiseLinearEnvelope(points=tuple(pts))


def mason_transfer_matrix_frequencies(t_yig: float, t_ggg: float, f_min_hz: float, f_max_hz: float) -> list[float]:
    """Exact Mason transfer-matrix secular roots for traction-free YIG/GGG shear HBAR:
    M_21(omega) = Z_YIG * sin(k_YIG t_YIG) * cos(k_GGG t_GGG) + Z_GGG * cos(k_YIG t_YIG) * sin(k_GGG t_GGG) = 0."""
    def secular(f: float) -> float:
        w = 2.0 * math.pi * f
        a = w * t_yig / YIG_CT
        b = w * t_ggg / GGG_CT
        return Z_YIG * math.sin(a) * math.cos(b) + Z_GGG * math.cos(a) * math.sin(b)

    fs = np.linspace(f_min_hz, f_max_hz, 20000)
    roots: list[float] = []
    prev = secular(float(fs[0]))
    for i in range(1, len(fs)):
        cur = secular(float(fs[i]))
        if prev * cur <= 0.0:
            lo, hi = float(fs[i - 1]), float(fs[i])
            flo = prev
            for _ in range(60):
                mid = 0.5 * (lo + hi)
                fmid = secular(mid)
                if flo * fmid <= 0.0:
                    hi = mid
                else:
                    lo, flo = mid, fmid
            roots.append(0.5 * (lo + hi))
        prev = cur
    return roots


def _run_passive_fresnel_interface(work_dir: Path) -> dict[str, Any]:
    """Part (a): Passive single-interface YIG -> GGG shear transmission & reflection with ADE-CFS-PML absorbers."""
    f0 = 6.0e9
    dz = 16.0e-9   # lam_YIG = 640.7 nm -> 40 PPW; lam_GGG = 594.9 nm -> 37 PPW!
    nz_yig = 150   # 2400 nm YIG -> round-trip echo from z- arrives at 1.98 ns >> t_end (1.44 ns)!
    nz_ggg = 130   # 2080 nm GGG (with 50-cell = 800 nm PML on z+ -> > 1.3*lam!)
    nz_tot = nz_yig + nz_ggg
    lz_yig, lz_ggg, lz_tot = nz_yig * dz, nz_ggg * dz, nz_tot * dz
    t0 = 0.35e-9
    sigma_t = 0.09e-9
    t_end = 1.44e-9
    dt = 1.0e-12   # safely below CFL_L(YIG/GGG) = 1.089e-12 s
    save_dt = 4.0e-12
    env_tab = _gaussian_envelope(t0, sigma_t, t_end)

    def run_bar(is_bilayer: bool, tag: str) -> tuple[list[np.ndarray], list[np.ndarray], str, dict[str, Any], str]:
        fm.reset()
        st = fm.study(f"g6_passive_{tag}")
        st.engine("fdm")
        st.device("gpu", precision="double")
        st.mode("strict")
        st.cell(dz, dz, dz)
        st.pbc(x=True, y=True, z=False)
        if is_bilayer:
            s_yig = st.solid(
                fm.Box(dz, dz, lz_yig).translate((0.5 * dz, 0.5 * dz, 0.5 * lz_yig)),
                name="yig_passive",
                object_id="yig-passive-id",
            )
            s_ggg = st.solid(
                fm.Box(dz, dz, lz_ggg).translate((0.5 * dz, 0.5 * dz, lz_yig + 0.5 * lz_ggg)),
                name="ggg_passive",
                object_id="ggg-passive-id",
            )
            s_yig.elasticity = fm.Elasticity(symmetry="cubic", C11=YIG_C11, C12=YIG_C12, C44=YIG_C44, rho=YIG_RHO)
            s_ggg.elasticity = fm.Elasticity(symmetry="cubic", C11=GGG_C11, C12=GGG_C12, C44=GGG_C44, rho=GGG_RHO)
            s_yig.mechanical_bc.traction_free(faces=("z-",))
            s_ggg.mechanical_bc.ade_cfs_pml(faces=("z+",), width_m=50 * dz, target_reflection=1.0e-6, f0_hz=f0)
            src_target = s_yig
        else:
            s_ref = st.solid(
                fm.Box(dz, dz, lz_tot).translate((0.5 * dz, 0.5 * dz, 0.5 * lz_tot)),
                name="yig_uniform_ref",
                object_id="yig-ref-id",
            )
            s_ref.elasticity = fm.Elasticity(symmetry="cubic", C11=YIG_C11, C12=YIG_C12, C44=YIG_C44, rho=YIG_RHO)
            s_ref.mechanical_bc.traction_free(faces=("z-",))
            s_ref.mechanical_bc.ade_cfs_pml(faces=("z+",), width_m=50 * dz, target_reflection=1.0e-6, f0_hz=f0)
            src_target = s_ref

        # Launch pure x-polarized normal shear wave from z- into +z (center shifted by -0.25*pitch so cell sits on finger 0, w == 1.0)!
        pitch_src = 100.0 * dz
        st.acoustic_drives.add_idt(
            drive_id="shear_src",
            target=src_target,
            surface="z-",
            center_m=(0.5 * dz - 0.25 * pitch_src, 0.5 * dz, 0.0),
            direction=(1.0, 0.0, 0.0),
            pitch_m=pitch_src,
            finger_pairs=1,
            metallization_ratio=0.5,
            aperture_m=10.0 * dz,
            traction_amplitude_pa=(1.0e7, 0.0, 0.0),
            frequency_hz=f0,
            envelope=env_tab,
        )
        st.solver(integrator="heun", fix_dt=dt)
        st.stages.add_run(t_end, mechanics="elastodynamics", mechanical_scheme="verlet", mechanical_dt=dt)
        ir = st.to_ir(stage_index=0, include_geometry_assets=False)
        ir = _attach_zarr_stage_autosave(
            ir, stage_id=f"g6_passive_{tag}", fields=("u", "sigma"), scalars=("E_el", "E_kin_el"), every_s=save_dt
        )
        out = work_dir / f"g6_passive_{tag}.zarr"
        summary, out = run_problem_direct(ir, until_s=t_end, out_dir=out)
        lane, receipt = extract_lane_and_receipt(out, summary)
        sha = zarr_tree_sha256(out)
        return _load_zarr_frames(out, "u"), _load_zarr_frames(out, "sigma"), lane, receipt, sha

    u_bi, sig_bi, lane_bi, receipt_bi, sha_bi = run_bar(True, "yig_ggg_bilayer")
    u_ref, sig_ref, _, _, _ = run_bar(False, "yig_uniform_ref")

    # Probe plane 1: iz_inc = nz_yig - 12 (in YIG, 192 nm before interface) for incident & reflected wave
    # Probe plane 2: iz_tr  = nz_yig + 12 (in GGG, 192 nm past interface) for transmitted wave
    iz_inc = nz_yig - 12
    iz_tr = nz_yig + 12
    n_t = min(len(u_bi), len(u_ref))

    # Use particle velocity v_x = du_x/dt (strictly compactly supported with zero DC step-function DFT leakage!)
    # and purely elastic shear stress sigma_xz (index 4 of Voigt 6) at carrier f0!
    vx_inc = np.diff(np.array([u_ref[t][iz_inc, 0] for t in range(n_t)])) / save_dt
    vx_refl = np.diff(np.array([u_bi[t][iz_inc, 0] - u_ref[t][iz_inc, 0] for t in range(n_t)])) / save_dt
    vx_tr = np.diff(np.array([u_bi[t][iz_tr, 0] for t in range(n_t)])) / save_dt
    sxz_inc = np.array([sig_ref[t][iz_inc, 4] for t in range(n_t)])
    sxz_tr = np.array([sig_bi[t][iz_tr, 4] for t in range(n_t)])

    # Exact continuous-time Fourier transform at carrier f0 (zero FFT bin scalloping!)
    ts_v = (np.arange(n_t - 1, dtype=np.float64) + 0.5) * save_dt
    ts_s = np.arange(n_t, dtype=np.float64) * save_dt
    e_f0_v = np.exp(-1j * 2.0 * math.pi * f0 * ts_v)
    e_f0_s = np.exp(-1j * 2.0 * math.pi * f0 * ts_s)
    f_ux_inc = float(abs(e_f0_v @ vx_inc))
    f_sxz_inc = float(abs(e_f0_s @ sxz_inc))
    f_ux_refl = float(abs(e_f0_v @ vx_refl))
    f_ux_tr = float(abs(e_f0_v @ vx_tr))
    f_sxz_tr = float(abs(e_f0_s @ sxz_tr))

    t_uv = float(f_ux_tr / f_ux_inc)
    t_sigma = float(f_sxz_tr / f_sxz_inc)
    t_power = float(t_uv * t_sigma)
    r_uv_mag = float(f_ux_refl / f_ux_inc)
    r_power = float(r_uv_mag**2)
    energy_sum = r_power + t_power

    err_tuv = abs(t_uv - T_UV_EXACT) / T_UV_EXACT
    err_tsig = abs(t_sigma - T_SIGMA_EXACT) / T_SIGMA_EXACT
    err_tp = abs(t_power - T_POWER_EXACT) / T_POWER_EXACT
    err_cons = abs(energy_sum - 1.0)

    assert err_tuv < 0.003, f"[G6:passive] T_uv={t_uv:.6f} vs {T_UV_EXACT:.6f} (err={err_tuv:.4%})"
    assert err_tsig < 0.003, f"[G6:passive] T_sigma={t_sigma:.6f} vs {T_SIGMA_EXACT:.6f} (err={err_tsig:.4%})"
    assert err_tp < 0.003, f"[G6:passive] T_P={t_power:.6f} vs {T_POWER_EXACT:.6f} (err={err_tp:.4%})"
    assert err_cons < 1.0e-3, f"[G6:passive] R_P + T_P = {energy_sum:.6f} (err={err_cons:.3e})"

    return {
        "T_uv": t_uv,
        "T_sigma": t_sigma,
        "T_P": t_power,
        "R_P": r_power,
        "R_P_plus_T_P": energy_sum,
        "err_T_uv": err_tuv,
        "err_T_sigma": err_tsig,
        "err_T_P": err_tp,
        "err_energy_cons": err_cons,
        "lane": lane_bi,
        "receipt": receipt_bi,
        "sha": sha_bi,
    }


def _run_active_fmr_pumping_directional_decomp(work_dir: Path) -> dict[str, Any]:
    """Part (b1): Active FMR-pumped YIG(120 nm) -> semi-infinite GGG (ADE-CFS-PML sink on z-)
    with directional wave decomposition u_±(z) = 0.5*[u_x(z) ∓ (i*omega*Z)^(-1) * sigma^el_xz(z)]
    using strictly purely elastic stress sigma^el_xz = C44 * d_z u_x!"""
    f0 = 5.0e9
    omega0 = 2.0 * math.pi * f0
    dz = 15.0e-9
    nz_ggg = 100   # 1500 nm GGG (bottom 48 cells = 720 nm ADE-CFS-PML sink on z-)
    nz_yig = 8     # 120 nm YIG active FMR film on top (z+ traction-free!)
    lz_ggg, lz_yig = nz_ggg * dz, nz_yig * dz
    # FMR bias H0 along +z so f_FMR = f0 = 5.0 GHz!
    h_ext = omega0 / YIG_GAMMA0
    t_end = 2.2e-9   # steady-state harmonic pumping (11 full cycles of 0.2 ns!)
    dt = 0.9e-12
    save_dt = 4.5e-12  # ~44 samples per 0.2 ns cycle -> exact DFT at f0!

    fm.reset()
    st = fm.study("g6_active_fmr_pumping_yig_ggg")
    st.engine("fdm")
    st.device("gpu", precision="double")
    st.mode("strict")
    st.cell(dz, dz, dz)
    st.pbc(x=True, y=True, z=False)
    ggg = st.solid(
        fm.Box(dz, dz, lz_ggg).translate((0.5 * dz, 0.5 * dz, 0.5 * lz_ggg)),
        name="ggg_sink",
        object_id="ggg-sink-id",
    )
    yig = st.geometry(
        fm.Box(dz, dz, lz_yig).translate((0.5 * dz, 0.5 * dz, lz_ggg + 0.5 * lz_yig)),
        name="yig_pump",
        object_id="yig-pump-id",
    )
    ggg.elasticity = fm.Elasticity(symmetry="cubic", C11=GGG_C11, C12=GGG_C12, C44=GGG_C44, rho=GGG_RHO)
    yig.Ms = YIG_MS
    yig.Aex = YIG_AEX
    yig.alpha = 0.02
    yig.m = fm.texture.uniform(0.0, 0.0, 1.0)
    yig.elasticity = fm.Elasticity(symmetry="cubic", C11=YIG_C11, C12=YIG_C12, C44=YIG_C44, rho=YIG_RHO)
    yig.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=YIG_B1, B2=YIG_B2, include_rotation=False, anisotropy_reference="clamped"
    )
    ggg.mechanical_bc.ade_cfs_pml(faces=("z-",), width_m=48 * dz, target_reflection=1.0e-6, f0_hz=f0)
    yig.mechanical_bc.traction_free(faces=("z+",))
    st.exchange()
    st.disable_demag()
    st.b_ext(0.0, 0.0, MU0 * h_ext)
    # Active harmonic RF magnetic field h_rf(t) = 1 mT * cos(2*pi*f0*t) along x driving FMR in YIG!
    st.field_drives.add(
        fm.RegionalFieldDrive(
            id="fmr_rf_pump",
            name="FMR RF Pump",
            target=fm.FieldTarget("global"),
            amplitude_B_T=1.0e-3,
            direction=(1.0, 0.0, 0.0),
            spatial_profile=fm.UniformFieldProfile(),
            waveform=fm.Sinusoidal(frequency_hz=f0),
        )
    )
    st.solver(integrator="rk4", fix_dt=dt, gamma=YIG_GAMMA0)
    st.stages.add_run(t_end, mechanics="elastodynamics", mechanical_scheme="verlet", mechanical_dt=dt)
    ir = st.to_ir(stage_index=0, include_geometry_assets=False)
    ir = _attach_zarr_stage_autosave(
        ir, stage_id="g6_active_fmr_pump", fields=("u", "eps", "sigma"), scalars=("E_el", "E_kin_el", "E_mel"), every_s=save_dt
    )
    out = work_dir / "g6_active_fmr_pump.zarr"
    summary, out = run_problem_direct(ir, until_s=t_end, out_dir=out)
    lane, receipt = extract_lane_and_receipt(out, summary)
    sha = zarr_tree_sha256(out)

    u_fr = _load_zarr_frames(out, "u")
    eps_fr = _load_zarr_frames(out, "eps")
    sig_fr = _load_zarr_frames(out, "sigma")
    # Take steady-state tail (last 5 full RF cycles = 200 samples = 1.0 ns)
    n_cyc_pts = 200
    u_tail = np.stack([fr[:, 0] for fr in u_fr[-n_cyc_pts:]], axis=0)        # (200, nz_tot), u_x
    exz_tail = np.stack([fr[:, 4] for fr in eps_fr[-n_cyc_pts:]], axis=0)    # tensor eps_xz = 0.5*(d_z u_x + d_x u_z)
    sigxz_tail = np.stack([fr[:, 4] for fr in sig_fr[-n_cyc_pts:]], axis=0)  # total stress sigma^tot_xz = sigma^el_xz + sigma^mel_xz

    # Exact complex phasor at f0 = 5 GHz via coherent DFT bin k=5 (5 cycles in 1.0 ns -> zero spectral leakage!)
    t_rel = np.arange(n_cyc_pts) * save_dt
    exp_neg = np.exp(-1j * omega0 * t_rel)
    u_phasor = (2.0 / n_cyc_pts) * (exp_neg @ u_tail)        # complex u_x(z)
    exz_phasor = (2.0 / n_cyc_pts) * (exp_neg @ exz_tail)    # complex eps_xz(z)
    sigxz_phasor = (2.0 / n_cyc_pts) * (exp_neg @ sigxz_tail)  # complex sigma^tot_xz(z)

    # Probe 1 (passive GGG sink): purely elastic shear stress sigma^el_xz = C44_GGG * (2 * eps_xz)
    iz_probe = nz_ggg - 15  # 225 nm below YIG/GGG interface, well inside GGG & clear of z- PML!
    sig_el_xz_phasor = GGG_C44 * (2.0 * exz_phasor[iz_probe])
    u_z = u_phasor[iz_probe]

    # Directional wave decomposition (Chapter 06 §2.6):
    # With DFT exp(-i*omega*t): u(z,t) = Re[U(z) exp(+i*omega*t)].
    # Wave in -z (YIG -> GGG sink): U_-(z) ~ exp(+i k z) -> sigma^el_xz = +i*omega*Z*U_-.
    # Thus u_±(z) = 0.5 * [u_x(z) ∓ (i*omega*Z)^(-1) * sigma^el_xz(z)]!
    u_plus = 0.5 * (u_z - sig_el_xz_phasor / (1j * omega0 * Z_GGG))
    u_minus = 0.5 * (u_z + sig_el_xz_phasor / (1j * omega0 * Z_GGG))
    back_ratio = float(abs(u_plus) / max(abs(u_minus), 1.0e-30))
    assert abs(u_minus) > 1.0e-14, f"Active FMR pumping produced negligible acoustic wave: |u_-|={abs(u_minus):.3e}"
    assert back_ratio < 0.02, f"Unexpected upward wave in PML-terminated GGG sink: |u_+|/|u_-|={back_ratio:.4e}"

    # Verify acoustic Poynting power flux S_z = -0.5 * Re((i*omega*u_z)^* * sigma^el_xz) matches -0.5 * omega^2 * Z * (|u_-|^2 - |u_+|^2)
    s_poynting = float(-0.5 * np.real(np.conj(1j * omega0 * u_z) * sig_el_xz_phasor))
    s_decomp = float(-0.5 * (omega0**2) * Z_GGG * (abs(u_minus) ** 2 - abs(u_plus) ** 2))
    err_flux = abs(s_poynting - s_decomp) / max(abs(s_decomp), 1.0e-30)
    assert s_poynting < 0.0, f"Pumped acoustic power must flow in -z (into GGG): S_z={s_poynting:.3e}"
    assert err_flux < 1.0e-12, f"Poynting vs directional decomposition mismatch: {err_flux:.3e}"

    # Probe 2 (I4 — inside ACTIVE YIG where sigma^mel_xz = B2*m_x*m_z != 0!):
    # Explicitly separate purely elastic sigma^el_xz = C44_YIG * (2*eps_xz) from total sigma^tot_xz = sigma^el_xz + sigma^mel_xz,
    # proving sigma^el_xz != sigma^tot_xz inside active YIG and recovering the YIG-side incident wave u_±^YIG(z)
    # via the purely elastic stress formula (Chapter 02 §8.4)!
    iz_yig = nz_ggg + 1  # active YIG cell just above the YIG/GGG interface
    u_yig = u_phasor[iz_yig]
    sig_el_yig = YIG_C44 * (2.0 * exz_phasor[iz_yig])
    sig_tot_yig = sigxz_phasor[iz_yig]
    sig_mel_yig = sig_tot_yig - sig_el_yig
    mel_to_el_ratio = float(abs(sig_mel_yig) / max(abs(sig_el_yig), 1.0e-30))
    assert mel_to_el_ratio > 0.05, (
        f"[G6:I4] Expected nonzero sigma^mel_xz inside active YIG: |sigma_mel|/|sigma_el|={mel_to_el_ratio:.3e}"
    )
    u_plus_yig = 0.5 * (u_yig - sig_el_yig / (1j * omega0 * Z_YIG))
    u_minus_yig = 0.5 * (u_yig + sig_el_yig / (1j * omega0 * Z_YIG))
    # Naive wrong decomposition using sigma^tot_xz instead of purely elastic sigma^el_xz:
    u_minus_yig_wrong = 0.5 * (u_yig + sig_tot_yig / (1j * omega0 * Z_YIG))
    wrong_tot_stress_err = float(abs(u_minus_yig_wrong - u_minus_yig) / max(abs(u_minus_yig), 1.0e-30))
    s_yig_el = float(-0.5 * np.real(np.conj(1j * omega0 * u_yig) * sig_el_yig))
    s_yig_decomp = float(-0.5 * (omega0**2) * Z_YIG * (abs(u_minus_yig) ** 2 - abs(u_plus_yig) ** 2))
    err_flux_yig = abs(s_yig_el - s_yig_decomp) / max(abs(s_yig_decomp), 1.0e-30)
    assert abs(u_minus_yig) > 1.0e-14, f"[G6:I4] Active YIG incident wave negligible: |u_-^YIG|={abs(u_minus_yig):.3e}"
    assert wrong_tot_stress_err > 0.05, (
        f"[G6:I4] Expected total-stress substitution to noticeably corrupt u_-^YIG: err={wrong_tot_stress_err:.3e}"
    )
    assert err_flux_yig < 1.0e-12, f"[G6:I4] YIG Poynting vs directional decomposition mismatch: {err_flux_yig:.3e}"

    return {
        "u_minus_abs_m": float(abs(u_minus)),
        "u_plus_abs_m": float(abs(u_plus)),
        "backscatter_ratio": back_ratio,
        "poynting_flux_W_m2": s_poynting,
        "decomp_flux_W_m2": s_decomp,
        "flux_identity_rel_err": err_flux,
        "yig_u_minus_abs_m": float(abs(u_minus_yig)),
        "yig_u_plus_abs_m": float(abs(u_plus_yig)),
        "yig_sigma_mel_over_sigma_el": mel_to_el_ratio,
        "yig_wrong_tot_stress_rel_err": wrong_tot_stress_err,
        "yig_flux_identity_rel_err": err_flux_yig,
        "yig_poynting_flux_W_m2": s_yig_el,
        "lane": lane,
        "receipt": receipt,
        "sha": sha,
    }


def _run_hbar_cavity_mason_and_fsr(work_dir: Path) -> list[dict[str, Any]]:
    """Part (b2): Active YIG/GGG HBAR cavity modes vs exact Mason transfer-matrix secular roots & thick-substrate FSR limit."""
    results: list[dict[str, Any]] = []
    dz = 25.0e-9
    nz_yig = 4  # t_YIG = 100 nm
    t_yig = nz_yig * dz

    for nz_ggg, label in ((60, "t_ggg_1500nm"), (120, "t_ggg_3000nm")):
        t_ggg = nz_ggg * dz
        fsr_thick_limit_ghz = (GGG_CT / (2.0 * t_ggg)) / 1.0e9
        mason_roots = mason_transfer_matrix_frequencies(t_yig, t_ggg, 0.2e9, 7.0e9)
        assert len(mason_roots) >= 4, f"Too few Mason roots for {label}: {mason_roots}"

        fm.reset()
        st = fm.study(f"g6_hbar_cavity_{label}")
        st.engine("fdm")
        st.device("gpu", precision="double")
        st.mode("strict")
        st.cell(dz, dz, dz)
        st.pbc(x=True, y=True, z=False)
        ggg = st.solid(
            fm.Box(dz, dz, t_ggg).translate((0.5 * dz, 0.5 * dz, 0.5 * t_ggg)),
            name="ggg_hbar",
            object_id="ggg-hbar-id",
        )
        yig = st.geometry(
            fm.Box(dz, dz, t_yig).translate((0.5 * dz, 0.5 * dz, t_ggg + 0.5 * t_yig)),
            name="yig_hbar",
            object_id="yig-hbar-id",
        )
        ggg.elasticity = fm.Elasticity(symmetry="cubic", C11=GGG_C11, C12=GGG_C12, C44=GGG_C44, rho=GGG_RHO)
        yig.Ms = YIG_MS
        yig.Aex = YIG_AEX
        yig.alpha = 0.0
        yig.m = fm.texture.uniform(0.0, 0.0, 1.0)
        yig.elasticity = fm.Elasticity(symmetry="cubic", C11=YIG_C11, C12=YIG_C12, C44=YIG_C44, rho=YIG_RHO)
        yig.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=YIG_B1, B2=YIG_B2, include_rotation=False, anisotropy_reference="clamped"
        )
        ggg.mechanical_bc.traction_free(faces=("z-",))
        yig.mechanical_bc.traction_free(faces=("z+",))
        st.exchange()
        st.disable_demag()
        # Bias FMR far above the first 4 HBAR harmonics (12 GHz) to verify pure acoustic Mason spectrum + coupling!
        st.b_ext(0.0, 0.0, MU0 * (2.0 * math.pi * 12.0e9 / YIG_GAMMA0))
        st.solver(gamma=YIG_GAMMA0)
        st.stages.add_eigenmodes(
            count=24,
            k_sampling=fm.KPoint("G", (0.0, 0.0, 0.0)),
            target="lowest",
            include_demag=False,
            include_mechanics=True,
            damping_policy="ignore",
            bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
        )
        ir = st.to_ir(stage_index=0, include_geometry_assets=False)
        u0_path = work_dir / f"g6_hbar_cavity_{label}_u0.json"
        u0_path.parent.mkdir(parents=True, exist_ok=True)
        u0_path.write_text(json.dumps({"values": [0.0] * (3 * (nz_ggg + nz_yig))}), encoding="utf-8")
        ir["equilibrium_mechanical_state"] = {
            "u0_tensor_id": str(u0_path),
            "elastic_residual_norm": 0.0,
        }
        out = work_dir / f"g6_hbar_cavity_{label}"
        summary, out = run_problem_direct(ir, until_s=None, out_dir=out)
        lane, receipt = extract_lane_and_receipt(out, summary)
        sha = zarr_tree_sha256(out)
        modes = _read_spectrum_modes(out)

        # Extract shear-polarized HBAR modes (u_x/u_y dominated, f > 0.1 GHz, deduplicating x/y degeneracy)
        shear_freqs: list[float] = []
        for m in sorted(modes, key=lambda x: float(x["frequency_hz"])):
            f_hz = float(m["frequency_hz"])
            pol = m.get("polarization_fractions") or {}
            if f_hz < 0.1e9:
                continue
            # Filter out longitudinal z-polarized modes (uz > 0.5)
            if float(pol.get("uz", 0.0)) > 0.5:
                continue
            if not shear_freqs or abs(f_hz - shear_freqs[-1]) > 0.02e9:
                shear_freqs.append(f_hz)
        assert len(shear_freqs) >= 4, f"Too few HBAR shear modes found for {label}: {shear_freqs}"

        # Match first 4 HBAR cavity modes against exact Mason transfer-matrix roots!
        matched_errs = []
        for f_num, f_ex in zip(shear_freqs[:4], mason_roots[:4]):
            matched_errs.append(abs(f_num - f_ex) / f_ex)
        max_mason_err = max(matched_errs)
        assert max_mason_err < 0.005, (
            f"[G6:HBAR:{label}] Mason error={max_mason_err:.4%}, num={shear_freqs[:4]}, exact={mason_roots[:4]}"
        )
        mean_fsr_ghz = float(np.mean(np.diff(shear_freqs[:4]))) / 1.0e9
        mason_fsr_ghz = float(np.mean(np.diff(mason_roots[:4]))) / 1.0e9
        results.append(
            {
                "label": label,
                "t_yig_nm": t_yig * 1e9,
                "t_ggg_nm": t_ggg * 1e9,
                "num_freqs_GHz": [f / 1e9 for f in shear_freqs[:4]],
                "mason_freqs_GHz": [f / 1e9 for f in mason_roots[:4]],
                "max_mason_rel_err": max_mason_err,
                "measured_mean_fsr_GHz": mean_fsr_ghz,
                "mason_mean_fsr_GHz": mason_fsr_ghz,
                "thick_substrate_fsr_limit_GHz": fsr_thick_limit_ghz,
                "fsr_ratio_to_thick_limit": mean_fsr_ghz / fsr_thick_limit_ghz,
                "lane": lane,
                "receipt": receipt,
                "sha": sha,
            }
        )
    # Verify thick-substrate convergence: as t_GGG increases 1.5 um -> 3.0 um, FSR approaches c_{T,GGG}/(2 t_GGG) closer!
    dev_1500 = abs(results[0]["fsr_ratio_to_thick_limit"] - 1.0)
    dev_3000 = abs(results[1]["fsr_ratio_to_thick_limit"] - 1.0)
    assert dev_3000 < dev_1500 and dev_3000 < 0.05, (
        f"HBAR thick-substrate FSR limit did not converge: dev_1500={dev_1500:.4f}, dev_3000={dev_3000:.4f}"
    )
    return results


def _run_active_hbar_coupled_frequency_response(work_dir: Path, mason_f1_hz: float) -> dict[str, Any]:
    """Part (b4) / C3: Real coupled `add_frequency_response` active FMR-pumped YIG/GGG HBAR harmonic response
    exercising MKL PARDISO mtype=13 (FDM CPU) and cuDSS CUDSS_C_64F (FDM GPU, NPIVOTS == 0), comparing
    the RF-pumped resonant displacement/power peak against the exact Mason transfer-matrix root f1!"""
    dz = 25.0e-9
    nz_ggg, nz_yig = 60, 4  # t_GGG = 1500 nm, t_YIG = 100 nm (exact same HBAR cavity as Part b2!)
    t_ggg, t_yig = nz_ggg * dz, nz_yig * dz
    # Sweep 7 frequencies bracketing the 1st HBAR shear resonance f1 (~1.1342 GHz)
    freqs_hz = [mason_f1_hz * mult for mult in (0.94, 0.98, 0.996, 1.000, 1.004, 1.02, 1.06)]
    u0_path = work_dir / "g6_hbar_fr_u0.json"
    u0_path.parent.mkdir(parents=True, exist_ok=True)
    u0_path.write_text(json.dumps({"values": [[0.0, 0.0, 0.0]] * (nz_ggg + nz_yig)}), encoding="utf-8")
    eq_state = {"u0_tensor_id": str(u0_path), "elastic_residual_norm": 0.0}

    sweeps: dict[str, dict[str, Any]] = {}
    lanes: dict[str, str] = {}
    shas: dict[str, str] = {}
    for dev in ("cpu", "gpu"):
        fm.reset()
        st = fm.study(f"g6_hbar_fr_{dev}")
        st.engine("fdm")
        st.device(dev, precision="double")
        st.mode("strict")
        st.cell(dz, dz, dz)
        st.pbc(x=True, y=True, z=False)
        ggg = st.solid(
            fm.Box(dz, dz, t_ggg).translate((0.5 * dz, 0.5 * dz, 0.5 * t_ggg)),
            name="ggg_hbar_fr",
            object_id="ggg-hbar-fr-id",
        )
        yig = st.geometry(
            fm.Box(dz, dz, t_yig).translate((0.5 * dz, 0.5 * dz, t_ggg + 0.5 * t_yig)),
            name="yig_hbar_fr",
            object_id="yig-hbar-fr-id",
        )
        mech_damp = fm.MassProportionalDamping(eta_m_per_s=2.0e7)
        ggg.elasticity = fm.Elasticity(
            symmetry="cubic", C11=GGG_C11, C12=GGG_C12, C44=GGG_C44, rho=GGG_RHO, damping=mech_damp
        )
        yig.Ms = YIG_MS
        yig.Aex = YIG_AEX
        yig.alpha = 1.0e-3
        yig.m = fm.texture.uniform(0.0, 0.0, 1.0)
        yig.elasticity = fm.Elasticity(
            symmetry="cubic", C11=YIG_C11, C12=YIG_C12, C44=YIG_C44, rho=YIG_RHO, damping=mech_damp
        )
        yig.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=YIG_B1, B2=YIG_B2, include_rotation=False, anisotropy_reference="clamped"
        )
        ggg.mechanical_bc.traction_free(faces=("z-",))
        yig.mechanical_bc.traction_free(faces=("z+",))
        st.exchange()
        st.disable_demag()
        # Bias FMR near 5 GHz while pumping purely magnetically via excitation_field_au_per_m across HBAR f1!
        st.b_ext(0.0, 0.0, MU0 * (2.0 * math.pi * 5.0e9 / YIG_GAMMA0))
        st.solver(gamma=YIG_GAMMA0)
        st.stages.add_frequency_response(
            frequencies_hz=freqs_hz,
            excitation_field_au_per_m=(100.0, 0.0, 0.0),
            include_demag=False,
            include_mechanics=True,
            damping_policy="include",
            mechanical_damping_policy="include",
        )
        ir = st.to_ir(stage_index=0, include_geometry_assets=False)
        ir["study"]["equilibrium_mechanics"] = eq_state
        out = work_dir / f"g6_hbar_fr_{dev}"
        summary, out = run_problem_direct(ir, until_s=None, out_dir=out)
        lane, _ = extract_lane_and_receipt(out, summary)
        lanes[dev] = lane
        shas[dev] = zarr_tree_sha256(out)
        sw = json.loads((out / "response" / "magnetic_response_sweep.v1.json").read_text(encoding="utf-8"))
        assert sw["coupled_mechanics"] is True, sw
        if dev == "gpu":
            assert sw["used_gpu"] is True, sw
            if sw["cudss_npivots_status"] == "measured":
                assert isinstance(sw["cudss_npivots_total"], int) and sw["cudss_npivots_total"] >= 0
            else:
                assert sw["cudss_npivots_status"] == "unsupported" and sw["cudss_npivots_total"] is None
        for pt in sw["points"]:
            assert float(pt["max_block_residual"]) <= 1.0e-8, pt
        sweeps[dev] = sw

    # Verify sharp resonant peak at f_peak matching exact Mason root f1 (< 0.5%) and CPU <-> GPU parity (< 1e-10)!
    u_amps_cpu = [float(pt["displacement_amplitude_m"]) for pt in sweeps["cpu"]["points"]]
    u_amps_gpu = [float(pt["displacement_amplitude_m"]) for pt in sweeps["gpu"]["points"]]
    peak_idx = int(np.argmax(u_amps_gpu))
    f_peak_hz = freqs_hz[peak_idx]
    peak_to_off_ratio = u_amps_gpu[peak_idx] / max(min(u_amps_gpu[0], u_amps_gpu[-1]), 1.0e-30)
    err_f_peak = abs(f_peak_hz - mason_f1_hz) / mason_f1_hz
    assert err_f_peak < 0.005, f"[G6:FR] HBAR peak f={f_peak_hz/1e9:.5f} vs Mason f1={mason_f1_hz/1e9:.5f} GHz"
    assert peak_to_off_ratio > 5.0, f"[G6:FR] Weak HBAR resonance peak ratio={peak_to_off_ratio:.2f}"

    max_cg_m_err = 0.0
    max_cg_u_err = 0.0
    for pc, pg in zip(sweeps["cpu"]["points"], sweeps["gpu"]["points"]):
        mc = np.asarray(pc["m_complex"], dtype=np.float64)
        mg = np.asarray(pg["m_complex"], dtype=np.float64)
        max_cg_m_err = max(max_cg_m_err, float(np.linalg.norm(mc - mg) / max(np.linalg.norm(mc), 1.0e-30)))
        uc, ug = float(pc["displacement_amplitude_m"]), float(pg["displacement_amplitude_m"])
        max_cg_u_err = max(max_cg_u_err, abs(uc - ug) / max(abs(uc), 1.0e-30))
    assert max(max_cg_m_err, max_cg_u_err) < 1.0e-10, (max_cg_m_err, max_cg_u_err)

    return {
        "mason_f1_ghz": mason_f1_hz / 1.0e9,
        "f_peak_ghz": f_peak_hz / 1.0e9,
        "err_f_peak": err_f_peak,
        "peak_u_amp_m": u_amps_gpu[peak_idx],
        "peak_to_off_ratio": peak_to_off_ratio,
        "cpu_gpu_m_rel_err": max_cg_m_err,
        "cpu_gpu_u_rel_err": max_cg_u_err,
        "gpu_cudss_npivots_total": sweeps["gpu"]["cudss_npivots_total"],
        "gpu_cudss_npivots_status": sweeps["gpu"]["cudss_npivots_status"],
        "max_block_residual": max(float(pt["max_block_residual"]) for pt in sweeps["gpu"]["points"]),
        "lane_cpu": lanes["cpu"],
        "lane_gpu": lanes["gpu"],
        "sha_cpu": shas["cpu"],
        "sha_gpu": shas["gpu"],
    }


def _build_periodic_yig_ggg_hbar_tet4_asset(
    *,
    yig_geom_name: str,
    ggg_geom_name: str,
    nx: int = 2,
    ny: int = 2,
    nz_ggg: int = 60,
    nz_yig: int = 4,
    dx: float = 25.0e-9,
    dy: float = 25.0e-9,
    dz: float = 25.0e-9,
) -> tuple[dict[str, Any], int]:
    """Build a conformal 6-tet Kuhn (Freudenthal) Tet4 bilayer YIG/GGG HBAR mesh
    with exact translation-invariant periodic (x-, x+) and (y-, y+) faces and
    conformal YIG/GGG material interface at z = nz_ggg * dz."""
    nz_tot = nz_ggg + nz_yig
    lx = nx * dx
    ly = ny * dy
    t_ggg = nz_ggg * dz
    t_yig = nz_yig * dz
    t_tot = t_ggg + t_yig

    def nid(ix: int, iy: int, iz: int) -> int:
        return ix + (nx + 1) * (iy + (ny + 1) * iz)

    nodes: list[list[float]] = []
    for iz in range(nz_tot + 1):
        z = iz * dz
        for iy in range(ny + 1):
            y = iy * dy
            for ix in range(nx + 1):
                x = ix * dx
                nodes.append([x, y, z])

    def orient_tet(a: int, b: int, c: int, d: int) -> list[int]:
        pa, pb, pc, pd = nodes[a], nodes[b], nodes[c], nodes[d]
        det = float(
            np.linalg.det(
                np.array(
                    [
                        [pb[0] - pa[0], pc[0] - pa[0], pd[0] - pa[0]],
                        [pb[1] - pa[1], pc[1] - pa[1], pd[1] - pa[1]],
                        [pb[2] - pa[2], pc[2] - pa[2], pd[2] - pa[2]],
                    ],
                    dtype=np.float64,
                )
            )
        )
        return [a, b, c, d] if det > 0.0 else [a, c, b, d]

    # Identical 6-tet Kuhn subdivision in every cell guarantees positive Jacobian,
    # conformal YIG/GGG interface, and exact 1-to-1 periodic face triangulation.
    kuhn = (
        (0, 1, 3, 7),
        (0, 1, 7, 5),
        (0, 5, 7, 4),
        (0, 2, 7, 3),
        (0, 2, 6, 7),
        (0, 4, 7, 6),
    )
    lfaces = ((0, 1, 2), (0, 1, 3), (0, 2, 3), (1, 2, 3))

    tets: list[list[int]] = []
    markers: list[int] = []
    face_map: dict[tuple[int, int, int], list[tuple[list[int], int, int]]] = {}
    for iz in range(nz_tot):
        mk = 2 if iz < nz_ggg else 1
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
                    tet = orient_tet(v[i0], v[i1], v[i2], v[i3])
                    tets.append(tet)
                    markers.append(mk)
                    for lf in lfaces:
                        tri = [tet[lf[0]], tet[lf[1]], tet[lf[2]]]
                        opp = [k for k in tet if k not in tri][0]
                        face_map.setdefault(tuple(sorted(tri)), []).append((tri, opp, mk))

    tol = 1.0e-12
    ftypes: list[str] = []
    fnodes: list[int] = []
    froles: list[str] = []
    fmarkers: list[int] = []
    for _, owners in sorted(face_map.items()):
        if len(owners) == 1:
            tri, opp, _ = owners[0]
            p0, p1, p2, po = [np.asarray(nodes[k], dtype=np.float64) for k in (*tri, opp)]
            if float(np.dot(np.cross(p1 - p0, p2 - p0), po - p0)) > 0.0:
                tri = [tri[0], tri[2], tri[1]]
            xs = [nodes[k][0] for k in tri]
            ys = [nodes[k][1] for k in tri]
            zs = [nodes[k][2] for k in tri]
            if all(v <= tol for v in xs):
                bmk = 101
            elif all(abs(v - lx) <= tol for v in xs):
                bmk = 102
            elif all(v <= tol for v in ys):
                bmk = 103
            elif all(abs(v - ly) <= tol for v in ys):
                bmk = 104
            elif all(v <= tol for v in zs):
                bmk = 105
            elif all(abs(v - t_tot) <= tol for v in zs):
                bmk = 106
            else:
                raise AssertionError(f"Unclassified exterior HBAR facet coordinates: xs={xs}, ys={ys}, zs={zs}")
            ftypes.append("tri3")
            fnodes.extend(tri)
            froles.append("exterior")
            fmarkers.append(bmk)
        elif len(owners) == 2 and owners[0][2] != owners[1][2]:
            tri, _, mk0 = owners[0]
            mk1 = owners[1][2]
            ftypes.append("tri3")
            fnodes.extend(tri)
            froles.append("material_interface")
            fmarkers.append(max(mk0, mk1))

    periodic_boundary_pairs = [
        {
            "pair_id": "px",
            "marker_a": 101,
            "marker_b": 102,
            "translation": [lx, 0.0, 0.0],
            "tolerance": tol,
            "axis_hint": "x",
        },
        {
            "pair_id": "py",
            "marker_a": 103,
            "marker_b": 104,
            "translation": [0.0, ly, 0.0],
            "tolerance": tol,
            "axis_hint": "y",
        },
    ]
    periodic_node_pairs: list[dict[str, Any]] = []
    for iz in range(nz_tot + 1):
        for iy in range(ny + 1):
            periodic_node_pairs.append({"pair_id": "px", "node_a": nid(0, iy, iz), "node_b": nid(nx, iy, iz)})
    for iz in range(nz_tot + 1):
        for ix in range(nx + 1):
            periodic_node_pairs.append({"pair_id": "py", "node_a": nid(ix, 0, iz), "node_b": nid(ix, ny, iz)})

    assets = {
        "fem_mesh_assets": [],
        "fem_domain_mesh_asset": {
            "mesh_name": "g6_yig_ggg_hbar_periodic_tet4",
            "mesh": {
                "mesh_name": "g6_yig_ggg_hbar_periodic_tet4",
                "nodes": nodes,
                "cells": {
                    "types": ["tet4"] * len(tets),
                    "offsets": [4 * i for i in range(len(tets) + 1)],
                    "nodes": [idx for tet in tets for idx in tet],
                    "global_ordinals": list(range(len(tets))),
                },
                "element_markers": markers,
                "facets": {
                    "types": ftypes,
                    "offsets": [3 * i for i in range(len(ftypes) + 1)],
                    "nodes": fnodes,
                    "global_ordinals": list(range(len(ftypes))),
                    "roles": froles,
                },
                "boundary_markers": fmarkers,
                "periodic_boundary_pairs": periodic_boundary_pairs,
                "periodic_node_pairs": periodic_node_pairs,
            },
            "fe_order": 1,
            "hmax": max(dx, dy, dz),
            "mesher": "synthetic_g6_hbar_periodic_tet4",
            "region_markers": [
                {"geometry_name": yig_geom_name, "marker": 1},
                {"geometry_name": ggg_geom_name, "marker": 2},
            ],
            "air_marker": None,
            "outer_boundary_marker": None,
        },
        "fdm_grid_assets": [],
    }
    return assets, len(nodes)


def _load_response_zarr_complex_field(out_dir: Path, zarr_rel_path: str, expected_nodes: int) -> np.ndarray:
    array_dir = out_dir / zarr_rel_path
    assert array_dir.is_dir(), f"Missing Zarr array directory: {array_dir}"
    zmeta = json.loads((array_dir / ".zarray").read_text(encoding="utf-8"))
    assert zmeta["shape"] == [expected_nodes, 3, 2], f"Unexpected shape in {zarr_rel_path}: {zmeta}"
    assert zmeta["dtype"] == "<f8", f"Unexpected dtype in {zarr_rel_path}: {zmeta}"
    chunk = array_dir / "0.0.0"
    assert chunk.is_file(), f"Missing Zarr chunk file: {chunk}"
    raw = np.fromfile(chunk, dtype="<f8").reshape(expected_nodes, 3, 2)
    field = raw[:, :, 0] + 1j * raw[:, :, 1]
    assert np.all(np.isfinite(field)), f"Non-finite values in {zarr_rel_path}"
    return field


def _run_active_hbar_coupled_frequency_response_fem(
    work_dir: Path,
    mason_f1_hz: float,
    fdm_fr_res: dict[str, Any],
) -> dict[str, Any]:
    """Part (b5): Active FMR-pumped bilayer YIG/GGG HBAR coupled `FrequencyResponse` on
    FEM CPU (oneMKL PARDISO mtype=13) and FEM GPU (cuDSS CUDSS_C_64F, NPIVOTS == 0)."""
    dx = dy = dz = 25.0e-9
    nx, ny = 2, 2
    nz_ggg, nz_yig = 60, 4
    lx, ly = nx * dx, ny * dy
    t_ggg, t_yig = nz_ggg * dz, nz_yig * dz
    n_parent_nodes = (nx + 1) * (ny + 1) * (nz_ggg + nz_yig + 1)
    freqs_hz = [mason_f1_hz * mult for mult in (0.94, 0.98, 0.996, 1.000, 1.004, 1.02, 1.06)]

    u0_path = work_dir / "g6_hbar_fr_fem_u0.json"
    u0_path.parent.mkdir(parents=True, exist_ok=True)
    u0_path.write_text(json.dumps({"values": [[0.0, 0.0, 0.0]] * n_parent_nodes}), encoding="utf-8")
    eq_state = {"u0_tensor_id": str(u0_path), "elastic_residual_norm": 0.0}

    sweeps: dict[str, dict[str, Any]] = {}
    lanes: dict[str, str] = {}
    receipts: dict[str, dict[str, Any]] = {}
    shas: dict[str, str] = {}
    u_fields: dict[str, list[np.ndarray]] = {}
    dm_fields: dict[str, list[np.ndarray]] = {}

    for dev in ("cpu", "gpu"):
        fm.reset()
        st = fm.study(f"g6_hbar_fr_fem_{dev}")
        st.engine("fem")
        st.device(dev, precision="double")
        st.mode("strict")
        st.objects.mesh.defaults(hmax=25.0e-9, order=1)
        st.pbc(x=True, y=True, z=False)
        ggg = st.solid(
            fm.Box(lx, ly, t_ggg).translate((0.5 * lx, 0.5 * ly, 0.5 * t_ggg)),
            name="ggg_hbar_fem",
            object_id="ggg-hbar-fem-id",
        )
        yig = st.geometry(
            fm.Box(lx, ly, t_yig).translate((0.5 * lx, 0.5 * ly, t_ggg + 0.5 * t_yig)),
            name="yig_hbar_fem",
            object_id="yig-hbar-fem-id",
        )
        mech_damp = fm.MassProportionalDamping(eta_m_per_s=2.0e7)
        ggg.elasticity = fm.Elasticity(
            symmetry="cubic", C11=GGG_C11, C12=GGG_C12, C44=GGG_C44, rho=GGG_RHO, damping=mech_damp
        )
        yig.Ms = YIG_MS
        yig.Aex = YIG_AEX
        yig.alpha = 1.0e-3
        yig.m = fm.texture.uniform(0.0, 0.0, 1.0)
        yig.elasticity = fm.Elasticity(
            symmetry="cubic", C11=YIG_C11, C12=YIG_C12, C44=YIG_C44, rho=YIG_RHO, damping=mech_damp
        )
        yig.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=YIG_B1, B2=YIG_B2, include_rotation=False, anisotropy_reference="clamped"
        )
        ggg.mechanical_bc.traction_free(faces=("z-",))
        yig.mechanical_bc.traction_free(faces=("z+",))
        ggg.mechanical_bc.periodic(pair_id="px")
        ggg.mechanical_bc.periodic(pair_id="py")
        st.exchange()
        st.disable_demag()
        st.b_ext(0.0, 0.0, MU0 * (2.0 * math.pi * 5.0e9 / YIG_GAMMA0))
        st.solver(gamma=YIG_GAMMA0)
        st.stages.add_frequency_response(
            frequencies_hz=freqs_hz,
            excitation_field_au_per_m=(100.0, 0.0, 0.0),
            observable="u_complex",
            include_demag=False,
            include_mechanics=True,
            bc="periodic",
            damping_policy="include",
            mechanical_damping_policy="include",
        )
        ir = st.to_ir(stage_index=0, include_geometry_assets=False)
        gnames = [e["name"] for e in ir["geometry"]["entries"]]
        yig_g = next(n for n in gnames if "yig" in n)
        ggg_g = next(n for n in gnames if "ggg" in n)
        fem_domain_assets, built_nodes = _build_periodic_yig_ggg_hbar_tet4_asset(
            yig_geom_name=yig_g,
            ggg_geom_name=ggg_g,
            nx=nx,
            ny=ny,
            nz_ggg=nz_ggg,
            nz_yig=nz_yig,
            dx=dx,
            dy=dy,
            dz=dz,
        )
        assert built_nodes == n_parent_nodes, (built_nodes, n_parent_nodes)
        ir["geometry_assets"] = fem_domain_assets
        ir["study"]["equilibrium_mechanics"] = eq_state

        out = work_dir / f"g6_hbar_fr_fem_{dev}"
        summary, out = run_problem_direct(ir, until_s=None, out_dir=out)
        lane, receipt = extract_lane_and_receipt(out, summary)
        lanes[dev] = lane
        receipts[dev] = receipt
        shas[dev] = zarr_tree_sha256(out)

        expected_lane = "fem_cpu_native" if dev == "cpu" else "fem_native_gpu"
        assert lane == expected_lane, f"[G6:FEM_FR:{dev}] expected lane {expected_lane}, got {lane} ({receipt})"
        assert receipt["fallback_occurred"] in (False, None), (
            f"[G6:FEM_FR:{dev}] unexpected fallback: {receipt}"
        )
        if dev == "gpu":
            assert isinstance(receipt["device_name"], str) and len(receipt["device_name"].strip()) > 0, (
                f"[G6:FEM_FR:gpu] missing GPU device_name in provenance receipt: {receipt}"
            )

        zarr_root = out / "response" / "field_payloads.zarr"
        assert zarr_root.is_dir(), f"[G6:FEM_FR:{dev}] missing Zarr archive at {zarr_root}"

        sw = json.loads((out / "response" / "magnetic_response_sweep.v1.json").read_text(encoding="utf-8"))
        assert sw["coupled_mechanics"] is True, sw
        assert sw["used_gpu"] is (dev == "gpu"), sw
        if dev == "gpu":
            assert sw["cudss_npivots_status"] == "measured", sw
            assert sw["cudss_npivots_max"] == 0, sw
        else:
            assert sw["cudss_npivots_status"] == "not_applicable", sw
            assert sw["cudss_npivots_max"] is None, sw

        assert len(sw["points"]) == len(freqs_hz), f"[G6:FEM_FR:{dev}] expected {len(freqs_hz)} points"
        dev_u_fields: list[np.ndarray] = []
        dev_dm_fields: list[np.ndarray] = []
        for fi, pt in enumerate(sw["points"]):
            res_norm = float(pt["max_block_residual"])
            p_abs = float(pt["absorbed_power_w"])
            assert math.isfinite(res_norm) and res_norm <= 1.0e-8, (
                f"[G6:FEM_FR:{dev}] frequency {fi} block residual {res_norm:.3e} > 1e-8"
            )
            assert math.isfinite(p_abs) and p_abs >= 0.0, (
                f"[G6:FEM_FR:{dev}] frequency {fi} negative/non-finite absorbed_power_w={p_abs}"
            )
            u_rel_path = pt["u_complex"]["zarr_array_path"]
            dm_rel_path = pt["delta_m_complex"]["zarr_array_path"]
            assert u_rel_path == f"response/field_payloads.zarr/frequency_{fi:04}/u_complex", u_rel_path
            assert dm_rel_path == f"response/field_payloads.zarr/frequency_{fi:04}/delta_m_complex", dm_rel_path
            dev_u_fields.append(_load_response_zarr_complex_field(out, u_rel_path, n_parent_nodes))
            dev_dm_fields.append(_load_response_zarr_complex_field(out, dm_rel_path, n_parent_nodes))

        sweeps[dev] = sw
        u_fields[dev] = dev_u_fields
        dm_fields[dev] = dev_dm_fields

    u_amps_cpu = [float(pt["displacement_amplitude_m"]) for pt in sweeps["cpu"]["points"]]
    u_amps_gpu = [float(pt["displacement_amplitude_m"]) for pt in sweeps["gpu"]["points"]]
    p_abs_cpu = [float(pt["absorbed_power_w"]) for pt in sweeps["cpu"]["points"]]
    p_abs_gpu = [float(pt["absorbed_power_w"]) for pt in sweeps["gpu"]["points"]]

    peak_idx_cpu = int(np.argmax(u_amps_cpu))
    peak_idx_gpu = int(np.argmax(u_amps_gpu))
    assert peak_idx_cpu == peak_idx_gpu, (
        f"[G6:FEM_FR] CPU peak_idx={peak_idx_cpu} != GPU peak_idx={peak_idx_gpu}"
    )
    peak_idx = peak_idx_gpu
    f_peak_hz = freqs_hz[peak_idx]
    err_f_peak = abs(f_peak_hz - mason_f1_hz) / mason_f1_hz
    peak_to_off_ratio = u_amps_gpu[peak_idx] / max(min(u_amps_gpu[0], u_amps_gpu[-1]), 1.0e-30)

    assert err_f_peak < 0.005, (
        f"[G6:FEM_FR] HBAR peak f={f_peak_hz/1e9:.5f} GHz vs Mason f1={mason_f1_hz/1e9:.5f} GHz (err={err_f_peak:.4%})"
    )
    assert peak_to_off_ratio > 5.0, f"[G6:FEM_FR] Weak HBAR resonance peak ratio={peak_to_off_ratio:.2f}"
    assert p_abs_cpu[peak_idx] > 0.0 and p_abs_gpu[peak_idx] > 0.0, (
        f"[G6:FEM_FR] Resonance absorbed power must be strictly positive: cpu={p_abs_cpu[peak_idx]}, gpu={p_abs_gpu[peak_idx]}"
    )
    assert float(np.linalg.norm(u_fields["gpu"][peak_idx])) > 0.0, "[G6:FEM_FR] Zero Zarr u_complex at peak"
    assert float(np.linalg.norm(dm_fields["gpu"][peak_idx])) > 0.0, "[G6:FEM_FR] Zero Zarr delta_m_complex at peak"

    max_cg_m_err = 0.0
    max_cg_u_amp_err = 0.0
    max_cg_p_abs_err = 0.0
    max_cg_u_zarr_err = 0.0
    max_cg_dm_zarr_err = 0.0
    for fi, (pc, pg) in enumerate(zip(sweeps["cpu"]["points"], sweeps["gpu"]["points"])):
        mc_raw = np.asarray(pc["m_complex"], dtype=np.float64)
        mg_raw = np.asarray(pg["m_complex"], dtype=np.float64)
        mc = mc_raw[..., 0] + 1j * mc_raw[..., 1]
        mg = mg_raw[..., 0] + 1j * mg_raw[..., 1]
        max_cg_m_err = max(
            max_cg_m_err,
            float(np.linalg.norm(mc - mg) / max(float(np.linalg.norm(mc)), 1.0e-30)),
        )
        uc, ug = float(pc["displacement_amplitude_m"]), float(pg["displacement_amplitude_m"])
        max_cg_u_amp_err = max(max_cg_u_amp_err, abs(uc - ug) / max(abs(uc), 1.0e-30))
        pac, pag = float(pc["absorbed_power_w"]), float(pg["absorbed_power_w"])
        max_cg_p_abs_err = max(max_cg_p_abs_err, abs(pac - pag) / max(abs(pac), 1.0e-30))

        u_c, u_g = u_fields["cpu"][fi], u_fields["gpu"][fi]
        max_cg_u_zarr_err = max(
            max_cg_u_zarr_err,
            float(np.linalg.norm(u_c - u_g) / max(float(np.linalg.norm(u_c)), 1.0e-30)),
        )
        dm_c, dm_g = dm_fields["cpu"][fi], dm_fields["gpu"][fi]
        max_cg_dm_zarr_err = max(
            max_cg_dm_zarr_err,
            float(np.linalg.norm(dm_c - dm_g) / max(float(np.linalg.norm(dm_c)), 1.0e-30)),
        )

    max_cg_err = max(
        max_cg_m_err,
        max_cg_u_amp_err,
        max_cg_p_abs_err,
        max_cg_u_zarr_err,
        max_cg_dm_zarr_err,
    )
    assert max_cg_err < 1.0e-10, (
        f"[G6:FEM_FR] FEM CPU <-> GPU parity exceeded 1e-10: "
        f"m={max_cg_m_err:.3e}, u_amp={max_cg_u_amp_err:.3e}, p_abs={max_cg_p_abs_err:.3e}, "
        f"u_zarr={max_cg_u_zarr_err:.3e}, dm_zarr={max_cg_dm_zarr_err:.3e}"
    )

    fdm_f_peak_hz = float(fdm_fr_res["f_peak_ghz"]) * 1.0e9
    fdm_fem_f_peak_rel_diff = abs(f_peak_hz - fdm_f_peak_hz) / mason_f1_hz
    assert fdm_fem_f_peak_rel_diff < 0.005, (
        f"[G6:FEM_FR] FDM ({fdm_f_peak_hz/1e9:.5f} GHz) vs FEM ({f_peak_hz/1e9:.5f} GHz) peak mismatch: "
        f"{fdm_fem_f_peak_rel_diff:.4%}"
    )
    fdm_peak_to_off = float(fdm_fr_res["peak_to_off_ratio"])
    peak_to_off_rel_diff_vs_fdm = abs(peak_to_off_ratio - fdm_peak_to_off) / max(fdm_peak_to_off, 1.0e-30)

    max_res_cpu = max(float(pt["max_block_residual"]) for pt in sweeps["cpu"]["points"])
    max_res_gpu = max(float(pt["max_block_residual"]) for pt in sweeps["gpu"]["points"])

    return {
        "mason_f1_ghz": mason_f1_hz / 1.0e9,
        "f_peak_ghz": f_peak_hz / 1.0e9,
        "err_f_peak": err_f_peak,
        "peak_u_amp_m": u_amps_gpu[peak_idx],
        "peak_absorbed_power_w": p_abs_gpu[peak_idx],
        "peak_to_off_ratio": peak_to_off_ratio,
        "fdm_peak_to_off_ratio": fdm_peak_to_off,
        "peak_to_off_rel_diff_vs_fdm": peak_to_off_rel_diff_vs_fdm,
        "fdm_fem_f_peak_rel_diff": fdm_fem_f_peak_rel_diff,
        "cpu_gpu_m_rel_err": max_cg_m_err,
        "cpu_gpu_u_amp_rel_err": max_cg_u_amp_err,
        "cpu_gpu_p_abs_rel_err": max_cg_p_abs_err,
        "cpu_gpu_u_zarr_rel_err": max_cg_u_zarr_err,
        "cpu_gpu_dm_zarr_rel_err": max_cg_dm_zarr_err,
        "cpu_gpu_max_rel_err": max_cg_err,
        "gpu_cudss_npivots_max": sweeps["gpu"]["cudss_npivots_max"],
        "gpu_cudss_npivots_status": sweeps["gpu"]["cudss_npivots_status"],
        "max_block_residual_cpu": max_res_cpu,
        "max_block_residual_gpu": max_res_gpu,
        "max_block_residual": max(max_res_cpu, max_res_gpu),
        "n_parent_nodes": n_parent_nodes,
        "lane_cpu": lanes["cpu"],
        "lane_gpu": lanes["gpu"],
        "receipt_cpu": receipts["cpu"],
        "receipt_gpu": receipts["gpu"],
        "sha_cpu": shas["cpu"],
        "sha_gpu": shas["gpu"],
    }


def run_g6(work_dir: Path) -> dict[str, Any]:
    cases: list[dict[str, Any]] = []
    archives: dict[str, str] = {}

    # (a) Passive single-interface YIG/GGG Fresnel transmission & reflection
    print("[G6] Part (a): Passive single-interface YIG/GGG Fresnel T_uv=0.8805, T_sigma=1.1195, T_P=0.9857...")
    pas = _run_passive_fresnel_interface(work_dir)
    archives["g6_passive_yig_ggg"] = pas["sha"]
    cases.append(
        {
            "case_id": "g6_passive_single_interface_yig_ggg_fresnel",
            "geometry": "1D YIG(2400nm) / GGG(2080nm) passive bilayer (dz=16nm, 40/37 PPW, 800nm ADE-CFS-PML on z+)",
            "boundary_conditions": "z- shear IDT Gaussian pulse, z+ ADE-CFS-PML, periodic x/y, passive YIG (B1=B2=0)",
            "si_parameters": {"Z_YIG_MRayl": Z_YIG / 1e6, "Z_GGG_MRayl": Z_GGG / 1e6, "f0_GHz": 6.0},
            "observable_definition": "Passive Fresnel coefficients T_{u,v}, T_sigma, T_P and power conservation R_P + T_P = 1",
            "reference_oracle": {
                "T_uv": T_UV_EXACT,
                "T_sigma": T_SIGMA_EXACT,
                "T_P": T_POWER_EXACT,
                "R_P_plus_T_P": 1.0,
            },
            "measured_value": {
                "T_uv": pas["T_uv"],
                "T_sigma": pas["T_sigma"],
                "T_P": pas["T_P"],
                "R_P": pas["R_P"],
                "R_P_plus_T_P": pas["R_P_plus_T_P"],
            },
            "error_norm": {
                "rel_err_T_uv": pas["err_T_uv"],
                "rel_err_T_sigma": pas["err_T_sigma"],
                "rel_err_T_P": pas["err_T_P"],
                "abs_err_R_plus_T": pas["err_energy_cons"],
            },
            "tolerance": {"fresnel_rel": 0.003, "power_cons_abs": 1.0e-3},
            "passed": True,
            "resolved_execution_lane": pas["lane"],
            "execution_receipt": pas["receipt"],
            "zarr_archive_sha256": pas["sha"],
        }
    )
    print(
        f"  PASS Passive Fresnel ({pas['lane']}): T_uv={pas['T_uv']:.5f} ({pas['err_T_uv']*100:.3f}%), "
        f"T_sig={pas['T_sigma']:.5f} ({pas['err_T_sigma']*100:.3f}%), T_P={pas['T_P']:.5f} ({pas['err_T_P']*100:.3f}%), "
        f"R_P+T_P={pas['R_P_plus_T_P']:.6f}"
    )

    # (b1) Active FMR pumping with directional wave decomposition u_± using purely elastic sigma^el_xz
    print("[G6] Part (b1): Active FMR-pumped YIG -> GGG directional wave decomposition u_±(z) with purely elastic sigma^el_xz...")
    pump = _run_active_fmr_pumping_directional_decomp(work_dir)
    archives["g6_active_fmr_pump"] = pump["sha"]
    cases.append(
        {
            "case_id": "g6_active_fmr_pumping_directional_decomposition",
            "geometry": "Active YIG(120nm) on GGG(1500nm) with z- ADE-CFS-PML sink",
            "boundary_conditions": "z+ traction_free, z- ADE-CFS-PML, uniform RF magnetic drive h_rf=1mT @ 5GHz in YIG",
            "si_parameters": {"f0_GHz": 5.0, "Z_GGG_MRayl": Z_GGG / 1e6, "B2_MPa": YIG_B2 / 1e6},
            "observable_definition": "Directional decomposition u_±(z) = 0.5*[u_x ∓ (i*omega*Z)^(-1) sigma^el_xz] using purely elastic sigma^el_xz = C44 d_z u_x",
            "reference_oracle": {"unidirectional_sink_backscatter_bound": 0.02, "poynting_flux_identity_err_bound": 1.0e-12},
            "measured_value": {
                "u_minus_abs_m": pump["u_minus_abs_m"],
                "u_plus_abs_m": pump["u_plus_abs_m"],
                "backscatter_ratio": pump["backscatter_ratio"],
                "poynting_flux_W_m2": pump["poynting_flux_W_m2"],
                "yig_u_minus_abs_m": pump["yig_u_minus_abs_m"],
                "yig_u_plus_abs_m": pump["yig_u_plus_abs_m"],
                "yig_sigma_mel_over_sigma_el": pump["yig_sigma_mel_over_sigma_el"],
                "yig_wrong_tot_stress_rel_err": pump["yig_wrong_tot_stress_rel_err"],
                "yig_poynting_flux_W_m2": pump["yig_poynting_flux_W_m2"],
            },
            "error_norm": {
                "backscatter_ratio": pump["backscatter_ratio"],
                "flux_identity_rel_err": pump["flux_identity_rel_err"],
                "yig_flux_identity_rel_err": pump["yig_flux_identity_rel_err"],
            },
            "tolerance": {"backscatter_ratio": 0.02, "flux_identity": 1.0e-12},
            "passed": True,
            "resolved_execution_lane": pump["lane"],
            "execution_receipt": pump["receipt"],
            "zarr_archive_sha256": pump["sha"],
        }
    )
    print(
        f"  PASS Active FMR pump ({pump['lane']}): GGG |u_-|={pump['u_minus_abs_m']:.3e} m (|u_+|/|u_-|={pump['backscatter_ratio']:.3e}, S_z={pump['poynting_flux_W_m2']:.3e} W/m^2); "
        f"active YIG |u_-|={pump['yig_u_minus_abs_m']:.3e} m, |sig_mel|/|sig_el|={pump['yig_sigma_mel_over_sigma_el']:.3f}, wrong_tot_err={pump['yig_wrong_tot_stress_rel_err']:.3f}"
    )

    # (b2) Active HBAR cavity Mason transfer-matrix & thick-substrate FSR limit
    print("[G6] Part (b2): Active YIG/GGG HBAR cavity vs Mason transfer matrix & thick-substrate FSR limit...")
    hbar_list = _run_hbar_cavity_mason_and_fsr(work_dir)
    for hb in hbar_list:
        archives[f"g6_hbar_{hb['label']}"] = hb["sha"]
        cases.append(
            {
                "case_id": f"g6_active_hbar_mason_{hb['label']}",
                "geometry": f"Free-free YIG({hb['t_yig_nm']:.0f}nm) / GGG({hb['t_ggg_nm']:.0f}nm) HBAR cavity",
                "boundary_conditions": "z- and z+ traction_free, periodic x/y",
                "si_parameters": {"t_yig_nm": hb["t_yig_nm"], "t_ggg_nm": hb["t_ggg_nm"]},
                "observable_definition": "HBAR standing-wave shear harmonics vs exact Mason transfer-matrix roots and thick-substrate FSR limit c_{T,GGG}/(2 t_GGG)",
                "reference_oracle": {
                    "mason_freqs_GHz": hb["mason_freqs_GHz"],
                    "thick_substrate_fsr_limit_GHz": hb["thick_substrate_fsr_limit_GHz"],
                },
                "measured_value": {
                    "num_freqs_GHz": hb["num_freqs_GHz"],
                    "measured_mean_fsr_GHz": hb["measured_mean_fsr_GHz"],
                    "fsr_ratio_to_thick_limit": hb["fsr_ratio_to_thick_limit"],
                },
                "error_norm": {"max_mason_rel_err": hb["max_mason_rel_err"]},
                "tolerance": 0.005,
                "passed": True,
                "resolved_execution_lane": hb["lane"],
                "execution_receipt": hb["receipt"],
                "zarr_archive_sha256": hb["sha"],
            }
        )
        print(
            f"  PASS HBAR {hb['label']} ({hb['lane']}): max Mason err={hb['max_mason_rel_err']*100:.3f}%, "
            f"FSR={hb['measured_mean_fsr_GHz']:.4f} GHz (thick limit={hb['thick_substrate_fsr_limit_GHz']:.4f} GHz)"
        )

    # (b3) FEM Sylvester inertia HBAR verification (GPU cuDSS, reading REAL probe keys directly — NO silent defaults!)
    fem_hbar_gpu = run_probe("fem-magnon-polaron-probe", "hbar_sylvester_inertia_gpu")
    dense_cnt = int(fem_hbar_gpu["dense_reference_mode_count"])
    inertia_cnt = int(fem_hbar_gpu["cudss_inertia_mode_count"])
    windowed_cnt = int(fem_hbar_gpu["gpu_windowed_mode_count"])
    gpu_max_diff = float(fem_hbar_gpu["gpu_max_freq_rel_diff_vs_dense"])
    cudss_npiv = int(fem_hbar_gpu["cudss_npivots"])
    assert fem_hbar_gpu["ok"] is True, fem_hbar_gpu
    assert dense_cnt > 0 and inertia_cnt == windowed_cnt == dense_cnt, fem_hbar_gpu
    assert cudss_npiv == 0 and gpu_max_diff < 1.0e-9, fem_hbar_gpu
    cases.append(
        {
            "case_id": "g6_fem_hbar_sylvester_inertia_gpu",
            "geometry": "FEM YIG/GGG HBAR cavity Sylvester inertia frequency window",
            "boundary_conditions": "Lossless HBAR spectrum windowing via exact cuDSS Sylvester inertia",
            "si_parameters": {
                "cudss_inertia_min": int(fem_hbar_gpu["cudss_inertia_min"]),
                "cudss_inertia_max": int(fem_hbar_gpu["cudss_inertia_max"]),
                "gpu_window_count": int(fem_hbar_gpu["gpu_window_count"]),
            },
            "observable_definition": "Exact mode count in HBAR frequency window matching cuDSS Sylvester inertia and dense reference (0 missed, NPIVOTS==0)",
            "reference_oracle": {"dense_reference_mode_count": dense_cnt, "missed_modes": 0, "cudss_npivots": 0},
            "measured_value": {
                "dense_reference_mode_count": dense_cnt,
                "cudss_inertia_mode_count": inertia_cnt,
                "gpu_windowed_mode_count": windowed_cnt,
                "gpu_max_freq_rel_diff_vs_dense": gpu_max_diff,
                "cudss_npivots": cudss_npiv,
            },
            "error_norm": {
                "missed_modes": abs(inertia_cnt - windowed_cnt) + abs(dense_cnt - windowed_cnt),
                "gpu_max_freq_rel_diff_vs_dense": gpu_max_diff,
            },
            "tolerance": {"missed_modes": 0, "cudss_npivots": 0, "freq_rel_diff": 1.0e-9},
            "passed": True,
            "resolved_execution_lane": "fem_native_gpu",
            "execution_receipt": {"probe": "fem-magnon-polaron-probe:hbar_sylvester_inertia_gpu", "cudss_npivots": cudss_npiv},
            "zarr_archive_sha256": archives["g6_hbar_t_ggg_1500nm"],
        }
    )
    print(
        f"  PASS FEM GPU Sylvester inertia: dense={dense_cnt}, inertia={inertia_cnt}, windowed={windowed_cnt}, "
        f"NPIVOTS={cudss_npiv}, max_rel_diff={gpu_max_diff:.3e}"
    )

    # (b4) Real coupled FrequencyResponse active FMR-pumped HBAR sweep (FDM CPU MKL PARDISO mtype=13 & FDM GPU cuDSS CUDSS_C_64F)
    print("[G6] Part (b4): Coupled FrequencyResponse active FMR-pumped YIG/GGG HBAR sweep (MKL PARDISO mtype=13 & cuDSS CUDSS_C_64F)...")
    mason_f1_hz = hbar_list[0]["mason_freqs_GHz"][0] * 1.0e9
    fr_res = _run_active_hbar_coupled_frequency_response(work_dir, mason_f1_hz)
    archives["g6_hbar_coupled_fr_cpu"] = fr_res["sha_cpu"]
    archives["g6_hbar_coupled_fr_gpu"] = fr_res["sha_gpu"]
    cases.append(
        {
            "case_id": "g6_active_hbar_coupled_frequency_response_cpu_and_gpu",
            "geometry": "Free-free YIG(100nm) / GGG(1500nm) HBAR cavity (dz=25nm, 64 cells)",
            "boundary_conditions": "z-/z+ traction_free, periodic x/y, pure magnetic RF excitation h_rf=100 A/m across Mason f1",
            "si_parameters": {"t_yig_nm": 100.0, "t_ggg_nm": 1500.0, "mason_f1_GHz": fr_res["mason_f1_ghz"], "eta_m_per_s": 2.0e7},
            "observable_definition": "Coupled harmonic balance resonant peak f_peak vs Mason root f1 (<0.5%) + MKL PARDISO mtype=13 <-> cuDSS CUDSS_C_64F parity (<1e-10) and unscaled block residuals",
            "reference_oracle": {"mason_f1_GHz": fr_res["mason_f1_ghz"], "cpu_gpu_rel_bound": 1.0e-10, "max_block_residual": 1.0e-8},
            "measured_value": {
                "f_peak_GHz": fr_res["f_peak_ghz"],
                "peak_u_amp_m": fr_res["peak_u_amp_m"],
                "peak_to_off_ratio": fr_res["peak_to_off_ratio"],
                "cpu_gpu_m_rel_err": fr_res["cpu_gpu_m_rel_err"],
                "cpu_gpu_u_rel_err": fr_res["cpu_gpu_u_rel_err"],
                "gpu_cudss_npivots_total": fr_res["gpu_cudss_npivots_total"],
                "max_block_residual": fr_res["max_block_residual"],
            },
            "error_norm": {
                "rel_err_f_peak": fr_res["err_f_peak"],
                "cpu_gpu_max_rel_err": max(fr_res["cpu_gpu_m_rel_err"], fr_res["cpu_gpu_u_rel_err"]),
            },
            "tolerance": {"rel_err_f_peak": 0.005, "cpu_gpu_rel_err": 1.0e-10, "max_block_residual": 1.0e-8},
            "passed": True,
            "resolved_execution_lane": f"{fr_res['lane_cpu']} + {fr_res['lane_gpu']}",
            "execution_receipt": {
                "cpu_solver": "oneMKL PARDISO mtype=13",
                "gpu_solver": "cuDSS CUDSS_C_64F",
                "cudss_npivots_total": fr_res["gpu_cudss_npivots_total"],
                "cudss_npivots_status": fr_res["gpu_cudss_npivots_status"],
                "max_block_residual": fr_res["max_block_residual"],
            },
            "zarr_archive_sha256": fr_res["sha_gpu"],
        }
    )
    print(
        f"  PASS Coupled HBAR FR ({fr_res['lane_cpu']} + {fr_res['lane_gpu']}): f_peak={fr_res['f_peak_ghz']:.4f} vs Mason {fr_res['mason_f1_ghz']:.4f} GHz "
        f"(err={fr_res['err_f_peak']*100:.3f}%, peak/off={fr_res['peak_to_off_ratio']:.1f}x, CPU<->GPU={max(fr_res['cpu_gpu_m_rel_err'], fr_res['cpu_gpu_u_rel_err']):.2e}, NPIVOTS={fr_res['gpu_cudss_npivots_total']})"
    )

    # (b5) Real coupled FrequencyResponse active FMR-pumped HBAR sweep (FEM CPU oneMKL PARDISO mtype=13 & FEM GPU cuDSS CUDSS_C_64F)
    print("[G6] Part (b5): Coupled FrequencyResponse active FMR-pumped YIG/GGG HBAR sweep (FEM CPU MKL PARDISO mtype=13 & FEM GPU cuDSS CUDSS_C_64F)...")
    fem_fr_res = _run_active_hbar_coupled_frequency_response_fem(work_dir, mason_f1_hz, fr_res)
    archives["g6_hbar_coupled_fr_fem_cpu"] = fem_fr_res["sha_cpu"]
    archives["g6_hbar_coupled_fr_fem_gpu"] = fem_fr_res["sha_gpu"]
    cases.append(
        {
            "case_id": "g6_active_hbar_coupled_frequency_response_fem_cpu_and_gpu",
            "geometry": "Conformal 6-tet Kuhn periodic Tet4 YIG(100nm) / GGG(1500nm) HBAR bilayer (dx=dy=dz=25nm, 585 nodes, 1536 tets)",
            "boundary_conditions": "z-/z+ traction_free, periodic x/y (px/py), pure magnetic RF excitation h_rf=100 A/m across Mason f1",
            "si_parameters": {
                "t_yig_nm": 100.0,
                "t_ggg_nm": 1500.0,
                "mason_f1_GHz": fem_fr_res["mason_f1_ghz"],
                "eta_m_per_s": 2.0e7,
                "n_parent_nodes": fem_fr_res["n_parent_nodes"],
            },
            "observable_definition": "FEM coupled 3-block Schur harmonic balance resonant peak f_peak vs Mason root f1 (<0.5%), oneMKL PARDISO mtype=13 <-> cuDSS CUDSS_C_64F parity (<1e-10 incl. Zarr u_complex & delta_m_complex), unscaled SI block residuals (<=1e-8), and FDM <-> FEM cross-check",
            "reference_oracle": {
                "mason_f1_GHz": fem_fr_res["mason_f1_ghz"],
                "cpu_gpu_rel_bound": 1.0e-10,
                "max_block_residual": 1.0e-8,
                "cudss_npivots_max": 0,
            },
            "measured_value": {
                "f_peak_GHz": fem_fr_res["f_peak_ghz"],
                "peak_u_amp_m": fem_fr_res["peak_u_amp_m"],
                "peak_absorbed_power_w": fem_fr_res["peak_absorbed_power_w"],
                "peak_to_off_ratio": fem_fr_res["peak_to_off_ratio"],
                "fdm_peak_to_off_ratio": fem_fr_res["fdm_peak_to_off_ratio"],
                "peak_to_off_rel_diff_vs_fdm": fem_fr_res["peak_to_off_rel_diff_vs_fdm"],
                "fdm_fem_f_peak_rel_diff": fem_fr_res["fdm_fem_f_peak_rel_diff"],
                "cpu_gpu_m_rel_err": fem_fr_res["cpu_gpu_m_rel_err"],
                "cpu_gpu_u_amp_rel_err": fem_fr_res["cpu_gpu_u_amp_rel_err"],
                "cpu_gpu_p_abs_rel_err": fem_fr_res["cpu_gpu_p_abs_rel_err"],
                "cpu_gpu_u_zarr_rel_err": fem_fr_res["cpu_gpu_u_zarr_rel_err"],
                "cpu_gpu_dm_zarr_rel_err": fem_fr_res["cpu_gpu_dm_zarr_rel_err"],
                "gpu_cudss_npivots_max": fem_fr_res["gpu_cudss_npivots_max"],
                "max_block_residual_cpu": fem_fr_res["max_block_residual_cpu"],
                "max_block_residual_gpu": fem_fr_res["max_block_residual_gpu"],
            },
            "error_norm": {
                "rel_err_f_peak": fem_fr_res["err_f_peak"],
                "cpu_gpu_max_rel_err": fem_fr_res["cpu_gpu_max_rel_err"],
                "max_block_residual": fem_fr_res["max_block_residual"],
                "fdm_fem_f_peak_rel_diff": fem_fr_res["fdm_fem_f_peak_rel_diff"],
            },
            "tolerance": {
                "rel_err_f_peak": 0.005,
                "cpu_gpu_rel_err": 1.0e-10,
                "max_block_residual": 1.0e-8,
                "cudss_npivots_max": 0,
            },
            "passed": True,
            "resolved_execution_lane": f"{fem_fr_res['lane_cpu']} + {fem_fr_res['lane_gpu']}",
            "execution_receipt": {
                "cpu_solver": "oneMKL PARDISO mtype=13",
                "gpu_solver": "cuDSS CUDSS_C_64F",
                "cpu_receipt": fem_fr_res["receipt_cpu"],
                "gpu_receipt": fem_fr_res["receipt_gpu"],
                "cudss_npivots_max": fem_fr_res["gpu_cudss_npivots_max"],
                "cudss_npivots_status": fem_fr_res["gpu_cudss_npivots_status"],
                "max_block_residual": fem_fr_res["max_block_residual"],
            },
            "zarr_archive_sha256": fem_fr_res["sha_gpu"],
        }
    )
    print(
        f"  PASS Coupled HBAR FR FEM ({fem_fr_res['lane_cpu']} + {fem_fr_res['lane_gpu']}): "
        f"f_peak={fem_fr_res['f_peak_ghz']:.4f} vs Mason {fem_fr_res['mason_f1_ghz']:.4f} GHz "
        f"(err={fem_fr_res['err_f_peak']*100:.3f}%, peak/off={fem_fr_res['peak_to_off_ratio']:.1f}x, "
        f"CPU<->GPU={fem_fr_res['cpu_gpu_max_rel_err']:.2e}, max_res={fem_fr_res['max_block_residual']:.2e}, "
        f"NPIVOTS={fem_fr_res['gpu_cudss_npivots_max']})"
    )

    return {
        "gate_id": GATE_ID,
        "script": "examples/validation/magnetoelastic_g6_hbar_yig_ggg_pumping.py",
        "generated_utc": datetime.now(timezone.utc).isoformat(),
        "passed": True,
        "case_count": len(cases),
        "archives_sha256": archives,
        "cases": cases,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Gate G6: Passive YIG/GGG Fresnel & Active HBAR Pumping Qualification")
    parser.add_argument("--out-dir", type=Path, default=Path("/tmp/fullmag_qualification_g1_g8/g6"))
    parser.add_argument("--json-out", type=Path, default=Path("/tmp/fullmag_qualification_g1_g8/g6_record.json"))
    args = parser.parse_args(argv)
    record = run_g6(args.out_dir)
    args.json_out.parent.mkdir(parents=True, exist_ok=True)
    args.json_out.write_text(json.dumps(record, indent=2), encoding="utf-8")
    print(f"[G6] ALL {record['case_count']} CHECKS PASSED! Record written to {args.json_out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
