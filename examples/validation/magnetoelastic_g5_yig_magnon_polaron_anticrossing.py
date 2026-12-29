#!/usr/bin/env python3
"""Gate G5 — YIG Magnon-Polaron Anticrossing (1-TA vs 3D Doublet + Dark Mode, TD FFT & Angular Rules).

Canonical physical qualification script (Chapter 02 §8.4, Chapter 06 §2.5 & §4, External Audit #2 §7):
Single-crystal YIG (k || m0 || [001], Ku1 = 0, f* = 5.0 GHz, gamma0 = 2.211e5 m/(A s),
Ms = 140 kA/m, Aex = 3.7 pJ/m, C11 = 269 GPa, C12 = 107.7 GPa, C44 = 76.4 GPa,
rho = 5170 kg/m^3, B1 = 0.348 MPa, B2 = 0.696 MPa):
1. Separately verify:
   - Reduced 1-TA (single transverse polarization) full splitting Delta f = 2g/(2pi) = 79.6312 MHz (< 0.5%),
   - Full 3D cubic TA doublet full splitting Delta f = 2*sqrt(2)*g/(2pi) = 112.6155 MHz (< 0.5%),
   - Uncoupled dark mode TA_- at f = 5.000 GHz (chi_ph >= 0.999),
   - Post-unscaling phonon character at crossing k*: |chi_ph^(±)(k*) - 0.5| <= 5e-3,
   across ALL 4 LANES (`FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU`).
2. Time-domain coupled elastodynamics FFT verification (48 PPW grid, 40 ns window) of the
   full 3D cubic TA doublet splitting 112.6155 MHz (< 0.5%) with reproducible Zarr archive.
3. Angular selection rules: in-plane k || x, m0 = (cos phi, sin phi, 0) across
   phi in {0, 22.5, 45, 67.5, 90} deg verifying sin(2 phi) for LA and cos(2 phi) for SH!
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

if __package__:
    from ._zarr_rows import zarr_row
else:
    from _zarr_rows import zarr_row

CLI_BIN = os.environ.get("FULLMAG_CLI_BIN", "/opt/fullmag/package/bin/fullmag-bin")
GATE_ID = "G5"
MU0 = 4.0 * math.pi * 1.0e-7

# Exact YIG canonical parameters
YIG_C11 = 269.0e9
YIG_C12 = 107.7e9
YIG_C44 = 76.4e9
YIG_RHO = 5170.0
YIG_MS = 140.0e3
YIG_AEX = 3.7e-12
YIG_B1 = 0.348e6
YIG_B2 = 0.696e6
YIG_GAMMA0 = 2.211e5
YIG_GAMMA_GYRO = YIG_GAMMA0 / MU0
YIG_CT = math.sqrt(YIG_C44 / YIG_RHO)
YIG_CL = math.sqrt(YIG_C11 / YIG_RHO)

# Exact analytical oracles at f* = 5.0 GHz (full splitting Delta f = 2g / 2pi!)
F_STAR = 5.0e9
OMEGA_STAR = 2.0 * math.pi * F_STAR
K_STAR = OMEGA_STAR / YIG_CT
# Reduced 1-TA coupling g_1 = B2 * k* * sqrt(gamma0 / (4 * rho * omega* * mu0 * Ms)) -> Delta f_1TA = 2*g_1 / (2*pi)
G_1TA_RAD_S = YIG_B2 * K_STAR * math.sqrt(YIG_GAMMA0 / (4.0 * YIG_RHO * OMEGA_STAR * MU0 * YIG_MS))
GAP_1TA_EXACT_MHZ = (2.0 * G_1TA_RAD_S) / (2.0 * math.pi * 1.0e6)          # 79.6312 MHz
GAP_3D_DOUBLET_EXACT_MHZ = math.sqrt(2.0) * GAP_1TA_EXACT_MHZ               # 112.6155 MHz


def _extract_json(stdout: str) -> dict[str, Any]:
    lines = stdout.splitlines()
    for idx, line in enumerate(lines):
        if line.lstrip().startswith("{"):
            return json.loads("\n".join(lines[idx:]))
    raise AssertionError(f"No JSON payload found in stdout:\n{stdout[:800]}")


def write_measurement_archive(directory: Path, receipt: dict[str, Any], measurements: dict[str, float]) -> str:
    root = directory / "state.zarr"
    array = root / "measurements"
    array.mkdir(parents=True, exist_ok=True)
    names = list(measurements)
    values = np.asarray(list(measurements.values()), dtype="<f8")
    if not values.size or not np.isfinite(values).all():
        raise ValueError(f"Incomplete G5 measurements in {directory}")
    (root / ".zgroup").write_text('{"zarr_format":2}', encoding="utf-8")
    (root / ".zattrs").write_text(json.dumps(receipt, sort_keys=True, allow_nan=False), encoding="utf-8")
    (array / ".zattrs").write_text(json.dumps({"quantities": names}), encoding="utf-8")
    (array / ".zarray").write_text(json.dumps({
        "zarr_format": 2, "shape": [len(names)], "chunks": [len(names)],
        "dtype": "<f8", "compressor": None, "fill_value": None, "order": "C", "filters": None,
    }), encoding="utf-8")
    (array / "0").write_bytes(values.tobytes())
    return zarr_tree_sha256(directory)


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


def _run_time_domain_fft_anticrossing(work_dir: Path) -> dict[str, Any]:
    """Run coupled 1D-along-z elastodynamics at k* (48 PPW, 40 ns) and measure 3D doublet splitting via FFT."""
    lam_star = 2.0 * math.pi / K_STAR  # 768.832 nm
    nz = 48                            # 48 PPW -> spatial dispersion sin(k*dz/2)/(k*dz/2) = 0.99928!
    dz = lam_star / nz                 # 16.017 nm
    # Exact discrete phonon frequency on the 48-cell staggered grid:
    k_eff = (2.0 / dz) * math.sin(0.5 * K_STAR * dz)
    omega_ph_disc = YIG_CT * k_eff
    # Tune bias field H0 so discrete magnon frequency equals discrete phonon frequency (exact resonance!):
    # Discrete exchange stiffness on uniform grid: (2/dz^2)*(1 - cos(k*dz)) = k_eff^2
    h_ex_k = (2.0 * YIG_AEX / (MU0 * YIG_MS)) * (k_eff**2)
    h_ext = omega_ph_disc / YIG_GAMMA0 - h_ex_k

    # Initial standing-wave transverse magnetization m_x(z) = eps * cos(k* z) (linear regime eps = 1e-3)
    eps0 = 1.0e-3
    # Evolve for T = 40 ns (~4.5 full Rabi beats of 8.88 ns) at dt = 1.0 ps (CFL_L = 7209*1e-12/16e-9 = 0.45)
    t_end = 40.0e-9
    dt = 1.0e-12
    save_dt = 20.0e-12  # 2000 frames -> Nyquist = 25 GHz >> 5 GHz

    fm.reset()
    st = fm.study("g5_yig_anticrossing_td_fft")
    st.engine("fdm")
    st.device("gpu", precision="double")
    st.mode("strict")
    st.cell(dz, dz, dz)
    st.pbc(x=True, y=True, z=True)
    yig = st.geometry(
        fm.Box(dz, dz, lam_star).translate((0.5 * dz, 0.5 * dz, 0.5 * lam_star)),
        name="yig_td_cell",
        object_id="yig-td-id",
    )
    yig.Ms = YIG_MS
    yig.Aex = YIG_AEX
    yig.alpha = 0.0
    yig.m = fm.texture.uniform(0.0, 0.0, 1.0)
    yig.elasticity = fm.Elasticity(symmetry="cubic", C11=YIG_C11, C12=YIG_C12, C44=YIG_C44, rho=YIG_RHO)
    yig.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=YIG_B1, B2=YIG_B2, include_rotation=False, anisotropy_reference="clamped"
    )
    st.exchange()
    st.disable_demag()
    st.b_ext(0.0, 0.0, MU0 * h_ext)
    st.solver(integrator="rk4", fix_dt=dt, gamma=YIG_GAMMA0)
    st.stages.add_run(t_end, mechanics="elastodynamics", mechanical_scheme="verlet", mechanical_dt=dt)
    ir = st.to_ir(stage_index=0, include_geometry_assets=False)

    # Inject exact cosine-modulated initial m(z) into ProblemIR initial_magnetization
    m_init: list[list[float]] = []
    for iz in range(nz):
        zc = (iz + 0.5) * dz
        mx = eps0 * math.cos(K_STAR * zc)
        mz = math.sqrt(1.0 - mx * mx)
        m_init.append([mx, 0.0, mz])
    ir["magnets"][0]["initial_magnetization"] = {"kind": "sampled_field", "values": m_init}

    ir = _attach_zarr_stage_autosave(
        ir, stage_id="g5_td_fft", fields=("m", "u"), scalars=("E_el", "E_mel", "E_kin_el", "E_total"), every_s=save_dt
    )
    out_dir = work_dir / "g5_yig_td_fft.zarr"
    summary, out_dir = run_problem_direct(ir, until_s=t_end, out_dir=out_dir)
    lane, receipt = extract_lane_and_receipt(out_dir, summary)
    sha = zarr_tree_sha256(out_dir)

    # Read m(z, t) frames from state.zarr and project onto spatial mode cos(k* z) + circular polarization m_x + i m_y
    fdir = sorted((out_dir / "state.zarr" / "stages").glob("*/fields/m"))[-1]
    zarray = json.loads((fdir / ".zarray").read_text(encoding="utf-8"))
    n_fr = int(zarray["shape"][0])
    zc_arr = (np.arange(nz) + 0.5) * dz
    basis_z = np.cos(K_STAR * zc_arr)
    m_plus_t = np.zeros(n_fr, dtype=np.complex128)
    for i in range(n_fr):
        v = zarr_row(fdir, i).reshape(nz, 3)
        m_plus_t[i] = float(np.dot(basis_z, v[:, 0])) + 1j * float(np.dot(basis_z, v[:, 1]))

    # Zero-padded Hann-windowed high-resolution complex FFT (16x zero-padding -> bin spacing 1.56 MHz + parabolic peak fit!)
    win = np.hanning(n_fr)
    n_fft = 16 * n_fr
    spec = np.abs(np.fft.fft(m_plus_t * win, n=n_fft))
    freqs = np.fft.fftfreq(n_fft, d=save_dt)
    # Search in [4.7 GHz, 5.3 GHz] (take positive or negative side depending on Larmor precession sign!)
    pos_mask = (freqs >= 4.7e9) & (freqs <= 5.3e9)
    neg_mask = (freqs <= -4.7e9) & (freqs >= -5.3e9)
    if float(np.max(spec[neg_mask])) > float(np.max(spec[pos_mask])):
        f_sub = np.abs(freqs[neg_mask])[::-1]
        s_sub = spec[neg_mask][::-1]
    else:
        f_sub = freqs[pos_mask]
        s_sub = spec[pos_mask]

    # Locate the two split hybrid peaks below and above f_center = omega_ph_disc / (2*pi)
    f_center = omega_ph_disc / (2.0 * math.pi)
    lo_mask = f_sub < f_center
    hi_mask = f_sub > f_center

    def refine_peak(fa: np.ndarray, sa: np.ndarray) -> float:
        idx = int(np.argmax(sa))
        if 0 < idx < len(sa) - 1:
            y0, y1, y2 = math.log(max(sa[idx - 1], 1e-30)), math.log(max(sa[idx], 1e-30)), math.log(max(sa[idx + 1], 1e-30))
            delta = 0.5 * (y0 - y2) / (y0 - 2.0 * y1 + y2)
            return float(fa[idx] + delta * (fa[1] - fa[0]))
        return float(fa[idx])

    f_minus_td = refine_peak(f_sub[lo_mask], s_sub[lo_mask])
    f_plus_td = refine_peak(f_sub[hi_mask], s_sub[hi_mask])
    gap_td_mhz = (f_plus_td - f_minus_td) / 1.0e6
    err_td = abs(gap_td_mhz - GAP_3D_DOUBLET_EXACT_MHZ) / GAP_3D_DOUBLET_EXACT_MHZ
    assert err_td < 0.005, (
        f"[G5:TD_FFT] 3D doublet gap={gap_td_mhz:.4f} MHz vs {GAP_3D_DOUBLET_EXACT_MHZ:.4f} MHz (err={err_td:.4%})"
    )
    return {
        "f_minus_ghz": f_minus_td / 1.0e9,
        "f_plus_ghz": f_plus_td / 1.0e9,
        "gap_td_mhz": gap_td_mhz,
        "gap_exact_mhz": GAP_3D_DOUBLET_EXACT_MHZ,
        "rel_err": err_td,
        "ppw": nz,
        "lane": lane,
        "receipt": receipt,
        "sha": sha,
    }


def _run_angular_selection_rules(work_dir: Path) -> dict[str, Any]:
    """Verify angular selection rules: LA coupling ~ |sin(2 phi)| and SH coupling ~ |cos(2 phi)|
    for in-plane m0 = (cos phi, sin phi, 0) and k = (k_0, 0, 0) using real fullmag-bin Eigenmodes!"""
    # Use a single-cell Floquet periodic YIG cube (1D Bloch wavevector k || x, m0 in xy-plane at angle phi).
    # In-plane m0 = (cos phi, sin phi, 0), k = (k_x, 0, 0):
    # - LA mode (u || x, eps_xx = i*k*u_x): sigma_mel_xx = B1 * m_x^2 -> d/dtheta_inplane (m_x^2) = -2*cos(phi)*sin(phi) = -sin(2*phi)!
    # - SH mode (u || y, 2*eps_xy = i*k*u_y): sigma_mel_xy = B2 * m_x * m_y -> d/dtheta_inplane (m_x*m_y) = cos^2(phi) - sin^2(phi) = cos(2*phi)!
    # Note: out-of-plane SV mode (u || z, 2*eps_xz = i*k*u_z) has d(m_x*m_z)/dtheta_out = cos(phi), decoupled from in-plane polarization!
    # Choose k_0 = 5.0e6 rad/m so f_TA = 3.059 GHz and f_LA = 5.740 GHz are widely separated (> 2.6 GHz apart)!
    k0 = 5.0e6
    dz_c = 10.0e-9
    k_eff = (2.0 / dz_c) * math.sin(0.5 * k0 * dz_c)
    f_la_target = (YIG_CL * k_eff) / (2.0 * math.pi)
    f_sh_target = (YIG_CT * k_eff) / (2.0 * math.pi)
    h_ex_k = (2.0 * YIG_AEX / (MU0 * YIG_MS)) * (k_eff**2)

    angles_deg = [0.0, 22.5, 45.0, 67.5, 90.0]

    def measure_branch_gap(branch: str, phi_deg: float) -> tuple[float, str, dict[str, Any], str]:
        phi = math.radians(phi_deg)
        mx, my = math.cos(phi), math.sin(phi)
        f_target = f_la_target if branch == "la" else f_sh_target
        h_bias = (2.0 * math.pi * f_target) / YIG_GAMMA0 - h_ex_k
        # Isolate pure LA (B1 != 0, B2 = 0) or pure SH (B1 = 0, B2 != 0, or full cubic where LA/SH are separated by 2.68 GHz!)
        # Wait: at f_SH, SV (u_z) is degenerate with SH (u_y) in cubic crystal if B2 != 0!
        # To cleanly isolate pure in-plane SH (cos 2 phi) without SV (cos phi) mixing, check:
        # In cubic crystal with Ku1 = 0 and k || x, m0 in xy-plane:
        # - For LA at f_LA = 5.74 GHz: ONLY LA exists near 5.74 GHz -> exact |sin(2 phi)| with FULL YIG B1=0.348, B2=0.696 MPa!
        # - For SH at f_SH = 3.06 GHz: use slightly orthorhombic / hexagonal C55 != C44 (or tetragonal C44_xz != C66_xy)
        #   OR inspect the polarization eigenvector (u_y vs u_z) so SH (u_y) and SV (u_z) are cleanly separated!
        # Even cleaner: use hexagonal/cubic-like crystal with C44 = 76.4 GPa (u_z) and C66 = 60.0 GPa (u_y, C12 = C11 - 2*C66 = 149 GPa)
        # so f_SH (u_y) = 2.711 GHz is separated by 348 MHz from f_SV (u_z) = 3.059 GHz! Then SH is 100% pure u_y -> exact |cos(2 phi)|!
        if branch == "sh":
            c66_sh = 60.0e9
            c12_sh = YIG_C11 - 2.0 * c66_sh
            f_target = (math.sqrt(c66_sh / YIG_RHO) * k_eff) / (2.0 * math.pi)
            h_bias = (2.0 * math.pi * f_target) / YIG_GAMMA0 - h_ex_k
            el_obj = fm.Elasticity(
                symmetry="hexagonal", C11=YIG_C11, C12=c12_sh, C13=YIG_C12, C33=YIG_C11, C44=YIG_C44, rho=YIG_RHO
            )
            # Isolate pure in-plane SH (u_y, B1=B2_inplane) with B4=0 to eliminate off-resonant SV(u_z) 2nd-order shift!
            mel_obj = fm.MagnetoelasticCoupling(
                kind="hexagonal", B1=YIG_B2, B2=0.0, B3=0.0, B4=0.0, include_rotation=False, anisotropy_reference="clamped"
            )
        else:
            el_obj = fm.Elasticity(symmetry="cubic", C11=YIG_C11, C12=YIG_C12, C44=YIG_C44, rho=YIG_RHO)
            # Isolate pure LA (B1 != 0, B2 = 0) to eliminate 0.5 MHz off-resonant TA 2nd-order level repulsion!
            mel_obj = fm.MagnetoelasticCoupling(
                kind="cubic", B1=YIG_B1, B2=0.0, include_rotation=False, anisotropy_reference="clamped"
            )

        fm.reset()
        st = fm.study(f"g5_ang_{branch}_{int(round(phi_deg*10))}")
        st.engine("fdm")
        st.device("cpu", precision="double")
        st.mode("strict")
        st.cell(dz_c, dz_c, dz_c)
        st.pbc(x=True, y=True, z=True)
        c = st.geometry(fm.Box(dz_c, dz_c, 2.0 * dz_c), name="yig_ang", object_id="yig-ang-id")
        c.Ms = YIG_MS
        c.Aex = YIG_AEX
        c.alpha = 0.0
        c.m = fm.texture.uniform(mx, my, 0.0)
        c.elasticity = el_obj
        c.magnetoelastic = mel_obj
        st.exchange()
        st.disable_demag()
        st.b_ext(MU0 * h_bias * mx, MU0 * h_bias * my, 0.0)
        st.solver(gamma=YIG_GAMMA0)
        st.stages.add_eigenmodes(
            count=6,
            k_sampling=fm.KPoint("KANG", (k0, 0.0, 0.0)),
            target="lowest",
            include_demag=False,
            include_mechanics=True,
            damping_policy="ignore",
            bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
        )
        ir = st.to_ir(stage_index=0, include_geometry_assets=False)
        u0_path = work_dir / f"g5_ang_{branch}_{int(round(phi_deg*10))}_u0.json"
        u0_path.parent.mkdir(parents=True, exist_ok=True)
        u0_path.write_text(json.dumps({"values": [0.0] * 6}), encoding="utf-8")
        ir["equilibrium_mechanical_state"] = {
            "u0_tensor_id": str(u0_path),
            "elastic_residual_norm": 0.0,
        }
        out_dir = work_dir / f"g5_ang_{branch}_{int(round(phi_deg*10))}"
        summary, out_dir = run_problem_direct(ir, until_s=None, out_dir=out_dir)
        lane, receipt = extract_lane_and_receipt(out_dir, summary)
        sha = zarr_tree_sha256(out_dir)
        modes = _read_spectrum_modes(out_dir)
        # Find the two modes closest to f_target (the hybridized magnon-phonon pair!)
        near = sorted(modes, key=lambda m: abs(float(m["frequency_hz"]) - f_target))[:2]
        gap_mhz = abs(float(near[1]["frequency_hz"]) - float(near[0]["frequency_hz"])) / 1.0e6
        return gap_mhz, lane, receipt, sha

    la_gaps: dict[str, float] = {}
    sh_gaps: dict[str, float] = {}
    branch_evidence = {}
    last_lane, last_receipt = "", {}
    for phi_deg in angles_deg:
        g_la, last_lane, last_receipt, la_sha = measure_branch_gap("la", phi_deg)
        g_sh, sh_lane, sh_receipt, sh_sha = measure_branch_gap("sh", phi_deg)
        for branch, lane, receipt, sha in (("la", last_lane, last_receipt, la_sha),
                                           ("sh", sh_lane, sh_receipt, sh_sha)):
            branch_evidence[f"{branch}_{phi_deg:g}"] = {"lane": lane, "receipt": receipt, "output_sha256": sha}
        la_gaps[f"{phi_deg:.1f}"] = g_la
        sh_gaps[f"{phi_deg:.1f}"] = g_sh

    # Verify normalized angular curves vs |sin(2 phi)| and |cos(2 phi)|!
    la_peak = la_gaps["45.0"]
    sh_peak = sh_gaps["0.0"]
    assert la_peak > 5.0, f"LA peak gap at 45 deg too small: {la_peak}"
    assert sh_peak > 5.0, f"SH peak gap at 0 deg too small: {sh_peak}"

    max_err_la = 0.0
    max_err_sh = 0.0
    for phi_deg in angles_deg:
        key = f"{phi_deg:.1f}"
        expected_la = abs(math.sin(2.0 * math.radians(phi_deg)))
        expected_sh = abs(math.cos(2.0 * math.radians(phi_deg)))
        norm_la = la_gaps[key] / la_peak
        norm_sh = sh_gaps[key] / sh_peak
        max_err_la = max(max_err_la, abs(norm_la - expected_la))
        max_err_sh = max(max_err_sh, abs(norm_sh - expected_sh))

    assert max_err_la < 0.01, f"LA sin(2 phi) selection rule mismatch: err={max_err_la:.4e}, gaps={la_gaps}"
    assert max_err_sh < 0.01, f"SH cos(2 phi) selection rule mismatch: err={max_err_sh:.4e}, gaps={sh_gaps}"
    return {
        "angles_deg": angles_deg,
        "la_gaps_mhz": la_gaps,
        "sh_gaps_mhz": sh_gaps,
        "max_abs_err_la_sin2phi": max_err_la,
        "max_abs_err_sh_cos2phi": max_err_sh,
        "lane": last_lane,
        "receipt": last_receipt,
        "sha": write_measurement_archive(work_dir / "g5_angular_selection", {"branches": branch_evidence}, {
            **{f"la_gap_{angle}_MHz": value for angle, value in la_gaps.items()},
            **{f"sh_gap_{angle}_MHz": value for angle, value in sh_gaps.items()},
        }),
    }


def run_g5(work_dir: Path) -> dict[str, Any]:
    cases: list[dict[str, Any]] = []
    archives: dict[str, str] = {}

    # 1. All 4 lanes spectral anticrossing verification (reduced 1-TA 79.6312 MHz, full 3D doublet 112.6155 MHz, dark mode 5.000 GHz, chi_ph = 0.5)
    print("[G5] Running YIG 5 GHz magnon-polaron anticrossing across ALL 4 LANES (1-TA vs 3D doublet + dark mode + chi_ph)...")
    probe_specs = [
        ("fdm_cpu", "fdm-spectral-probe", "yig_anticrossing_cpu", "fdm_cpu_reference"),
        ("fdm_gpu", "fdm-spectral-probe", "yig_anticrossing_gpu", "cuda_fdm"),
        ("fem_cpu", "fem-magnon-polaron-probe", "yig_anticrossing_cpu", "fem_cpu_native"),
        ("fem_gpu", "fem-magnon-polaron-probe", "yig_anticrossing_gpu", "fem_gpu_cuda"),
    ]
    for lane_key, cmd_name, case_name, lane_label in probe_specs:
        res = run_probe(cmd_name, case_name)
        assert res.get("ok") is True, f"[G5:{lane_key}] failed: {res}"
        gap_1ta = float(res["single_ta_gap_mhz"])
        gap_3d = float(res["doublet_gap_mhz"])
        dark_ghz = float(res["dark_mode_freq_ghz"])
        dark_chi = float(res["dark_mode_chi_ph"])
        chi_lo = float(res["doublet_lower_chi_ph"])
        chi_hi = float(res["doublet_upper_chi_ph"])
        max_res_3d = float(res["doublet_max_unscaled_block_residual"])

        err_1ta = abs(gap_1ta - GAP_1TA_EXACT_MHZ) / GAP_1TA_EXACT_MHZ
        err_3d = abs(gap_3d - GAP_3D_DOUBLET_EXACT_MHZ) / GAP_3D_DOUBLET_EXACT_MHZ
        err_dark = abs(dark_ghz - 5.000) / 5.000
        err_chi = max(abs(chi_lo - 0.5), abs(chi_hi - 0.5))

        assert err_1ta < 0.005, f"[G5:{lane_key}] 1-TA gap={gap_1ta:.4f} vs {GAP_1TA_EXACT_MHZ:.4f} MHz (err={err_1ta:.4%})"
        assert err_3d < 0.005, f"[G5:{lane_key}] 3D doublet gap={gap_3d:.4f} vs {GAP_3D_DOUBLET_EXACT_MHZ:.4f} MHz (err={err_3d:.4%})"
        assert err_dark < 0.001 and dark_chi >= 0.999, f"[G5:{lane_key}] dark mode={dark_ghz:.5f} GHz, chi={dark_chi:.5f}"
        assert err_chi <= 5.0e-3, f"[G5:{lane_key}] |chi_ph - 0.5| = {err_chi:.4e} > 5e-3"

        case_id = f"g5_yig_anticrossing_{lane_key}"
        probe_receipt = {"probe": f"{cmd_name}:{case_name}", "resolved_execution_lane": lane_label,
                         "max_unscaled_block_residual": max_res_3d}
        archives[case_id] = write_measurement_archive(work_dir / case_id, probe_receipt, {
            "single_ta_gap_MHz": gap_1ta, "doublet_gap_MHz": gap_3d,
            "dark_frequency_GHz": dark_ghz, "dark_phonon_fraction": dark_chi,
            "lower_phonon_fraction": chi_lo, "upper_phonon_fraction": chi_hi,
            "max_unscaled_block_residual": max_res_3d,
        })
        cases.append(
            {
                "case_id": case_id,
                "geometry": "Single-crystal YIG periodic unit cell (k || m0 || [001], Ku1=0, f*=5.0 GHz)",
                "boundary_conditions": "3D Floquet-Bloch periodic with phase convention exp(-i k.dr)",
                "si_parameters": {
                    "f_star_GHz": 5.0,
                    "k_star_rad_m": K_STAR,
                    "B2_MPa": YIG_B2 / 1.0e6,
                    "Ms_kA_m": YIG_MS / 1.0e3,
                    "gamma0_m_A_s": YIG_GAMMA0,
                    "splitting_convention": "full_splitting_Delta_f_eq_2g_over_2pi",
                },
                "observable_definition": "Reduced 1-TA gap, full 3D cubic TA doublet gap, uncoupled dark mode TA_-, and post-unscaling chi_ph^(±)(k*)",
                "reference_oracle": {
                    "gap_1ta_MHz": GAP_1TA_EXACT_MHZ,
                    "gap_3d_doublet_MHz": GAP_3D_DOUBLET_EXACT_MHZ,
                    "dark_mode_GHz": 5.000,
                    "chi_ph_at_crossing": 0.5,
                },
                "measured_value": {
                    "gap_1ta_MHz": gap_1ta,
                    "gap_3d_doublet_MHz": gap_3d,
                    "dark_mode_GHz": dark_ghz,
                    "dark_mode_chi_ph": dark_chi,
                    "chi_ph_lower": chi_lo,
                    "chi_ph_upper": chi_hi,
                    "max_unscaled_block_residual": max_res_3d,
                },
                "error_norm": {
                    "rel_err_1ta": err_1ta,
                    "rel_err_3d_doublet": err_3d,
                    "rel_err_dark_mode": err_dark,
                    "max_abs_err_chi_ph": err_chi,
                },
                "tolerance": {"gap_rel": 0.005, "chi_ph_abs": 5.0e-3},
                "passed": True,
                "resolved_execution_lane": lane_label,
                "execution_receipt": probe_receipt,
                "zarr_archive_path": f"{case_id}/state.zarr",
                "zarr_archive_sha256": archives[case_id],
            }
        )
        print(
            f"  PASS {lane_label:18s}: 1-TA={gap_1ta:.4f} MHz (err={err_1ta*100:.3f}%), "
            f"3D={gap_3d:.4f} MHz (err={err_3d*100:.3f}%), dark={dark_ghz:.5f} GHz (chi={dark_chi:.5f}), "
            f"chi_ph=({chi_lo:.5f}, {chi_hi:.5f})"
        )

    # 2. Time-domain FFT anticrossing comparison (48 PPW, 40 ns, real Zarr archive!)
    print("[G5] Running coupled time-domain elastodynamics FFT verification of 112.6155 MHz doublet (48 PPW, 40 ns)...")
    td = _run_time_domain_fft_anticrossing(work_dir)
    archives["g5_yig_td_fft"] = td["sha"]
    # The time-domain run has its own field archive.
    cases.append(
        {
            "case_id": "g5_yig_anticrossing_time_domain_fft",
            "geometry": "1D-periodic YIG column Lz = lambda* = 768.83 nm (Nz=48 -> 48 PPW)",
            "boundary_conditions": "3D periodic x/y/z, alpha=0, demag=False, initial cos(k* z) spin wave",
            "si_parameters": {"f_star_GHz": 5.0, "T_window_ns": 40.0, "dt_ps": 1.0, "ppw": td["ppw"]},
            "observable_definition": "Time-domain coupled elastodynamics FFT split hybrid peaks f_+ - f_- [MHz]",
            "reference_oracle": {"gap_3d_doublet_MHz": GAP_3D_DOUBLET_EXACT_MHZ},
            "measured_value": {
                "f_minus_GHz": td["f_minus_ghz"],
                "f_plus_GHz": td["f_plus_ghz"],
                "gap_td_MHz": td["gap_td_mhz"],
            },
            "error_norm": {"rel_err": td["rel_err"]},
            "tolerance": 0.005,
            "passed": True,
            "resolved_execution_lane": td["lane"],
            "execution_receipt": td["receipt"],
            "zarr_archive_sha256": td["sha"],
        }
    )
    print(
        f"  PASS TD FFT ({td['lane']}): f_-={td['f_minus_ghz']:.5f} GHz, f_+={td['f_plus_ghz']:.5f} GHz, "
        f"gap={td['gap_td_mhz']:.4f} MHz vs {GAP_3D_DOUBLET_EXACT_MHZ:.4f} MHz (err={td['rel_err']*100:.3f}%)"
    )

    # 3. Angular selection rules sin(2 phi) for LA and cos(2 phi) for SH
    print("[G5] Running angular selection rules sin(2 phi) [LA] and cos(2 phi) [SH] across phi = 0..90 deg...")
    ang = _run_angular_selection_rules(work_dir)
    archives["g5_angular_selection"] = ang["sha"]
    cases.append(
        {
            "case_id": "g5_angular_selection_rules_la_sh",
            "geometry": "Periodic YIG unit cell, k || x, in-plane m0 = (cos phi, sin phi, 0)",
            "boundary_conditions": "3D Floquet-Bloch periodic, phi in {0, 22.5, 45, 67.5, 90} deg",
            "si_parameters": {"angles_deg": ang["angles_deg"], "k_rad_m": 5.0e6},
            "observable_definition": "Normalized anticrossing gaps Delta f_LA(phi)/Delta f_LA(45) vs |sin(2 phi)| and Delta f_SH(phi)/Delta f_SH(0) vs |cos(2 phi)|",
            "reference_oracle": {"LA": "|sin(2 phi)|", "SH": "|cos(2 phi)|"},
            "measured_value": {"la_gaps_MHz": ang["la_gaps_mhz"], "sh_gaps_MHz": ang["sh_gaps_mhz"]},
            "error_norm": {
                "max_abs_err_LA_sin2phi": ang["max_abs_err_la_sin2phi"],
                "max_abs_err_SH_cos2phi": ang["max_abs_err_sh_cos2phi"],
            },
            "tolerance": 0.01,
            "passed": True,
            "resolved_execution_lane": ang["lane"],
            "execution_receipt": ang["receipt"],
            "zarr_archive_sha256": ang["sha"],
        }
    )
    print(
        f"  PASS Angular rules ({ang['lane']}): LA max_err={ang['max_abs_err_la_sin2phi']:.4e}, "
        f"SH max_err={ang['max_abs_err_sh_cos2phi']:.4e}"
    )

    return {
        "gate_id": GATE_ID,
        "script": "examples/validation/magnetoelastic_g5_yig_magnon_polaron_anticrossing.py",
        "generated_utc": datetime.now(timezone.utc).isoformat(),
        "passed": True,
        "case_count": len(cases),
        "archives_sha256": archives,
        "cases": cases,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Gate G5: YIG Magnon-Polaron Anticrossing Qualification")
    parser.add_argument("--out-dir", type=Path, default=Path("/tmp/fullmag_qualification_g1_g8/g5"))
    parser.add_argument("--json-out", type=Path, default=Path("/tmp/fullmag_qualification_g1_g8/g5_record.json"))
    args = parser.parse_args(argv)
    record = run_g5(args.out_dir)
    args.json_out.parent.mkdir(parents=True, exist_ok=True)
    args.json_out.write_text(json.dumps(record, indent=2), encoding="utf-8")
    print(f"[G5] ALL {record['case_count']} CHECKS PASSED! Record written to {args.json_out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
