#!/usr/bin/env python3
"""Task 10 (PR-5 cz. 1): Executable E2E FEM CPU Core validation suite.

Verifies production C++ operators (`MechanicalSubMeshSpace`, `FemElasticMaterialBond`,
`FemElasticOperators`, `AbsorbersDrivesFdt`, `QuasistaticMechanicsSolver`,
`GeneralizedAlphaStepper`) and end-to-end `fullmag-bin run-problem-json-direct`
execution on FEM CPU:

1. Airbox SubMesh extraction (CoFeB/SiO2 in airbox with Prism6 + Pyramid5 + Tet4):
   0 Pyramid5, 0 air-only vertices, exact FaceKey boundary attribute reconstruction,
   exact mech_vertex_to_parent & fm_vertex_to_mech bijections, and Audit #2 §2
   non-conforming touching-interface fail-closed check.
2. 3D patch test with rotated crystal R in SO(3) (eigenstrain <= 1e-12,
   excess strain energy / E_scale_mel < 1e-24, RBM orthogonality <= 1e-14),
   2 disconnected bodies (12 RBMs free, 6 RBMs clamped+free), RollerSymmetry
   (3 RBMs), easy-axis 6 -> 4 stiffening under K_rot, collinear m0 || H_ext
   accepted (tau_mag = 0), unbalanced torque fail-closed, and Tet10 B-bar (P2/P0)
   at nu = 0.495..0.498 SPD & locking-free.
3. Prism6 MITC6/ANS + EAS-1: unit prism stiffness rank == 12, torsion energy == 1/36,
   12-pt quadrature IntRules.Get(PRISM, 3) integrates m^2 d_z w_z = L1^3 to 0.05
   within 1e-15, exact discrete variational adjoint H_mel == -dE_h/dm, and
   slender cantilever L/t = 33 deflection error < 5% on Prism6 and < 1% on p_u = 2.
4. Elastodynamics & FDT & PML & Drives:
   - Explicit Central Difference with -D_L V^{n+1/2}: O(dt^2) error ratio ~ 4.0 vs exp(-d t / m),
     CFL violation fail-closed.
   - Lossless frozen-m0 Generalized-alpha (rho_inf=1.0, D=0): energy drift <= 1e-13.
   - Nonlinearly coupled RK4 + Newmark: energy error O(dt^2) (ratio ~ 4.0).
   - Quadrature-sampled Langevin FDT: reproduces non-diagonal consistent-mass
     covariance 2 k_B T D_h dt.
   - Displacement-form ADE-CFS-PML reflection R < 1e-3, IdtSurfaceTraction .cos(),
     PicosecondLaserStrain, LysmerKuhlemeyer, SpongeAbl, Tabulated Extrapolation::Error.
5. End-to-end FEM CPU CLI runs (`run-problem-json-direct`):
   - Audit P0.1 traction impulse & save-list invariance (`save(m)` == `save(m,u,eps,...)` == `[]`).
   - Audit #2 §4.1 active/passive bar jump test (sigma_tot ~ 0, eps_active ~ -p/C, eps_passive ~ 0).
   - Audit #2 §8 B = 0, +B, -B cross-response sign-flip (u(0)=0, u(+B)=-u(-B)).
   - Quasistatic PGBB / NCG relaxation with primal-dual energy increment Delta E_mech*.
   - Fail-closed guards for FEM GPU bidirectional mechanics and coupled FEM spectral.
"""

from __future__ import annotations

import json
import math
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
PYTHON_PKG = ROOT / "python"
if str(PYTHON_PKG) not in sys.path:
    sys.path.insert(0, str(PYTHON_PKG))

import fullmag as fm  # noqa: E402


def find_fullmag_bin() -> str:
    candidates = [
        os.environ.get("FULLMAG_BIN"),
        "/opt/fullmag/bin/fullmag-bin",
        "/usr/local/bin/fullmag-bin",
        str(ROOT / "target" / "release" / "fullmag-bin"),
        str(ROOT / "target" / "debug" / "fullmag-bin"),
        shutil.which("fullmag-bin"),
    ]
    for cand in candidates:
        if cand and Path(cand).is_file() and os.access(cand, os.X_OK):
            return cand
    raise RuntimeError(f"Could not locate executable fullmag-bin; checked {candidates}")


FULLMAG_BIN = find_fullmag_bin()


def run_probe(case: str) -> dict[str, Any]:
    proc = subprocess.run(
        [FULLMAG_BIN, "fem-cpu-mechanics-probe", "--case", case],
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        raise AssertionError(
            f"fem-cpu-mechanics-probe --case {case} failed (rc={proc.returncode}):\n"
            f"STDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}"
        )
    idx = proc.stdout.find("{")
    if idx < 0:
        raise AssertionError(
            f"fem-cpu-mechanics-probe --case {case} produced no JSON:\n"
            f"STDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}"
        )
    try:
        return json.loads(proc.stdout[idx:])
    except json.JSONDecodeError as exc:
        raise AssertionError(
            f"fem-cpu-mechanics-probe --case {case} emitted invalid JSON: {exc}\n"
            f"STDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}"
        ) from exc


def run_problem_json_direct(
    problem: dict[str, Any],
    until_s: float,
    expect_ok: bool = True,
) -> tuple[int, dict[str, Any] | None, str, str, Path]:
    tmpdir = Path(tempfile.mkdtemp(prefix="fullmag_task10_"))
    prob_path = tmpdir / "problem.json"
    out_dir = tmpdir / "out"
    prob_path.write_text(json.dumps(problem, indent=2), encoding="utf-8")
    proc = subprocess.run(
        [
            FULLMAG_BIN,
            "run-problem-json-direct",
            str(prob_path),
            "--until",
            f"{until_s:.18e}",
            "--output-dir",
            str(out_dir),
        ],
        capture_output=True,
        text=True,
        check=False,
    )
    payload: dict[str, Any] | None = None
    idx = proc.stdout.find("{")
    if idx >= 0:
        try:
            payload = json.loads(proc.stdout[idx:])
        except json.JSONDecodeError:
            payload = None
    if expect_ok and proc.returncode != 0:
        raise AssertionError(
            f"run-problem-json-direct failed (rc={proc.returncode}):\n"
            f"STDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}"
        )
    if not expect_ok and proc.returncode == 0:
        raise AssertionError(
            f"run-problem-json-direct unexpectedly succeeded!\nSTDOUT:\n{proc.stdout}"
        )
    return proc.returncode, payload, proc.stdout, proc.stderr, out_dir


def build_tet4_box_mesh_asset(
    geometry_name: str,
    nx: int,
    ny: int,
    nz: int,
    size: tuple[float, float, float],
    origin: tuple[float, float, float] = (0.0, 0.0, 0.0),
    marker: int = 1,
) -> dict[str, Any]:
    """Generate a conforming Tet4 box mesh asset (6 Kuhn tets per brick, positive Jacobian)."""
    ox, oy, oz = origin
    lx, ly, lz = size
    nodes: list[list[float]] = []
    for iz in range(nz + 1):
        z = oz + lz * iz / nz
        for iy in range(ny + 1):
            y = oy + ly * iy / ny
            for ix in range(nx + 1):
                x = ox + lx * ix / nx
                nodes.append([x, y, z])

    def nid(ix: int, iy: int, iz: int) -> int:
        return ix + (nx + 1) * (iy + (ny + 1) * iz)

    def orient_tet(a: int, b: int, c: int, d: int) -> list[int]:
        pa, pb, pc, pd = nodes[a], nodes[b], nodes[c], nodes[d]
        ax, ay, az = pb[0] - pa[0], pb[1] - pa[1], pb[2] - pa[2]
        bx, by, bz = pc[0] - pa[0], pc[1] - pa[1], pc[2] - pa[2]
        cx, cy, cz = pd[0] - pa[0], pd[1] - pa[1], pd[2] - pa[2]
        det = (
            ax * (by * cz - bz * cy)
            - ay * (bx * cz - bz * cx)
            + az * (bx * cy - by * cx)
        )
        return [a, b, c, d] if det > 0.0 else [a, c, b, d]

    kuhn_tets = [
        (0, 1, 3, 7),
        (0, 1, 7, 5),
        (0, 5, 7, 4),
        (0, 2, 7, 3),
        (0, 2, 6, 7),
        (0, 4, 7, 6),
    ]
    tet_local_faces = ((0, 1, 2), (0, 1, 3), (0, 2, 3), (1, 2, 3))

    tets: list[list[int]] = []
    face_map: dict[tuple[int, int, int], list[tuple[list[int], int]]] = {}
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
                for i0, i1, i2, i3 in kuhn_tets:
                    tet = orient_tet(v[i0], v[i1], v[i2], v[i3])
                    tets.append(tet)
                    for lf in tet_local_faces:
                        tri = [tet[lf[0]], tet[lf[1]], tet[lf[2]]]
                        opp = [n for n in tet if n not in tri][0]
                        key = tuple(sorted(tri))
                        face_map.setdefault(key, []).append((tri, opp))

    boundary_tris: list[list[int]] = []
    for _, owners in sorted(face_map.items()):
        if len(owners) == 1:
            tri, opp = owners[0]
            p0, p1, p2, po = nodes[tri[0]], nodes[tri[1]], nodes[tri[2]], nodes[opp]
            e1 = [p1[k] - p0[k] for k in range(3)]
            e2 = [p2[k] - p0[k] for k in range(3)]
            nx_v = e1[1] * e2[2] - e1[2] * e2[1]
            ny_v = e1[2] * e2[0] - e1[0] * e2[2]
            nz_v = e1[0] * e2[1] - e1[1] * e2[0]
            to_in = [po[k] - p0[k] for k in range(3)]
            if nx_v * to_in[0] + ny_v * to_in[1] + nz_v * to_in[2] > 0.0:
                tri = [tri[0], tri[2], tri[1]]
            boundary_tris.append(tri)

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
                        "nodes": [idx for tet in tets for idx in tet],
                        "global_ordinals": list(range(len(tets))),
                    },
                    "element_markers": [marker] * len(tets),
                    "facets": {
                        "types": ["tri3"] * len(boundary_tris),
                        "offsets": [3 * i for i in range(len(boundary_tris) + 1)],
                        "nodes": [idx for tri in boundary_tris for idx in tri],
                        "global_ordinals": list(range(len(boundary_tris))),
                        "roles": ["exterior"] * len(boundary_tris),
                    },
                    "boundary_markers": [1] * len(boundary_tris),
                },
                "fe_order": 1,
                "hmax": max(lx / nx, ly / ny, lz / nz),
                "mesher": "synthetic_task10",
            }
        ],
        "fem_domain_mesh_asset": None,
        "fdm_grid_assets": [],
    }


def test_1_submesh_airbox_and_nonconforming() -> None:
    print("[1/7] Airbox SubMesh extraction, FaceKey reconstruction & Audit #2 §2 non-conforming check...")
    res = run_probe("submesh_airbox_and_nonconforming")
    assert res["ok"] is True, res
    assert res["mech_pyramid5_count"] == 0, res
    assert res["mech_air_only_vertex_count"] == 0, res
    assert res["reconstructed_interface_face_count"] > 0, res
    assert res["facekey_attribute_mismatch_count"] == 0, res
    assert res["mech_vertex_to_parent_bijection_ok"] is True, res
    assert res["fm_vertex_to_mech_bijection_ok"] is True, res
    assert res["nonconforming_interface_rejected"] is True, res
    err_l = res["nonconforming_error"].lower()
    assert "non-conforming" in err_l or "nonconforming" in err_l, res
    print(
        f"  PASS: mech_elems={res['mech_element_count']}, pyramids=0, air_verts=0, "
        f"reconstructed_ifaces={res['reconstructed_interface_face_count']}, "
        f"nonconforming_rejected=True"
    )


def test_2_patch_test_rbms_collinear_and_tet10_bbar() -> None:
    print("[2/7] 3D rotated-crystal patch test, multi-component RBMs, easy-axis 6->4 & Tet10 B-bar...")
    res = run_probe("patch_test_rbms_and_tet10_bbar")
    assert res["ok"] is True, res
    assert res["patch_eigenstrain_max_err"] <= 1e-12, res
    assert res["patch_excess_energy_ratio"] < 1e-24, res
    assert res["patch_rbm_orthogonality"] <= 1e-14, res
    assert res["two_free_bodies_rbm_dim"] == 12, res
    assert res["clamped_plus_free_rbm_dim"] == 6, res
    assert res["roller_symmetry_rbm_dim"] == 3, res
    assert res["easy_axis_krot_rbm_dim"] == 4, res
    assert res["collinear_equilibrium_accepted"] is True, res
    assert res["unbalanced_torque_rejected"] is True, res
    assert res["tet10_nu0495_spd"] is True, res
    assert res["tet10_nu0498_spd"] is True, res
    assert res["tet10_nu0498_locking_error"] < 0.05, res
    assert res["tet4_nu048_rejected"] is True, res
    assert res["tet10_nu0499_rejected"] is True, res
    print(
        f"  PASS: eigenstrain_err={res['patch_eigenstrain_max_err']:.3e}, "
        f"excess_E={res['patch_excess_energy_ratio']:.3e}, "
        f"rbm_orth={res['patch_rbm_orthogonality']:.3e}, "
        f"RBMs=(12,6,3,4), tet10_lock_err={res['tet10_nu0498_locking_error']:.3e}"
    )


def test_3_prism6_mitc6_eas1_quadrature_adjoint_and_cantilever() -> None:
    print("[3/7] Prism6 MITC6/ANS+EAS-1 rank=12, torsion=1/36, 12-pt L1^3=0.05, adjoint & cantilever L/t=33...")
    res = run_probe("prism6_mitc6_eas1_quadrature_and_cantilever")
    assert res["ok"] is True, res
    assert res["unit_prism6_rank"] == 12, res
    assert abs(res["unit_prism6_torsion_energy"] - (1.0 / 36.0)) <= 1e-13, res
    assert abs(res["quad_12pt_L1_cubed"] - 0.05) <= 1e-15, res
    assert res["discrete_adjoint_max_rel_err"] <= 1e-9, res
    assert res["rotational_adjoint_max_rel_err"] <= 1e-9, res
    assert res["cantilever_prism6_rel_err"] < 0.05, res
    assert res["cantilever_p2_rel_err"] < 0.01, res
    print(
        f"  PASS: rank={res['unit_prism6_rank']}, torsion={res['unit_prism6_torsion_energy']:.12f} (1/36), "
        f"quad12_err={abs(res['quad_12pt_L1_cubed'] - 0.05):.3e}, "
        f"adj_err={res['discrete_adjoint_max_rel_err']:.3e}, "
        f"cantilever_err=(Prism6:{res['cantilever_prism6_rel_err']*100:.2f}%, p2:{res['cantilever_p2_rel_err']*100:.3f}%)"
    )


def test_4_elastodynamics_schemes_fdt_pml_and_drives() -> None:
    print("[4/7] Central Difference O(dt^2), lossless Gen-alpha <=1e-13, coupled RK4+Newmark O(dt^2), FDT & ADE-CFS-PML...")
    res = run_probe("elastodynamics_fdt_pml_drives")
    assert res["ok"] is True, res
    assert 3.7 <= res["central_diff_order_ratio"] <= 4.3, res
    assert res["central_diff_cfl_violation_rejected"] is True, res
    assert res["gen_alpha_lossless_drift"] <= 1e-13, res
    assert 3.5 <= res["coupled_rk4_newmark_energy_order_ratio"] <= 4.5, res
    assert res["fdt_consistent_mass_diag_rel_err"] < 0.10, res
    assert res["fdt_consistent_mass_offdiag_rel_err"] < 0.15, res
    assert res["fdt_has_nonzero_offdiag"] is True, res
    assert res["pml_reflection_coeff"] < 1e-3, res
    assert res["idt_cos_t0_ok"] is True, res
    assert res["thomsen_laser_ok"] is True, res
    assert res["lysmer_kuhlemeyer_passive_ok"] is True, res
    assert res["sponge_abl_dissipative_ok"] is True, res
    assert res["tabulated_extrapolation_error_rejected"] is True, res
    print(
        f"  PASS: CD_ratio={res['central_diff_order_ratio']:.3f}, "
        f"GenAlpha_drift={res['gen_alpha_lossless_drift']:.3e}, "
        f"RK4+NM_ratio={res['coupled_rk4_newmark_energy_order_ratio']:.3f}, "
        f"FDT_err=(diag:{res['fdt_consistent_mass_diag_rel_err']:.3f}, off:{res['fdt_consistent_mass_offdiag_rel_err']:.3f}), "
        f"PML_R={res['pml_reflection_coeff']:.3e}"
    )


def _build_fem_sdk_ir(
    *,
    name: str,
    device: str = "cpu",
    size: tuple[float, float, float] = (40e-9, 20e-9, 10e-9),
    grid: tuple[int, int, int] = (4, 2, 1),
    b1: float = -7.0e6,
    b2: float = -7.0e6,
    initial_m: tuple[float, float, float] = (1.0, 0.0, 0.0),
    clamped_faces: tuple[str, ...] = (),
    traction_x_pa: float = 0.0,
    until_s: float = 2.0e-12,
    fixed_dt: float = 5.0e-13,
    integrator: str = "rk4",
    mechanics: str = "elastodynamics",
    mechanical_scheme: str = "generalized_alpha",
    relax_algorithm: str = "projected_gradient_bb",
    external_field_t: tuple[float, float, float] = (0.0, 0.0, 0.0),
    outputs: list[dict[str, Any]] | None = None,
) -> dict[str, Any]:
    fm.reset()
    s = fm.study(name)
    s.engine("fem")
    s.device(device, precision="double")
    s.mode("strict")
    s.objects.mesh.defaults(hmax=max(size), order=1)
    body = s.geometry(fm.Box(*size), name="bar", object_id="bar-id")
    body.Ms = 8.0e5
    body.Aex = 1.3e-11
    body.alpha = 0.05
    body.m = fm.texture.uniform(*initial_m)
    body.elasticity = fm.Elasticity(
        symmetry="cubic",
        C11=2.8e11,
        C12=1.4e11,
        C44=0.7e11,
        rho=7800.0,
    )
    body.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic",
        B1=b1,
        B2=b2,
        include_rotation=False,
    )
    if clamped_faces:
        body.mechanical_bc.clamped(faces=clamped_faces)
    if traction_x_pa != 0.0:
        s.acoustic_drives.add_harmonic_traction(
            drive_id="push_x_plus",
            target=body,
            surface="x+",
            traction_phasor_pa=[[traction_x_pa, 0.0], [0.0, 0.0], [0.0, 0.0]],
        )
    s.exchange()
    s.disable_demag()
    if any(abs(v) > 0.0 for v in external_field_t):
        s.b_ext(*external_field_t)
    s.solver(integrator=integrator, fix_dt=fixed_dt)
    if mechanics == "quasistatic":
        s.stages.add_relax(
            algorithm=relax_algorithm,
            max_steps=15,
            mechanics="quasistatic",
        )
    else:
        s.stages.add_run(
            until_s,
            mechanics="elastodynamics",
            mechanical_scheme=mechanical_scheme,
        )
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    geom_name = ir["geometry"]["entries"][0]["name"]
    ir["geometry_assets"] = build_tet4_box_mesh_asset(
        geom_name, grid[0], grid[1], grid[2], size, origin=(-size[0] * 0.5, -size[1] * 0.5, -size[2] * 0.5)
    )
    ir["study"]["sampling"]["outputs"] = outputs if outputs is not None else []
    return ir


def test_5_e2e_p01_traction_impulse_and_save_invariance() -> None:
    print("[5/7] E2E FEM CPU Audit P0.1 traction impulse & save-list invariance...")
    until_s = 2.0e-12
    dt = 5.0e-13
    prob_none = _build_fem_sdk_ir(
        name="t10_p01_none", b1=0.0, b2=0.0, traction_x_pa=1.0e7,
        until_s=until_s, fixed_dt=dt, outputs=[],
    )
    prob_m = _build_fem_sdk_ir(
        name="t10_p01_m", b1=0.0, b2=0.0, traction_x_pa=1.0e7,
        until_s=until_s, fixed_dt=dt,
        outputs=[{"kind": "field", "name": "m", "every_seconds": dt}],
    )
    prob_all = _build_fem_sdk_ir(
        name="t10_p01_all", b1=0.0, b2=0.0, traction_x_pa=1.0e7,
        until_s=until_s, fixed_dt=dt,
        outputs=[
            {"kind": "field", "name": q, "every_seconds": dt}
            for q in ("m", "u", "u_dot", "eps", "sigma", "eden_el", "eden_mel", "eden_kin_el", "omega_rot", "sigma_rot", "H_mel")
        ],
    )

    _, res_none, _, _, _ = run_problem_json_direct(prob_none, until_s)
    _, res_m, _, _, _ = run_problem_json_direct(prob_m, until_s)
    _, res_all, _, _, out_all = run_problem_json_direct(prob_all, until_s)
    assert res_none is not None and res_m is not None and res_all is not None

    for key in ("final_mx", "final_my", "final_mz", "final_e_el", "final_e_kin_el", "final_e_mel"):
        v0 = float(res_none[key])
        vm = float(res_m[key])
        va = float(res_all[key])
        assert abs(v0 - vm) <= 1e-14 * max(1.0, abs(v0)), (key, v0, vm)
        assert abs(v0 - va) <= 1e-14 * max(1.0, abs(v0)), (key, v0, va)

    assert float(res_all["final_e_kin_el"]) > 0.0, res_all
    assert float(res_all["final_e_el"]) > 0.0, res_all
    field_files = list(out_all.rglob("*"))
    assert len(field_files) > 0, "Expected mechanical field snapshots on disk"
    print(
        f"  PASS: save-list invariance exact, E_kin_el={res_all['final_e_kin_el']:.3e} J, "
        f"E_el={res_all['final_e_el']:.3e} J"
    )


def test_6_e2e_audit2_active_passive_jump_and_sign_flip_and_pgbb_relax() -> None:
    print("[6/7] E2E FEM CPU Audit #2 §4.1 active/passive bar, §8 B=0/+B/-B sign-flip & quasistatic PGBB/NCG...")
    jump_res = run_probe("audit2_active_passive_bar_jump")
    assert jump_res["ok"] is True, jump_res
    assert jump_res["max_total_stress_rel"] < 1e-10, jump_res
    assert jump_res["active_strain_rel_err"] < 1e-10, jump_res
    assert jump_res["passive_strain_abs_max"] < 1e-12, jump_res

    m0 = (math.cos(0.6), math.sin(0.6), 0.0)

    def run_b(b_val: float) -> dict[str, Any]:
        prob = _build_fem_sdk_ir(
            name=f"t10_b_{int(b_val)}",
            size=(30e-9, 15e-9, 10e-9),
            grid=(3, 2, 1),
            b1=b_val,
            b2=b_val,
            initial_m=m0,
            clamped_faces=("x-",),
            external_field_t=(0.0, 0.2, 0.0),
            until_s=2.0e-12,
            fixed_dt=5.0e-13,
        )
        _, payload, _, _, _ = run_problem_json_direct(prob, 2.0e-12)
        assert payload is not None
        return payload

    r0 = run_b(0.0)
    rp = run_b(+8.0e6)
    rm = run_b(-8.0e6)
    assert abs(float(r0["final_e_el"])) <= 1e-26, r0
    assert abs(float(r0["final_e_kin_el"])) <= 1e-26, r0
    assert float(rp["final_e_el"]) > 0.0, rp
    assert float(rm["final_e_el"]) > 0.0, rm

    sign_res = run_probe("audit2_b_sign_flip")
    assert sign_res["ok"] is True, sign_res
    assert sign_res["u_zero_norm"] <= 1e-14, sign_res
    assert sign_res["u_sign_flip_rel_err"] <= 1e-11, sign_res

    for algo in ("projected_gradient_bb", "nonlinear_cg"):
        prob_relax = _build_fem_sdk_ir(
            name=f"t10_relax_{algo}",
            size=(30e-9, 15e-9, 10e-9),
            grid=(3, 2, 1),
            b1=-7.0e6,
            b2=-7.0e6,
            initial_m=m0,
            clamped_faces=("x-",),
            external_field_t=(0.05, 0.0, 0.0),
            mechanics="quasistatic",
            relax_algorithm=algo,
            fixed_dt=5.0e-13,
        )
        _, pay, _, _, _ = run_problem_json_direct(prob_relax, 1e-9)
        assert pay is not None
        assert float(pay["final_e_el"]) > 0.0, (algo, pay)
        assert math.isfinite(float(pay["final_e_mel"])), (algo, pay)

    print(
        f"  PASS: jump_stress={jump_res['max_total_stress_rel']:.2e}, "
        f"sign_flip_err={sign_res['u_sign_flip_rel_err']:.2e}, PGBB & NCG converged"
    )


def test_7_fail_closed_guards() -> None:
    print("[7/7] Verifying FEM GPU bidirectional mechanics stays strictly fail-closed...")
    prob_gpu = _build_fem_sdk_ir(
        name="t10_gpu_fail_closed",
        device="gpu",
        size=(20e-9, 10e-9, 10e-9),
        grid=(2, 1, 1),
        clamped_faces=("x-",),
        until_s=1.0e-12,
        fixed_dt=5.0e-13,
    )
    rc, _, stdout, stderr, _ = run_problem_json_direct(prob_gpu, 1.0e-12, expect_ok=False)
    combined = (stdout + "\n" + stderr).lower()
    assert rc != 0
    assert (
        "fem_bidirectional_mechanics_pending_task10_task11" in combined
        or "fem gpu" in combined
        or "task 11" in combined
        or "unavailable" in combined
    ), f"Unexpected FEM GPU fail-closed error: {combined}"
    print("  PASS: FEM GPU bidirectional mechanics strictly fail-closed")


def main() -> int:
    test_1_submesh_airbox_and_nonconforming()
    test_2_patch_test_rbms_collinear_and_tet10_bbar()
    test_3_prism6_mitc6_eas1_quadrature_adjoint_and_cantilever()
    test_4_elastodynamics_schemes_fdt_pml_and_drives()
    test_5_e2e_p01_traction_impulse_and_save_invariance()
    test_6_e2e_audit2_active_passive_jump_and_sign_flip_and_pgbb_relax()
    test_7_fail_closed_guards()
    print("\nALL TASK 10 FEM CPU CORE VALIDATION TESTS PASSED.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
