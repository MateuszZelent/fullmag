#!/usr/bin/env python3
"""Task 7 validation suite: Reference Rust FDM CPU Elastodynamics Engine.

Verifies ALL Review Focus #1, #2, #3, #5 and External Audit §3 P0.1 gates on the
real compiled `fullmag-bin` inside the managed Docker DEV backend container:

Group 1: Free magnetostrictive cube, multi-body RBM, hydrostatic/shear offset,
         audit §3 traction impulse & save-list invariance, and multilayer FDM
         with VolumeWeightedTransfer:
  - (40 nm)^3 free cube (4x4x4), lambda_100 = +20e-6, lambda_111 = +15e-6 along
    [100] and [111] with add_relax(mechanics="quasistatic"):
      <eps_xx>_[100] == +20e-6 (< 1e-13),
      tensor shear <eps_xy>_[111] == +7.5e-6 (< 1e-13),
      direct SPD excess strain energy
        0.5 * ||eps_h - eps_mag(m0)||_{C_h}^2 / E_scale_mel < 1e-26.
  - Multi-body RBM: 2 disjoint free cubes (12 RBMs), 1 clamped + 1 free (6 RBMs),
    and RollerSymmetry on z- (3 RBMs).
  - Hydrostatic (eps_ii = a) and pure shear comparison between Mode 1
    (prescribed_strain legacy) and Mode 2 (quasistatic traceless v2).
  - Audit §3 P0.1 traction impulse (+1 MPa on z+, 40 nm cube, dt=1e-13 s, 2 steps):
      v_z_cm ~= 1e-3 m/s, u_z_cm ~= 1e-16 m, AND identical m / E_el / E_mel /
      E_kin_el / E_total across save(m), save(m, u, eps), and empty outputs!
  - Multilayer FDM (FdmMultilayerPlanIR) with 2 magnetic layers + shared mech_grid.

Group 2: Homogeneous vs interface theta_c, viscous IMEX-z HEVI (PC2), L-stable
         viscoelastic BDF2 free-surface closure, PlaneStress2D & ImplicitHht:
  - Homogeneous C_V = I, C_16 = 0.99 (and 1-cell soft layer): theta_c == 1.000000
    and strictly positive energy; 4-cell periodic A/B/A/B interface:
    theta_A = 0.150460, E_h = +2.252121 > 0; 1:3 corner interface SPD.
  - Viscous IMEX-z HEVI (PC2) on audit 06 viscous_hevi() counterexample
    (diag=1, off=0.9, dz=1e-3, dt=0.01): max|xi| <= 1.000000; resolved viscous
    convergence order O(dt^2) (error ratio ~= 4.0) with D_rem != 0; stiff
    reduction to stable O(dt) (ratio ~= 2.0) when dt * nu_KV * s_z^2 >> 1;
    plus real end-to-end thin-film YIG/GGG IMEX-z run and 3D ImplicitHht run.
  - L-stable viscoelastic BDF2 (with BDF1 startup at n=0) free-surface closure:
    identical reduction to static formula with 0.0 error at eta=0 (zero (-1)^n
    ringing), 1D harmonic amplitude & phase matching [2(C55 + i*omega*eta55)]^-1
    at O(dt^2) for both omega*eta55/C55 = 0.3125 and low-loss YIG, plus rotated
    crystal Variant A K_gg a posteriori residual check and automatic fallback to
    exact 3x3 Variant B.
  - Exact 3-equation anisotropic PlaneStress2D condensation (Nz=1, C14=0.6 GPa).

Group 3: Melcher O(omega^2) Theorem 1.1 adjointness, Verlet shadow-Hamiltonian,
         DP45+Hermite orders & FSAL, ADE-CFS-PML reflection, IDT/Thomsen/ABL,
         and FDT Langevin equipartition:
  - Theorem 1.1 semi-discrete power balance error < 1e-13 on a free 3D cube with
    6 free faces + 12 corner edges (B1, B2, Ku1, Kc1 != 0, include_rotation=True).
  - Symplectic Velocity-Verlet shadow-Hamiltonian oscillation O(dt^2) with zero
    secular drift.
  - Measured DP45 + Hermite multirate convergence orders vs refined reference:
    order 2.0 at fixed h_n/delta_tau, order 3.0 in densely subcycled limit
    delta_tau^2 << h_n^3, order 5.0 at frozen strain, plus fsal_reused == True.
  - Displacement-form ADE-CFS-PML reflection R < 1e-3, per-object SpongeAbl,
    IdtSurfaceTraction, PicosecondLaserStrain (Thomsen bipolar reflection).
  - FDT Langevin thermal bath equipartition: <E_tot,n> = k_B T (< 10% sampling
    tolerance) per non-zero harmonic eigenmode omega_n > 0.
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
    keep_dir: Path | None = None,
) -> tuple[int, dict[str, Any] | None, Path, str]:
    """Run `fullmag-bin run-problem-json-direct` and return (rc, summary, out_dir, raw_out)."""
    if keep_dir is None:
        tmpdir = Path(tempfile.mkdtemp(prefix="fullmag_task07_"))
    else:
        tmpdir = keep_dir
        tmpdir.mkdir(parents=True, exist_ok=True)
    ir_path = tmpdir / "problem.json"
    out_dir = tmpdir / "out"
    ir_path.write_text(json.dumps(ir), encoding="utf-8")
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
) -> tuple[dict[str, Any], Path]:
    rc, parsed, out_dir, combined = run_problem_direct(ir, until=until)
    if rc != 0 or parsed is None:
        raise AssertionError(f"[{label}] expected run SUCCESS, got exit={rc}:\n{combined}")
    return parsed, out_dir


def run_mechanics_probe(case: str) -> dict[str, Any]:
    """Run hidden kernel-level verification probe directly on Rust FdmCpuElastodynamicsEngine."""
    proc = subprocess.run(
        [CLI_BIN, "fdm-cpu-mechanics-probe", "--case", case],
        capture_output=True,
        text=True,
        check=False,
    )
    stdout = proc.stdout.strip()
    stderr = proc.stderr.strip()
    if proc.returncode != 0:
        raise AssertionError(
            f"[probe:{case}] failed with exit={proc.returncode}:\n{stderr}\n{stdout}"
        )
    idx = stdout.find("{")
    if idx < 0:
        raise AssertionError(f"[probe:{case}] missing JSON output:\n{stdout}\n{stderr}")
    return json.loads(stdout[idx:])


def load_latest_field(out_dir: Path, name: str) -> dict[str, Any]:
    field_dir = out_dir / "fields" / name
    if not field_dir.is_dir():
        raise AssertionError(f"Expected field directory {field_dir} to exist")
    files = sorted(field_dir.glob("step_*.json"))
    if not files:
        raise AssertionError(f"No step_*.json files found in {field_dir}")
    return json.loads(files[-1].read_text(encoding="utf-8"))


def field_array(snap: dict[str, Any]) -> np.ndarray:
    cc = int(snap["component_count"])
    raw = snap["values"]
    arr = np.asarray(raw, dtype=float)
    if cc == 1:
        return arr.reshape(-1)
    return arr.reshape(-1, cc)


def cubic_stiffness_voigt(c11: float, c12: float, c44: float) -> np.ndarray:
    c = np.zeros((6, 6), dtype=float)
    c[0, 0] = c[1, 1] = c[2, 2] = c11
    c[0, 1] = c[1, 0] = c[0, 2] = c[2, 0] = c[1, 2] = c[2, 1] = c12
    c[3, 3] = c[4, 4] = c[5, 5] = c44
    return c


def mat6_to_upper21(c: np.ndarray) -> list[float]:
    return [float(c[i, j]) for i in range(6) for j in range(i, 6)]


# ===========================================================================
# GROUP 1: Free cube, multi-body RBM, hydrostatic/shear offset, P0.1 impulse,
#          and multilayer FDM with VolumeWeightedTransfer
# ===========================================================================


def test_group_1_free_cube_rbm_hydrostatic_impulse_multilayer() -> None:
    print("[Group 1] Free magnetostrictive cube, multi-body RBM, Mode 1 vs Mode 2, P0.1 impulse & multilayer...")

    c11, c12, c44 = 269.0e9, 107.7e9, 76.4e9
    lam100, lam111 = 20.0e-6, 15.0e-6
    b1 = -1.5 * lam100 * (c11 - c12)
    b2 = -3.0 * lam111 * c44
    c_mat = cubic_stiffness_voigt(c11, c12, c44)
    cell_m = 10.0e-9
    vc = cell_m**3
    n_cells = 4 * 4 * 4
    v_fm = n_cells * vc

    def run_free_cube(m_dir: tuple[float, float, float], tag: str) -> tuple[dict[str, Any], np.ndarray]:
        m_vec = np.asarray(m_dir, dtype=float)
        m_vec = m_vec / np.linalg.norm(m_vec)
        fm.reset()
        s = fm.study(f"t7_free_cube_{tag}")
        s.engine("fdm")
        s.device("cpu", precision="double")
        s.mode("strict")
        s.cell(cell_m, cell_m, cell_m)
        cube = s.geometry(fm.Box(40.0e-9, 40.0e-9, 40.0e-9), name="cube", object_id="cube-id")
        cube.Ms = 140.0e3
        cube.Aex = 3.7e-12
        cube.alpha = 0.05
        cube.m = fm.texture.uniform(float(m_vec[0]), float(m_vec[1]), float(m_vec[2]))
        cube.elasticity = fm.Elasticity(symmetry="cubic", C11=c11, C12=c12, C44=c44, rho=5170.0)
        cube.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic",
            B1=b1,
            B2=b2,
            include_rotation=False,
            anisotropy_reference="clamped",
        )
        s.exchange()
        s.disable_demag()
        s.stages.add_relax(algorithm="projected_gradient_bb", mechanics="quasistatic", elastic_rtol=1.0e-13)
        ir = s.to_ir(stage_index=0, include_geometry_assets=False)
        ir["study"]["sampling"]["outputs"] = [
            {"kind": "field", "name": "m", "every_seconds": 1.0e-12},
            {"kind": "field", "name": "u", "every_seconds": 1.0e-12},
            {"kind": "field", "name": "eps", "every_seconds": 1.0e-12},
            {"kind": "field", "name": "sigma", "every_seconds": 1.0e-12},
            {"kind": "field", "name": "eden_el", "every_seconds": 1.0e-12},
            {"kind": "field", "name": "eden_mel", "every_seconds": 1.0e-12},
        ]
        summary, out_dir = expect_run_ok(f"free cube [{tag}]", ir, until=1.0e-11)
        eps = field_array(load_latest_field(out_dir, "eps"))  # (64, 6) tensor shear
        sigma = field_array(load_latest_field(out_dir, "sigma"))
        assert eps.shape == (n_cells, 6), f"unexpected eps shape {eps.shape}"
        assert sigma.shape == (n_cells, 6), f"unexpected sigma shape {sigma.shape}"
        assert np.max(np.abs(sigma)) < 1.0e-5, f"free cube total stress must vanish, got max={np.max(np.abs(sigma))}"

        # Exact target eigenstrain in tensor order [xx, yy, zz, yz, xz, xy]
        eps_mag_ten = np.array([
            1.5 * lam100 * (m_vec[0] ** 2 - 1.0 / 3.0),
            1.5 * lam100 * (m_vec[1] ** 2 - 1.0 / 3.0),
            1.5 * lam100 * (m_vec[2] ** 2 - 1.0 / 3.0),
            1.5 * lam111 * m_vec[1] * m_vec[2],
            1.5 * lam111 * m_vec[0] * m_vec[2],
            1.5 * lam111 * m_vec[0] * m_vec[1],
        ])
        w_v = np.array([1.0, 1.0, 1.0, 2.0, 2.0, 2.0])
        diff_voigt = (eps - eps_mag_ten[None, :]) * w_v[None, :]
        excess_energy = 0.5 * vc * float(np.einsum("ni,ij,nj->", diff_voigt, c_mat, diff_voigt))
        e_mel_abs = abs(float(summary.get("final_e_mel", 0.0)))
        e_scale_mel = max(e_mel_abs, v_fm * max(b1 * b1, b2 * b2) / c44)
        excess_ratio = excess_energy / e_scale_mel
        print(
            f"  Free cube [{tag}]: <eps>={np.mean(eps, axis=0)}, "
            f"excess_E/E_scale={excess_ratio:.3e}, res={summary.get('final_elastic_residual_norm')}"
        )
        assert excess_ratio < 1.0e-26, f"excess energy ratio {excess_ratio:.3e} >= 1e-26"
        return summary, eps

    _, eps_100 = run_free_cube((1.0, 0.0, 0.0), "100")
    assert abs(float(np.mean(eps_100[:, 0])) - 20.0e-6) < 1.0e-13
    assert abs(float(np.mean(eps_100[:, 1])) - (-10.0e-6)) < 1.0e-13
    assert abs(float(np.mean(eps_100[:, 2])) - (-10.0e-6)) < 1.0e-13
    assert np.max(np.abs(eps_100[:, 3:])) < 1.0e-14

    _, eps_111 = run_free_cube((1.0, 1.0, 1.0), "111")
    assert np.max(np.abs(eps_111[:, :3])) < 1.0e-14
    assert abs(float(np.mean(eps_111[:, 5])) - 7.5e-6) < 1.0e-13
    assert abs(float(np.mean(eps_111[:, 4])) - 7.5e-6) < 1.0e-13
    assert abs(float(np.mean(eps_111[:, 3])) - 7.5e-6) < 1.0e-13

    # 1(b). Multi-body RBM: 2 disjoint free cubes (12 RBMs) and 1 clamped + 1 free (6 RBMs)
    def run_two_bodies(clamp_first: bool) -> None:
        fm.reset()
        tag = "clamped_plus_free" if clamp_first else "two_free"
        s = fm.study(f"t7_two_bodies_{tag}")
        s.engine("fdm")
        s.device("cpu", precision="double")
        s.mode("strict")
        s.cell(10.0e-9, 10.0e-9, 10.0e-9)
        body1 = s.geometry(fm.Box(20.0e-9, 20.0e-9, 20.0e-9).translate((-30.0e-9, 0.0, 0.0)), name="b1", object_id="b1-id")
        body2 = s.geometry(fm.Box(20.0e-9, 20.0e-9, 20.0e-9).translate((+30.0e-9, 0.0, 0.0)), name="b2", object_id="b2-id")
        for b in (body1, body2):
            b.Ms = 140.0e3; b.Aex = 3.7e-12; b.alpha = 0.05
            b.m = fm.texture.uniform(1.0, 0.0, 0.0)
            b.elasticity = fm.Elasticity(symmetry="cubic", C11=c11, C12=c12, C44=c44, rho=5170.0)
            b.magnetoelastic = fm.MagnetoelasticCoupling(
                kind="cubic", B1=b1, B2=b2, include_rotation=False, anisotropy_reference="clamped"
            )
        if clamp_first:
            body1.mechanical_bc.clamped(faces=("z-",))
        s.exchange()
        s.disable_demag()
        s.solver(fix_dt=1.0e-13)
        s.stages.add_run(1.0e-13, mechanics="quasistatic", elastic_rtol=1.0e-12)
        ir = s.to_ir(stage_index=0, include_geometry_assets=False)
        ir["study"]["sampling"]["outputs"] = [
            {"kind": "field", "name": "eps", "every_seconds": 1.0e-13},
            {"kind": "field", "name": "u", "every_seconds": 1.0e-13},
        ]
        summary, out_dir = expect_run_ok(f"multi-body {tag}", ir, until=1.0e-13)
        eps = field_array(load_latest_field(out_dir, "eps"))
        res = float(summary.get("final_elastic_residual_norm", 1.0))
        assert res < 1.0e-11, f"{tag} elastic residual too high: {res}"
        # Extract body 2 (right half of x-axis: ix >= nx - 2) -> ALWAYS free -> exact +20e-6!
        # Grid spans x in [-40, +40] nm => nx=8, ny=2, nz=2; body2 is ix in {6, 7}
        eps_3d = eps.reshape(2, 2, 8, 6)
        b2_exx = float(np.mean(eps_3d[:, :, 6:8, 0]))
        assert abs(b2_exx - 20.0e-6) < 1.0e-12, f"{tag} free body2 <eps_xx>={b2_exx} != 20e-6"
        if not clamp_first:
            b1_exx = float(np.mean(eps_3d[:, :, 0:2, 0]))
            assert abs(b1_exx - 20.0e-6) < 1.0e-12, f"{tag} free body1 <eps_xx>={b1_exx} != 20e-6"
        print(f"  Multi-body {tag}: body2 <eps_xx>={b2_exx:.9e}, residual={res:.3e}")

    run_two_bodies(clamp_first=False)
    run_two_bodies(clamp_first=True)

    # 1(c). RollerSymmetry on z- (3 RBMs)
    fm.reset()
    s_rol = fm.study("t7_roller_z")
    s_rol.engine("fdm"); s_rol.device("cpu", precision="double"); s_rol.mode("strict")
    s_rol.cell(10.0e-9, 10.0e-9, 10.0e-9)
    rc = s_rol.geometry(fm.Box(30.0e-9, 30.0e-9, 30.0e-9), name="rc", object_id="rc-id")
    rc.Ms = 140.0e3; rc.Aex = 3.7e-12; rc.alpha = 0.05; rc.m = fm.texture.uniform(1.0, 0.0, 0.0)
    rc.elasticity = fm.Elasticity(symmetry="cubic", C11=c11, C12=c12, C44=c44, rho=5170.0)
    rc.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=b1, B2=b2, include_rotation=False, anisotropy_reference="clamped"
    )
    rc.mechanical_bc.roller_symmetry(faces=("z-",))
    s_rol.exchange(); s_rol.disable_demag()
    s_rol.stages.add_relax(algorithm="projected_gradient_bb", mechanics="quasistatic", elastic_rtol=1.0e-12)
    ir_rol = s_rol.to_ir(stage_index=0, include_geometry_assets=False)
    ir_rol["study"]["sampling"]["outputs"] = [{"kind": "field", "name": "eps", "every_seconds": 1.0e-12}]
    sum_rol, out_rol = expect_run_ok("roller_symmetry z-", ir_rol, until=1.0e-11)
    eps_rol = field_array(load_latest_field(out_rol, "eps"))
    assert abs(float(np.mean(eps_rol[:, 0])) - 20.0e-6) < 1.0e-12
    print(f"  RollerSymmetry z- (3 RBMs): <eps_xx>={np.mean(eps_rol[:, 0]):.9e}, res={sum_rol.get('final_elastic_residual_norm'):.3e}")

    # 1(d). Mode 1 (prescribed_strain legacy) vs Mode 2 (quasistatic traceless v2):
    #       hydrostatic (eps_ii = a) offset B1*a*V vs 0, and identical pure shear!
    hydro_probe = run_mechanics_probe("hydrostatic_and_shear_mode1_vs_mode2")
    assert abs(hydro_probe["mode1_hydrostatic_e_mel_density"] - hydro_probe["expected_b1_a"]) < 1.0e-9
    assert abs(hydro_probe["mode2_hydrostatic_e_mel_density"]) < 1.0e-14 * abs(hydro_probe["expected_b1_a"])
    assert abs(hydro_probe["mode1_pure_shear_e_mel_density"] - hydro_probe["mode2_pure_shear_e_mel_density"]) < 1.0e-14 * abs(hydro_probe["mode1_pure_shear_e_mel_density"])
    assert hydro_probe["mode1_vs_mode2_h_mel_max_diff"] < 1.0e-12
    print(
        f"  Mode 1 vs Mode 2 offset: hydro_m1={hydro_probe['mode1_hydrostatic_e_mel_density']:.3f}, "
        f"hydro_m2={hydro_probe['mode2_hydrostatic_e_mel_density']:.3e}, "
        f"shear_diff={abs(hydro_probe['mode1_pure_shear_e_mel_density'] - hydro_probe['mode2_pure_shear_e_mel_density']):.3e}"
    )

    # 1(e). Audit §3 P0.1 traction impulse & save-list invariance:
    #       40 nm cube, 10 nm cell, rho=5000, E=200 GPa, nu=0.3, B1=B2=0.1 MPa,
    #       traction +1 MPa on z+, dt=1e-13 s, 2 steps => Fz=1.6e-9 N, M=3.2e-19 kg,
    #       v_z_cm = Fz*t/M = 1.0e-3 m/s, u_z_cm = 0.5*a*t^2 = 1.0e-16 m!
    impulse_runs: dict[str, tuple[dict[str, Any], Path]] = {}
    for tag, fields in [
        ("m_only", ["m"]),
        ("m_u_eps", ["m", "u", "u_dot", "eps", "sigma"]),
        ("empty", []),
    ]:
        fm.reset()
        si = fm.study(f"t7_audit_p01_{tag}")
        si.engine("fdm"); si.device("cpu", precision="double"); si.mode("strict")
        si.cell(1.0e-8, 1.0e-8, 1.0e-8)
        bi = si.geometry(fm.Box(4.0e-8, 4.0e-8, 4.0e-8), name="film", object_id="film-id")
        bi.Ms = 1.4e5; bi.Aex = 3.7e-12; bi.alpha = 0.01
        bi.m = fm.texture.uniform(0.0, 0.0, 1.0)
        bi.elasticity = fm.Elasticity(symmetry="isotropic", E=200.0e9, nu=0.3, rho=5000.0)
        bi.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=1.0e5, B2=1.0e5, include_rotation=False, anisotropy_reference="clamped"
        )
        bi.mechanical_bc.prescribed_traction(faces=("z+",), t=(0.0, 0.0, 1.0e6))
        si.exchange(); si.disable_demag()
        si.solver(fix_dt=1.0e-13)
        si.stages.add_run(2.0e-13, mechanics="elastodynamics", mechanical_scheme="verlet", mechanical_dt=1.0e-13)
        ir_i = si.to_ir(stage_index=0, include_geometry_assets=False)
        ir_i["study"]["sampling"]["outputs"] = [{"kind": "field", "name": q, "every_seconds": 1.0e-13} for q in fields]
        impulse_runs[tag] = expect_run_ok(f"P0.1 traction impulse ({tag})", ir_i, until=2.0e-13)

    # Verify save-list invariance across m_only, m_u_eps, and empty!
    for key in ("final_total_energy", "final_e_el", "final_e_mel", "final_e_kin_el"):
        v_m = float(impulse_runs["m_only"][0][key])
        v_all = float(impulse_runs["m_u_eps"][0][key])
        v_empty = float(impulse_runs["empty"][0][key])
        assert v_m == v_all == v_empty, f"P0.1 save-list invariance broken for {key}: {v_m}, {v_all}, {v_empty}"

    u_arr = field_array(load_latest_field(impulse_runs["m_u_eps"][1], "u"))
    v_arr = field_array(load_latest_field(impulse_runs["m_u_eps"][1], "u_dot"))
    vz_cm = float(np.mean(v_arr[:, 2]))
    uz_cm = float(np.mean(u_arr[:, 2]))
    print(f"  Audit §3 P0.1 impulse: vz_cm={vz_cm:.6e} m/s (expect 1.0e-3), uz_cm={uz_cm:.6e} m (expect 1.0e-16)")
    assert math.isclose(vz_cm, 1.0e-3, rel_tol=1.0e-2), f"vz_cm={vz_cm} != 1e-3"
    assert math.isclose(uz_cm, 1.0e-16, rel_tol=5.0e-2), f"uz_cm={uz_cm} != 1e-16"

    # 1(f). Multilayer FDM (FdmMultilayerPlanIR) with VolumeWeightedTransfer
    fm.reset()
    sm = fm.study("t7_multilayer_fdm")
    sm.engine("fdm"); sm.device("cpu", precision="double"); sm.mode("strict")
    sm.cell(10.0e-9, 10.0e-9, 10.0e-9)
    l1 = sm.geometry(fm.Box(20.0e-9, 20.0e-9, 20.0e-9).translate((0.0, 0.0, -10.0e-9)), name="layer1", object_id="l1-id")
    l2 = sm.geometry(fm.Box(20.0e-9, 20.0e-9, 20.0e-9).translate((0.0, 0.0, +10.0e-9)), name="layer2", object_id="l2-id")
    for lyr in (l1, l2):
        lyr.Ms = 140.0e3; lyr.Aex = 3.7e-12; lyr.alpha = 0.05
        lyr.m = fm.texture.uniform(1.0, 0.0, 0.0)
        lyr.elasticity = fm.Elasticity(symmetry="cubic", C11=c11, C12=c12, C44=c44, rho=5170.0)
        lyr.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=b1, B2=b2, include_rotation=False, anisotropy_reference="clamped"
        )
    sm.exchange(); sm.disable_demag()
    sm.solver(fix_dt=1.0e-13)
    sm.stages.add_run(2.0e-13, mechanics="elastodynamics", mechanical_scheme="verlet", mechanical_dt=1.0e-13)
    ir_ml = sm.to_ir(stage_index=0, include_geometry_assets=False)
    ir_ml["study"]["sampling"]["outputs"] = [{"kind": "field", "name": "eps", "every_seconds": 1.0e-13}]
    sum_ml, out_ml = expect_run_ok("multilayer FDM CPU elastodynamics", ir_ml, until=2.0e-13)
    eps_ml = field_array(load_latest_field(out_ml, "eps"))
    assert np.all(np.isfinite(eps_ml)) and np.max(np.abs(eps_ml)) > 0.0
    print(f"  Multilayer FDM CPU: steps={sum_ml['total_steps']}, max|eps|={np.max(np.abs(eps_ml)):.3e}")

    print("  Group 1 PASSED.")


# ===========================================================================
# GROUP 2: Homogeneous vs interface theta_c, viscous IMEX-z HEVI (PC2),
#          L-stable viscoelastic BDF2 free surface, PlaneStress2D & ImplicitHht
# ===========================================================================


def test_group_2_theta_c_imex_z_bdf2_plane_stress_hht() -> None:
    print("[Group 2] Interface theta_c, viscous IMEX-z HEVI (PC2), BDF2 free surface, PlaneStress2D & ImplicitHht...")

    # 2(a). Homogeneous C_V=I, C16=0.99 & 1-cell soft layer vs 4-cell periodic A/B/A/B & 1:3 corner
    iface = run_mechanics_probe("interface_theta_and_coercivity")
    assert abs(iface["homogeneous_theta"] - 1.0) < 1.0e-15
    assert iface["homogeneous_energy"] > 0.0
    assert abs(iface["soft_1cell_theta"] - 1.0) < 1.0e-15
    assert math.isclose(iface["abab_theta_a"], 0.150459711962, rel_tol=1.0e-5)
    assert math.isclose(iface["abab_energy_h"], 2.252121215, rel_tol=1.0e-5)
    assert iface["corner_1to3_min_eig"] > 0.04
    print(
        f"  Interface theta_c: hom_theta={iface['homogeneous_theta']:.6f}, "
        f"abab_theta_A={iface['abab_theta_a']:.6f}, E_h={iface['abab_energy_h']:+.6f}, "
        f"corner_1to3_eig={iface['corner_1to3_min_eig']:.6f}"
    )

    # 2(b). Viscous IMEX-z HEVI (PC2): spectral radius <= 1.000000 on viscous_hevi(),
    #       O(dt^2) convergence in resolved viscous regime (D_rem != 0),
    #       stiff O(dt) reduction when dt*nu_KV*s_z^2 >> 1!
    hevi = run_mechanics_probe("viscous_hevi_pc2")
    assert hevi["alpha_kv_z"] >= 5.599999, f"expected adaptive alpha_kv_z=5.6, got {hevi['alpha_kv_z']}"
    assert hevi["spectral_radius_max"] <= 1.0 + 1.0e-12, (
        f"viscous_hevi spectral radius {hevi['spectral_radius_max']} > 1.0!"
    )
    assert 3.7 <= hevi["resolved_error_ratio"] <= 4.3, (
        f"resolved viscous PC2 error ratio must be ~4.0 (O(dt^2)), got {hevi['resolved_error_ratio']}"
    )
    assert 1.7 <= hevi["stiff_error_ratio"] <= 2.4, (
        f"stiff viscous PC2 error ratio must be ~2.0 (O(dt)), got {hevi['stiff_error_ratio']}"
    )
    print(
        f"  Viscous IMEX-z HEVI (PC2): alpha_kv_z={hevi['alpha_kv_z']:.4f}, "
        f"max|xi|={hevi['spectral_radius_max']:.6f}, "
        f"resolved_ratio={hevi['resolved_error_ratio']:.3f} (O(dt^2)), "
        f"stiff_ratio={hevi['stiff_error_ratio']:.3f} (O(dt))"
    )

    # Real end-to-end thin-film YIG/GGG bilayer run with IMEX-z HEVI & ImplicitHht
    for scheme in ("imex_z", "implicit_hht"):
        fm.reset()
        st = fm.study(f"t7_thin_film_{scheme}")
        st.engine("fdm"); st.device("cpu", precision="double"); st.mode("strict")
        st.cell(20.0e-9, 20.0e-9, 2.0e-9)
        yig = st.geometry(fm.Box(40.0e-9, 40.0e-9, 4.0e-9).translate((0.0, 0.0, 2.0e-9)), name="YIG", object_id="yig-id")
        ggg = st.solid(fm.Box(40.0e-9, 40.0e-9, 4.0e-9).translate((0.0, 0.0, -2.0e-9)), name="GGG", object_id="ggg-id")
        yig.Ms = 140.0e3; yig.Aex = 3.7e-12; yig.alpha = 2.0e-4
        yig.m = fm.texture.uniform(0.70710678, 0.70710678, 0.0)
        yig.elasticity = fm.Elasticity(symmetry="cubic", C11=269.0e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
        ggg.elasticity = fm.Elasticity(symmetry="cubic", C11=285.7e9, C12=114.9e9, C44=90.2e9, rho=7080.0)
        yig.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=3.48e5, B2=6.96e5, include_rotation=True, anisotropy_reference="clamped"
        )
        ggg.mechanical_bc.clamped(faces=("z-",))
        st.exchange(); st.disable_demag()
        st.solver(fix_dt=5.0e-13)
        st.stages.add_run(1.5e-12, mechanics="elastodynamics", mechanical_scheme=scheme)
        ir_t = st.to_ir(stage_index=0, include_geometry_assets=False)
        ir_t["study"]["sampling"]["outputs"] = [
            {"kind": "field", "name": "u", "every_seconds": 5.0e-13},
            {"kind": "field", "name": "eps", "every_seconds": 5.0e-13},
        ]
        sum_t, out_t = expect_run_ok(f"YIG/GGG thin-film {scheme}", ir_t, until=1.5e-12)
        u_t = field_array(load_latest_field(out_t, "u"))
        assert np.all(np.isfinite(u_t)) and np.max(np.abs(u_t)) > 0.0
        print(f"  YIG/GGG {scheme}: steps={sum_t['total_steps']}, max|u|={np.max(np.abs(u_t)):.3e} m")

    # 2(c). L-stable viscoelastic BDF2 (with BDF1 startup) free-surface closure
    bdf2 = run_mechanics_probe("viscoelastic_bdf2_free_surface")
    assert bdf2["eta_zero_max_err"] == 0.0, f"eta=0 BDF2 must match static with 0.0 error, got {bdf2['eta_zero_max_err']}"
    assert bdf2["eta_zero_oscillation_amp"] == 0.0
    assert 3.8 <= bdf2["harmonic_strong_order_ratio"] <= 4.2, (
        f"BDF2 harmonic strong damping order ratio must be ~4.0, got {bdf2['harmonic_strong_order_ratio']}"
    )
    assert bdf2["harmonic_strong_rel_err_fine"] < 1.0e-3
    assert 3.8 <= bdf2["harmonic_yig_order_ratio"] <= 4.2
    assert bdf2["harmonic_yig_rel_err_fine"] < 1.0e-5
    assert bdf2["variant_a_triggered_fallback"] is True
    assert bdf2["variant_b_residual_rel"] < 1.0e-13
    print(
        f"  BDF2 free surface: eta0_err={bdf2['eta_zero_max_err']:.1e}, "
        f"strong_ratio={bdf2['harmonic_strong_order_ratio']:.3f} (err={bdf2['harmonic_strong_rel_err_fine']:.3e}), "
        f"yig_ratio={bdf2['harmonic_yig_order_ratio']:.3f}, "
        f"varA->B_fallback={bdf2['variant_a_triggered_fallback']} (res={bdf2['variant_b_residual_rel']:.3e})"
    )

    # 2(d). Exact 3-equation anisotropic PlaneStress2D Schur condensation (audit 07 §5 P1)
    ps2d = run_mechanics_probe("plane_stress_2d_anisotropic")
    assert abs(ps2d["gamma_yz"] - (-0.0006)) < 1.0e-14
    assert abs(ps2d["sigma_zz"]) < 1.0e-9
    assert abs(ps2d["sigma_yz"]) < 1.0e-9
    assert abs(ps2d["sigma_xz"]) < 1.0e-9
    print(
        f"  PlaneStress2D (C14=0.6 GPa): gamma_yz={ps2d['gamma_yz']:.6f} (expect -0.000600), "
        f"max|sigma_oop|={max(abs(ps2d['sigma_zz']), abs(ps2d['sigma_yz']), abs(ps2d['sigma_xz'])):.3e}"
    )

    print("  Group 2 PASSED.")


# ===========================================================================
# GROUP 3: Melcher O(omega^2) Theorem 1.1 adjointness, Verlet shadow-Hamiltonian,
#          DP45+Hermite orders & FSAL, ADE-CFS-PML, IDT/Thomsen/ABL, and FDT
# ===========================================================================


def test_group_3_melcher_verlet_dp45_pml_drives_fdt() -> None:
    print("[Group 3] Melcher Theorem 1.1, Verlet shadow-Hamiltonian, DP45+Hermite, ADE-CFS-PML, Drives & FDT...")

    # 3(a). Theorem 1.1 Melcher O(omega^2) discrete variational adjointness on free cube with 12 corner edges
    adj = run_mechanics_probe("melcher_theorem11_adjoint")
    assert adj["power_identity_rel_err"] < 1.0e-13, (
        f"Theorem 1.1 power identity rel error {adj['power_identity_rel_err']:.3e} >= 1e-13"
    )
    assert adj["fd_h_mel_rel_err"] < 1.0e-9
    assert adj["fd_force_rel_err"] < 1.0e-9
    assert adj["stiffness_symmetry_rel_err"] < 1.0e-14
    print(
        f"  Melcher O(omega^2) Theorem 1.1 (free cube, 12 corners): "
        f"power_err={adj['power_identity_rel_err']:.3e}, K_sym={adj['stiffness_symmetry_rel_err']:.3e}, "
        f"fd_H={adj['fd_h_mel_rel_err']:.3e}, fd_f={adj['fd_force_rel_err']:.3e}"
    )

    # 3(b). Symplectic Velocity-Verlet shadow-Hamiltonian oscillation O(dt^2), zero secular drift
    verlet = run_mechanics_probe("verlet_shadow_hamiltonian")
    assert 3.7 <= verlet["oscillation_dt2_ratio"] <= 4.3, (
        f"Verlet energy oscillation ratio must scale as O(dt^2) (~4.0), got {verlet['oscillation_dt2_ratio']}"
    )
    assert verlet["secular_drift_rel"] < 1.0e-10, (
        f"Verlet secular drift must be negligible, got {verlet['secular_drift_rel']}"
    )
    print(
        f"  Verlet shadow-Hamiltonian: osc_ratio={verlet['oscillation_dt2_ratio']:.3f} (O(dt^2)), "
        f"secular_drift={verlet['secular_drift_rel']:.3e}"
    )

    # 3(c). DP45 + Hermite multirate orders: 2.0 (fixed ratio), 3.0 (subcycled), 5.0 (frozen strain) + FSAL
    dp45 = run_mechanics_probe("dp45_hermite_orders")
    assert 1.8 <= dp45["order_fixed_ratio"] <= 2.25, f"expected order ~2.0, got {dp45['order_fixed_ratio']}"
    assert 2.75 <= dp45["order_subcycled"] <= 3.3, f"expected order ~3.0, got {dp45['order_subcycled']}"
    assert 4.7 <= dp45["order_frozen_strain"] <= 5.4, f"expected order ~5.0, got {dp45['order_frozen_strain']}"
    assert dp45["fsal_reused_steps"] > 0 and dp45["hermite_eta_u_positive"] is True
    print(
        f"  DP45 + Hermite orders: fixed_ratio={dp45['order_fixed_ratio']:.3f} (expect 2.0), "
        f"subcycled={dp45['order_subcycled']:.3f} (expect 3.0), "
        f"frozen={dp45['order_frozen_strain']:.3f} (expect 5.0), "
        f"fsal_reused_steps={dp45['fsal_reused_steps']}"
    )

    # 3(d). Displacement-form ADE-CFS-PML reflection R < 1e-3 + local transfer function check
    pml = run_mechanics_probe("ade_cfs_pml_reflection")
    assert pml["transfer_func_err"] < 1.0e-14
    assert pml["reflection_coeff"] < 1.0e-3, (
        f"ADE-CFS-PML reflection R={pml['reflection_coeff']:.3e} >= 1e-3"
    )
    print(
        f"  ADE-CFS-PML: transfer_err={pml['transfer_func_err']:.3e}, "
        f"reflection R={pml['reflection_coeff']:.3e} (< 1e-3)"
    )

    # 3(e). Acoustic drives (IDT, Thomsen bipolar pulse) & per-object SpongeAbl
    drives = run_mechanics_probe("acoustic_drives_and_abl")
    assert drives["idt_peak_u_m"] > 0.0
    assert drives["thomsen_bipolar_min"] < 0.0 < drives["thomsen_bipolar_max"]
    assert drives["abl_energy_damped_ratio"] < 0.5
    print(
        f"  Drives & ABL: idt_peak_u={drives['idt_peak_u_m']:.3e} m, "
        f"thomsen=[{drives['thomsen_bipolar_min']:.3e}, {drives['thomsen_bipolar_max']:.3e}], "
        f"abl_ratio={drives['abl_energy_damped_ratio']:.4f}"
    )

    # 3(f). FDT Langevin thermal bath equipartition: <E_tot,n> = k_B T per harmonic mode omega_n > 0
    fdt = run_mechanics_probe("fdt_langevin_equipartition")
    assert fdt["nonzero_mode_count"] >= 6
    assert abs(fdt["mean_ekin_over_half_kbt"] - 1.0) < 0.12, (
        f"FDT <E_kin>/(0.5 kBT) = {fdt['mean_ekin_over_half_kbt']:.4f}"
    )
    assert abs(fdt["mean_epot_over_half_kbt"] - 1.0) < 0.12, (
        f"FDT <E_pot>/(0.5 kBT) = {fdt['mean_epot_over_half_kbt']:.4f}"
    )
    assert abs(fdt["mean_etot_over_kbt"] - 1.0) < 0.10, (
        f"FDT <E_tot>/(kBT) = {fdt['mean_etot_over_kbt']:.4f}"
    )
    print(
        f"  FDT Langevin ({fdt['nonzero_mode_count']} modes): "
        f"<E_kin>/(0.5 kBT)={fdt['mean_ekin_over_half_kbt']:.4f}, "
        f"<E_pot>/(0.5 kBT)={fdt['mean_epot_over_half_kbt']:.4f}, "
        f"<E_tot>/(kBT)={fdt['mean_etot_over_kbt']:.4f}"
    )

    print("  Group 3 PASSED.")


def main() -> int:
    test_group_1_free_cube_rbm_hydrostatic_impulse_multilayer()
    test_group_2_theta_c_imex_z_bdf2_plane_stress_hht()
    test_group_3_melcher_verlet_dp45_pml_drives_fdt()
    print("ALL TASK 7 FDM CPU REFERENCE ENGINE TESTS PASSED.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
