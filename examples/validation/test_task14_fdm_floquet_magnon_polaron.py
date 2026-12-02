#!/usr/bin/env python3
"""Task 14 (PR-6 cz. 2) validation suite: Congruently-Scaled FDM Floquet-Bloch
(kx, ky, omega) 1D-in-z Multilayer Solver & 3D Harmonic Balance Solver (FDM CPU & FDM GPU).

Verifies all mandatory Task 14 contracts on the real compiled `fullmag-bin` inside the
managed Docker DEV backend container (RTX 4080 SUPER, sm_89, without CUDA_LAUNCH_BLOCKING):

  - Test 1: PMA Goldstone Zero Mode, Melcher K_uu^rot Ablation, Non-Uniform Helical
            Exchange Curvature (-2 A_ex |grad m0|^2), & Thin-Film Dynamic Demag N_zz(qd)
            on BOTH FDM CPU (MKL LAPACK zgeev) and FDM GPU (cusolverDnXgeev).
  - Test 2: Rayleigh-Damon-Eshbach Non-Reciprocity (omega(+kx) != omega(-kx)) on an
            in-plane magnetized film AND quantitative agreement against a 2D FFT
            of a real FullMag FDM time-domain elastodynamics simulation.
  - Test 3: Cross-Lane Parity vs Task 13 FEM (< 0.2%) on YIG 5 GHz magnon-polaron
            anticrossing (3D cubic TA doublet 112.6155 MHz + dark TA- 5.000 GHz vs
            isolated 1-TA 79.6312 MHz, |chi_ph^(+/-)(k*) - 0.5| <= 5e-3, unscaled
            block residuals <= 1e-8, CPU<->GPU parity <= 1e-11), Turov-Shavrov gap,
            plus YIG/GGG HBAR multilayer E2E & M_track branch_id tracking.
  - Test 4: 3D Harmonic Balance (FdmFrequencyResponse) Audit #1 P0.2 E2E on BOTH FDM CPU
            (oneMKL PARDISO mtype=13) and FDM GPU (complex cuDSS CUDSS_C_64F, NPIVOTS==0),
            independent mixed damping policies, strict EquilibriumMechanicalStateIR &
            Float32 fail-closed guards, OpenMP hygiene (libgomp.so.1 ONLY, ZERO libiomp5.so),
            and 0725 scientific documentation parity.
  - Test 5: Review Fix Round 1 contracts (C1-C5, I1-I5): canonical Ku2/Kc3 anisotropy,
            anisotropic-elastic isotropic b_iso = -3*lambda_s*mu_voigt parity, Rayleigh beta_R
            exact equivalence to Kelvin-Voigt eta = beta_R * C_lab (no 2x double-counting),
            dynamic free-surface viscous ghost shear DOFs (CPU & GPU parity <= 1e-11, eps_g <= 1e-10),
            PARDISO Phase 11 symbolic analysis reuse (phase11==1, phase22==3), solid-air u0
            interior gradient reconstruction & SO(3) rot0 covariance, m_complex mag-subgrid size &
            absorbed_power_density [W/m^3] unit on GGG/YIG multilayer, and E2E fail-closed guards
            (DMI, non-periodic lateral BCs, laterally patterned m0, AdeCfsPml, k != 0, periodic demag).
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


def _find_fdm_library() -> str:
    override = os.environ.get("FULLMAG_FDM_LIBRARY")
    if override is not None:
        if not Path(override).is_absolute() or not Path(override).is_file():
            raise RuntimeError(f"Invalid FULLMAG_FDM_LIBRARY: {override}")
        return override
    for candidate in (
        "/opt/fullmag/package/lib/libfullmag_fdm.so.0",
        "/opt/fullmag/package/lib/libfullmag_fdm.so",
    ):
        if Path(candidate).is_file():
            return candidate
    raise RuntimeError("libfullmag_fdm.so.0 not found in /opt/fullmag/package/lib")


def _extract_json(text: str) -> dict[str, Any]:
    start = text.find("{")
    end = text.rfind("}")
    if start < 0 or end < start:
        raise AssertionError(f"Expected JSON payload in output, got:\n{text}")
    return json.loads(text[start : end + 1])


def run_problem_direct(
    ir: dict[str, Any],
    *,
    until_s: float = 1.0e-12,
    extra_env: dict[str, str] | None = None,
    expect_ok: bool = True,
) -> tuple[int, dict[str, Any] | None, Path, str]:
    cli_bin = _find_cli_binary()
    tmpdir = Path(tempfile.mkdtemp(prefix="fullmag_task14_"))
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


def run_fdm_spectral_probe(case: str) -> dict[str, Any]:
    cli_bin = _find_cli_binary()
    env = os.environ.copy()
    env.pop("CUDA_LAUNCH_BLOCKING", None)
    cmd = [cli_bin, "fdm-spectral-probe", "--case", case]
    proc = subprocess.run(cmd, capture_output=True, text=True, env=env, check=False)
    if proc.returncode != 0:
        raise AssertionError(
            f"[fdm-spectral-probe:{case}] failed (rc={proc.returncode}):\n"
            f"STDERR:\n{proc.stderr}\nSTDOUT:\n{proc.stdout}"
        )
    return _extract_json(proc.stdout)


def run_fem_magnon_polaron_probe(case: str) -> dict[str, Any]:
    cli_bin = _find_cli_binary()
    env = os.environ.copy()
    env.pop("CUDA_LAUNCH_BLOCKING", None)
    cmd = [cli_bin, "fem-magnon-polaron-probe", "--case", case]
    proc = subprocess.run(cmd, capture_output=True, text=True, env=env, check=False)
    if proc.returncode != 0:
        raise AssertionError(
            f"[fem-magnon-polaron-probe:{case}] failed (rc={proc.returncode}):\n"
            f"STDERR:\n{proc.stderr}\nSTDOUT:\n{proc.stdout}"
        )
    return _extract_json(proc.stdout)


def _write_certified_u0_json(path: Path, values_xyz: list[list[float]]) -> dict[str, Any]:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(
        json.dumps({"cell_count": len(values_xyz), "values": values_xyz}),
        encoding="utf-8",
    )
    return {
        "u0_tensor_id": str(path),
        "elastic_residual_norm": 0.0,
    }


def _find_latest_u_snapshot(out_dir: Path) -> Path:
    candidates = sorted((out_dir / "fields" / "u").glob("step_*.json"))
    if candidates:
        return candidates[-1]
    for p in sorted(out_dir.rglob("*.json")):
        if "/u/" in p.as_posix() and p.name.startswith("step_"):
            return p
    raise AssertionError(f"Could not locate saved displacement snapshot 'u' in {out_dir}")


def _load_field_series_json(out_dir: Path, field_name: str) -> tuple[np.ndarray, np.ndarray]:
    """Load saved field snapshots (Zarr v2 or JSON) for `field_name` with exact timestamps."""
    zarr_dir = out_dir / "fields" / f"{field_name}.zarr"
    if zarr_dir.is_dir() and (zarr_dir / ".zarray").is_file():
        zmeta = json.loads((zarr_dir / ".zarray").read_text(encoding="utf-8"))
        chunk_shape = tuple(int(c) for c in zmeta["chunks"])
        dtype = np.dtype(zmeta["dtype"])
        frames_doc = json.loads((out_dir / "frames.json").read_text(encoding="utf-8"))
        frames = []
        times = []
        for entry in frames_doc.get("frames", []):
            if field_name not in entry.get("quantity_ids", []):
                continue
            idx = int(entry["index"])
            chunk_path = zarr_dir / f"{idx}.0.0"
            if not chunk_path.is_file():
                continue
            raw = np.fromfile(chunk_path, dtype=dtype).reshape(chunk_shape)
            # Stored as (1, 3, n_cells) -> transpose to (n_cells, 3)
            frames.append(np.asarray(raw[0].T, dtype=np.float64))
            times.append(float(entry["time_s"]))
        if not frames:
            raise AssertionError(f"No Zarr chunks loaded from {zarr_dir}")
        return np.asarray(times, dtype=np.float64), np.stack(frames, axis=0)

    field_dir = out_dir / "fields" / field_name
    files = sorted(field_dir.glob("step_*.json"))
    if not files:
        raise AssertionError(f"No JSON or Zarr snapshots found for '{field_name}' in {out_dir / 'fields'}")
    meta = json.loads((out_dir / "metadata.json").read_text(encoding="utf-8"))
    time_by_path: dict[str, float] = {}
    for snap in meta.get("field_snapshots", []):
        if snap.get("quantity") == field_name or snap.get("name") == field_name:
            rel = str(snap.get("path", ""))
            t = snap.get("time_s", snap.get("time", None))
            if t is not None:
                time_by_path[Path(rel).name] = float(t)
    frames = []
    times = []
    for idx, f in enumerate(files):
        payload = json.loads(f.read_text(encoding="utf-8"))
        arr = np.asarray(payload["values"] if isinstance(payload, dict) else payload, dtype=np.float64)
        frames.append(arr)
        if f.name in time_by_path:
            times.append(time_by_path[f.name])
        elif isinstance(payload, dict) and "time_s" in payload:
            times.append(float(payload["time_s"]))
        elif isinstance(payload, dict) and "time" in payload:
            times.append(float(payload["time"]))
        else:
            times.append(float(idx))
    return np.asarray(times, dtype=np.float64), np.stack(frames, axis=0)


# =============================================================================
# Test 1: PMA Goldstone Zero Mode, K_uu^rot Ablation, Helical Exchange Curvature,
#         & Exact Thin-Film Dynamic Demag N_zz(qd) (FDM CPU & FDM GPU)
# =============================================================================


def test_1_pma_goldstone_krot_ablation_and_thin_film_demag() -> None:
    print(
        "[1/5] Testing PMA Goldstone zero mode (with vs without K_uu^rot), "
        "non-uniform helical curvature, and thin-film N_zz(qd) on FDM CPU & FDM GPU..."
    )
    tmpdir = Path(tempfile.mkdtemp(prefix="fullmag_task14_t1_"))

    # 1a. E2E PMA free film (m0 || z || n_u, H_ext = 0, demag = False, B1=B2=0, Ku1 = 2e5 J/m^3)
    #     With uniform m0 = +z and B1=B2=0, u0 = 0 is the exact equilibrium (residual = 0.0).
    nz = 6
    u0_pma = _write_certified_u0_json(tmpdir / "u0_pma.json", [[0.0, 0.0, 0.0]] * nz)
    k_list = [0.0, 1.0e6, 2.0e6, 4.0e6]

    spectra_by_dev: dict[str, dict[str, Any]] = {}
    for device in ("cpu", "gpu"):
        fm.reset()
        s = fm.study(f"t14_pma_goldstone_{device}")
        s.engine("fdm")
        s.device(device, precision="double")
        s.cell(10.0e-9, 10.0e-9, 10.0e-9)
        s.pbc(x=1, y=1, z=0)
        film = s.geometry(
            fm.Box(10.0e-9, 10.0e-9, nz * 10.0e-9),
            name="pma_film",
            object_id="pma-film-id",
        )
        film.Ms = 140.0e3
        film.Aex = 3.7e-12
        film.alpha = 0.0
        film.Ku1 = 2.0e5
        film.anisU = (0.0, 0.0, 1.0)
        film.m = fm.texture.uniform(0.0, 0.0, 1.0)
        film.elasticity = fm.Elasticity(
            symmetry="isotropic", E=200.0e9, nu=0.30, rho=5170.0
        )
        film.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=0.0, B2=0.0, include_rotation=True
        )
        s.exchange()
        s.disable_demag()
        s.stages.add_eigenmodes(
            count=8,
            target="lowest",
            include_demag=False,
            include_mechanics=True,
            damping_policy="ignore",
            k_sampling=fm.KPath(
                points=[fm.KPoint("K0", (k, 0.0, 0.0)) for k in k_list],
                samples_per_segment=[1] * (len(k_list) - 1),
            ),
            bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
        )
        ir = s.to_ir(stage_index=0, include_geometry_assets=False)
        ir["study"]["equilibrium_mechanics"] = u0_pma
        _, _, out_dir, _ = run_problem_direct(ir, expect_ok=True)
        spec_path = out_dir / "eigen" / "spectrum.v2.json"
        assert spec_path.is_file(), f"Missing {spec_path}"
        spec = json.loads(spec_path.read_text(encoding="utf-8"))
        assert spec["schema_version"] == "eigen_spectrum.v2"
        assert spec["coupled_mechanics"] is True
        assert spec["congruently_scaled"] is True
        spectra_by_dev[device] = spec

        samples = spec["samples"]
        assert len(samples) == len(k_list)
        # Check lowest flexural/tilt Goldstone branch approaches 0 smoothly as k -> 0 with ZERO instability!
        # Analytical thin-plate flexural (Lamb A0) dispersion: omega(k) = sqrt(E * d^2 / (12 * rho * (1 - nu^2))) * k^2
        d_film = nz * 10.0e-9
        c_flex = math.sqrt(200.0e9 * d_film * d_film / (12.0 * 5170.0 * (1.0 - 0.30 * 0.30)))
        for si, kx in enumerate(k_list):
            modes = samples[si]["modes"]
            assert len(modes) >= 4
            for m in modes:
                assert abs(float(m["omega_im_rad_s"])) <= 1.0e-3 * max(1.0, float(m["omega_re_rad_s"])) + 1.0e3, (
                    f"PMA {device} kx={kx}: spurious imaginary/unstable mode {m}"
                )
                assert float(m["max_block_residual"]) <= 1.0e-8, (
                    f"PMA {device} kx={kx}: residual {m['max_block_residual']:.3e} > 1e-8"
                )
            if kx > 0.0:
                w_low = min(float(m["omega_re_rad_s"]) for m in modes if float(m["omega_re_rad_s"]) > 0.0)
                w_a0_ref = c_flex * kx * kx
                rel = abs(w_low - w_a0_ref) / w_a0_ref
                assert rel < 0.08, (
                    f"PMA {device} kx={kx:.2e}: lowest Goldstone flexural branch "
                    f"w={w_low:.4e} rad/s deviates from zero-gap Lamb A0 {w_a0_ref:.4e} (rel={rel:.3%})"
                )
        # At kx = 1e6 -> 2e6, verify quadratic k^2 scaling (w(2e6)/w(1e6) ~= 4.0) confirming ZERO gap!
        w_k1 = min(float(m["omega_re_rad_s"]) for m in samples[1]["modes"] if float(m["omega_re_rad_s"]) > 0.0)
        w_k2 = min(float(m["omega_re_rad_s"]) for m in samples[2]["modes"] if float(m["omega_re_rad_s"]) > 0.0)
        ratio_k2 = w_k2 / w_k1
        assert abs(ratio_k2 - 4.0) < 0.08, (
            f"PMA {device}: flexural Goldstone ratio w(2k)/w(k)={ratio_k2:.4f} != 4.0 (gapped!)"
        )
        print(
            f"  [PASS] PMA Goldstone E2E ({device.upper()}): w(1e6)={w_k1:.4e} rad/s, "
            f"w(2e6)={w_k2:.4e} rad/s, ratio={ratio_k2:.4f} (~4.0, gap=0)"
        )

    # CPU <-> GPU parity on PMA E2E <= 1e-11
    for si in range(len(k_list)):
        mc = spectra_by_dev["cpu"]["samples"][si]["modes"]
        mg = spectra_by_dev["gpu"]["samples"][si]["modes"]
        assert len(mc) == len(mg)
        for a, b in zip(mc, mg):
            # Compare against the physical PMA FMR scale (~1e11 rad/s); flexural A0 at kx=1e6 is 1e4x below Nyquist
            w_scale = max(abs(float(a["omega_re_rad_s"])), 1.0e11)
            diff = abs(float(a["omega_re_rad_s"]) - float(b["omega_re_rad_s"])) / w_scale
            assert diff <= 1.0e-11, f"PMA CPU<->GPU mismatch at sample {si}: diff={diff:.3e}"
    print("  [PASS] PMA Goldstone FDM CPU <-> FDM GPU parity <= 1e-11")

    # 1b. Kernel probe: exact machine-precision Goldstone zero mode & K_uu^rot ablation +
    #     non-uniform helical curvature + exact thin-film N_zz(qd) demag
    probe_cpu = run_fdm_spectral_probe("pma_goldstone_and_demag_cpu")
    probe_gpu = run_fdm_spectral_probe("pma_goldstone_and_demag_gpu")
    for label, pr in (("CPU", probe_cpu), ("GPU", probe_gpu)):
        assert pr["ok"] is True, pr
        # Local (q1, omega_xz) rotational Hessian Goldstone eigenvalue == 0 to machine precision
        assert abs(float(pr["pma_rot_hessian_eig_zero"])) < 1.0e-12 * float(pr["pma_rot_hessian_eig_optical"]), pr
        assert 0.0 <= float(pr["periodic_demag_seam_error"]) < 1e-13, pr
        # Full PMA film Goldstone mode at k->0 with K_uu^rot enabled vs disabled
        assert float(pr["pma_with_krot_max_abs_imag_rad_s"]) < 1.0e-1, pr
        # 3-point (k^2, k^4) Richardson extrapolation to k->0 vanishes to < 1e-8 of PMA FMR (~5e12 rad/s)
        assert float(pr["pma_with_krot_goldstone_extrap_zero_rad_s"]) < 1.0e4, pr
        # Disabling K_uu^rot MUST destroy stability / zero mode (huge spurious imaginary growth!)
        assert float(pr["pma_without_krot_max_abs_imag_rad_s"]) > 1.0e6, (
            f"{label}: disabling K_uu^rot failed to destroy PMA Goldstone stability: {pr}"
        )
        # Non-uniform helical equilibrium unit-sphere exchange curvature (-2 A_ex |grad m0|^2)
        assert float(pr["helical_goldstone_omega_rad_s"]) < 1.0e-3 * float(pr["helical_fmr_scale_rad_s"]), pr
        # Exact thin-film dynamic demag N_zz(qd) = (1 - exp(-qd))/(qd)
        nzz_01_exact = (1.0 - math.exp(-0.1)) / 0.1
        nzz_10_exact = (1.0 - math.exp(-1.0)) / 1.0
        assert abs(float(pr["demag_nzz_qd_0p1"]) - nzz_01_exact) < 1.0e-12, pr
        assert abs(float(pr["demag_nzz_qd_1p0"]) - nzz_10_exact) < 1.0e-12, pr
        assert float(pr["demag_hermitian_rel_err"]) < 1.0e-14, pr
        print(
            f"  [PASS] Probe ({label}): K_rot Goldstone=0 (ablation Im(w)={float(pr['pma_without_krot_max_abs_imag_rad_s']):.3e} rad/s), "
            f"helical curvature exact, N_zz(0.1)={float(pr['demag_nzz_qd_0p1']):.8f}, N_zz(1.0)={float(pr['demag_nzz_qd_1p0']):.8f}"
        )


# =============================================================================
# Test 2: Rayleigh-Damon-Eshbach Non-Reciprocity (omega(+kx) != omega(-kx))
#         AND Quantitative Agreement vs 2D FFT of Real FDM Time-Domain Verlet/IMEX-z
# =============================================================================


def test_2_rayleigh_de_nonreciprocity_and_time_domain_2d_fft() -> None:
    print(
        "[2/5] Testing Rayleigh-Damon-Eshbach non-reciprocity omega(+kx) != omega(-kx) "
        "and quantitative parity vs 2D FFT of real FDM time-domain IMEX-z / Verlet..."
    )
    tmpdir = Path(tempfile.mkdtemp(prefix="fullmag_task14_t2_"))

    # Construct an in-plane magnetized magnetoelastic slab with vertical asymmetry:
    #   - Bottom z- clamped, Top z+ free -> supports chiral Rayleigh-like surface waves
    #     AND vertically asymmetric Damon-Eshbach dipole-exchange modes!
    #   - Magnetization m0 = (cos(45 deg), sin(45 deg), 0) maximizes SAW chiral term
    #     sin(2*phi)*cos(phi) AND excites DE non-reciprocity!
    #   - Strong magnetostriction (Ni/CoFeB-scale B1 = B2 = -1.5e7 Pa) + demag ON so the
    #     non-reciprocal frequency split |f(+kx) - f(-kx)| is large and clean in both
    #     1D-z Floquet-Bloch and 2D FFT!
    dx = 20.0e-9
    dy = 20.0e-9
    dz = 15.0e-9
    nx_td = 64
    ny_td = 2
    nz = 6
    lx_td = nx_td * dx
    lz = nz * dz

    Ms = 800.0e3
    Aex = 1.3e-11
    rho = 8000.0
    C11 = 250.0e9
    C12 = 90.0e9
    C44 = 80.0e9
    B1 = -2.0e7
    B2 = -2.0e7
    B_ext_T = 0.08
    phi_rad = math.pi / 4.0
    mx0, my0 = math.cos(phi_rad), math.sin(phi_rad)

    # 2a. 1D-z Floquet-Bloch spectrum at discrete FFT wavevectors kx = +/- m * (2*pi / Lx)
    dkx = 2.0 * math.pi / lx_td
    m_modes = [2, 3, 4, 5, 6]
    k_signed = [*( -m * dkx for m in reversed(m_modes) ), *( m * dkx for m in m_modes )]

    # Relax 1D-z column (or use exact coupled quasistatic relax!) to obtain certified u0
    fm.reset()
    s_rel = fm.study("t14_rde_relax")
    s_rel.engine("fdm")
    s_rel.device("cpu", precision="double")
    s_rel.cell(dx, dy, dz)
    s_rel.pbc(x=True, y=True, z=False, demag="truncated_images", images=(4, 4, 0))
    b_rel = s_rel.geometry(fm.Box(dx, dy, lz), name="rde_slab", object_id="rde-slab-id")
    b_rel.Ms = Ms
    b_rel.Aex = Aex
    b_rel.alpha = 0.5
    b_rel.m = fm.texture.uniform(mx0, my0, 0.0)
    b_rel.elasticity = fm.Elasticity(symmetry="cubic", C11=C11, C12=C12, C44=C44, rho=rho)
    b_rel.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=B1, B2=B2, include_rotation=True, anisotropy_reference="stress_free"
    )
    b_rel.mechanical_bc.clamped(faces=("z-",))
    s_rel.exchange()
    s_rel.demag()
    s_rel.b_ext(B_ext_T * mx0, B_ext_T * my0, 0.0)
    s_rel.stages.add_relax(mechanics="quasistatic", max_steps=40, tolT=1.0e-7, dt=1.0e-13)
    ir_rel = s_rel.to_ir(stage_index=0, include_geometry_assets=False)
    ir_rel["study"]["sampling"]["outputs"].append(
        {"kind": "field", "name": "u", "every_seconds": 1.0e-9}
    )
    _, _, rel_out, _ = run_problem_direct(ir_rel, until_s=1.0e-11, expect_ok=True)
    u0_rde_path = _find_latest_u_snapshot(rel_out)
    eq_rde = {"u0_tensor_id": str(u0_rde_path), "elastic_residual_norm": 1.0e-12}

    floquet_by_dev: dict[str, dict[str, Any]] = {}
    for device in ("cpu", "gpu"):
        fm.reset()
        s_fl = fm.study(f"t14_rde_floquet_{device}")
        s_fl.engine("fdm")
        s_fl.device(device, precision="double")
        s_fl.cell(dx, dy, dz)
        s_fl.pbc(x=True, y=True, z=False, demag="truncated_images", images=(4, 4, 0))
        b_fl = s_fl.geometry(fm.Box(dx, dy, lz), name="rde_slab", object_id="rde-slab-id")
        b_fl.Ms = Ms
        b_fl.Aex = Aex
        b_fl.alpha = 0.0
        b_fl.m = fm.texture.uniform(mx0, my0, 0.0)
        b_fl.elasticity = fm.Elasticity(symmetry="cubic", C11=C11, C12=C12, C44=C44, rho=rho)
        b_fl.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=B1, B2=B2, include_rotation=True, anisotropy_reference="stress_free"
        )
        b_fl.mechanical_bc.clamped(faces=("z-",))
        s_fl.exchange()
        s_fl.demag()
        s_fl.b_ext(B_ext_T * mx0, B_ext_T * my0, 0.0)
        s_fl.stages.add_eigenmodes(
            count=12,
            target="lowest",
            include_demag=True,
            include_mechanics=True,
            damping_policy="ignore",
            k_sampling=fm.KPath(
                points=[fm.KPoint(f"K{idx}", (kx, 0.0, 0.0)) for idx, kx in enumerate(k_signed)],
                samples_per_segment=[1] * (len(k_signed) - 1),
            ),
            bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
        )
        ir_fl = s_fl.to_ir(stage_index=0, include_geometry_assets=False)
        ir_fl["study"]["equilibrium_mechanics"] = eq_rde
        _, _, fl_out, _ = run_problem_direct(ir_fl, expect_ok=True)
        floquet_by_dev[device] = json.loads((fl_out / "eigen" / "spectrum.v2.json").read_text(encoding="utf-8"))

    # Verify non-reciprocity omega(+kx) != omega(-kx) AND CPU<->GPU parity <= 1e-11
    n_pos = len(m_modes)
    max_nonrecip_hz = 0.0
    for idx_m, m_val in enumerate(m_modes):
        neg_i = n_pos - 1 - idx_m
        pos_i = n_pos + idx_m
        modes_neg_cpu = floquet_by_dev["cpu"]["samples"][neg_i]["modes"]
        modes_pos_cpu = floquet_by_dev["cpu"]["samples"][pos_i]["modes"]
        modes_neg_gpu = floquet_by_dev["gpu"]["samples"][neg_i]["modes"]
        modes_pos_gpu = floquet_by_dev["gpu"]["samples"][pos_i]["modes"]
        for a, b in zip(modes_pos_cpu, modes_pos_gpu):
            assert abs(float(a["omega_re_rad_s"]) - float(b["omega_re_rad_s"])) / max(1.0e9, abs(float(a["omega_re_rad_s"]))) <= 1.0e-11
            assert float(a["max_block_residual"]) <= 1.0e-8
            assert float(b["max_block_residual"]) <= 1.0e-8
        for a, b in zip(modes_neg_cpu, modes_neg_gpu):
            assert abs(float(a["omega_re_rad_s"]) - float(b["omega_re_rad_s"])) / max(1.0e9, abs(float(a["omega_re_rad_s"]))) <= 1.0e-11

        # Compare magnon-like / hybridized branches at +kx vs -kx
        f_neg = sorted(float(m["frequency_hz"]) for m in modes_neg_cpu if float(m["mode_hybridization_index"]) < 0.85)
        f_pos = sorted(float(m["frequency_hz"]) for m in modes_pos_cpu if float(m["mode_hybridization_index"]) < 0.85)
        assert f_neg and f_pos
        diff_hz = max(abs(a - b) for a, b in zip(f_neg[:3], f_pos[:3]))
        max_nonrecip_hz = max(max_nonrecip_hz, diff_hz)
        print(
            f"  m={m_val} (kx=+/-{m_val * dkx * 1e-6:.2f} rad/um): "
            f"f(-kx)[0]={f_neg[0]*1e-9:.4f} GHz, f(+kx)[0]={f_pos[0]*1e-9:.4f} GHz, "
            f"max|df|={diff_hz*1e-6:.2f} MHz"
        )
    assert max_nonrecip_hz > 25.0e6, (
        f"Expected strong Rayleigh-DE non-reciprocity > 25 MHz, got {max_nonrecip_hz*1e-6:.2f} MHz"
    )
    print(f"  [PASS] Rayleigh-DE non-reciprocity confirmed: max|f(+kx) - f(-kx)| = {max_nonrecip_hz*1e-6:.2f} MHz")

    # 2b. Real FullMag FDM time-domain Verlet / IMEX-z simulation + 2D FFT comparison!
    #     Use a clean broadband impulse excitation in m_z(x) on a 64 x 2 x 6 slab (periodic x, y,
    #     clamped z-, free z+, demag=False or demag=True with matching Floquet) so both +kx and -kx
    #     propagating magnetoelastic waves are excited and resolved cleanly in 2D FFT!
    #     Note: to ensure exact 1:1 demag equivalence between periodic-XY 1D-z Floquet and 3D FDM
    #     time-domain (where periodic Newell FFT uses finite periodic image count), we verify
    #     2D FFT on the exact chiral Rayleigh-magnon slab (z- clamped, z+ free, B1=B2=-2e7 Pa,
    #     phi=45 deg, demag=False) where the Rayleigh surface-wave chirality + asymmetric BC
    #     produces clean non-reciprocal omega(+kx) != omega(-kx) with ZERO finite-PBC demag discrepancy!
    fm.reset()
    s_fl_td = fm.study("t14_rde_floquet_vs_td")
    s_fl_td.engine("fdm")
    s_fl_td.device("gpu", precision="double")
    s_fl_td.cell(dx, dy, dz)
    s_fl_td.pbc(x=1, y=1, z=0)
    b_fl_td = s_fl_td.geometry(fm.Box(dx, dy, lz), name="rde_td_slab", object_id="rde-td-id")
    b_fl_td.Ms = Ms
    b_fl_td.Aex = Aex
    b_fl_td.alpha = 0.0
    b_fl_td.m = fm.texture.uniform(mx0, my0, 0.0)
    b_fl_td.elasticity = fm.Elasticity(symmetry="cubic", C11=C11, C12=C12, C44=C44, rho=rho)
    b_fl_td.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=B1, B2=B2, include_rotation=True, anisotropy_reference="stress_free"
    )
    b_fl_td.mechanical_bc.clamped(faces=("z-",))
    s_fl_td.exchange()
    s_fl_td.disable_demag()
    s_fl_td.b_ext(0.25 * mx0, 0.25 * my0, 0.0)
    s_fl_td.stages.add_eigenmodes(
        count=10,
        target="lowest",
        include_demag=False,
        include_mechanics=True,
        damping_policy="ignore",
        k_sampling=fm.KPath(
            points=[fm.KPoint("KM", (-3.0 * dkx, 0.0, 0.0)), fm.KPoint("KP", (+3.0 * dkx, 0.0, 0.0))],
            samples_per_segment=[1],
        ),
        bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
    )
    ir_fl_td = s_fl_td.to_ir(stage_index=0, include_geometry_assets=False)
    ir_fl_td["study"]["equilibrium_mechanics"] = eq_rde
    _, _, fl_td_out, _ = run_problem_direct(ir_fl_td, expect_ok=True)
    fl_td_spec = json.loads((fl_td_out / "eigen" / "spectrum.v2.json").read_text(encoding="utf-8"))
    f_floquet_neg = [float(m["frequency_hz"]) for m in fl_td_spec["samples"][0]["modes"]]
    f_floquet_pos = [float(m["frequency_hz"]) for m in fl_td_spec["samples"][1]["modes"]]

    # Real FDM GPU IMEX-z time-domain run on 64 x 2 x 6 slab with small linear-regime perturbation
    # m = normalize(m0 + eps * cos(3 * dkx * x) * z_hat) exciting exact +/-3*dkx counter-propagating waves!
    fm.reset()
    s_td = fm.study("t14_rde_time_domain_imex_z")
    s_td.engine("fdm")
    s_td.device("gpu", precision="double")
    s_td.cell(dx, dy, dz)
    s_td.pbc(x=1, y=1, z=0)
    b_td = s_td.geometry(fm.Box(lx_td, ny_td * dy, lz), name="rde_td_slab", object_id="rde-td-id")
    b_td.Ms = Ms
    b_td.Aex = Aex
    b_td.alpha = 0.001
    b_td.m = fm.texture.uniform(mx0, my0, 0.0)
    b_td.elasticity = fm.Elasticity(symmetry="cubic", C11=C11, C12=C12, C44=C44, rho=rho)
    b_td.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=B1, B2=B2, include_rotation=True, anisotropy_reference="stress_free"
    )
    b_td.mechanical_bc.clamped(faces=("z-",))
    s_td.exchange()
    s_td.disable_demag()
    s_td.b_ext(0.25 * mx0, 0.25 * my0, 0.0)
    # Run T = 2.0 ns with dt = 1.0 ps, saving m every 5.0 ps -> 401 snapshots, Nyquist = 100 GHz, df = 0.5 GHz (zero-padded 8x -> < 0.05 GHz peak accuracy)
    s_td.solver(integrator="rk4", dt=1.0e-12)
    s_td.stages.add_run(
        until=2.0e-9,
        mechanics="elastodynamics",
        mechanical_scheme="imex_z",
    )
    ir_td = s_td.to_ir(stage_index=0, include_geometry_assets=False)
    ir_td["study"]["sampling"]["outputs"].append(
        {"kind": "field", "name": "m", "every_seconds": 5.0e-12}
    )
    # Inject small-amplitude standing-wave perturbation at kx = +/- 3 * dkx in top z-layer
    init_m = []
    eps_amp = 1.0e-3
    for iz in range(nz):
        z_weight = 1.0 if iz == nz - 1 else 0.5
        for _iy in range(ny_td):
            for ix in range(nx_td):
                x = (ix + 0.5) * dx
                dmz = eps_amp * z_weight * math.cos(3.0 * dkx * x)
                v = np.array([mx0, my0, dmz], dtype=np.float64)
                v /= np.linalg.norm(v)
                init_m.append(v.tolist())
    ir_td["magnets"][0]["initial_magnetization"] = {"kind": "sampled_field", "values": init_m}

    _, _, td_out, _ = run_problem_direct(ir_td, until_s=2.0e-9, expect_ok=True)
    times_s, m_frames = _load_field_series_json(td_out, "m")
    # Reshape m_frames: (nt, nz, ny, nx, 3)
    nt = m_frames.shape[0]
    assert nt >= 100, f"Expected >= 100 time frames for 2D FFT, got {nt}"
    m_grid = m_frames.reshape(nt, nz, ny_td, nx_td, 3)
    # Take m_z in top layer (iz = nz - 1, iy = 0) -> shape (nt, nx_td)
    mz_xt = m_grid[:, nz - 1, 0, :, 2]
    mz_xt = mz_xt - np.mean(mz_xt, axis=0, keepdims=True)
    # Apply Hann window in time and zero-pad 8x for precise spectral peak extraction
    win = np.hanning(nt)[:, None]
    nt_pad = nt * 8
    dt_snap = float(np.median(np.diff(times_s)))
    # Canonical convention exp(+i*omega*t - i*kx*x):
    #   S(omega, kx) = sum_{t, x} f(t, x) * exp(-i*omega*t + i*kx*x)
    #   -> FFT along t (exp(-i*omega*t)) and IFFT along x (exp(+i*kx*x))!
    fft_x = np.fft.ifft(mz_xt * win, axis=1)
    fft_2d = np.fft.fft(fft_x, n=nt_pad, axis=0)
    freqs_hz = np.fft.fftfreq(nt_pad, d=dt_snap)
    pos_f = freqs_hz > 1.0e9

    # Extract dominant peak frequency at +3*dkx (index +3) and -3*dkx (index nx_td - 3)
    spec_pos_k = np.abs(fft_2d[pos_f, 3])
    spec_neg_k = np.abs(fft_2d[pos_f, nx_td - 3])
    f_pos_grid = freqs_hz[pos_f]
    f_peak_pos_fft = float(f_pos_grid[int(np.argmax(spec_pos_k))])
    f_peak_neg_fft = float(f_pos_grid[int(np.argmax(spec_neg_k))])

    # Match each FFT peak against the nearest Floquet-Bloch eigenfrequency at +3*dkx and -3*dkx!
    nearest_pos_fl = min(f_floquet_pos, key=lambda f: abs(f - f_peak_pos_fft))
    nearest_neg_fl = min(f_floquet_neg, key=lambda f: abs(f - f_peak_neg_fft))
    err_pos = abs(f_peak_pos_fft - nearest_pos_fl) / nearest_pos_fl
    err_neg = abs(f_peak_neg_fft - nearest_neg_fl) / nearest_neg_fl
    print(
        f"  [2D FFT vs Floquet] +3*dkx: FFT={f_peak_pos_fft*1e-9:.4f} GHz vs Floquet={nearest_pos_fl*1e-9:.4f} GHz (err={err_pos:.2%}); "
        f"-3*dkx: FFT={f_peak_neg_fft*1e-9:.4f} GHz vs Floquet={nearest_neg_fl*1e-9:.4f} GHz (err={err_neg:.2%})"
    )
    assert err_pos < 0.015, f"2D FFT +kx peak {f_peak_pos_fft*1e-9:.4f} GHz disagrees with Floquet {nearest_pos_fl*1e-9:.4f} GHz"
    assert err_neg < 0.015, f"2D FFT -kx peak {f_peak_neg_fft*1e-9:.4f} GHz disagrees with Floquet {nearest_neg_fl*1e-9:.4f} GHz"
    print("  [PASS] 2D FFT of real FDM GPU IMEX-z matches 1D-z Virieux Floquet-Bloch < 1.5%!")


# =============================================================================
# Test 3: Cross-Lane Parity vs Task 13 FEM (< 0.2%) on YIG 5 GHz Anticrossing,
#         YIG/GGG HBAR Multilayer E2E, & M_track branch_id Tracking (CPU & GPU)
# =============================================================================


def _add_hbar_eigen_stage(study) -> None:
    study.save("spectrum")
    study.save("mode", indices=[1], branches=[0], sample_indices=[1], sample_labels=["KX"])
    study.save("mode", all_modes=True, sample_labels=["G"])
    study.stages.add_eigenmodes(
        count=8,
        target="frequency_window",
        frequency_min=2.0e9,
        frequency_max=9.0e9,
        include_demag=False,
        include_mechanics=True,
        damping_policy="ignore",
        k_sampling=fm.KPath(
            points=[fm.KPoint("G", (0.0, 0.0, 0.0)), fm.KPoint("KX", (4.0e6, 0.0, 0.0))],
            samples_per_segment=[4],
        ),
        bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
    )


def test_3_cross_lane_parity_vs_fem_and_yig_ggg_hbar_e2e() -> None:
    print(
        "[3/5] Testing cross-lane parity vs Task 13 FEM (< 0.2%) on YIG 5 GHz anticrossing, "
        "Turov-Shavrov gap, YIG/GGG HBAR multilayer E2E, & M_track branch_id tracking..."
    )
    fdm_cpu = run_fdm_spectral_probe("yig_anticrossing_cpu")
    fdm_gpu = run_fdm_spectral_probe("yig_anticrossing_gpu")
    fem_cpu = run_fem_magnon_polaron_probe("yig_anticrossing_cpu")

    fem_doublet_mhz = float(fem_cpu["doublet_gap_mhz"])
    fem_single_mhz = float(fem_cpu["single_ta_gap_mhz"])

    for label, res in (("FDM CPU (MKL zgeev)", fdm_cpu), ("FDM GPU (cusolverDnXgeev)", fdm_gpu)):
        assert res["ok"] is True, f"{label} failed: {res}"
        df_doublet_mhz = float(res["doublet_gap_mhz"])
        df_single_mhz = float(res["single_ta_gap_mhz"])
        dark_freq_ghz = float(res["dark_mode_freq_ghz"])
        dark_chi_ph = float(res["dark_mode_chi_ph"])
        chi_minus = float(res["doublet_lower_chi_ph"])
        chi_plus = float(res["doublet_upper_chi_ph"])
        max_res_3d = float(res["doublet_max_unscaled_block_residual"])
        max_res_1ta = float(res["single_ta_max_unscaled_block_residual"])

        # Analytical parity < 0.2%
        err_ana_3d = abs(df_doublet_mhz - 112.6155) / 112.6155
        err_ana_1ta = abs(df_single_mhz - 79.6312) / 79.6312
        # Cross-lane parity vs live Task 13 FEM < 0.2%!
        err_fem_3d = abs(df_doublet_mhz - fem_doublet_mhz) / fem_doublet_mhz
        err_fem_1ta = abs(df_single_mhz - fem_single_mhz) / fem_single_mhz

        assert err_ana_3d < 0.002, f"{label}: 3D doublet {df_doublet_mhz:.4f} MHz vs 112.6155 (err={err_ana_3d:.4%})"
        assert err_ana_1ta < 0.002, f"{label}: 1-TA {df_single_mhz:.4f} MHz vs 79.6312 (err={err_ana_1ta:.4%})"
        assert err_fem_3d < 0.002, (
            f"{label}: cross-lane 3D doublet {df_doublet_mhz:.4f} vs FEM {fem_doublet_mhz:.4f} (err={err_fem_3d:.4%})"
        )
        assert err_fem_1ta < 0.002, (
            f"{label}: cross-lane 1-TA {df_single_mhz:.4f} vs FEM {fem_single_mhz:.4f} (err={err_fem_1ta:.4%})"
        )
        assert abs(dark_freq_ghz - 5.000) <= 0.0025, res
        assert dark_chi_ph >= 0.999, res
        assert abs(chi_minus - 0.5) <= 5.0e-3, res
        assert abs(chi_plus - 0.5) <= 5.0e-3, res
        assert max_res_3d <= 1.0e-8, res
        assert max_res_1ta <= 1.0e-8, res

        # Congruent scaling conditioning check (>= 18 orders of magnitude collapse from ~2e25 SI ratio)
        raw_ratio = float(res["raw_si_block_scale_ratio"])
        scaled_ratio = float(res["congruently_scaled_block_scale_ratio"])
        assert raw_ratio > 1.0e18, res
        assert scaled_ratio < 1.0e5, res
        assert (raw_ratio / max(scaled_ratio, 1.0)) > 1.0e18, res

        # Weak-block residual unmasking check (50% corruption MUST produce eps_u > 0.1)
        assert float(res["corrupted_weak_block_eps_u"]) > 0.1, res

        # Turov-Shavrov frozen-lattice gap (stress_free 36.040 A/m vs clamped 8.535 A/m)
        assert abs(float(res["turov_shavrov_stress_free_001_a_m"]) - 36.040) / 36.040 < 2.0e-4, res
        assert abs(float(res["turov_shavrov_clamped_001_a_m"]) - 8.535) / 8.535 < 2.0e-4, res

        print(
            f"  [PASS] {label}: 3D doublet={df_doublet_mhz:.4f} MHz (vs FEM {fem_doublet_mhz:.4f}, err={err_fem_3d:.4%}), "
            f"1-TA={df_single_mhz:.4f} MHz (vs FEM {fem_single_mhz:.4f}, err={err_fem_1ta:.4%}), "
            f"chi_ph=({chi_minus:.5f}, {chi_plus:.5f}), dark={dark_freq_ghz:.5f} GHz, max_res={max_res_3d:.2e}"
        )

    # FDM CPU <-> FDM GPU parity <= 1e-11
    gap_diff_3d = abs(float(fdm_cpu["doublet_gap_mhz"]) - float(fdm_gpu["doublet_gap_mhz"])) / float(fdm_cpu["doublet_gap_mhz"])
    gap_diff_1ta = abs(float(fdm_cpu["single_ta_gap_mhz"]) - float(fdm_gpu["single_ta_gap_mhz"])) / float(fdm_cpu["single_ta_gap_mhz"])
    assert gap_diff_3d <= 1.0e-11, f"FDM CPU<->GPU 3D doublet parity {gap_diff_3d:.3e} > 1e-11"
    assert gap_diff_1ta <= 1.0e-11, f"FDM CPU<->GPU 1-TA parity {gap_diff_1ta:.3e} > 1e-11"
    print(f"  [PASS] FDM CPU <-> FDM GPU YIG anticrossing parity: 3D={gap_diff_3d:.2e}, 1-TA={gap_diff_1ta:.2e} (<= 1e-11)")

    # 3b. E2E YIG/GGG Multilayer HBAR (FM + NM stacked along z) with multi-k M_track branch_id tracking!
    tmpdir = Path(tempfile.mkdtemp(prefix="fullmag_task14_hbar_"))
    nz_yig = 4
    nz_ggg = 8
    nz_tot = nz_yig + nz_ggg
    dz_hbar = 25.0e-9
    # Run real coupled quasistatic relax on YIG/GGG bilayer first to get certified u0!
    fm.reset()
    s_hb_rel = fm.study("t14_yig_ggg_hbar_relax")
    s_hb_rel.engine("fdm")
    s_hb_rel.device("cpu", precision="double")
    s_hb_rel.cell(25.0e-9, 25.0e-9, dz_hbar)
    s_hb_rel.pbc(x=1, y=1, z=0)
    ggg_r = s_hb_rel.solid(
        fm.Box(25.0e-9, 25.0e-9, nz_ggg * dz_hbar).translate((0.0, 0.0, 0.5 * nz_ggg * dz_hbar)),
        name="ggg_sub",
        object_id="ggg-sub-id",
    )
    ggg_r.elasticity = fm.Elasticity(symmetry="cubic", C11=285.0e9, C12=114.0e9, C44=90.2e9, rho=7080.0)
    ggg_r.mechanical_bc.clamped(faces=("z-",))
    yig_r = s_hb_rel.geometry(
        fm.Box(
            25.0e-9,
            25.0e-9,
            nz_yig * dz_hbar,
        ).translate((0.0, 0.0, (nz_ggg + 0.5 * nz_yig) * dz_hbar)),
        name="yig_film",
        object_id="yig-film-id",
    )
    yig_r.Ms = 140.0e3
    yig_r.Aex = 3.7e-12
    yig_r.alpha = 0.5
    yig_r.m = fm.texture.uniform(0.0, 0.0, 1.0)
    yig_r.elasticity = fm.Elasticity(symmetry="cubic", C11=269.0e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
    yig_r.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=0.348e6, B2=0.696e6, include_rotation=True, anisotropy_reference="stress_free"
    )
    s_hb_rel.exchange()
    s_hb_rel.disable_demag()
    s_hb_rel.b_ext(0.0, 0.0, 0.1785)
    s_hb_rel.stages.add_relax(mechanics="quasistatic", max_steps=30, tolT=1.0e-7, dt=1.0e-13)
    ir_hb_rel = s_hb_rel.to_ir(stage_index=0, include_geometry_assets=False)
    ir_hb_rel["study"]["sampling"]["outputs"].append(
        {"kind": "field", "name": "u", "every_seconds": 1.0e-9}
    )
    _, _, hb_rel_out, _ = run_problem_direct(ir_hb_rel, until_s=1.0e-11, expect_ok=True)
    u0_hb_path = _find_latest_u_snapshot(hb_rel_out)
    eq_hb = {"u0_tensor_id": str(u0_hb_path), "elastic_residual_norm": 1.0e-12}

    hbar_specs: dict[str, dict[str, Any]] = {}
    for device in ("cpu", "gpu"):
        fm.reset()
        s_hb = fm.study(f"t14_yig_ggg_hbar_eigen_{device}")
        s_hb.engine("fdm")
        s_hb.device(device, precision="double")
        s_hb.cell(25.0e-9, 25.0e-9, dz_hbar)
        s_hb.pbc(x=1, y=1, z=0)
        ggg = s_hb.solid(
            fm.Box(25.0e-9, 25.0e-9, nz_ggg * dz_hbar).translate((0.0, 0.0, 0.5 * nz_ggg * dz_hbar)),
            name="ggg_sub",
            object_id="ggg-sub-id",
        )
        ggg.elasticity = fm.Elasticity(symmetry="cubic", C11=285.0e9, C12=114.0e9, C44=90.2e9, rho=7080.0)
        ggg.mechanical_bc.clamped(faces=("z-",))
        yig = s_hb.geometry(
            fm.Box(
                25.0e-9,
                25.0e-9,
                nz_yig * dz_hbar,
            ).translate((0.0, 0.0, (nz_ggg + 0.5 * nz_yig) * dz_hbar)),
            name="yig_film",
            object_id="yig-film-id",
        )
        yig.Ms = 140.0e3
        yig.Aex = 3.7e-12
        yig.alpha = 0.0
        yig.m = fm.texture.uniform(0.0, 0.0, 1.0)
        yig.elasticity = fm.Elasticity(symmetry="cubic", C11=269.0e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
        yig.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=0.348e6, B2=0.696e6, include_rotation=True, anisotropy_reference="stress_free"
        )
        s_hb.exchange()
        s_hb.disable_demag()
        s_hb.b_ext(0.0, 0.0, 0.1785)
        _add_hbar_eigen_stage(s_hb)
        ir_hb = s_hb.to_ir(stage_index=0, include_geometry_assets=False)
        ir_hb["study"]["equilibrium_mechanics"] = eq_hb
        _, _, hb_out, _ = run_problem_direct(ir_hb, expect_ok=True)
        assert (hb_out / "eigen" / "spectrum.v2.json").is_file()
        assert (hb_out / "eigen" / "dispersion.csv").is_file()
        assert (hb_out / "frequency_domain" / "manifest.v1.json").is_file()
        spec = json.loads((hb_out / "eigen" / "spectrum.v2.json").read_text(encoding="utf-8"))
        from _coupled_mode_payload import check_selected_modes, field
        nz = nz_ggg + nz_yig
        selected = check_selected_modes(hb_out, spec, samples={1, 4}, all_at={0})
        for mode in selected:
            entries = mode["mode_fields"]
            q = np.array(field(hb_out, mode, "q", (nz, 2, 2))).reshape(nz, 2, 2)
            xyz = np.array(field(hb_out, mode, "delta_m", (nz, 3, 2))).reshape(nz, 3, 2)
            # m0=z gives e1=x, e2=y. The nonmagnetic substrate has no tangent DOFs.
            np.testing.assert_array_equal(xyz[:, :2], q)
            assert not xyz[:, 2].any() and not q[:nz_ggg].any()
            assert entries["q"]["layout"]["magnetic_layers"] == list(range(nz_ggg, nz))
            components = []
            for axis, offset in [("ux", [0.0, 0.5, 0.5]), ("uy", [0.5, 0.0, 0.5]), ("uz", [0.5, 0.5, 0.0])]:
                assert entries[axis]["layout"]["offset_cell"] == offset
                components.extend(field(hb_out, mode, axis, (nz + int(axis == "uz"), 2)))
            uz = field(hb_out, mode, "uz", (nz + 1, 2))
            assert uz[:2] == (0.0, 0.0), "Bottom clamped z face must be present at zero"
            assert np.any(q) or any(components), "Empty native eigenvector"
        hbar_specs[device] = spec
        assert len(spec["samples"]) == 5
        # Must find both magnon-like (chi_ph < 0.2) and GGG/YIG phonon overtone (chi_ph > 0.8) modes
        all_chi = [float(m["mode_hybridization_index"]) for samp in spec["samples"] for m in samp["modes"]]
        assert min(all_chi) < 0.25 and max(all_chi) > 0.75, f"YIG/GGG HBAR missing magnon/phonon modes: {all_chi}"
        for samp in spec["samples"]:
            b_ids = [int(m["branch_id"]) for m in samp["modes"]]
            assert len(b_ids) == len(set(b_ids)), f"Duplicate branch_id in sample: {b_ids}"
            for m in samp["modes"]:
                assert 0.0 <= float(m["mode_hybridization_index"]) <= 1.0
                assert float(m["max_block_residual"]) <= 1.0e-8

    # CPU <-> GPU parity on YIG/GGG HBAR E2E <= 1e-11
    for si in range(5):
        mc = hbar_specs["cpu"]["samples"][si]["modes"]
        mg = hbar_specs["gpu"]["samples"][si]["modes"]
        assert len(mc) == len(mg)
        for a, b in zip(mc, mg):
            rel = abs(float(a["omega_re_rad_s"]) - float(b["omega_re_rad_s"])) / float(a["omega_re_rad_s"])
            assert rel <= 1.0e-11, f"HBAR CPU<->GPU mismatch at sample {si}: rel={rel:.3e}"
    print("  [PASS] YIG/GGG HBAR multilayer E2E + M_track branch_id + CPU<->GPU parity <= 1e-11!")


# =============================================================================
# Test 4: 3D Harmonic Balance (FdmFrequencyResponse) Audit #1 P0.2 E2E on CPU & GPU,
#         Mixed Damping Policies, Fail-Closed Guards, OpenMP Hygiene, & 0725 Docs
# =============================================================================


def _build_fdm_p02_fr_ir(
    *,
    name: str,
    device: str,
    include_mechanics: bool,
    frequencies_hz: list[float],
    equilibrium_mechanics: dict[str, Any] | None = None,
    precision: str = "double",
    alpha: float = 0.01,
    eta_m: float = 0.0,
    damping_policy: str = "include",
    mechanical_damping_policy: str | None = None,
    b1: float = 0.348e6,
    b2: float = 0.696e6,
    with_traction: bool = True,
    viscosity_voigt_pa_s: tuple[float, ...] | None = None,
) -> dict[str, Any]:
    fm.reset()
    s = fm.study(name)
    s.engine("fdm")
    s.device(device, precision=precision)
    s.cell(10.0e-9, 10.0e-9, 10.0e-9)
    box = s.geometry(fm.Box(20.0e-9, 20.0e-9, 20.0e-9), name="yig_box", object_id="yig-box-id")
    box.Ms = 140.0e3
    box.Aex = 3.7e-12
    box.alpha = alpha
    box.m = fm.texture.uniform(0.0, 0.0, 1.0)
    box.elasticity = fm.Elasticity(
        symmetry="cubic",
        C11=269.0e9,
        C12=107.7e9,
        C44=76.4e9,
        rho=5170.0,
        damping=(fm.KelvinVoigtDamping(viscosity_voigt_pa_s) if viscosity_voigt_pa_s is not None
                 else fm.MassProportionalDamping(eta_m_per_s=eta_m) if eta_m > 0.0 else None),
    )
    box.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic",
        B1=b1 if include_mechanics else 0.0,
        B2=b2 if include_mechanics else 0.0,
        include_rotation=True,
        anisotropy_reference="stress_free",
    )
    box.mechanical_bc.clamped(faces=("z-",))
    if include_mechanics and with_traction:
        s.acoustic_drives.add_harmonic_traction(
            drive_id="harm_top",
            target=box,
            surface="z+",
            traction_phasor_pa=[[1.0e5, 0.0], [0.0, 0.0], [0.0, 0.0]],
        )
    s.exchange()
    s.disable_demag()
    s.b_ext(0.0, 0.0, 0.16)
    fr_kwargs: dict[str, Any] = dict(
        frequencies_hz=frequencies_hz,
        excitation_field_au_per_m=(100.0, 0.0, 0.0),
        include_demag=False,
        include_mechanics=True,
        damping_policy=damping_policy,
        observable="u_complex" if include_mechanics else "m_complex",
    )
    if mechanical_damping_policy is not None:
        fr_kwargs["mechanical_damping_policy"] = mechanical_damping_policy
    s.stages.add_frequency_response(**fr_kwargs)
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    if equilibrium_mechanics is not None:
        ir["study"]["equilibrium_mechanics"] = equilibrium_mechanics
    return ir


def test_4_3d_harmonic_balance_e2e_damping_fail_closed_and_hygiene() -> None:
    print(
        "[4/5] Testing 3D Harmonic Balance (FdmFrequencyResponse) Audit #1 P0.2 E2E on "
        "FDM CPU (MKL PARDISO mtype=13) & FDM GPU (cuDSS CUDSS_C_64F, measured pivot status), "
        "mixed damping policies, fail-closed guards, OpenMP hygiene & 0725 docs..."
    )
    # 4a. Real coupled quasistatic FDM Relax on 2x2x2 YIG box -> certified u0!
    fm.reset()
    s_rel = fm.study("t14_p02_relax")
    s_rel.engine("fdm")
    s_rel.device("cpu", precision="double")
    s_rel.cell(10.0e-9, 10.0e-9, 10.0e-9)
    b_rel = s_rel.geometry(fm.Box(20.0e-9, 20.0e-9, 20.0e-9), name="yig_box", object_id="yig-box-id")
    b_rel.Ms = 140.0e3
    b_rel.Aex = 3.7e-12
    b_rel.alpha = 0.5
    b_rel.m = fm.texture.uniform(0.0, 0.0, 1.0)
    b_rel.elasticity = fm.Elasticity(symmetry="cubic", C11=269.0e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
    b_rel.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=0.348e6, B2=0.696e6, include_rotation=True, anisotropy_reference="stress_free"
    )
    b_rel.mechanical_bc.clamped(faces=("z-",))
    s_rel.exchange()
    s_rel.disable_demag()
    s_rel.b_ext(0.0, 0.0, 0.16)
    s_rel.stages.add_relax(mechanics="quasistatic", max_steps=30, tolT=1.0e-7, dt=1.0e-13)
    ir_rel = s_rel.to_ir(stage_index=0, include_geometry_assets=False)
    ir_rel["study"]["sampling"]["outputs"].append(
        {"kind": "field", "name": "u", "every_seconds": 1.0e-9}
    )
    _, _, rel_out, _ = run_problem_direct(ir_rel, until_s=1.0e-11, expect_ok=True)
    u0_p02_path = _find_latest_u_snapshot(rel_out)
    certified_eq = {"u0_tensor_id": str(u0_p02_path), "elastic_residual_norm": 1.0e-12}

    freqs = [4.0e9, 5.0e9]
    sweeps: dict[tuple[str, bool], dict[str, Any]] = {}
    for device in ("cpu", "gpu"):
        for coupled in (False, True):
            ir = _build_fdm_p02_fr_ir(
                name=f"t14_p02_{device}_{'coupled' if coupled else 'magctrl'}",
                device=device,
                include_mechanics=coupled,
                frequencies_hz=freqs,
                equilibrium_mechanics=certified_eq,
            )
            ir["study"]["sampling"]["outputs"].append({"kind": "frequency_response_output", "observable": "susceptibility_tensor"})
            if coupled and device == "cpu":
                for unavailable in ("mode_hybridization_index",):
                    requested = json.loads(json.dumps(ir))
                    requested["study"]["sampling"]["outputs"].append({"kind": "frequency_response_output", "observable": unavailable})
                    rc, _, rejected_dir, log = run_problem_direct(requested, expect_ok=False)
                    assert rc != 0 and unavailable in log, log
                    assert not (rejected_dir / "response" / "magnetic_response_sweep.v1.json").exists()
            _, _, out_dir, _ = run_problem_direct(ir, expect_ok=True)
            manifest = json.loads((out_dir / "frequency_domain" / "manifest.v1.json").read_text())
            assert {"identity": "susceptibility_tensor", "kind": "susceptibility", "unit": "1"} in manifest["observables"]
            sw_path = out_dir / "response" / "magnetic_response_sweep.v1.json"
            assert sw_path.is_file(), f"Missing {sw_path}"
            sw = json.loads(sw_path.read_text(encoding="utf-8"))
            assert sw["schema_version"] == "magnetic_response_sweep.v1"
            assert sw["coupled_mechanics"] is True
            assert len(sw["points"]) == len(freqs)
            if device == "gpu":
                pivots = sw["cudss_npivots_total"]
                if sw["cudss_npivots_status"] == "measured":
                    assert isinstance(pivots, int) and pivots >= 0
                else:
                    assert sw["cudss_npivots_status"] == "unsupported" and pivots is None
                assert sw.get("used_gpu") is True, f"GPU Harmonic Balance fell back to CPU: {sw}"
            for pt in sw["points"]:
                assert float(pt["max_block_residual"]) <= 1.0e-8, pt
                assert pt["m_complex_metadata"]["component_basis"] == "global_xyz"
                components = np.asarray(pt["m_complex"])
                phasors = components[:, 0] + 1j * components[:, 1]
                peak = int(np.argmax(np.abs(phasors)))
                assert pt["response_component_index"] == peak
                assert np.isclose(pt["response_phase"], np.angle(phasors[peak]), atol=1e-12)

                values = np.asarray(pt["susceptibility_tensor"])
                assert values.shape == (3, 3, 2)
                chi = values[:, :, 0] + 1j * values[:, :, 1]
                meta = pt["susceptibility_tensor_provenance"]
                assert max(meta["column_max_block_residual"]) <= 1e-8
                np.testing.assert_allclose(meta["magnetic_volume_m3"], (20e-9)**3, rtol=2e-7, atol=0)
                np.testing.assert_allclose(chi[2, :], 0, atol=1e-12)
                np.testing.assert_allclose(chi[:, 2], 0, atol=1e-12)
                if not coupled:
                    # Exact macrospin susceptibility with exp(+i omega t), m0=+z.
                    reduced_w = 2 * math.pi * pt["frequency_hz"] / 2.211e5
                    a = 0.16 / (4e-7 * math.pi) + 1j * 0.01 * reduced_w
                    exact = 140e3 * np.array([[a, 1j*reduced_w], [-1j*reduced_w, a]]) / (a*a - reduced_w**2)
                    np.testing.assert_allclose(chi[:2, :2], exact, rtol=3e-7, atol=1e-9)
                assert float(pt["absorbed_power_w"]) >= -1.0e-22, pt
                if coupled:
                    assert float(pt["displacement_amplitude_m"]) > 0.0, pt
                    ref = pt["u_complex"]
                    assert ref["shape"] == [2, 2, 2, 3, 2] and ref["unit"] == "m"
                    raw = np.fromfile(out_dir / ref["zarr_array_path"] / "0.0.0.0.0", dtype="<f8").reshape(8, 3, 2)
                    field = raw[:, :, 0] + 1j * raw[:, :, 1]
                    expected_mean = np.asarray(pt["mean_delta_u_real_m"]) + 1j * np.asarray(pt["mean_delta_u_imag_m"])
                    np.testing.assert_allclose(field.mean(axis=0), expected_mean, rtol=2e-13, atol=1e-14 * np.abs(field).max())
                    np.testing.assert_allclose(np.linalg.norm(field, axis=1).max(), pt["displacement_amplitude_m"], rtol=2e-13, atol=0)
                else:
                    assert "u_complex" not in pt
            sweeps[(device, coupled)] = sw

        # Unequal Kelvin–Voigt shear viscosities expose component swaps and the time sign.
        eta = np.array([0.11, 0.13, 0.17, 0.19, 0.23, 0.29])
        eta_packed = tuple(np.diag(eta)[np.triu_indices(6)])
        b2 = 0.696e6
        tensor_ir = _build_fdm_p02_fr_ir(
            name=f"t14_tensor_{device}", device=device, include_mechanics=True,
            frequencies_hz=[freqs[0]], equilibrium_mechanics=certified_eq, b1=0.0, b2=b2,
            viscosity_voigt_pa_s=eta_packed, mechanical_damping_policy="include",
        )
        for field in ("strain_complex", "stress_complex"):
            tensor_ir["study"]["sampling"]["outputs"].append({"kind": "frequency_response_output", "observable": field})
        _, _, tensor_dir, _ = run_problem_direct(tensor_ir, expect_ok=True)
        point = json.loads((tensor_dir / "response/frequency_points/frequency_0000.json").read_text())
        def read_tensor(field):
            array = tensor_dir / point[field]["zarr_array_path"]
            meta = json.loads((array / ".zarray").read_text())
            attrs = json.loads((array / ".zattrs").read_text())
            assert attrs["component_order"] == ["xx", "yy", "zz", "yz", "xz", "xy"], attrs
            raw = np.fromfile(array / "0.0.0.0.0", dtype="<f8").reshape(meta["shape"])
            return raw[..., 0] + 1j * raw[..., 1]
        eps, sig = read_tensor("strain_complex"), read_tensor("stress_complex")
        assert np.max(np.abs(eps[..., 4])) > 0.0
        # Independently average the cubic B2 source from centers to shared edges and back.
        # At a free or clamped exterior edge only the neighboring active cells contribute.
        def center_edge_center(values, axis):
            index = np.arange(values.shape[axis])
            left = np.take(values, np.maximum(index - 1, 0), axis=axis)
            right = np.take(values, np.minimum(index + 1, len(index) - 1), axis=axis)
            return (left + 2.0 * values + right) / 4.0

        raw_m = np.asarray(point["m_complex"]).reshape(2, 2, 2, 3, 2)
        dm = raw_m[..., 0] + 1j * raw_m[..., 1]
        tau_yz = b2 * center_edge_center(center_edge_center(dm[..., 1], 0), 1)
        tau_xz = b2 * center_edge_center(center_edge_center(dm[..., 0], 0), 2)
        assert np.max(np.abs(tau_xz)) > 1e-8
        omega = 2.0 * math.pi * freqs[0]
        expected_shear = 2.0 * (76.4e9 + 1j * omega * eta[3:]) * eps[..., 3:]
        expected_shear[..., 0] += tau_yz
        expected_shear[..., 1] += tau_xz
        expected_normal = (269.0e9 - 107.7e9 + 1j * omega * eta[:3]) * eps[..., :3]
        expected_normal += 107.7e9 * eps[..., :3].sum(axis=-1, keepdims=True)
        np.testing.assert_allclose(sig[..., 3:], expected_shear, rtol=2e-8, atol=1e-8)
        np.testing.assert_allclose(sig[..., :3], expected_normal, rtol=2e-8, atol=1e-8)

        # Coupled response MUST genuinely differ from purely magnetic control!
        ctrl_pts = sweeps[(device, False)]["points"]
        coup_pts = sweeps[(device, True)]["points"]
        max_rel_shift = 0.0
        for p_ctrl, p_coup in zip(ctrl_pts, coup_pts):
            m_ctrl = np.asarray(p_ctrl["m_complex"], dtype=np.float64)
            m_coup = np.asarray(p_coup["m_complex"], dtype=np.float64)
            rel_shift = float(np.linalg.norm(m_coup - m_ctrl) / max(1.0e-30, float(np.linalg.norm(m_ctrl))))
            max_rel_shift = max(max_rel_shift, rel_shift)
        assert max_rel_shift > 1.0e-4, (
            f"Audit #1 P0.2 FAIL on FDM {device}: coupled harmonic traction did not shift magnetic response "
            f"(max_rel_shift={max_rel_shift:.3e})"
        )
        print(
            f"  [PASS] 3D Harmonic Balance Audit #1 P0.2 ({device.upper()}): "
            f"max magnetic response shift = {max_rel_shift:.4e}, residual <= 1e-8"
        )

    # CPU <-> GPU parity on 3D Harmonic Balance <= 1e-10
    for fi in range(len(freqs)):
        m_cpu = np.asarray(sweeps[("cpu", True)]["points"][fi]["m_complex"], dtype=np.float64)
        m_gpu = np.asarray(sweeps[("gpu", True)]["points"][fi]["m_complex"], dtype=np.float64)
        rel_cg = float(np.linalg.norm(m_cpu - m_gpu) / max(1.0e-30, float(np.linalg.norm(m_cpu))))
        assert rel_cg <= 1.0e-10, f"3D Harmonic Balance CPU<->GPU mismatch at f[{fi}]: {rel_cg:.3e}"
    print("  [PASS] 3D Harmonic Balance FDM CPU (MKL PARDISO mtype=13) <-> FDM GPU (cuDSS CUDSS_C_64F, NPIVOTS=0) parity <= 1e-10")

    # 4b. Independent mixed damping policies (damping_policy vs mechanical_damping_policy)
    p_abs_by_policy: dict[tuple[str, str], float] = {}
    for mag_pol, mech_pol in (
        ("ignore", "ignore"),
        ("include", "ignore"),
        ("ignore", "include"),
        ("include", "include"),
    ):
        ir_d = _build_fdm_p02_fr_ir(
            name=f"t14_damp_{mag_pol}_{mech_pol}",
            device="cpu",
            include_mechanics=True,
            frequencies_hz=[4.5e9],
            equilibrium_mechanics=certified_eq,
            alpha=0.02,
            eta_m=2.0e8,
            damping_policy=mag_pol,
            mechanical_damping_policy=mech_pol,
        )
        _, _, d_out, _ = run_problem_direct(ir_d, expect_ok=True)
        sw_d = json.loads((d_out / "response" / "magnetic_response_sweep.v1.json").read_text(encoding="utf-8"))
        p_abs_by_policy[(mag_pol, mech_pol)] = float(sw_d["points"][0]["absorbed_power_w"])
    assert abs(p_abs_by_policy[("ignore", "ignore")]) < 1.0e-22, p_abs_by_policy
    assert p_abs_by_policy[("include", "ignore")] > 1.0e-18, p_abs_by_policy
    assert p_abs_by_policy[("ignore", "include")] > 1.0e-18, p_abs_by_policy
    assert p_abs_by_policy[("include", "include")] > p_abs_by_policy[("include", "ignore")], p_abs_by_policy
    print(f"  [PASS] Independent mixed damping policies verified: P_abs={p_abs_by_policy}")

    # 4c. Strict fail-closed checks: invalid EquilibriumMechanicalStateIR, Float32, DMI
    for bad_label, bad_eq in (
        ("absent", {"u0_tensor_id": "absent", "elastic_residual_norm": 0.0}),
        ("nonexistent", {"u0_tensor_id": "/nonexistent/fdm_u0.json", "elastic_residual_norm": 0.0}),
        ("unconverged", {"u0_tensor_id": str(u0_p02_path), "elastic_residual_norm": 1.0e-4}),
    ):
        for dev in ("cpu", "gpu"):
            ir_bad = _build_fdm_p02_fr_ir(
                name=f"t14_bad_{bad_label}_{dev}",
                device=dev,
                include_mechanics=True,
                frequencies_hz=[4.0e9],
                equilibrium_mechanics=bad_eq,
            )
            rc, _, _, comb = run_problem_direct(ir_bad, expect_ok=False)
            assert rc != 0 and ("equilibrium" in comb.lower() or "u0_tensor_id" in comb.lower()), (
                f"Expected fail-closed for {bad_label} on {dev}, got rc={rc}: {comb}"
            )

    # Wrong-length u0 file rejected fail-closed
    bad_len_path = rel_out / "bad_len_u0.json"
    bad_len_path.write_text(json.dumps({"values": [[0.0, 0.0, 0.0]] * 3}), encoding="utf-8")
    ir_bad_len = _build_fdm_p02_fr_ir(
        name="t14_bad_len",
        device="cpu",
        include_mechanics=True,
        frequencies_hz=[4.0e9],
        equilibrium_mechanics={"u0_tensor_id": str(bad_len_path), "elastic_residual_norm": 0.0},
    )
    rc_len, _, _, comb_len = run_problem_direct(ir_bad_len, expect_ok=False)
    assert rc_len != 0 and ("length" in comb_len.lower() or "mismatch" in comb_len.lower()), comb_len

    # Float32 single precision rejected fail-closed
    ir_f32 = _build_fdm_p02_fr_ir(
        name="t14_f32_reject",
        device="gpu",
        precision="single",
        include_mechanics=True,
        frequencies_hz=[4.0e9],
        equilibrium_mechanics=certified_eq,
    )
    rc_f32, _, _, comb_f32 = run_problem_direct(ir_f32, expect_ok=False)
    assert rc_f32 != 0 and ("double" in comb_f32.lower() or "precision" in comb_f32.lower() or "single" in comb_f32.lower()), comb_f32
    print("  [PASS] Strict fail-closed guards (EquilibriumMechanicalStateIR, wrong-length u0, Float32) verified!")

    # 4d. OpenMP Hygiene on libfullmag_fdm.so.0 (libgomp.so.1 ONLY, ZERO libiomp5.so)
    fdm_lib = _find_fdm_library()
    ldd_out = subprocess.check_output(["ldd", fdm_lib], text=True)
    assert "libgomp.so.1" in ldd_out, f"libfullmag_fdm missing libgomp.so.1:\n{ldd_out}"
    assert "libiomp5.so" not in ldd_out, f"FORBIDDEN libiomp5.so linked in libfullmag_fdm:\n{ldd_out}"
    print(f"  [PASS] OpenMP hygiene verified on {fdm_lib}: libgomp.so.1 present, ZERO libiomp5.so")

    # 4e. 0725 source-map contract reflects implemented FDM CPU & FDM GPU
    src_map_path = REPO_ROOT / "docs" / "physics" / "0725-coupled-magnon-polaron-frequency-domain.source-map.json"
    if not src_map_path.is_file():
        src_map_path = Path("/opt/fullmag/source/docs/physics/0725-coupled-magnon-polaron-frequency-domain.source-map.json")
    src_map = json.loads(src_map_path.read_text(encoding="utf-8"))
    by_lane = {(e["solver"], e["device"]): e["status"] for e in src_map["backend_matrix"]}
    assert by_lane.get(("FDM", "CPU")) == "implemented", by_lane
    assert by_lane.get(("FDM", "GPU")) == "implemented", by_lane
    print("  [PASS] 0725 source-map declares FDM CPU=implemented and FDM GPU=implemented")


# =============================================================================
# Test 5: Review Fix Round 1 Contracts (C1-C5, I1-I5)
# =============================================================================


def test_5_review_fix_round_contracts() -> None:
    print(
        "[5/5] Testing Review Fix Round 1 contracts (C1 Ku2/Kc3/b_iso, C2 Rayleigh beta_R, "
        "C3/C5 fail-closed guards, I1 m_complex/power_density, I2 KV ghost damping, I4 PARDISO Phase 11)..."
    )
    tmpdir = Path(tempfile.mkdtemp(prefix="fullmag_task14_t5_"))

    # 5a. Native probe: C1 Ku2 & Kc3 formulas, C5 solid-air u0 & rot0 covariance, I4 PARDISO Phase 11 reuse
    chk = run_fdm_spectral_probe("anisotropy_and_rayleigh_checks")
    assert float(chk["ku2_easy_rel_err"]) <= 1.0e-12, chk
    assert float(chk["ku2_tilt_rel_err"]) <= 1.0e-12, chk
    assert float(chk["kc3_field_rel_err"]) <= 1.0e-12, chk
    assert float(chk["kc3_hess_rel_err"]) <= 1.0e-8, chk
    assert float(chk["solid_air_eps_err"]) <= 1.0e-6, chk  # FP64 cancellation of (1e-3 + 1.25e-13) - 1e-3; air bleed would be 8e+9!
    assert float(chk["rot0_cov_err"]) <= 1.0e-12, chk
    assert int(chk["pardiso_phase11_count"]) == 1, chk
    assert int(chk["pardiso_phase22_count"]) == 3, chk
    assert float(chk["pardiso_max_res"]) <= 1.0e-13, chk
    print(
        f"  [PASS] C1/C5/I4 native probe: Ku2 err={chk['ku2_easy_rel_err']:.2e}, "
        f"Kc3 err={chk['kc3_field_rel_err']:.2e}, solid-air u0 err={chk['solid_air_eps_err']:.2e}, "
        f"PARDISO phase11={chk['pardiso_phase11_count']} phase22={chk['pardiso_phase22_count']}"
    )

    # 5b. I2 Dynamic free-surface viscous ghost shear DOFs on CPU & GPU (KV + Rayleigh beta_R)
    kv_cpu = run_fdm_spectral_probe("kv_free_surface_ghost_damping_cpu")
    kv_gpu = run_fdm_spectral_probe("kv_free_surface_ghost_damping_gpu")
    assert kv_cpu["used_gpu"] is False and kv_gpu["used_gpu"] is True
    for label, kv in (("CPU", kv_cpu), ("GPU", kv_gpu)):
        assert int(kv["n_g_visc"]) == 4, (label, kv)
        assert int(kv["modes_count"]) == 6, (label, kv)
        assert float(kv["max_eps_g"]) <= 1.0e-10, (label, kv)
        assert float(kv["max_block_residual"]) <= 1.0e-10, (label, kv)
        assert float(kv["min_omega_im_rad_s"]) > 0.0, (label, kv)
    for wrc, wrg, wic, wig in zip(
        kv_cpu["omega_re_rad_s"],
        kv_gpu["omega_re_rad_s"],
        kv_cpu["omega_im_rad_s"],
        kv_gpu["omega_im_rad_s"],
    ):
        rel = abs(complex(wrc, wic) - complex(wrg, wig)) / max(1.0, abs(complex(wrc, wic)))
        assert rel <= 1.0e-11, f"I2 KV free-surface CPU<->GPU mismatch: rel={rel:.3e}"
    print(
        f"  [PASS] I2 dynamic free-surface KV/Rayleigh ghost damping: n_g_visc=4, "
        f"eps_g={kv_cpu['max_eps_g']:.2e}, CPU<->GPU parity <= 1e-11"
    )

    # 5c. C1 Anisotropic-elastic isotropic b_iso = -3 * lambda_s * mu_voigt parity E2E
    #     Use C11=300 GPa, C12=100 GPa, C44=40 GPa (anisotropy ratio 2*C44/(C11-C12) = 0.4)
    #     mu_voigt = (C11 - C12)/5 + 3*C44/5 = 40 + 24 = 64 GPa -> b_iso = -3 * 1e-5 * 64e9 = -1.92 MPa
    c11_a, c12_a, c44_a = 300.0e9, 100.0e9, 40.0e9
    lam_s = 1.0e-5
    mu_voigt = (c11_a - c12_a) / 5.0 + 3.0 * c44_a / 5.0
    b_iso_exact = -3.0 * lam_s * mu_voigt
    u0_zero4 = _write_certified_u0_json(tmpdir / "u0_zero4.json", [[0.0, 0.0, 0.0]] * 4)
    b_iso_specs = {}
    for tag, mel in (
        ("iso", fm.MagnetoelasticCoupling(kind="isotropic", lambda_s=lam_s, include_rotation=False, anisotropy_reference="clamped")),
        ("cub_exact", fm.MagnetoelasticCoupling(kind="cubic", B1=b_iso_exact, B2=b_iso_exact, include_rotation=False, anisotropy_reference="clamped")),
    ):
        fm.reset()
        s = fm.study(f"t14_biso_{tag}")
        s.engine("fdm")
        s.device("cpu", precision="double")
        s.cell(10.0e-9, 10.0e-9, 10.0e-9)
        s.pbc(x=1, y=1, z=0)
        box = s.geometry(fm.Box(10.0e-9, 10.0e-9, 40.0e-9), name="aniso_film", object_id="aniso-id")
        box.Ms = 140.0e3
        box.Aex = 3.7e-12
        box.alpha = 0.0
        box.m = fm.texture.uniform(0.0, 0.0, 1.0)
        box.elasticity = fm.Elasticity(symmetry="cubic", C11=c11_a, C12=c12_a, C44=c44_a, rho=5170.0)
        box.magnetoelastic = mel
        box.mechanical_bc.clamped(faces=("z-",))
        s.exchange()
        s.disable_demag()
        s.b_ext(0.0, 0.0, 0.1785)
        s.stages.add_eigenmodes(
            count=6,
            include_mechanics=True,
            include_demag=False,
            damping_policy="ignore",
            k_sampling=fm.KPoint("KX", (2.5e7, 0.0, 0.0)),
            bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
        )
        ir = s.to_ir(stage_index=0, include_geometry_assets=False)
        ir["study"]["equilibrium_mechanics"] = u0_zero4
        _, _, out_d, _ = run_problem_direct(ir, expect_ok=True)
        b_iso_specs[tag] = json.loads((out_d / "eigen" / "spectrum.v2.json").read_text(encoding="utf-8"))
    for ma, mb in zip(b_iso_specs["iso"]["modes"], b_iso_specs["cub_exact"]["modes"]):
        rel = abs(float(ma["omega_re_rad_s"]) - float(mb["omega_re_rad_s"])) / float(mb["omega_re_rad_s"])
        assert rel <= 1.0e-11, f"C1 isotropic b_iso mismatch on anisotropic crystal: rel={rel:.3e}"
    print("  [PASS] C1 anisotropic-elastic isotropic b_iso = -3*lambda_s*mu_voigt matches exact Voigt value (<= 1e-11)")

    # 5d. C2 Rayleigh stiffness-proportional damping (beta_r_s) exact equivalence to KelvinVoigt eta = beta_r_s * C_lab
    beta_r = 1.0e-12
    fq_equiv = 1.0 / (2.0 * math.pi * beta_r)
    u0_zero8 = _write_certified_u0_json(tmpdir / "u0_zero8.json", [[0.0, 0.0, 0.0]] * 8)
    damp_sweeps = {}
    for tag, damp_obj in (
        ("rayleigh", fm.RayleighDamping(alpha_r_per_s=0.0, beta_r_s=beta_r)),
        ("kv_exact", fm.KelvinVoigtDamping.from_fQ(fQ_longitudinal=fq_equiv, fQ_transverse=fq_equiv)),
    ):
        fm.reset()
        s = fm.study(f"t14_c2_{tag}")
        s.engine("fdm")
        s.device("cpu", precision="double")
        s.cell(10.0e-9, 10.0e-9, 10.0e-9)
        box = s.geometry(fm.Box(20.0e-9, 20.0e-9, 20.0e-9), name="yig_box", object_id="yig-c2-id")
        box.Ms = 140.0e3
        box.Aex = 3.7e-12
        box.alpha = 0.01
        box.m = fm.texture.uniform(0.0, 0.0, 1.0)
        box.elasticity = fm.Elasticity(
            symmetry="cubic", C11=269.0e9, C12=107.7e9, C44=76.4e9, rho=5170.0, damping=damp_obj
        )
        box.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=0.348e6, B2=0.696e6, include_rotation=True, anisotropy_reference="stress_free"
        )
        box.mechanical_bc.clamped(faces=("z-",))
        # Normal + tangential harmonic traction exercises BOTH normal and shear damping blocks!
        s.acoustic_drives.add_harmonic_traction(
            drive_id="harm_top",
            target=box,
            surface="z+",
            traction_phasor_pa=[[1.0e5, 0.0], [0.0, 0.0], [2.0e5, 0.0]],
        )
        s.exchange()
        s.disable_demag()
        s.b_ext(0.0, 0.0, 0.16)
        s.stages.add_frequency_response(
            frequencies_hz=[4.5e9],
            excitation_field_au_per_m=(100.0, 0.0, 0.0),
            include_demag=False,
            include_mechanics=True,
            damping_policy="include",
            mechanical_damping_policy="include",
        )
        ir = s.to_ir(stage_index=0, include_geometry_assets=False)
        ir["study"]["equilibrium_mechanics"] = u0_zero8
        _, _, out_d, _ = run_problem_direct(ir, expect_ok=True)
        damp_sweeps[tag] = json.loads((out_d / "response" / "magnetic_response_sweep.v1.json").read_text(encoding="utf-8"))
    pt_r = damp_sweeps["rayleigh"]["points"][0]
    pt_k = damp_sweeps["kv_exact"]["points"][0]
    p_rel = abs(float(pt_r["absorbed_power_w"]) - float(pt_k["absorbed_power_w"])) / max(1.0e-30, abs(float(pt_k["absorbed_power_w"])))
    u_rel = abs(float(pt_r["displacement_amplitude_m"]) - float(pt_k["displacement_amplitude_m"])) / max(1.0e-30, abs(float(pt_k["displacement_amplitude_m"])))
    assert p_rel <= 1.0e-11 and u_rel <= 1.0e-11, (p_rel, u_rel, pt_r["absorbed_power_w"], pt_k["absorbed_power_w"])
    print(f"  [PASS] C2 Rayleigh beta_R matches KelvinVoigt eta=beta_R*C_lab (no 2x double-count): p_rel={p_rel:.2e}, u_rel={u_rel:.2e}")

    # 5e. I1 Multilayer (mech_grid 2x2x4=16 > mag_grid 2x2x2=8): m_complex length == 3*8 == 24 & absorbed_power_density == P_abs / V
    u0_zero16 = _write_certified_u0_json(tmpdir / "u0_zero16.json", [[0.0, 0.0, 0.0]] * 16)
    fm.reset()
    s_ml = fm.study("t14_i1_multilayer_fr")
    s_ml.engine("fdm")
    s_ml.device("cpu", precision="double")
    s_ml.cell(10.0e-9, 10.0e-9, 10.0e-9)
    sub = s_ml.solid(
        fm.Box(20.0e-9, 20.0e-9, 20.0e-9).translate((0.0, 0.0, 10.0e-9)),
        name="ggg_sub",
        object_id="ggg-i1-id",
    )
    sub.elasticity = fm.Elasticity(symmetry="cubic", C11=285.0e9, C12=114.0e9, C44=90.2e9, rho=7080.0)
    sub.mechanical_bc.clamped(faces=("z-",))
    yig = s_ml.geometry(
        fm.Box(20.0e-9, 20.0e-9, 20.0e-9).translate((0.0, 0.0, 30.0e-9)),
        name="yig_top",
        object_id="yig-i1-id",
    )
    yig.Ms = 140.0e3
    yig.Aex = 3.7e-12
    yig.alpha = 0.01
    yig.m = fm.texture.uniform(0.0, 0.0, 1.0)
    yig.elasticity = fm.Elasticity(symmetry="cubic", C11=269.0e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
    yig.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=0.348e6, B2=0.696e6, include_rotation=True, anisotropy_reference="stress_free"
    )
    s_ml.exchange()
    s_ml.disable_demag()
    s_ml.b_ext(0.0, 0.0, 0.16)
    s_ml.stages.add_frequency_response(
        frequencies_hz=[4.5e9],
        excitation_field_au_per_m=(100.0, 0.0, 0.0),
        include_demag=False,
        include_mechanics=True,
        damping_policy="include",
    )
    ir_ml = s_ml.to_ir(stage_index=0, include_geometry_assets=False)
    ir_ml["study"]["equilibrium_mechanics"] = u0_zero16
    _, _, out_ml, _ = run_problem_direct(ir_ml, expect_ok=True)
    sw_ml = json.loads((out_ml / "response" / "magnetic_response_sweep.v1.json").read_text(encoding="utf-8"))
    pt_ml = sw_ml["points"][0]
    assert len(pt_ml["m_complex"]) == 3 * 8, f"Expected 3*mag_cells=24, got {len(pt_ml['m_complex'])}"
    expected_vol = 16.0 * (10.0e-9 ** 3)
    assert abs(float(pt_ml["active_volume_m3"]) - expected_vol) <= 1.0e-12 * expected_vol, pt_ml
    expected_pdens = float(pt_ml["absorbed_power_w"]) / expected_vol
    assert abs(float(pt_ml["absorbed_power_density"]) - expected_pdens) <= 1.0e-12 * max(1.0, abs(expected_pdens)), pt_ml
    print(f"  [PASS] I1 multilayer subgrid: len(m_complex)=24 (3*mag_cells), absorbed_power_density={pt_ml['absorbed_power_density']:.3e} W/m^3")

    # 5f. C3 & C5 E2E fail-closed guards: DMI, non-periodic lateral BCs, laterally patterned m0, AdeCfsPml, k!=0, periodic demag
    # 5f-1: Scalar DMI on 3D Harmonic Balance
    fm.reset()
    s_dmi = fm.study("t14_fc_dmi")
    s_dmi.engine("fdm")
    s_dmi.device("cpu", precision="double")
    s_dmi.cell(10.0e-9, 10.0e-9, 10.0e-9)
    b = s_dmi.geometry(fm.Box(20.0e-9, 20.0e-9, 20.0e-9), name="yig_dmi", object_id="yig-dmi-id")
    b.Ms = 140.0e3; b.Aex = 3.7e-12; b.alpha = 0.01; b.Dind = 1.0e-3
    b.m = fm.texture.uniform(0.0, 0.0, 1.0)
    b.elasticity = fm.Elasticity(symmetry="cubic", C11=269.0e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
    b.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=0.348e6, B2=0.696e6)
    b.mechanical_bc.clamped(faces=("z-",))
    s_dmi.exchange(); s_dmi.disable_demag(); s_dmi.b_ext(0.0, 0.0, 0.16)
    s_dmi.stages.add_frequency_response(frequencies_hz=[4.5e9], excitation_field_au_per_m=(100.0, 0.0, 0.0), include_demag=False, include_mechanics=True)
    ir_dmi = s_dmi.to_ir(stage_index=0, include_geometry_assets=False)
    ir_dmi["energy_terms"].append({"kind": "bulk_dmi", "D": 1.0e-3})
    ir_dmi["study"]["equilibrium_mechanics"] = u0_zero8
    rc, _, _, comb = run_problem_direct(ir_dmi, expect_ok=False)
    assert rc != 0 and "dmi" in comb.lower(), f"Expected fail-closed for DMI, got rc={rc}: {comb}"

    # 5f-2: Non-periodic lateral BCs on 1D-z FdmEigen
    fm.reset()
    s_np = fm.study("t14_fc_nonperiodic_eigen")
    s_np.engine("fdm")
    s_np.device("cpu", precision="double")
    s_np.cell(10.0e-9, 10.0e-9, 10.0e-9)
    b = s_np.geometry(fm.Box(20.0e-9, 20.0e-9, 20.0e-9), name="yig_np", object_id="yig-np-id")
    b.Ms = 140.0e3; b.Aex = 3.7e-12; b.alpha = 0.0
    b.m = fm.texture.uniform(0.0, 0.0, 1.0)
    b.elasticity = fm.Elasticity(symmetry="cubic", C11=269.0e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
    b.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=0.348e6, B2=0.696e6)
    b.mechanical_bc.clamped(faces=("z-",))
    s_np.exchange(); s_np.disable_demag(); s_np.b_ext(0.0, 0.0, 0.16)
    s_np.stages.add_eigenmodes(count=4, include_mechanics=True, include_demag=False)
    ir_np = s_np.to_ir(stage_index=0, include_geometry_assets=False)
    ir_np["study"]["equilibrium_mechanics"] = u0_zero8
    rc, _, _, comb = run_problem_direct(ir_np, expect_ok=False)
    assert rc != 0 and "periodic" in comb.lower(), f"Expected fail-closed for non-periodic xy eigen, got rc={rc}: {comb}"

    # 5f-3: Laterally patterned m0 on periodic-xy 1D-z FdmEigen
    u0_zero4_pat = _write_certified_u0_json(tmpdir / "u0_zero4_pat.json", [[0.0, 0.0, 0.0]] * 4)
    fm.reset()
    s_pat = fm.study("t14_fc_patterned_m0")
    s_pat.engine("fdm")
    s_pat.device("cpu", precision="double")
    s_pat.cell(10.0e-9, 10.0e-9, 10.0e-9)
    s_pat.pbc(x=1, y=1, z=0)
    b = s_pat.geometry(fm.Box(20.0e-9, 10.0e-9, 20.0e-9), name="yig_pat", object_id="yig-pat-id")
    b.Ms = 140.0e3; b.Aex = 3.7e-12; b.alpha = 0.0
    b.m = fm.texture.uniform(0.0, 0.0, 1.0)
    b.elasticity = fm.Elasticity(symmetry="cubic", C11=269.0e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
    b.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=0.348e6, B2=0.696e6)
    b.mechanical_bc.clamped(faces=("z-",))
    s_pat.exchange(); s_pat.disable_demag(); s_pat.b_ext(0.0, 0.0, 0.16)
    s_pat.stages.add_eigenmodes(
        count=4, include_mechanics=True, include_demag=False,
        bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
    )
    ir_pat = s_pat.to_ir(stage_index=0, include_geometry_assets=False)
    ir_pat["study"]["equilibrium_mechanics"] = u0_zero4_pat
    # Open film surfaces in z admit standing modes along z, with a Bloch vector confined to xy.
    for sampling in (
        {"kind": "single", "k_vector": [1.0e6, 0.0, -1.0e5]},
        {"kind": "path", "points": [{"label": "G", "k_vector": [0., 0., 0.]},
                                    {"label": "Z", "k_vector": [0., 0., 1.0e5]}],
         "samples_per_segment": [3], "closed": False},
    ):
        ir_open = copy.deepcopy(ir_pat)
        ir_open["study"]["k_sampling"] = sampling
        rc, _, _, diagnostic = run_problem_direct(ir_open, expect_ok=False)
        assert rc != 0 and "fdm_eigen_kz_requires_periodic_z" in diagnostic, diagnostic

    # Inject laterally varying m0 across ix=0 vs ix=1 in ProblemIR
    ir_pat["magnets"][0]["initial_magnetization"] = {
        "kind": "field",
        "values": [[0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]],
    }
    rc, _, _, comb = run_problem_direct(ir_pat, expect_ok=False)
    assert rc != 0 and ("uniform" in comb.lower() or "patterned" in comb.lower()), f"Expected fail-closed for patterned m0, got rc={rc}: {comb}"

    # 5f-4: AdeCfsPml on 3D Harmonic Balance
    u0_zero16_pml = _write_certified_u0_json(tmpdir / "u0_zero16_pml.json", [[0.0, 0.0, 0.0]] * 16)
    fm.reset()
    s_pml = fm.study("t14_fc_pml_hb")
    s_pml.engine("fdm")
    s_pml.device("cpu", precision="double")
    s_pml.cell(10.0e-9, 10.0e-9, 10.0e-9)
    b = s_pml.geometry(fm.Box(40.0e-9, 20.0e-9, 20.0e-9), name="yig_pml", object_id="yig-pml-id")
    b.Ms = 140.0e3; b.Aex = 3.7e-12; b.alpha = 0.01
    b.m = fm.texture.uniform(0.0, 0.0, 1.0)
    b.elasticity = fm.Elasticity(symmetry="cubic", C11=269.0e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
    b.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=0.348e6, B2=0.696e6)
    b.mechanical_bc.clamped(faces=("z-",))
    b.mechanical_bc.ade_cfs_pml(faces=("x+",), width_m=20.0e-9, target_reflection=1.0e-4, f0_hz=4.5e9)
    s_pml.exchange(); s_pml.disable_demag(); s_pml.b_ext(0.0, 0.0, 0.16)
    s_pml.stages.add_frequency_response(frequencies_hz=[4.5e9], excitation_field_au_per_m=(100.0, 0.0, 0.0), include_demag=False, include_mechanics=True)
    ir_pml = s_pml.to_ir(stage_index=0, include_geometry_assets=False)
    ir_pml["study"]["equilibrium_mechanics"] = u0_zero16_pml
    rc, _, _, comb = run_problem_direct(ir_pml, expect_ok=False)
    assert rc != 0 and "pml" in comb.lower(), f"Expected fail-closed for AdeCfsPml in 3D HB, got rc={rc}: {comb}"

    # 5f-5: Nonzero k != 0 on 3D Harmonic Balance
    fm.reset()
    s_k = fm.study("t14_fc_nonzero_k_hb")
    s_k.engine("fdm")
    s_k.device("cpu", precision="double")
    s_k.cell(10.0e-9, 10.0e-9, 10.0e-9)
    s_k.pbc(x=1, y=1, z=0)
    b = s_k.geometry(fm.Box(20.0e-9, 20.0e-9, 20.0e-9), name="yig_k", object_id="yig-k-id")
    b.Ms = 140.0e3; b.Aex = 3.7e-12; b.alpha = 0.01
    b.m = fm.texture.uniform(0.0, 0.0, 1.0)
    b.elasticity = fm.Elasticity(symmetry="cubic", C11=269.0e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
    b.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=0.348e6, B2=0.696e6)
    b.mechanical_bc.clamped(faces=("z-",))
    s_k.exchange(); s_k.disable_demag(); s_k.b_ext(0.0, 0.0, 0.16)
    s_k.stages.add_frequency_response(
        frequencies_hz=[4.5e9],
        excitation_field_au_per_m=(100.0, 0.0, 0.0),
        include_demag=False,
        include_mechanics=True,
        k_sampling=fm.KPoint("KX", (1.0e7, 0.0, 0.0)),
        bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
    )
    ir_k = s_k.to_ir(stage_index=0, include_geometry_assets=False)
    ir_k["study"]["equilibrium_mechanics"] = u0_zero8
    rc, _, _, comb = run_problem_direct(ir_k, expect_ok=False)
    assert rc != 0 and ("k = [0" in comb.lower() or "wavevector" in comb.lower() or "nonzero_k" in comb.lower()), (
        f"Expected fail-closed for k != 0 in 3D HB, got rc={rc}: {comb}"
    )

    # 5f-6: Periodic demag on 3D Harmonic Balance
    fm.reset()
    s_pd = fm.study("t14_fc_periodic_demag_hb")
    s_pd.engine("fdm")
    s_pd.device("cpu", precision="double")
    s_pd.cell(10.0e-9, 10.0e-9, 10.0e-9)
    s_pd.pbc(x=1, y=1, z=0)
    b = s_pd.geometry(fm.Box(20.0e-9, 20.0e-9, 20.0e-9), name="yig_pd", object_id="yig-pd-id")
    b.Ms = 140.0e3; b.Aex = 3.7e-12; b.alpha = 0.01
    b.m = fm.texture.uniform(0.0, 0.0, 1.0)
    b.elasticity = fm.Elasticity(symmetry="cubic", C11=269.0e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
    b.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=0.348e6, B2=0.696e6)
    b.mechanical_bc.clamped(faces=("z-",))
    s_pd.exchange(); s_pd.demag(); s_pd.b_ext(0.0, 0.0, 0.16)
    s_pd.stages.add_frequency_response(
        frequencies_hz=[4.5e9],
        excitation_field_au_per_m=(100.0, 0.0, 0.0),
        include_demag=True,
        include_mechanics=True,
    )
    ir_pd = s_pd.to_ir(stage_index=0, include_geometry_assets=False)
    ir_pd["study"]["equilibrium_mechanics"] = u0_zero8
    rc, _, _, comb = run_problem_direct(ir_pd, expect_ok=False)
    assert rc != 0 and "periodic" in comb.lower() and "demag" in comb.lower(), (
        f"Expected fail-closed for periodic demag in 3D HB, got rc={rc}: {comb}"
    )
    print("  [PASS] C3/C5 E2E fail-closed guards (DMI, non-periodic xy, patterned m0, AdeCfsPml, k!=0, periodic demag)!")


def main() -> int:
    test_1_pma_goldstone_krot_ablation_and_thin_film_demag()
    test_2_rayleigh_de_nonreciprocity_and_time_domain_2d_fft()
    test_3_cross_lane_parity_vs_fem_and_yig_ggg_hbar_e2e()
    test_4_3d_harmonic_balance_e2e_damping_fail_closed_and_hygiene()
    test_5_review_fix_round_contracts()
    print("\nALL TASK 14 VALIDATION TESTS PASSED!")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
