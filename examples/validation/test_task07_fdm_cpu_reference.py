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

# These checks read the per-sample field files.
os.environ.setdefault("FULLMAG_ARTIFACT_FIELD_STORAGE", "json")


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
    if field_dir.is_dir():
        files = sorted(field_dir.glob("step_*.json"))
        if not files:
            raise AssertionError(f"No step_*.json files found in {field_dir}")
        return json.loads(files[-1].read_text(encoding="utf-8"))
    zarr_dir = out_dir / "fields" / f"{name}.zarr"
    if zarr_dir.is_dir():
        import csv

        zarr_meta = json.loads((zarr_dir / ".zarray").read_text(encoding="utf-8"))
        zattrs = json.loads((zarr_dir / ".zattrs").read_text(encoding="utf-8"))
        with (zarr_dir / "samples.csv").open(encoding="utf-8") as fp:
            rows = list(csv.DictReader(fp))
        if not rows:
            raise AssertionError(f"No samples recorded in {zarr_dir / 'samples.csv'}")
        last = rows[-1]
        dtype = np.dtype(last.get("dtype") or zarr_meta["dtype"])
        raw = np.frombuffer((zarr_dir / last["chunk_key"]).read_bytes(), dtype=dtype)
        cc = int(zattrs.get("component_count", 1))
        n_cells = int(last["cell_count"])
        if cc > 1 and zattrs.get("storage_layout") == "soa_component_major":
            values = raw.reshape(cc, n_cells).T.reshape(-1).tolist()
        else:
            values = raw.reshape(-1).tolist()
        return {
            "observable": zattrs.get("observable", name),
            "step": int(last["step"]),
            "time": float(last["time"]),
            "component_count": cc,
            "component_order": zattrs.get("component_order", "scalar" if cc == 1 else ["x", "y", "z"]),
            "location": zattrs.get("location", "sample"),
            "scope": zattrs.get("scope", "full"),
            "values": values,
        }
    raise AssertionError(f"Expected field directory {field_dir} or {zarr_dir} to exist")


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

    # 1(f). Multilayer FDM (FdmMultilayerPlanIR) with VolumeWeightedTransfer,
    #       exact partial-fill/overlapping adjointness probe, & fail-closed checks
    ml_adj = run_mechanics_probe("multilayer_partial_fill_adjoint")
    assert ml_adj["native_density_relative_error"] < 2e-14
    assert ml_adj["energy_partition_relative_error"] < 2e-14
    assert ml_adj["fd_force_rel_err"] < 1.0e-10, (
        f"multilayer partial-fill force FD error too large: {ml_adj['fd_force_rel_err']:.3e}"
    )
    assert ml_adj["fd_h_mel_rel_err"] < 1.0e-10, (
        f"multilayer partial-fill H_mel FD error too large: {ml_adj['fd_h_mel_rel_err']:.3e}"
    )
    print(
        f"  Multilayer partial-fill adjoint: fd_f={ml_adj['fd_force_rel_err']:.3e}, "
        f"fd_H_mel={ml_adj['fd_h_mel_rel_err']:.3e}"
    )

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

    # Multilayer fail-closed checks: ABM3 and PG-BB must NOT silently bypass mechanics!
    ir_ml_abm3 = json.loads(json.dumps(ir_ml))
    ir_ml_abm3["study"]["dynamics"]["integrator"] = "abm3"
    rc_ml_abm3, _, _, out_ml_abm3 = run_problem_direct(ir_ml_abm3, until=2.0e-13)
    assert rc_ml_abm3 != 0, f"multilayer Abm3 with bidirectional mechanics must fail closed, got rc=0:\n{out_ml_abm3}"

    fm.reset()
    sm_bb = fm.study("t7_multilayer_bb_fail_closed")
    sm_bb.engine("fdm"); sm_bb.device("cpu", precision="double"); sm_bb.mode("strict")
    sm_bb.cell(10.0e-9, 10.0e-9, 10.0e-9)
    lb1 = sm_bb.geometry(fm.Box(20.0e-9, 20.0e-9, 20.0e-9).translate((0.0, 0.0, -10.0e-9)), name="layer1", object_id="lb1-id")
    lb2 = sm_bb.geometry(fm.Box(20.0e-9, 20.0e-9, 20.0e-9).translate((0.0, 0.0, +10.0e-9)), name="layer2", object_id="lb2-id")
    for lyr in (lb1, lb2):
        lyr.Ms = 140.0e3; lyr.Aex = 3.7e-12; lyr.alpha = 0.05
        lyr.m = fm.texture.uniform(1.0, 0.0, 0.0)
        lyr.elasticity = fm.Elasticity(symmetry="cubic", C11=c11, C12=c12, C44=c44, rho=5170.0)
        lyr.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=b1, B2=b2, include_rotation=False, anisotropy_reference="clamped"
        )
    sm_bb.exchange(); sm_bb.disable_demag()
    sm_bb.stages.add_relax(algorithm="projected_gradient_bb", mechanics="quasistatic", elastic_rtol=1.0e-12)
    ir_ml_bb = sm_bb.to_ir(stage_index=0, include_geometry_assets=False)
    rc_ml_bb, _, _, out_ml_bb = run_problem_direct(ir_ml_bb, until=1.0e-12)
    assert rc_ml_bb != 0, f"multilayer PG-BB with bidirectional mechanics must fail closed, got rc=0:\n{out_ml_bb}"
    print("  Multilayer fail-closed guards (Abm3 & PG-BB): OK")

    # 1(g). Exact observable snapshot materialization (Finding 4):
    #       H_ani, eden_total, eden_el, eden_mel must have exact shapes & physical values!
    fm.reset()
    so = fm.study("t7_observable_materialization")
    so.engine("fdm"); so.device("cpu", precision="double"); so.mode("strict")
    so.cell(10.0e-9, 10.0e-9, 10.0e-9)
    co = so.geometry(fm.Box(20.0e-9, 20.0e-9, 20.0e-9), name="obs_cube", object_id="obs-id")
    co.Ms = 140.0e3; co.Aex = 3.7e-12; co.alpha = 0.05
    co.Ku1 = 2.0e5; co.anisU = (0.0, 0.0, 1.0)
    m_tilt = np.array([0.6, 0.0, 0.8])
    co.m = fm.texture.uniform(float(m_tilt[0]), float(m_tilt[1]), float(m_tilt[2]))
    co.elasticity = fm.Elasticity(symmetry="cubic", C11=c11, C12=c12, C44=c44, rho=5170.0)
    co.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=b1, B2=b2, include_rotation=False, anisotropy_reference="clamped"
    )
    so.exchange(); so.disable_demag()
    so.solver(fix_dt=1.0e-13)
    so.stages.add_run(1.0e-13, mechanics="quasistatic", elastic_rtol=1.0e-12)
    ir_obs = so.to_ir(stage_index=0, include_geometry_assets=False)
    ir_obs["study"]["sampling"]["outputs"] = [
        {"kind": "field", "name": "m", "every_seconds": 1.0e-13},
        {"kind": "field", "name": "H_ani", "every_seconds": 1.0e-13},
        {"kind": "field", "name": "eden_ani", "every_seconds": 1.0e-13},
        {"kind": "field", "name": "eden_el", "every_seconds": 1.0e-13},
        {"kind": "field", "name": "eden_mel", "every_seconds": 1.0e-13},
        {"kind": "field", "name": "eden_total", "every_seconds": 1.0e-13},
    ]
    sum_obs, out_obs = expect_run_ok("observable materialization", ir_obs, until=1.0e-13)
    m_snap = field_array(load_latest_field(out_obs, "m"))
    h_ani_snap = load_latest_field(out_obs, "H_ani")
    h_ani = field_array(h_ani_snap)
    eden_total_snap = load_latest_field(out_obs, "eden_total")
    eden_total = field_array(eden_total_snap)
    eden_el_snap = load_latest_field(out_obs, "eden_el")
    eden_el = field_array(eden_el_snap)
    eden_mel_snap = load_latest_field(out_obs, "eden_mel")
    eden_mel = field_array(eden_mel_snap)
    assert h_ani_snap["component_count"] == 3 and h_ani.shape == (8, 3)
    assert eden_total_snap["component_count"] == 1 and eden_total.shape == (8,)
    assert eden_el_snap["component_count"] == 1 and eden_el.shape == (8,)
    assert eden_mel_snap["component_count"] == 1 and eden_mel.shape == (8,)
    mu0 = 4.0 * math.pi * 1.0e-7
    h_ani_expected = np.zeros_like(m_snap)
    h_ani_expected[:, 2] = (2.0 * 2.0e5 / (mu0 * 140.0e3)) * m_snap[:, 2]
    h_ani_rel_err = float(np.max(np.abs(h_ani - h_ani_expected)) / np.max(np.abs(h_ani_expected)))
    assert h_ani_rel_err < 1.0e-10, f"H_ani snapshot mismatch: rel_err={h_ani_rel_err:.3e}"
    vc_obs = (10.0e-9) ** 3
    e_el_from_eden = float(np.sum(eden_el) * vc_obs)
    e_mel_from_eden = float(np.sum(eden_mel) * vc_obs)
    e_tot_from_eden = float(np.sum(eden_total) * vc_obs)
    assert math.isclose(e_el_from_eden, float(sum_obs["final_e_el"]), rel_tol=1.0e-10)
    assert math.isclose(e_mel_from_eden, float(sum_obs["final_e_mel"]), rel_tol=1.0e-10)
    # Note: eden_total on magnetic cells equals E_mag + E_mel (E_el lives on mech_grid).
    e_tot_mag_plus_mel = float(sum_obs["final_total_energy"]) - float(sum_obs["final_e_el"])
    assert math.isclose(e_tot_from_eden, e_tot_mag_plus_mel, rel_tol=1.0e-9), (
        f"eden_total integral {e_tot_from_eden:.6e} != E_mag+E_mel {e_tot_mag_plus_mel:.6e}"
    )
    print(f"  Observable materialization: H_ani rel_err={h_ani_rel_err:.3e}, eden_total/el/mel shapes & integrals OK")

    # 1(h). anisotropy_reference="stress_free" vs "clamped" + explicit Kc1_eff = Kc1 + delta_Kc1 (Finding 10)
    delta_kc1 = (b2 * b2) / (2.0 * c44) - (b1 * b1) / (c11 - c12)
    kc1_base = -1.0e4
    ref_results: dict[str, tuple[dict[str, Any], np.ndarray]] = {}
    for tag, ref_mode, kc1_val in [
        ("stress_free", "stress_free", kc1_base),
        ("clamped_shifted", "clamped", kc1_base + delta_kc1),
    ]:
        fm.reset()
        sr = fm.study(f"t7_aniso_ref_{tag}")
        sr.engine("fdm"); sr.device("cpu", precision="double"); sr.mode("strict")
        sr.cell(10.0e-9, 10.0e-9, 10.0e-9)
        cr = sr.geometry(fm.Box(20.0e-9, 20.0e-9, 20.0e-9), name="cube", object_id="cube-id")
        cr.Ms = 140.0e3; cr.Aex = 3.7e-12; cr.alpha = 0.05
        cr.Kc1 = kc1_val
        cr.anisC1 = (1.0, 0.0, 0.0)
        cr.anisC2 = (0.0, 1.0, 0.0)
        m_t = np.array([0.6, 0.5, math.sqrt(1.0 - 0.36 - 0.25)])
        cr.m = fm.texture.uniform(float(m_t[0]), float(m_t[1]), float(m_t[2]))
        cr.elasticity = fm.Elasticity(symmetry="cubic", C11=c11, C12=c12, C44=c44, rho=5170.0)
        cr.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=b1, B2=b2, include_rotation=False, anisotropy_reference=ref_mode
        )
        sr.exchange(); sr.disable_demag()
        sr.solver(fix_dt=1.0e-13)
        sr.stages.add_run(2.0e-13, mechanics="quasistatic", elastic_rtol=1.0e-12)
        ir_r = sr.to_ir(stage_index=0, include_geometry_assets=False)
        ir_r["study"]["sampling"]["outputs"] = [{"kind": "field", "name": "m", "every_seconds": 1.0e-13}]
        s_r, o_r = expect_run_ok(f"anisotropy_reference {tag}", ir_r, until=2.0e-13)
        ref_results[tag] = (s_r, field_array(load_latest_field(o_r, "m")))
    e_sf = float(ref_results["stress_free"][0]["final_total_energy"])
    e_cl = float(ref_results["clamped_shifted"][0]["final_total_energy"])
    m_diff = float(np.max(np.abs(ref_results["stress_free"][1] - ref_results["clamped_shifted"][1])))
    assert math.isclose(e_sf, e_cl, rel_tol=1.0e-12), f"stress_free E={e_sf} != clamped+deltaKc1 E={e_cl}"
    assert m_diff < 1.0e-12, f"stress_free vs clamped+deltaKc1 m_diff={m_diff:.3e}"
    print(f"  anisotropy_reference='stress_free' equivalence (delta_Kc1={delta_kc1:.3f} J/m^3): dE={abs(e_sf - e_cl):.3e}, dm={m_diff:.3e}")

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
    assert hevi["engine_stiff_stable"] is True, (
        f"real ImexZHevi anisotropic KV engine unstable: ratio={hevi['engine_stiff_energy_ratio']}"
    )
    assert hevi["engine_stiff_cfl_ratio"] > 5.0, (
        f"real ImexZHevi stiff probe did not exceed vertical explicit CFL (>5x): {hevi['engine_stiff_cfl_ratio']}"
    )
    assert hevi["engine_bdf2_steps"] == 40, (
        f"real ImexZHevi must take exactly 40 stiff steps (zero subcycling), got {hevi['engine_bdf2_steps']}"
    )
    assert 1.7 <= hevi["engine_resolved_order"] <= 2.35, (
        f"real ImexZHevi resolved viscous order must be ~2.0, got {hevi['engine_resolved_order']}"
    )
    print(
        f"  Viscous IMEX-z HEVI (PC2): alpha_kv_z={hevi['alpha_kv_z']:.4f}, "
        f"max|xi|={hevi['spectral_radius_max']:.6f}, "
        f"resolved_ratio={hevi['resolved_error_ratio']:.3f} (O(dt^2)), "
        f"stiff_ratio={hevi['stiff_error_ratio']:.3f} (O(dt)), "
        f"engine_order={hevi['engine_resolved_order']:.3f}, "
        f"stiff_cfl={hevi['engine_stiff_cfl_ratio']:.1f}x, bdf2_steps={hevi['engine_bdf2_steps']}"
    )

    # Real end-to-end thin-film YIG/GGG bilayer run with IMEX-z HEVI & ImplicitHht
    # plus Finding 10 verification of distinct mech_grid layout metadata vs magnetic grid!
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
            {"kind": "field", "name": "m", "every_seconds": 5.0e-13},
            {"kind": "field", "name": "u", "every_seconds": 5.0e-13},
            {"kind": "field", "name": "eps", "every_seconds": 5.0e-13},
        ]
        sum_t, out_t = expect_run_ok(f"YIG/GGG thin-film {scheme}", ir_t, until=1.5e-12)
        u_snap = load_latest_field(out_t, "u")
        m_snap_t = load_latest_field(out_t, "m")
        u_t = field_array(u_snap)
        assert np.all(np.isfinite(u_t)) and np.max(np.abs(u_t)) > 0.0
        assert u_snap["layout"]["backend"] == "fdm_mech_grid", f"expected fdm_mech_grid layout, got {u_snap['layout']}"
        assert u_snap["layout"]["grid_cells"] == [2, 2, 4], f"expected mech_grid [2,2,4], got {u_snap['layout']}"
        assert u_snap["layout"]["total_cell_count"] == 16
        assert u_t.shape == (16, 3)
        assert m_snap_t["layout"]["grid_cells"] == [2, 2, 2], f"expected mag grid [2,2,2], got {m_snap_t['layout']}"
        print(
            f"  YIG/GGG {scheme}: steps={sum_t['total_steps']}, max|u|={np.max(np.abs(u_t)):.3e} m, "
            f"mech_grid={u_snap['layout']['grid_cells']} vs mag_grid={m_snap_t['layout']['grid_cells']}"
        )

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

    # 2(d). Exact 3-equation anisotropic PlaneStress2D Schur condensation (audit 07 §5 P1 + Finding 7)
    ps2d = run_mechanics_probe("plane_stress_2d_anisotropic")
    assert abs(ps2d["gamma_yz"] - (-0.0006)) < 1.0e-14
    assert abs(ps2d["sigma_zz"]) < 1.0e-9
    assert abs(ps2d["sigma_yz"]) < 1.0e-9
    assert abs(ps2d["sigma_xz"]) < 1.0e-9
    assert ps2d["ps2d_variational_grad_rel_err"] < 1.0e-10, (
        f"PlaneStress2D variational H_mel gradient error too large: {ps2d['ps2d_variational_grad_rel_err']:.3e}"
    )
    assert 0.0 < ps2d["ps2d_viscous_energy_ratio"] < 0.99, (
        f"PlaneStress2D condensed Kelvin–Voigt damping ratio out of range: {ps2d['ps2d_viscous_energy_ratio']}"
    )
    print(
        f"  PlaneStress2D (C14=0.6 GPa): gamma_yz={ps2d['gamma_yz']:.6f} (expect -0.000600), "
        f"var_grad_err={ps2d['ps2d_variational_grad_rel_err']:.3e}, "
        f"visc_ratio={ps2d['ps2d_viscous_energy_ratio']:.4f}"
    )

    # 2(e). Real 4-subgrid Lisitsa–Vishnevskiy Lebedev4Grid on heterogeneous triclinic interface (Finding 2)
    leb = run_mechanics_probe("lebedev4_triclinic_interface")
    assert leb["lebedev_active"] is True
    assert leb["theta_all_one"] is True
    assert leb["elastic_energy_initial"] > 0.0
    assert leb["force_fd_rel_err"] < 1.0e-10, f"Lebedev4 force FD error: {leb['force_fd_rel_err']:.3e}"
    assert leb["verlet_max_energy_drift"] < 1.0e-3, f"Lebedev4 Verlet energy drift: {leb['verlet_max_energy_drift']:.3e}"
    assert leb["quasistatic_rel_residual"] < 1.0e-11, f"Lebedev4 quasistatic residual: {leb['quasistatic_rel_residual']:.3e}"
    assert leb["unsupported_features_failed_closed"] is True, (
        "Lebedev4Grid must fail closed on PrescribedTraction, thermal bath, LysmerKuhlemeyer, and unknown object_id!"
    )
    assert leb["all_exterior_roller_interface_free"] is True, (
        "Lebedev4Grid all_exterior RollerSymmetry must NOT pin internal bonded interface nodes!"
    )
    assert leb["all_exterior_roller_step_corners_ok"] is True, (
        "Lebedev4Grid all_exterior RollerSymmetry must constrain both s=3 face and s=0 corner on stepped shoulders!"
    )
    print(
        f"  Lebedev4Grid triclinic interface: E0={leb['elastic_energy_initial']:.3e} J, "
        f"fd_err={leb['force_fd_rel_err']:.3e}, drift={leb['verlet_max_energy_drift']:.3e}, "
        f"qs_res={leb['quasistatic_rel_residual']:.3e}, fail_closed={leb['unsupported_features_failed_closed']}"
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

    # 3(c). Production DP45 + Hermite multirate orders: 2.0, 3.0, 5.0 + FSAL + adaptive rollback (Finding 3)
    dp45 = run_mechanics_probe("dp45_hermite_orders")
    assert 1.8 <= dp45["order_fixed_ratio"] <= 2.25, f"expected order ~2.0, got {dp45['order_fixed_ratio']}"
    assert 2.75 <= dp45["order_subcycled"] <= 3.3, f"expected order ~3.0, got {dp45['order_subcycled']}"
    assert 4.7 <= dp45["order_frozen_strain"] <= 5.4, f"expected order ~5.0, got {dp45['order_frozen_strain']}"
    assert dp45["fsal_reused_steps"] > 0 and dp45["hermite_eta_u_positive"] is True
    assert dp45["adaptive_rollback_verified"] is True, "adaptive DP45+Hermite transactional rollback failed!"
    assert 4.6 <= dp45["quasistatic_dp45_order"] <= 5.5, (
        f"Quasistatic DP45 order must preserve ~5.0 (exact stage equilibrium), got {dp45['quasistatic_dp45_order']}"
    )
    assert dp45["quasistatic_final_residual"] < 1.0e-12, (
        f"Quasistatic DP45 committed m_next equilibrium residual too high: {dp45['quasistatic_final_residual']:.3e}"
    )
    assert dp45["quasistatic_fsal_err"] < 1.0e-13, (
        f"Quasistatic DP45 FSAL k7 mismatch at committed (m_next, u*(m_next)): {dp45['quasistatic_fsal_err']:.3e}"
    )
    print(
        f"  DP45 + Hermite orders (production): fixed_ratio={dp45['order_fixed_ratio']:.3f} (expect 2.0), "
        f"subcycled={dp45['order_subcycled']:.3f} (expect 3.0), "
        f"frozen={dp45['order_frozen_strain']:.3f} (expect 5.0), "
        f"qs_order={dp45['quasistatic_dp45_order']:.3f} (res={dp45['quasistatic_final_residual']:.2e}, fsal={dp45['quasistatic_fsal_err']:.2e}), "
        f"fsal_reused={dp45['fsal_reused_steps']}, rollback={dp45['adaptive_rollback_verified']}"
    )

    # 3(c2). E2E production adaptive Rk45, adaptive Rk23, Riemannian NonlinearCg, and fail-closed Abm3!
    c11, c12, c44 = 269.0e9, 107.7e9, 76.4e9
    lam100, lam111 = 20.0e-6, 15.0e-6
    b1_c = -1.5 * lam100 * (c11 - c12)
    b2_c = -3.0 * lam111 * c44
    for integ in ("rk45", "rk23"):
        fm.reset()
        sa = fm.study(f"t7_adaptive_{integ}")
        sa.engine("fdm"); sa.device("cpu", precision="double"); sa.mode("strict")
        sa.cell(10.0e-9, 10.0e-9, 10.0e-9)
        ca = sa.geometry(fm.Box(20.0e-9, 20.0e-9, 20.0e-9), name="cube", object_id="cube-id")
        ca.Ms = 140.0e3; ca.Aex = 3.7e-12; ca.alpha = 0.05
        ca.m = fm.texture.uniform(0.6, 0.5, math.sqrt(1.0 - 0.36 - 0.25))
        ca.elasticity = fm.Elasticity(symmetry="cubic", C11=c11, C12=c12, C44=c44, rho=5170.0)
        ca.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=b1_c, B2=b2_c, include_rotation=False, anisotropy_reference="clamped"
        )
        ca.mechanical_bc.clamped(faces=("z-",))
        sa.exchange(); sa.disable_demag()
        sa.solver(integrator=integ, dt_min=1.0e-15, dt_max=5.0e-13, max_err=1.0e-6)
        sa.stages.add_run(1.0e-12, mechanics="elastodynamics", mechanical_scheme="verlet", mechanical_dt=1.0e-13)
        ir_a = sa.to_ir(stage_index=0, include_geometry_assets=False)
        sum_a, _ = expect_run_ok(f"E2E adaptive {integ}", ir_a, until=1.0e-12)
        assert int(sum_a["total_steps"]) >= 1 and math.isfinite(float(sum_a["final_e_el"]))
        print(f"  E2E adaptive {integ}: steps={sum_a['total_steps']}, E_el={sum_a['final_e_el']:.3e} J")

    # E2E NonlinearCg relaxation on free cube along [100] -> exact <eps_xx> == +20e-6
    fm.reset()
    sncg = fm.study("t7_nonlinear_cg_relax")
    sncg.engine("fdm"); sncg.device("cpu", precision="double"); sncg.mode("strict")
    sncg.cell(10.0e-9, 10.0e-9, 10.0e-9)
    cncg = sncg.geometry(fm.Box(30.0e-9, 30.0e-9, 30.0e-9), name="cube", object_id="cube-id")
    cncg.Ms = 140.0e3; cncg.Aex = 3.7e-12; cncg.alpha = 0.05
    cncg.m = fm.texture.uniform(1.0, 0.0, 0.0)
    cncg.elasticity = fm.Elasticity(symmetry="cubic", C11=c11, C12=c12, C44=c44, rho=5170.0)
    cncg.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=b1_c, B2=b2_c, include_rotation=False, anisotropy_reference="clamped"
    )
    sncg.exchange(); sncg.disable_demag()
    sncg.stages.add_relax(algorithm="nonlinear_cg", mechanics="quasistatic", elastic_rtol=1.0e-12)
    ir_ncg = sncg.to_ir(stage_index=0, include_geometry_assets=False)
    ir_ncg["study"]["sampling"]["outputs"] = [{"kind": "field", "name": "eps", "every_seconds": 1.0e-12}]
    _, out_ncg = expect_run_ok("E2E NonlinearCg quasistatic relax", ir_ncg, until=1.0e-11)
    eps_ncg = field_array(load_latest_field(out_ncg, "eps"))
    assert abs(float(np.mean(eps_ncg[:, 0])) - 20.0e-6) < 1.0e-12
    print(f"  E2E NonlinearCg quasistatic relax: <eps_xx>={np.mean(eps_ncg[:, 0]):.9e} (expect 20.0e-6)")

    # E2E Abm3 must fail closed (NEVER silently run Heun!)
    fm.reset()
    sabm = fm.study("t7_abm3_fail_closed")
    sabm.engine("fdm"); sabm.device("cpu", precision="double"); sabm.mode("strict")
    sabm.cell(10.0e-9, 10.0e-9, 10.0e-9)
    cabm = sabm.geometry(fm.Box(20.0e-9, 20.0e-9, 20.0e-9), name="cube", object_id="cube-id")
    cabm.Ms = 140.0e3; cabm.Aex = 3.7e-12; cabm.alpha = 0.05
    cabm.m = fm.texture.uniform(1.0, 0.0, 0.0)
    cabm.elasticity = fm.Elasticity(symmetry="cubic", C11=c11, C12=c12, C44=c44, rho=5170.0)
    cabm.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=b1_c, B2=b2_c, include_rotation=False, anisotropy_reference="clamped"
    )
    sabm.exchange(); sabm.disable_demag()
    sabm.solver(fix_dt=1.0e-13)
    sabm.stages.add_run(2.0e-13, mechanics="elastodynamics", mechanical_scheme="verlet", mechanical_dt=1.0e-13)
    ir_abm = sabm.to_ir(stage_index=0, include_geometry_assets=False)
    ir_abm["study"]["dynamics"]["integrator"] = "abm3"
    rc_abm, _, _, out_abm = run_problem_direct(ir_abm, until=2.0e-13)
    assert rc_abm != 0, f"single-grid Abm3 with bidirectional mechanics must fail closed, got rc=0:\n{out_abm}"
    print("  E2E Abm3 fail-closed guard: OK")

    # 3(d). Displacement-form ADE-CFS-PML reflection R < 1e-3 + local transfer function + periodic/invalid guards
    pml = run_mechanics_probe("ade_cfs_pml_reflection")
    assert pml["transfer_func_err"] < 1.0e-14
    assert pml["reflection_coeff"] < 1.0e-3, (
        f"ADE-CFS-PML reflection R={pml['reflection_coeff']:.3e} >= 1e-3"
    )
    assert pml["periodic_x_skipped"] is True, (
        "ADE-CFS-PML 'all' on x-periodic grid must skip x-axis while activating y/z!"
    )
    assert pml["invalid_face_failed_closed"] is True, (
        "ADE-CFS-PML must fail closed on unrecognized face tokens!"
    )
    print(
        f"  ADE-CFS-PML: transfer_err={pml['transfer_func_err']:.3e}, "
        f"reflection R={pml['reflection_coeff']:.3e} (< 1e-3), "
        f"periodic_x_skipped={pml['periodic_x_skipped']}, invalid_fail_closed={pml['invalid_face_failed_closed']}"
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

    # 3(e2). Lysmer–Kuhlemeyer shear impedance, IDT cos() phase at t=0, & Tabulated envelope (Finding 9)
    lk_tab = run_mechanics_probe("lysmer_kuhlemeyer_and_tabulated_envelope")
    assert lk_tab["lk_shear_energy_ratio"] < 0.25, (
        f"Lysmer–Kuhlemeyer shear reflection too large: ratio={lk_tab['lk_shear_energy_ratio']:.4f}"
    )
    assert lk_tab["idt_t0_cos_nonzero"] is True, "IDT drive must use cos(2*pi*f*t + phi) (nonzero at t=0, phi=0)"
    assert lk_tab["tabulated_interp_err"] < 1.0e-14, (
        f"Tabulated envelope interpolation error: {lk_tab['tabulated_interp_err']:.3e}"
    )
    assert lk_tab["missing_artifact_failed_closed"] is True, (
        "Missing Tabulated envelope artifact must fail closed!"
    )
    assert lk_tab["extrapolation_error_failed_closed"] is True, (
        "TimeEnvelopeExtrapolationIR::Error out-of-range evaluation must fail closed!"
    )
    print(
        f"  LK shear & Tabulated: lk_ratio={lk_tab['lk_shear_energy_ratio']:.4f}, "
        f"idt_cos_t0={lk_tab['idt_t0_cos_nonzero']}, tab_err={lk_tab['tabulated_interp_err']:.3e}, "
        f"missing_fail_closed={lk_tab['missing_artifact_failed_closed']}, "
        f"extrap_err_fail_closed={lk_tab['extrapolation_error_failed_closed']}"
    )

    # 3(f). FDT Langevin thermal bath equipartition: Verlet + ImexZHevi + ImplicitHht (Finding 8)
    pml_faces = run_mechanics_probe("scoped_opposite_pml_profiles")
    assert pml_faces["left"] > 0.0 and pml_faces["other"] == 0.0
    assert abs(pml_faces["right"] / pml_faces["left"] - 1.6875) < 1e-14
    assert abs(pml_faces["alpha_left"] - 2.0 * math.pi) < 1e-14
    assert abs(pml_faces["alpha_right"] - 1.5 * math.pi) < 1e-14

    energies = run_mechanics_probe("staggered_energy_partition")
    for kind, density in (("elastic", 0.008), ("kinetic", 1.0)):
        values = energies[f"{kind}_density"]
        assert len(values) == 8 and all(abs(v - density) < 1e-14 for v in values)
        assert abs(sum(values) - energies[kind]) < 1e-14

    local = run_mechanics_probe("material_local_rayleigh_bath")
    assert local["total_per_s"] == [2.0, 6.5, 8.0]
    assert local["bath_per_s"] == [2.0, 0.5, 0.0]
    hot, interface, cold = local["impulse_m_s"]
    assert hot != 0.0 and cold == 0.0
    assert abs(interface / hot - 0.25) < 1e-14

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
    assert 0.70 <= fdt["imex_ekin_over_half_kbt"] <= 1.30, (
        f"FDT ImexZHevi <E_kin>/(0.5 kBT) = {fdt['imex_ekin_over_half_kbt']:.4f}"
    )
    assert 0.70 <= fdt["hht_ekin_over_half_kbt"] <= 1.30, (
        f"FDT ImplicitHht <E_kin>/(0.5 kBT) = {fdt['hht_ekin_over_half_kbt']:.4f}"
    )
    print(
        f"  FDT Langevin ({fdt['nonzero_mode_count']} modes): "
        f"Verlet E_tot/kBT={fdt['mean_etot_over_kbt']:.4f}, "
        f"ImexZ E_kin/(0.5kBT)={fdt['imex_ekin_over_half_kbt']:.4f}, "
        f"HHT E_kin/(0.5kBT)={fdt['hht_ekin_over_half_kbt']:.4f}"
    )

    # 3(g). FDM CPU runtime mechanical BC surface parser & extremal-plane parity
    #       (all, multi-face x-,x+, underscore aliases z_min/z_max, and monolithic stepped body)
    def _build_cube_bc_ir(*, b1_val: float, b2_val: float, bcs: list[dict[str, Any]]) -> dict[str, Any]:
        fm.reset()
        st = fm.study("t7_runtime_bc_parser")
        st.engine("fdm"); st.device("cpu", precision="double"); st.mode("strict")
        st.cell(10.0e-9, 10.0e-9, 10.0e-9)
        cb = st.geometry(fm.Box(30.0e-9, 30.0e-9, 30.0e-9), name="cube", object_id="cube-id")
        cb.Ms = 140.0e3; cb.Aex = 3.7e-12; cb.alpha = 0.05
        cb.m = fm.texture.uniform(1.0, 0.0, 0.0)
        cb.elasticity = fm.Elasticity(symmetry="cubic", C11=c11, C12=c12, C44=c44, rho=5170.0)
        cb.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=b1_val, B2=b2_val, include_rotation=False, anisotropy_reference="clamped"
        )
        st.exchange(); st.disable_demag()
        st.stages.add_relax(algorithm="nonlinear_cg", mechanics="quasistatic", elastic_rtol=1.0e-12)
        ir_bc = st.to_ir(stage_index=0, include_geometry_assets=False)
        ir_bc["mechanical_bcs"] = bcs
        ir_bc["study"]["sampling"]["outputs"] = [{"kind": "field", "name": "eps", "every_seconds": 1.0e-12}]
        return ir_bc

    # (i) "all" clamping suppresses all magnetostrictive strain
    _, out_all = expect_run_ok(
        "FDM runtime BC 'all' clamped",
        _build_cube_bc_ir(b1_val=b1_c, b2_val=b2_c, bcs=[{"kind": "clamped", "surface": "all"}]),
        until=1.0e-11,
    )
    eps_all = field_array(load_latest_field(out_all, "eps"))
    max_eps_all = float(np.max(np.abs(eps_all)))
    assert max_eps_all < 1.0e-12, f"'all' clamped cube must have ~0 strain, got max|eps|={max_eps_all:.3e}"

    # (ii) multi-face "x-,x+" clamping enforces <eps_xx> == 0
    _, out_xx = expect_run_ok(
        "FDM runtime BC 'x-,x+' multi-face clamped",
        _build_cube_bc_ir(b1_val=b1_c, b2_val=b2_c, bcs=[{"kind": "clamped", "surface": "x-,x+"}]),
        until=1.0e-11,
    )
    eps_xx_mean = float(np.mean(field_array(load_latest_field(out_xx, "eps"))[:, 0]))
    assert abs(eps_xx_mean) < 1.0e-12, f"'x-,x+' clamped cube must have <eps_xx>=0, got {eps_xx_mean:.3e}"

    # (iii) underscore aliases "z_min" clamped + "z_max" prescribed_displacement -> exact <eps_zz> == 1e-4
    _, out_zmax = expect_run_ok(
        "FDM runtime BC 'z_min'/'z_max' prescribed displacement",
        _build_cube_bc_ir(
            b1_val=0.0,
            b2_val=0.0,
            bcs=[
                {"kind": "clamped", "surface": "z_min"},
                {"kind": "prescribed_displacement", "surface": "z_max", "u": [0.0, 0.0, 3.0e-12]},
            ],
        ),
        until=1.0e-11,
    )
    eps_zz_mean = float(np.mean(field_array(load_latest_field(out_zmax, "eps"))[:, 2]))
    assert abs(eps_zz_mean - 1.0e-4) < 1.0e-10, (
        f"'z_min'+'z_max' uniaxial stretch must give <eps_zz>=1e-4, got {eps_zz_mean:.9e}"
    )

    # (iv) monolithic stepped FDM body: 'stepped-id:z+' traction loads ONLY top cap (iz=3), NOT lower shoulder (iz=1)!
    fm.reset()
    s_step = fm.study("t7_runtime_monolithic_stepped_extremal")
    s_step.engine("fdm"); s_step.device("cpu", precision="double"); s_step.mode("strict")
    s_step.cell(10.0e-9, 10.0e-9, 10.0e-9)
    step_geom = (
        fm.Box(80.0e-9, 40.0e-9, 20.0e-9).translate((0.0, 0.0, -10.0e-9))
        | fm.Box(40.0e-9, 40.0e-9, 20.0e-9).translate((0.0, 0.0, 10.0e-9))
    )
    sb = s_step.geometry(step_geom, name="stepped", object_id="stepped-id")
    sb.Ms = 140.0e3; sb.Aex = 3.7e-12; sb.alpha = 0.05
    sb.m = fm.texture.uniform(0.0, 0.0, 1.0)
    sb.elasticity = fm.Elasticity(symmetry="isotropic", E=200.0e9, nu=0.3, rho=5170.0)
    sb.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=0.0, B2=0.0, include_rotation=False, anisotropy_reference="clamped"
    )
    sb.mechanical_bc.clamped(faces=("z-",))
    sb.mechanical_bc.prescribed_traction(faces=("z+",), t=(0.0, 0.0, 1.0e7))
    s_step.exchange(); s_step.disable_demag()
    s_step.stages.add_relax(algorithm="nonlinear_cg", mechanics="quasistatic", elastic_rtol=1.0e-12)
    ir_step = s_step.to_ir(stage_index=0, include_geometry_assets=False)
    ir_step["study"]["sampling"]["outputs"] = [{"kind": "field", "name": "eps", "every_seconds": 1.0e-12}]
    _, out_step = expect_run_ok("FDM runtime monolithic stepped extremal z+ traction", ir_step, until=1.0e-11)
    eps_step = field_array(load_latest_field(out_step, "eps")).reshape(4, 4, 8, 6)
    cap_eps_zz = float(np.mean(eps_step[3, :, 2:6, 2]))
    wing_eps_zz = float(np.mean(np.concatenate([eps_step[1, :, 0:1, 2].ravel(), eps_step[1, :, 7:8, 2].ravel()])))
    assert cap_eps_zz > 3.0e-5, f"Loaded top cap must carry tensile eps_zz > 3e-5, got {cap_eps_zz:.3e}"
    assert abs(wing_eps_zz) < 0.2 * cap_eps_zz, (
        f"Unloaded lower shoulder wing must NOT receive z+ traction (wing={wing_eps_zz:.3e} vs cap={cap_eps_zz:.3e})"
    )
    print(
        f"  Runtime BC parity (all/x-,x+/z_max/stepped): "
        f"all_max_eps={max_eps_all:.2e}, xx_mean={eps_xx_mean:.2e}, "
        f"zmax_eps_zz={eps_zz_mean:.6e}, stepped cap/wing={cap_eps_zz:.3e}/{wing_eps_zz:.3e}"
    )

    print("  Group 3 PASSED.")


def check_v2_prescribed_field_and_energy(device: str, precision: str) -> None:
    # m is parallel to its field throughout the run. The two measured quantities
    # distinguish a lost v2 load and a legacy cubic energy missing the trace offset.
    fm.reset()
    study = fm.study(f"v2_prescribed_{device}_{precision}")
    study.engine("fdm")
    study.device(device, precision=precision)
    study.mode("strict")
    a = 1.0e-8
    study.cell(a, a, a)
    cube = study.geometry(fm.Box(4*a, 4*a, 4*a), name="film", object_id="prescribed-film")
    ms, b1, strain_xx = 140.0e3, -3.0e6, 2.0e-3
    cube.Ms, cube.Aex, cube.alpha = ms, 3.7e-12, 0.05
    cube.m = fm.texture.uniform(1, 0, 0)
    cube.elasticity = fm.Elasticity(symmetry="cubic", C11=269e9, C12=107e9, C44=76e9, rho=5170.)
    cube.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=b1, B2=2e6,
                                                    anisotropy_reference="clamped", include_rotation=False)
    study.exchange()
    study.disable_demag()
    study.solver(integrator="heun", fix_dt=1.0e-13)
    study.stages.add_run(1.0e-13, mechanics="prescribed_strain")
    ir = study.to_ir(stage_index=0, include_geometry_assets=False)
    ir["mechanical_loads"] = [{"kind": "prescribed_strain", "strain": [strain_xx, 0, 0, 0, 0, 0]}]
    ir["study"]["sampling"]["outputs"] = [
        {"kind": "field", "name": name, "every_seconds": 1e-13} for name in ("H_eff", "H_mel", "eden_mel", "eden_total")
    ]
    if device == "cpu":
        ir["study"]["sampling"]["outputs"].append({"kind": "field", "name": "eden_ex", "every_seconds": 1e-13})
    summary, directory = expect_run_ok("v2 object prescribed strain", ir, until=1.0e-13)
    if device == "cpu":
        for name in ("eden_ex", "eden_mel", "H_mel"):
            initial = json.loads((directory / "fields" / name / "step_000000.json").read_bytes())
            assert (initial["step"], initial["time"]) == (0, 0.0)
        np.testing.assert_array_equal(field_array(load_latest_field(directory, "eden_ex")), np.zeros(64))
    h = field_array(load_latest_field(directory, "H_eff")).reshape(-1, 3)
    density = np.asarray(load_latest_field(directory, "eden_total")["values"]).reshape(-1)
    assert h.shape == (64, 3) and density.shape == (64,)
    tol = 2e-6 if precision == "single" else 2e-10
    expected = -2*b1*strain_xx / (4e-7*math.pi*ms)
    np.testing.assert_allclose(h[:, 0], expected, rtol=tol)
    np.testing.assert_allclose(h[:, 1:], 0, atol=tol*abs(expected))
    np.testing.assert_allclose(density, (2.0/3)*b1*strain_xx, rtol=tol)
    np.testing.assert_allclose(field_array(load_latest_field(directory, "H_mel")), h, rtol=tol)
    mel = load_latest_field(directory, "eden_mel")
    assert (mel["component_count"], mel["component_order"], mel["location"], mel["scope"]) == (1, "scalar", "sample", "full")
    np.testing.assert_allclose(field_array(mel), density, rtol=tol)
    np.testing.assert_allclose(summary["final_e_mel"], density.sum()*a**3, rtol=tol)
    np.testing.assert_allclose(summary["final_total_energy"], density.sum()*a**3, rtol=tol)


def load_native_layer_field(out: Path, name: str, step: int) -> np.ndarray:
    directory = out / "fields" / name
    manifest = json.loads((directory / "manifest.json").read_text())
    assert manifest["schema_version"] == "fdm_multilayer_field_manifest.v1"
    assert manifest["observable"] == name and manifest["layer_count"] == len(manifest["layers"]) > 0
    components = int(manifest["component_count"])
    frames, offset, time = [], 0, None
    for layer in manifest["layers"]:
        frame = json.loads((directory / layer["directory"] / f"step_{step:06}.json").read_text())
        assert frame["observable"] == name and frame["step"] == step and frame["scope"] == "layer"
        assert frame["layer"]["id"] == layer["id"] and frame["component_count"] == components
        assert layer["value_offset"] == offset and (time is None or frame["time"] == time)
        values = field_array(frame)
        count = int(layer["value_count"])
        assert values.shape == ((count,) if components == 1 else (count, components))
        time, offset = frame["time"], offset + count
        frames.append(values)
    return np.concatenate(frames)


def check_v2_prescribed_bilayer(device: str, precision: str, *, compare_scalar_only: bool = False) -> None:
    fm.reset()
    study = fm.study(f"v2_bilayer_{device}_{precision}")
    study.engine("fdm")
    study.device(device, precision=precision)
    study.mode("strict")
    a, ms, eps = 1e-8, 140e3, 0.002
    study.cell(a, a, a)
    law = dict(symmetry="cubic", C11=269e9, C12=107e9, C44=76e9, rho=5170.)
    for label, z, direction, b1 in [("one", -a, 1, -3e6), ("two", a, -1, 1.5e6)]:
        layer = study.geometry(fm.Box(2*a, 2*a, 2*a).translate((0,0,z)), name=label, object_id=label)
        layer.Ms, layer.Aex, layer.alpha = ms, 3.7e-12, 0.05
        layer.m = fm.texture.uniform(direction,0,0)
        layer.elasticity = fm.Elasticity(**law)
        layer.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=b1, B2=2e6,
            include_rotation=False, anisotropy_reference="clamped")
    sub = study.solid(fm.Box(2*a,2*a,2*a).translate((0,0,-3*a)), name="sub", object_id="sub")
    sub.elasticity = fm.Elasticity(**law)
    study.exchange()
    study.disable_demag()
    study.solver(integrator="heun", fix_dt=1e-13)
    study.stages.add_run(1e-13, mechanics="prescribed_strain")
    ir = study.to_ir(stage_index=0, include_geometry_assets=False)
    ir["mechanical_loads"] = [{"kind":"prescribed_strain", "strain":[eps,0,0,0,0,0]}]
    ir["study"]["sampling"]["outputs"] = [{"kind":"field", "name":n, "every_seconds":1e-13}
        for n in ("H_mel", "H_eff", "eden_mel", "eden_total")]
    summary, out = expect_run_ok("two prescribed layers and a substrate", ir, until=1e-13)
    tol = 2e-6 if precision == "single" else 2e-10
    expected_e = np.repeat(np.array([-3e6, 1.5e6])*eps*(2.0/3),8)
    expected_h = np.repeat(np.array([3e6, 1.5e6])*2*eps/(4e-7*math.pi*ms),8)
    for n in ("H_mel", "H_eff"):
        h = load_native_layer_field(out, n, int(summary["final_step"]))
        assert h.shape == (16,3)
        np.testing.assert_allclose(h[:,0], expected_h, rtol=tol)
        np.testing.assert_allclose(h[:,1:], 0, atol=tol*max(expected_h))
    for n in ("eden_mel", "eden_total"):
        e = load_native_layer_field(out, n, int(summary["final_step"]))
        assert e.shape == (16,)
        np.testing.assert_allclose(e,expected_e,rtol=tol)
    for name in ("final_e_mel", "final_total_energy"):
        np.testing.assert_allclose(summary[name], expected_e.sum()*a**3, rtol=tol, atol=0.)

    if compare_scalar_only:
        ir["study"]["sampling"]["outputs"] = [
            {"kind": "scalar", "name": "E_total", "every_seconds": 1e-13}]
        scalar, _ = expect_run_ok("two prescribed layers, scalar-only", ir, until=1e-13)
        for key in ("final_e_mel", "final_total_energy"):
            np.testing.assert_allclose(scalar[key], summary[key], rtol=tol, atol=0.)
        by_layer = expected_e.reshape(2, 8).sum(axis=1) * a**3
        for label, expected in zip(("one", "two"), by_layer):
            for key in ("e_mel", "e_total"):
                from_fields = summary["final_per_object_scalars"][label][key]
                from_scalars = scalar["final_per_object_scalars"][label][key]
                np.testing.assert_allclose(from_fields, expected, rtol=tol, atol=0.)
                np.testing.assert_allclose(from_scalars, from_fields, rtol=tol, atol=0.)


def test_reference_thermal_stress_covariance() -> None:
    from test_task08_fdm_gpu_cuda import native_bath_ir

    for scheme in ("verlet", "imex_z", "implicit_hht"):
        shear = native_bath_ir("cpu", scheme=scheme)
        rc, _, _, output = run_problem_direct(shear, until=1e-13)
        assert rc != 0 and "fdm_reference_thermal_shear_covariance_unsupported" in output, output
        velocities = []
        for temperature in (75., 300.):
            ir = native_bath_ir("cpu", normal_only=True, temperature=temperature, scheme=scheme)
            ir["study"]["sampling"]["outputs"] = [{"kind":"field", "name":"u_dot", "every_seconds":1e-13}]
            _, out = expect_run_ok("longitudinal stochastic stress", ir, until=1e-13)
            velocities.append(field_array(load_latest_field(out, "u_dot")))
        assert np.max(np.abs(velocities[0])) > 1e-12, scheme
        np.testing.assert_allclose(velocities[1], 2*velocities[0], rtol=2e-8, atol=1e-12)


def test_v2_prescribed_field_and_energy() -> None:
    check_v2_prescribed_field_and_energy("cpu", "double")
    check_v2_prescribed_bilayer("cpu", "double")


def test_bidirectional_multilayer_total_density():
    fm.reset()
    study = fm.study("bidirectional_multilayer_total_density")
    study.engine("fdm")
    study.device("cpu", precision="double")
    study.mode("strict")
    h, dt, ms, bias = 1e-8, 1e-13, 1.4e5, 0.02
    study.cell(h, h, h)
    elastic = dict(symmetry="cubic", C11=200e9, C12=100e9, C44=50e9, rho=7000.)
    b1 = {"one": -3e6, "two": 1.5e6}
    for layer, z, direction in [("one", -h, (1., 0., 0.)), ("two", h, (0., 1., 0.))]:
        film = study.geometry(fm.Box(2*h, 2*h, 2*h).translate((0., 0., z)), name=layer, object_id=layer)
        film.Ms, film.Aex, film.alpha = ms, 3.7e-12, 0.05
        film.m = fm.texture.uniform(*direction)
        film.elasticity = fm.Elasticity(**elastic)
        film.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=b1[layer], B2=0.,
            include_rotation=False, anisotropy_reference="clamped")
    substrate = study.solid(fm.Box(2*h, 2*h, 2*h).translate((0., 0., -3*h)), name="sub", object_id="sub")
    substrate.elasticity = fm.Elasticity(**elastic)
    study.disable_exchange()
    study.disable_demag()
    study.b_ext(0., 0., bias)
    study.solver(integrator="rk4", fix_dt=dt)
    end = dt + 0.5e-18
    study.stages.add_run(end, mechanics="elastodynamics", mechanical_scheme="verlet", mechanical_dt=dt)
    ir = study.to_ir(stage_index=0, include_geometry_assets=False)
    ir["study"]["sampling"]["outputs"] = [
        {"kind": "field", "name": name, "every_seconds": dt}
        for name in ("m", "eps", "eden_mel", "eden_total")
    ]
    summary, out = expect_run_ok("bidirectional two-layer magnetic density", ir, until=end)
    assert summary["final_step"] == 2
    fields = out / "fields"
    manifest = json.loads((fields / "eden_total/manifest.json").read_text())
    assert manifest["component_count"] == 1 and len(manifest["layers"]) == 2
    assert {layer["magnet_name"] for layer in manifest["layers"]} == set(b1)
    for step, time, solver_dt in [(0, 0., 0.), (1, dt, dt), (2, end, end - dt)]:
        stamp = f"step_{step:06}.json"
        strain = json.loads((fields / "eps" / stamp).read_text())
        mel = json.loads((fields / "eden_mel" / stamp).read_text())
        assert mel["scope"] == "mech_grid" and mel["component_count"] == 1
        mech_density, eps = field_array(mel), field_array(strain)
        assert mech_density.shape == (24,) and eps.shape == (24, 6)
        # The substrate occupies the first two mechanical planes, eight cells.
        np.testing.assert_array_equal(mech_density[:8], np.zeros(8))
        reconstructed = 0.
        for layer in manifest["layers"]:
            folder, name = layer["directory"], layer["magnet_name"]
            assert layer["value_shape"] == [8] and "vector_shape" not in layer
            total = json.loads((fields / "eden_total" / folder / stamp).read_text())
            magnetic = json.loads((fields / "m" / folder / stamp).read_text())
            m = field_array(magnetic)
            for record in (total, magnetic, strain, mel):
                assert record["step"] == step and record["time"] == time
                assert math.isclose(record["solver_dt"], solver_dt, rel_tol=1e-12)
            assert total["scope"] == "layer" and total["component_count"] == 1
            assert field_array(total).shape == (8,) and m.shape == (8, 3)
            sel = slice(8, 16) if name == "one" else slice(16, 24)
            expected_mel = b1[name] * np.sum((m*m - 1./3.) * eps[sel, :3], axis=1)
            np.testing.assert_allclose(mech_density[sel], expected_mel, rtol=2e-8, atol=1e-9)
            np.testing.assert_allclose(field_array(total), expected_mel - ms*bias*m[:, 2],
                                       rtol=2e-8, atol=1e-9)
            reconstructed += float(field_array(total).sum()) * h**3
        if step == summary["final_step"]:
            assert np.max(np.abs(mech_density)) > 1e-4
            np.testing.assert_allclose(summary["final_e_mel"], mech_density.sum()*h**3,
                                       rtol=2e-8, atol=1e-31)
            np.testing.assert_allclose(summary["final_total_energy"], reconstructed
                + summary["final_e_el"] + summary["final_e_kin_el"], rtol=2e-8, atol=1e-31)


def test_free_bilayer_rejects_net_quasistatic_traction() -> None:
    fm.reset()
    study = fm.study("free_bilayer_net_traction")
    study.engine("fdm")
    study.device("cpu", precision="double")
    study.cell(10e-9, 10e-9, 10e-9)
    for name, z in (("bottom", -10e-9), ("top", 10e-9)):
        body = study.geometry(
            fm.Box(20e-9, 20e-9, 20e-9).translate((0, 0, z)), name=name, object_id=name
        )
        body.Ms = 140e3
        body.Aex = 3.7e-12
        body.alpha = 0.1
        body.m = fm.texture.uniform(1, 0, 0)
        body.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=5000)
        body.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=1e5, B2=1e5, include_rotation=False, anisotropy_reference="clamped"
        )
        if name == "top":
            body.mechanical_bc.prescribed_traction(faces=("z+",), t=(0, 0, 1e6))
    study.exchange()
    study.disable_demag()
    study.stages.add_relax(algorithm="llg_overdamped", dt=1e-13, mechanics="quasistatic")
    ir = study.to_ir(stage_index=0, include_geometry_assets=False)
    rc, _, _, diagnostic = run_problem_direct(ir, until=1e-13)
    # 1 MPa on the 20 nm square free surface supplies 4e-10 N along z.
    assert rc != 0 and "quasistatic_unbalanced_external_load_on_free_component" in diagnostic, diagnostic


def check_coupled_rotated_dmi_scalars(device, run_problem, extra_env=None, layers=1):
    """Four signed x faces per layer. E_dmi includes E_rotated_dmi exactly once."""
    import csv

    fm.reset()
    study = fm.study("coupled_rotated_dmi_scalars")
    study.engine("fdm")
    study.device(device, precision="double")
    study.mode("strict")
    h, d, dt = 2e-9, -1e-3, 1e-15
    study.cell(h, h, h)
    for layer in range(layers):
        box = fm.Box(2*h, 2*h, 2*h).translate((0., 0., layer*2*h))
        film = study.geometry(box, name=f"film{layer}", object_id=f"film-{layer}")
        film.Ms, film.Aex, film.alpha = 8e5, 1.3e-11, 0.1
        film.m = fm.texture.uniform(0., 0., 1.)
        film.elasticity = fm.Elasticity(symmetry="isotropic", E=200e9, nu=0.3, rho=5000.)
        film.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=0., B2=0.,
            include_rotation=False, anisotropy_reference="clamped")
    study.exchange()
    study.disable_demag()
    # Scope the rotation to layer 0. A second magnetic layer tests native-layer selection.
    study.terms.add(fm.RotatedInterfacialDMI(d, object_ids=["film-0"]))
    study.solver(integrator="rk4", fix_dt=dt)
    study.stages.add_run(dt, mechanics="elastodynamics", mechanical_scheme="verlet", mechanical_dt=dt)
    ir = study.to_ir(stage_index=0, include_geometry_assets=False)
    for magnet in ir["magnets"]:
        magnet["initial_magnetization"] = {"kind": "sampled_field", "values": [[0.,0.,1.], [1.,0.,0.]] * 4}
    ir["study"]["sampling"]["outputs"] = [
        {"kind": "scalar", "name": name, "every_seconds": dt}
        for name in ("E_total", "E_dmi", "E_rotated_dmi")
    ]
    rc, summary, out, message = run_problem(ir, until=dt, **({"extra_env": extra_env} if extra_env else {}))
    assert rc == 0, message
    with (out / "scalars.csv").open() as fp:
        rows = list(csv.DictReader(fp))
    assert [int(r["step"]) for r in rows] == [0, 1], rows
    np.testing.assert_allclose(float(rows[0]["E_rotated_dmi"]), 4*d*h*h, rtol=2e-10, atol=1e-33)
    for row in rows:
        aggregate, component = float(row["E_dmi"]), float(row["E_rotated_dmi"])
        np.testing.assert_allclose(component, aggregate, rtol=2e-10, atol=1e-33)
        np.testing.assert_allclose(float(row["E_total"]), float(row["E_ex"]) + aggregate,
                                   rtol=2e-10, atol=1e-33)
    np.testing.assert_allclose(summary["final_total_energy"], float(rows[-1]["E_total"]),
                               rtol=2e-10, atol=1e-33)


def check_weak_rigid_curvature(device, run_problem, extra_env=None):
    """The stationary magnetic spin can still be mechanically unstable to a lattice rotation."""
    for ku, direction, stable in [(0., (0., 0., 1.), True),
                                  (1e-3, (0., 0., 1.), True),
                                  (1e-3, (1., 0., 0.), False)]:
        fm.reset()
        study = fm.study("weak_rigid_curvature")
        study.engine("fdm")
        study.device(device, precision="double")
        study.mode("strict")
        h = 1e-8
        study.cell(h, h, h)
        cube = study.geometry(fm.Box(4*h, 4*h, 4*h), name="cube", object_id="cube")
        cube.Ms, cube.Aex, cube.alpha = 8e5, 1.3e-11, 0.05
        cube.Ku1, cube.anisU = ku, (0., 0., 1.)
        cube.m = fm.texture.uniform(*direction)
        cube.elasticity = fm.Elasticity(symmetry="cubic", C11=200e9, C12=100e9, C44=50e9, rho=7800.)
        cube.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=0., B2=0.,
            include_rotation=True, anisotropy_reference="clamped")
        study.exchange()
        study.disable_demag()
        # Align the one-tesla laboratory field with m. Both magnetic torques vanish;
        # Zeeman energy has no mechanical curvature for a rotation of the lattice alone.
        study.b_ext(*direction)
        study.solver(integrator="rk4", fix_dt=1e-13)
        study.stages.add_run(1e-13, mechanics="quasistatic", mechanical_solver="auto")
        ir = study.to_ir(stage_index=0, include_geometry_assets=False)
        rc, _, _, output = run_problem(ir, until=1e-13, **({"extra_env": extra_env} if extra_env else {}))
        if stable:
            assert rc == 0, output
        else:
            assert rc != 0 and "quasistatic rotational instability" in output.lower(), output


def test_weak_rigid_curvature_reference():
    check_weak_rigid_curvature("cpu", run_problem_direct)


def main() -> int:
    check_coupled_rotated_dmi_scalars("cpu", run_problem_direct)
    test_weak_rigid_curvature_reference()
    test_reference_thermal_stress_covariance()
    test_v2_prescribed_field_and_energy()
    test_free_bilayer_rejects_net_quasistatic_traction()
    test_bidirectional_multilayer_total_density()
    test_group_1_free_cube_rbm_hydrostatic_impulse_multilayer()
    test_group_2_theta_c_imex_z_bdf2_plane_stress_hht()
    test_group_3_melcher_verlet_dp45_pml_drives_fdt()
    print("ALL TASK 7 FDM CPU REFERENCE ENGINE TESTS PASSED.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
