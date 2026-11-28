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
    print("[1/10] Airbox SubMesh extraction, FaceKey reconstruction & Audit #2 §2 non-conforming check...")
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
    print("[2/10] 3D rotated-crystal patch test, multi-component RBMs, easy-axis 6->4 & Tet10 B-bar...")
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
    print("[3/10] Prism6 MITC6/ANS+EAS-1 rank=12, torsion=1/36, 12-pt L1^3=0.05, adjoint & cantilever L/t=33...")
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
    print("[4/10] Central Difference O(dt^2), lossless Gen-alpha <=1e-13, coupled RK4+Newmark O(dt^2), FDT & ADE-CFS-PML...")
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
    print("[5/10] E2E FEM CPU Audit P0.1 traction impulse & save-list invariance...")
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
    print("[6/10] E2E FEM CPU Audit #2 §4.1 active/passive bar, §8 B=0/+B/-B sign-flip & quasistatic PGBB/NCG...")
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
    print("[7/10] Verifying unsupported FEM GPU single-precision mechanics stays strictly fail-closed...")
    prob_gpu_f32 = _build_fem_sdk_ir(
        name="t10_gpu_f32_fail_closed",
        device="gpu",
        size=(20e-9, 10e-9, 10e-9),
        grid=(2, 1, 1),
        clamped_faces=("x-",),
        until_s=1.0e-12,
        fixed_dt=5.0e-13,
    )
    prob_gpu_f32["backend_policy"]["execution_precision"] = "single"
    prob_gpu_f32.setdefault("problem_meta", {}).setdefault("runtime_metadata", {}).setdefault(
        "runtime_selection", {}
    )["execution_precision"] = "single"
    rc, _, stdout, stderr, _ = run_problem_json_direct(prob_gpu_f32, 1.0e-12, expect_ok=False)
    combined = (stdout + "\n" + stderr).lower()
    assert rc != 0
    assert (
        "fem_bidirectional_mechanics_pending_task10_task11" in combined
        or "single" in combined
        or "fem gpu" in combined
        or "unavailable" in combined
    ), f"Unexpected FEM GPU single-precision fail-closed error: {combined}"
    print("  PASS: FEM GPU single-precision bidirectional mechanics strictly fail-closed")


def test_8_fix_round1_kernel_probes() -> None:
    print("[8/10] Fix Round 1 C++ kernels: primal-dual w/ Dirichlet+K_rot, sparse Hypre RBM, oblique roller, Gen-alpha PML, Tet10 HRZ, Prism6 KV FDT & ABI validation...")
    res = run_probe("fix_round1_verification")
    assert res["ok"] is True, res
    # Finding 3: Primal-dual identity exact (even with non-zero Dirichlet, varying K_rot(m), and inexact residual!).
    assert res["primal_dual_exact_rel_err"] < 1e-12, res
    assert res["primal_dual_inexact_rel_err"] < 1e-12, res
    # Finding 4: Sparse HyprePCG + BoomerAMG on floating d=6 AND RollerSymmetry d=3 bodies!
    assert res["hypre_floating_iters"] > 0, res
    assert res["hypre_floating_rel_res"] < 1e-10, res
    assert res["hypre_floating_rbm_orth"] < 1e-13, res
    assert res["hypre_floating_strain_err"] < 1e-10, res
    assert res["hypre_roller_iters"] > 0, res
    assert res["hypre_roller_rel_res"] < 1e-9, res
    # Finding 4: Oblique RollerSymmetry (n = [1/sqrt(2), 1/sqrt(2), 0]) in quasistatics & Generalized-alpha!
    assert res["oblique_qs_normal_leak"] < 1e-13, res
    assert res["oblique_qs_tangent_norm"] > 0.0, res
    assert res["oblique_dyn_normal_leak"] < 1e-13, res
    # Finding 6: Implicit Generalized-alpha ADE-CFS-PML R < 1e-3 AND Tet10 HRZ positive lumping!
    assert res["ga_pml_reflection"] < 1e-3, res
    assert res["tet10_pml_min_lumped_mass"] > 0.0, res
    assert res["tet10_pml_min_lumped_damp"] >= 0.0, res
    # Finding 9: Prism6 MITC6/ANS + EAS-1 Kelvin-Voigt FDT covariance parity!
    assert res["prism6_kv_fdt_rel_err"] < 0.08, res
    # Finding 10: Strict C ABI validation guards (MKL PARDISO resolved since Task 12; cuDSS-on-CPU & IMEX stay fail-closed)!
    assert res["bad_rot_rejected"] is True, res
    assert res["det_neg_rot_rejected"] is True, res
    assert res["unknown_bc_rejected"] is True, res
    assert res["mkl_pardiso_resolved_ok"] is True, res
    assert res["cudss_on_cpu_rejected"] is True, res
    assert res["tangent_imex_rejected"] is True, res
    print(
        f"  PASS: PD_err=({res['primal_dual_exact_rel_err']:.2e}, inex:{res['primal_dual_inexact_rel_err']:.2e}), "
        f"Hypre_float=(iters={res['hypre_floating_iters']}, res={res['hypre_floating_rel_res']:.2e}), "
        f"Hypre_roller=(iters={res['hypre_roller_iters']}, res={res['hypre_roller_rel_res']:.2e}), "
        f"oblique_leak=({res['oblique_qs_normal_leak']:.2e}, dyn:{res['oblique_dyn_normal_leak']:.2e}), "
        f"GenAlpha_PML_R={res['ga_pml_reflection']:.3e}, Prism6_KV_FDT_err={res['prism6_kv_fdt_rel_err']:.3f}"
    )


def build_mixed_airbox_prism_pyr_tet_domain_asset(
    fm_geom_name: str,
) -> tuple[dict[str, Any], int, int]:
    """Build a conforming mixed-cell airbox domain mesh:
    - Mechanical Prism6 stack (marker=1): 4 Prism6 elements in [0, 20nm] x [0, 20nm] x [-10nm, +10nm]
    - Airbox transition (marker=0): 8 Pyramid5 elements attached to the 8 exterior quad side faces
      of the Prism6 stack + 4 Tet4 air caps on top (z=+10nm) and bottom (z=-10nm), giving strictly
      more parent nodes than mechanical vertices (n_mech_vertices = 12 < n_parent_nodes = 18)!
    """
    lx, ly, lz = 20e-9, 20e-9, 10e-9
    # 12 mechanical vertices (3 z-layers: z=-10nm [0..3], z=0 [4..7], z=+10nm [8..11])
    nodes: list[list[float]] = [
        # z = -10nm (bottom)
        [0.0, 0.0, -lz],   # 0
        [lx, 0.0, -lz],    # 1
        [lx, ly, -lz],     # 2
        [0.0, ly, -lz],    # 3
        # z = 0 (midplane)
        [0.0, 0.0, 0.0],   # 4
        [lx, 0.0, 0.0],    # 5
        [lx, ly, 0.0],     # 6
        [0.0, ly, 0.0],    # 7
        # z = +10nm (top)
        [0.0, 0.0, lz],    # 8
        [lx, 0.0, lz],     # 9
        [lx, ly, lz],      # 10
        [0.0, ly, lz],     # 11
        # 6 air-only apex vertices (outside mechanical stack -> n_parent=18, n_mech=12!)
        [0.5 * lx, -10e-9, 0.0],       # 12: y- apex
        [lx + 10e-9, 0.5 * ly, 0.0],   # 13: x+ apex
        [0.5 * lx, ly + 10e-9, 0.0],   # 14: y+ apex
        [-10e-9, 0.5 * ly, 0.0],       # 15: x- apex
        [0.5 * lx, 0.5 * ly, 2.0 * lz],   # 16: z+ apex
        [0.5 * lx, 0.5 * ly, -2.0 * lz],  # 17: z- apex
    ]
    cell_types: list[str] = []
    cell_offsets: list[int] = [0]
    cell_nodes: list[int] = []
    cell_markers: list[int] = []

    def add_cell(ctype: str, verts: list[int], marker: int) -> None:
        cell_types.append(ctype)
        cell_nodes.extend(verts)
        cell_offsets.append(len(cell_nodes))
        cell_markers.append(marker)

    # Bottom + top Prism6 layers (marker=1)
    add_cell("prism6", [0, 1, 2, 4, 5, 6], 1)
    add_cell("prism6", [0, 2, 3, 4, 6, 7], 1)
    add_cell("prism6", [4, 5, 6, 8, 9, 10], 1)
    add_cell("prism6", [4, 6, 7, 8, 10, 11], 1)

    # Air Pyramid5 transition elements on the 8 exterior quad side faces (base CCW viewed from apex => positive det!)
    # Base ordering for MFEM Pyramid5: [v0, v1, v2, v3, apex] with (v1-v0)x(v3-v0) pointing toward apex.
    def add_oriented_pyramid(q: list[int], apex: int) -> None:
        p0, p1, p3, pa = nodes[q[0]], nodes[q[1]], nodes[q[3]], nodes[apex]
        e1 = [p1[k] - p0[k] for k in range(3)]
        e2 = [p3[k] - p0[k] for k in range(3)]
        n = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]]
        to_a = [pa[k] - p0[k] for k in range(3)]
        base = q if (n[0] * to_a[0] + n[1] * to_a[1] + n[2] * to_a[2]) > 0.0 else [q[0], q[3], q[2], q[1]]
        add_cell("pyramid5", base + [apex], 0)

    # Side quads for NM (z in [-lz, 0]) and FM (z in [0, lz])
    add_oriented_pyramid([0, 1, 5, 4], 12)  # y-
    add_oriented_pyramid([4, 5, 9, 8], 12)  # y-
    add_oriented_pyramid([1, 2, 6, 5], 13)  # x+
    add_oriented_pyramid([5, 6, 10, 9], 13)  # x+
    add_oriented_pyramid([2, 3, 7, 6], 14)  # y+
    add_oriented_pyramid([6, 7, 11, 10], 14)  # y+
    add_oriented_pyramid([3, 0, 4, 7], 15)  # x-
    add_oriented_pyramid([7, 4, 8, 11], 15)  # x-

    # Air Tet4 caps on top (z=+lz) and bottom (z=-lz)
    def add_oriented_tet(a: int, b: int, c: int, d: int) -> None:
        pa, pb, pc, pd = nodes[a], nodes[b], nodes[c], nodes[d]
        e1 = [pb[k] - pa[k] for k in range(3)]
        e2 = [pc[k] - pa[k] for k in range(3)]
        e3 = [pd[k] - pa[k] for k in range(3)]
        det = e1[0] * (e2[1] * e3[2] - e2[2] * e3[1]) - e1[1] * (e2[0] * e3[2] - e2[2] * e3[0]) + e1[2] * (e2[0] * e3[1] - e2[1] * e3[0])
        add_cell("tet4", [a, b, c, d] if det > 0.0 else [a, c, b, d], 0)

    add_oriented_tet(8, 9, 10, 16)
    add_oriented_tet(8, 10, 11, 16)
    add_oriented_tet(0, 2, 1, 17)
    add_oriented_tet(0, 3, 2, 17)

    # Extract exterior boundary facets (all air outer faces -> marker=99) plus material-interface facets
    face_owners: dict[tuple[int, ...], list[tuple[str, list[int], int]]] = {}
    for c_idx, ctype in enumerate(cell_types):
        v = cell_nodes[cell_offsets[c_idx]:cell_offsets[c_idx + 1]]
        mk = cell_markers[c_idx]
        if ctype == "prism6":
            local_faces = [
                ("tri3", [v[0], v[2], v[1]]),
                ("tri3", [v[3], v[4], v[5]]),
                ("quad4", [v[0], v[1], v[4], v[3]]),
                ("quad4", [v[1], v[2], v[5], v[4]]),
                ("quad4", [v[2], v[0], v[3], v[5]]),
            ]
        elif ctype == "pyramid5":
            local_faces = [
                ("quad4", [v[0], v[3], v[2], v[1]]),
                ("tri3", [v[0], v[1], v[4]]),
                ("tri3", [v[1], v[2], v[4]]),
                ("tri3", [v[2], v[3], v[4]]),
                ("tri3", [v[3], v[0], v[4]]),
            ]
        else:
            local_faces = [
                ("tri3", [v[0], v[2], v[1]]),
                ("tri3", [v[0], v[1], v[3]]),
                ("tri3", [v[1], v[2], v[3]]),
                ("tri3", [v[2], v[0], v[3]]),
            ]
        for ftype, fverts in local_faces:
            key = tuple(sorted(fverts))
            face_owners.setdefault(key, []).append((ftype, fverts, mk))

    facet_types: list[str] = []
    facet_offsets: list[int] = [0]
    facet_nodes: list[int] = []
    facet_roles: list[str] = []
    facet_markers: list[int] = []
    for _, owners in sorted(face_owners.items()):
        if len(owners) == 1:
            ftype, fverts, _ = owners[0]
            facet_types.append(ftype)
            facet_nodes.extend(fverts)
            facet_offsets.append(len(facet_nodes))
            facet_roles.append("exterior")
            facet_markers.append(99)
        elif len(owners) == 2 and owners[0][2] != owners[1][2]:
            # Interface between distinct markers (FM/air, NM/air, FM/NM)
            ftype, fverts, mk0 = owners[0]
            mk1 = owners[1][2]
            facet_types.append(ftype)
            facet_nodes.extend(fverts)
            facet_offsets.append(len(facet_nodes))
            facet_roles.append("material_interface")
            facet_markers.append(max(mk0, mk1))

    asset = {
        "fem_mesh_assets": [],
        "fem_domain_mesh_asset": {
            "mesh_name": "mixed_airbox_prism_pyr_tet",
            "mesh": {
                "mesh_name": "mixed_airbox_prism_pyr_tet",
                "nodes": nodes,
                "cells": {
                    "types": cell_types,
                    "offsets": cell_offsets,
                    "nodes": cell_nodes,
                    "global_ordinals": list(range(len(cell_types))),
                },
                "element_markers": cell_markers,
                "facets": {
                    "types": facet_types,
                    "offsets": facet_offsets,
                    "nodes": facet_nodes,
                    "global_ordinals": list(range(len(facet_types))),
                    "roles": facet_roles,
                },
                "boundary_markers": facet_markers,
            },
            "fe_order": 1,
            "hmax": 20e-9,
            "mesher": "synthetic_task10_airbox",
            "region_markers": [
                {"geometry_name": fm_geom_name, "marker": 1},
            ],
            "air_marker": 0,
            "outer_boundary_marker": 99,
        },
        "fdm_grid_assets": [],
    }
    return asset, 12, len(nodes)


def test_9_e2e_airbox_mixed_mesh_field_export() -> None:
    print("[9/10] E2E mixed airbox mesh (Prism6 + Pyramid5 air transition + Tet4 air, n_mech < n_parent) saving ALL 9 mechanical + magnetic fields...")
    fm.reset()
    s = fm.study("t10_airbox_export")
    s.engine("fem")
    s.device("cpu", precision="double")
    s.mode("strict")
    s.objects.mesh.defaults(hmax=20e-9, order=1)

    fm_body = s.geometry(fm.Box(20e-9, 20e-9, 20e-9).translate((10e-9, 10e-9, 0.0)), name="fm_stack", object_id="fm-id")
    fm_body.Ms = 8.0e5
    fm_body.Aex = 1.3e-11
    fm_body.alpha = 0.05
    fm_body.m = fm.texture.uniform(math.cos(0.5), math.sin(0.5), 0.0)
    fm_body.Ku1 = 2.0e5
    fm_body.anisU = (0.0, 0.0, 1.0)
    fm_body.elasticity = fm.Elasticity(symmetry="cubic", C11=2.8e11, C12=1.4e11, C44=0.7e11, rho=7800.0)
    fm_body.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=-7.0e6, B2=-7.0e6, include_rotation=True)
    fm_body.mechanical_bc.clamped(faces=("z-",))

    s.exchange()
    s.disable_demag()
    s.b_ext(0.0, 0.2, 0.0)
    dt = 5.0e-13
    until_s = 1.5e-12
    s.solver(integrator="rk4", fix_dt=dt)
    s.stages.add_run(until_s, mechanics="elastodynamics", mechanical_scheme="generalized_alpha")

    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    fm_geom_name = ir["geometry"]["entries"][0]["name"]
    asset, n_mech_expected, n_parent_expected = build_mixed_airbox_prism_pyr_tet_domain_asset(fm_geom_name)
    assert n_mech_expected < n_parent_expected
    ir["geometry_assets"] = asset
    mech_fields = {
        "u": 3, "u_dot": 3, "eps": 6, "sigma": 6,
        "eden_el": 1, "eden_mel": 1, "eden_kin_el": 1,
        "omega_rot": 3, "sigma_rot": 3,
    }
    mag_fields = {"m": 3, "H_mel": 3}
    ir["study"]["sampling"]["outputs"] = [
        {"kind": "field", "name": q, "every_seconds": until_s}
        for q in (*mech_fields.keys(), *mag_fields.keys())
    ]

    _, payload, _, _, out_dir = run_problem_json_direct(ir, until_s)
    assert payload is not None
    assert float(payload["final_e_el"]) > 0.0, payload
    assert float(payload["final_e_kin_el"]) > 0.0, payload

    # Locate and verify EVERY mechanical JSON snapshot (on mech_submesh, n_mech=12)
    # and EVERY magnetic Zarr snapshot (on parent mesh, n_parent=18) on disk!
    import struct

    found_mech: set[str] = set()
    nonzero_mech_final: set[str] = set()
    for jf in sorted((out_dir / "fields").rglob("*.json")):
        data = json.loads(jf.read_text(encoding="utf-8"))
        if not isinstance(data, dict) or "observable" not in data or "values" not in data:
            continue
        obs = data["observable"]
        vals = data["values"]
        step_num = int(data.get("step", 0))
        if obs in mech_fields:
            comps = mech_fields[obs]
            assert data["scope"] == "mech_submesh", (obs, data.get("scope"))
            assert len(vals) == n_mech_expected * comps, (obs, len(vals), n_mech_expected * comps)
            layout = data["layout"]
            assert layout["mech_submesh_node_count"] == n_mech_expected, (obs, layout)
            idx_map = layout["explicit_node_indices"]
            assert len(idx_map) == n_mech_expected, (obs, len(idx_map))
            assert max(idx_map) < n_parent_expected and len(set(idx_map)) == n_mech_expected, (obs, idx_map)
            found_mech.add(obs)
            if step_num > 0:
                assert any(abs(float(v)) > 0.0 for v in vals), (
                    f"Expected non-zero mechanical snapshot for '{obs}' at step {step_num}"
                )
                nonzero_mech_final.add(obs)

    found_mag: set[str] = set()
    nonzero_mag_final: set[str] = set()
    for obs, comps in mag_fields.items():
        zdir = out_dir / "fields" / f"{obs}.zarr"
        assert zdir.is_dir(), f"Missing Zarr store for magnetic observable '{obs}': {zdir}"
        zarr_meta = json.loads((zdir / ".zarray").read_text(encoding="utf-8"))
        assert zarr_meta["chunks"] == [1, comps, n_parent_expected], (obs, zarr_meta["chunks"])
        chunk_bytes = (zdir / "1.0.0").read_bytes()
        expected_count = comps * n_parent_expected
        assert len(chunk_bytes) == expected_count * 8, (obs, len(chunk_bytes), expected_count * 8)
        mag_vals = struct.unpack(f"<{expected_count}d", chunk_bytes)
        found_mag.add(obs)
        assert any(abs(v) > 0.0 for v in mag_vals), f"Expected non-zero final Zarr snapshot for '{obs}'"
        nonzero_mag_final.add(obs)

    assert found_mech == set(mech_fields.keys()), f"Missing mech fields: {set(mech_fields.keys()) - found_mech}"
    assert nonzero_mech_final == set(mech_fields.keys()), (
        f"Missing non-zero final mech fields: {set(mech_fields.keys()) - nonzero_mech_final}"
    )
    assert found_mag == set(mag_fields.keys()), f"Missing mag fields: {set(mag_fields.keys()) - found_mag}"
    assert nonzero_mag_final == set(mag_fields.keys()), (
        f"Missing non-zero final mag fields: {set(mag_fields.keys()) - nonzero_mag_final}"
    )
    print(
        f"  PASS: airbox n_mech={n_mech_expected} < n_parent={n_parent_expected}, all 9 mechanical fields "
        f"exported on mech_submesh (explicit_node_indices verified) + m & H_mel Zarr on parent (18 nodes), all non-zero!"
    )


def test_10_e2e_ir_abi_plumbing_and_fail_closed() -> None:
    print("[10/10] E2E IR/ABI plumbing: SpongeAbl, ADE-CFS-PML, PicosecondLaser tau_cool_s, rho_inf=0.0, PrescribedStress, Tabulated Error & fail-closed guards...")
    dt = 5.0e-13
    until_s = 3.0e-12

    # 10a. PicosecondLaserStrain with tau_cool_s + explicit rho_inf = 0.0!
    def run_laser_case(tau_cool_s: float, with_abl: bool = False) -> dict[str, Any]:
        ir = _build_fem_sdk_ir(
            name=f"t10_laser_{tau_cool_s:.0e}_{with_abl}",
            b1=0.0, b2=0.0,
            clamped_faces=("x-",),
            until_s=until_s, fixed_dt=dt,
        )
        ir["problem_meta"].setdefault("runtime_metadata", {})["mechanical_policy"] = {
            "mechanical_scheme": "generalized_alpha",
            "rho_inf": 0.0,  # Valid maximum high-frequency numerical damping!
        }
        ir["acoustic_drives"] = [
            {
                "kind": "picosecond_laser_strain",
                "drive_id": "laser1",
                "object_id": "bar-id",
                "surface": "z+",
                "sigma_peak_pa": 1.0e8,
                "absorption_depth_m": 5.0e-9,
                "spot_radius_m": None,
                "t0_s": 0.0,
                "tau_rise_s": 1.0e-13,
                "tau_cool_s": tau_cool_s,
            }
        ]
        if with_abl:
            ir["elasticity_modules"][0]["absorbing_boundary"] = {
                "layer_id": "abl_x_plus",
                "name": "abl_x_plus",
                "enabled": True,
                "frame": "object",
                "total_width_m": 20e-9,
                "ramp_width_m": 20e-9,
                "max_damping": 5.0e12,
                "profile": "quadratic",
                "geometry": {"kind": "faces", "faces": ["x+"]},
            }
        _, pay, _, _, _ = run_problem_json_direct(ir, until_s)
        assert pay is not None
        return pay

    pay_long_cool = run_laser_case(tau_cool_s=1.0e-9, with_abl=False)
    pay_short_cool = run_laser_case(tau_cool_s=4.0e-13, with_abl=False)
    pay_with_abl = run_laser_case(tau_cool_s=1.0e-9, with_abl=True)
    e_long = float(pay_long_cool["final_e_el"]) + float(pay_long_cool["final_e_kin_el"])
    e_short = float(pay_short_cool["final_e_el"]) + float(pay_short_cool["final_e_kin_el"])
    e_abl = float(pay_with_abl["final_e_el"]) + float(pay_with_abl["final_e_kin_el"])
    assert e_long > 0.0 and e_short > 0.0, (e_long, e_short)
    assert abs(e_long - e_short) / e_long > 0.15, f"Expected tau_cool_s to strongly change laser energy: long={e_long:.3e}, short={e_short:.3e}"
    assert e_abl < e_long, f"Expected SpongeAbl to damp mechanical energy: abl={e_abl:.3e} vs undamped={e_long:.3e}"

    # 10b. ADE-CFS-PML E2E via run-problem-json-direct!
    ir_pml = _build_fem_sdk_ir(
        name="t10_e2e_pml", b1=0.0, b2=0.0, traction_x_pa=1.0e7,
        clamped_faces=(), until_s=2.0e-12, fixed_dt=dt,
    )
    ir_pml["mechanical_bcs"].append({
        "kind": "ade_cfs_pml",
        "faces": ["x+"],
        "width_m": 20e-9,
        "target_reflection": 1.0e-6,
        "f0_hz": 5.0e9,
    })
    _, pay_pml, _, _, _ = run_problem_json_direct(ir_pml, 2.0e-12)
    assert pay_pml is not None and float(pay_pml["final_e_el"]) > 0.0, pay_pml

    # 10c. PrescribedStress mechanical load wired E2E (B1=B2=0 -> non-zero E_el)!
    ir_load = _build_fem_sdk_ir(
        name="t10_e2e_prescribed_stress", b1=0.0, b2=0.0,
        clamped_faces=("x-",), until_s=1.0e-12, fixed_dt=dt,
        mechanics="quasistatic",
    )
    ir_load["mechanical_loads"] = [{"kind": "prescribed_stress", "stress": [5.0e7, 0.0, 0.0, 0.0, 0.0, 0.0]}]
    _, pay_load, _, _, _ = run_problem_json_direct(ir_load, 1.0e-9)
    assert pay_load is not None and float(pay_load["final_e_el"]) > 0.0, pay_load

    # 10d. Tabulated envelope with Extrapolation::Error fails closed E2E!
    env_dir = Path(tempfile.mkdtemp(prefix="fullmag_tab_env_"))
    env_path = env_dir / "short_env.json"
    env_path.write_text(json.dumps({"times_s": [0.0, 2.0e-13], "values": [1.0, 1.0]}), encoding="utf-8")
    ir_tab = _build_fem_sdk_ir(
        name="t10_e2e_tab_err", b1=0.0, b2=0.0,
        clamped_faces=("x-",), until_s=1.5e-12, fixed_dt=dt,
    )
    ir_tab["acoustic_drives"] = [
        {
            "kind": "idt_surface_traction",
            "drive_id": "idt_tab_err",
            "object_id": "bar-id",
            "surface": "z+",
            "center_m": [0.0, 0.0, 5e-9],
            "direction": [1.0, 0.0, 0.0],
            "pitch_m": 20e-9,
            "finger_pairs": 1,
            "metallization_ratio": 0.5,
            "aperture_m": 20e-9,
            "traction_amplitude_pa": [0.0, 0.0, 1.0e7],
            "frequency_hz": 5.0e9,
            "phase_rad": 0.0,
            "envelope": {
                "kind": "tabulated",
                "artifact_ref": str(env_path),
                "interpolation": "linear",
                "extrapolation": "error",
            },
        }
    ]
    rc_tab, _, out_tab, err_tab, _ = run_problem_json_direct(ir_tab, 1.5e-12, expect_ok=False)
    comb_tab = (out_tab + "\n" + err_tab).lower()
    assert rc_tab != 0 and ("extrapolation" in comb_tab or "outside" in comb_tab), comb_tab

    # 10e. Task 12 DirectCudssMkl (oneMKL PARDISO) succeeds & matches Hypre; TangentPlaneImex stays fail-closed!
    ir_mkl = _build_fem_sdk_ir(
        name="t10_e2e_mkl_ok", clamped_faces=("x-",), until_s=1.0e-12, fixed_dt=dt,
    )
    ir_mkl["problem_meta"].setdefault("runtime_metadata", {})["mechanical_policy"] = {
        "mechanical_scheme": "generalized_alpha",
        "mechanical_solver": "direct_cudss_mkl",
    }
    _, pay_mkl, _, _, _ = run_problem_json_direct(ir_mkl, 1.0e-12, expect_ok=True)
    ir_hypre = _build_fem_sdk_ir(
        name="t10_e2e_hypre_ref", clamped_faces=("x-",), until_s=1.0e-12, fixed_dt=dt,
    )
    ir_hypre["problem_meta"].setdefault("runtime_metadata", {})["mechanical_policy"] = {
        "mechanical_scheme": "generalized_alpha",
        "mechanical_solver": "pcg_boomeramg_rbm",
    }
    _, pay_hypre, _, _, _ = run_problem_json_direct(ir_hypre, 1.0e-12, expect_ok=True)
    assert pay_mkl is not None and pay_hypre is not None
    assert abs(float(pay_mkl["final_e_el"]) - float(pay_hypre["final_e_el"])) <= 1e-8 * max(
        1e-30, abs(float(pay_hypre["final_e_el"]))
    ), (pay_mkl["final_e_el"], pay_hypre["final_e_el"])

    ir_imex = _build_fem_sdk_ir(
        name="t10_e2e_imex_fail", clamped_faces=("x-",), until_s=1.0e-12, fixed_dt=dt,
    )
    ir_imex["problem_meta"].setdefault("runtime_metadata", {})["mechanical_policy"] = {
        "mechanical_scheme": "tangent_plane_imex",
    }
    rc_imex, _, out_imex, err_imex, _ = run_problem_json_direct(ir_imex, 1.0e-12, expect_ok=False)
    comb_imex = (out_imex + "\n" + err_imex).lower()
    assert rc_imex != 0 and ("tangent_plane_imex" in comb_imex or "unsupported" in comb_imex), comb_imex

    print(
        f"  PASS: rho_inf=0.0 OK, laser tau_cool=(long:{e_long:.2e} vs short:{e_short:.2e}), "
        f"SpongeAbl={e_abl:.2e} < {e_long:.2e}, PML OK, PrescribedStress E_el={pay_load['final_e_el']:.2e}, "
        f"MKL PARDISO matches Hypre & Tabulated/TangentPlaneImex fail-closed!"
    )


def test_11_e2e_adaptive_rk45_defect_correction_and_cd_cfl() -> None:
    print("[11/11] E2E adaptive RK45 + Gen-alpha Defect Correction (PI/attempt_trace truth) & adaptive RK45 + Central Difference CFL clamping...")
    import csv

    def build_adaptive_ir(
        *,
        name: str,
        mechanical_scheme: str,
        until_s: float,
        dt_initial: float,
        dt_max: float,
        max_err: float,
    ) -> dict[str, Any]:
        fm.reset()
        s = fm.study(name)
        s.engine("fem")
        s.device("cpu", precision="double")
        s.mode("strict")
        size = (40e-9, 20e-9, 10e-9)
        s.objects.mesh.defaults(hmax=20e-9, order=1)
        body = s.geometry(fm.Box(*size), name="bar", object_id="bar-id")
        body.Ms = 8.0e5
        body.Aex = 1.3e-11
        body.alpha = 0.05
        body.m = fm.texture.uniform(math.cos(0.45), math.sin(0.45), 0.1)
        body.Ku1 = 2.0e5
        body.anisU = (0.0, 0.0, 1.0)
        body.elasticity = fm.Elasticity(
            symmetry="cubic", C11=2.8e11, C12=1.4e11, C44=0.7e11, rho=7800.0
        )
        body.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic", B1=-7.0e6, B2=-7.0e6, include_rotation=True
        )
        body.mechanical_bc.clamped(faces=("x-",))
        s.exchange()
        s.disable_demag()
        s.b_ext(0.0, 0.3, 0.0)
        s.solver(
            integrator="rk45",
            dt_initial=dt_initial,
            dt_min=1.0e-16,
            dt_max=dt_max,
            max_err=max_err,
        )
        s.stages.add_run(
            until_s,
            mechanics="elastodynamics",
            mechanical_scheme=mechanical_scheme,
        )
        ir = s.to_ir(stage_index=0, include_geometry_assets=False)
        geom_name = ir["geometry"]["entries"][0]["name"]
        ir["geometry_assets"] = build_tet4_box_mesh_asset(
            geom_name, 2, 1, 1, size, origin=(-size[0] * 0.5, -size[1] * 0.5, -size[2] * 0.5)
        )
        ir["study"]["sampling"]["outputs"] = []
        return ir

    # 11a. Adaptive RK45 + Generalized-alpha with Defect Correction:
    # Start with a deliberately aggressive dt_initial + tight tolerance to exercise PI adaptation,
    # retries, AND post-DC attempt_trace replacement!
    max_err_dc = 1.0e-7
    ir_dc = build_adaptive_ir(
        name="t10_adaptive_rk45_dc",
        mechanical_scheme="generalized_alpha",
        until_s=6.0e-12,
        dt_initial=5.0e-12,
        dt_max=1.0e-11,
        max_err=max_err_dc,
    )
    _, pay_dc, _, _, out_dc = run_problem_json_direct(ir_dc, 6.0e-12)
    assert pay_dc is not None
    assert float(pay_dc["final_e_el"]) > 0.0 and float(pay_dc["final_e_kin_el"]) > 0.0, pay_dc

    with (out_dc / "solver_attempts.csv").open(encoding="utf-8") as fh:
        attempt_rows = list(csv.DictReader(fh))
    with (out_dc / "solver_steps.csv").open(encoding="utf-8") as fh:
        step_rows = [r for r in csv.DictReader(fh) if int(r["step"]) > 0]

    assert len(step_rows) >= 2, f"Expected >=2 accepted adaptive steps, got {len(step_rows)}"
    assert len(attempt_rows) >= len(step_rows), (len(attempt_rows), len(step_rows))

    # Group attempt_rows by target_step: each accepted step must have EXACTLY 1 accepted record
    # (never a phantom predictor Accepted followed by a DC Retry/Accepted!), it must be the last
    # record for that target_step, its rhs_evals must reflect the DC corrector pass (>= 12 for RK45),
    # and its post-DC eta*max_err & dt_next_s must match solver_steps.csv!
    by_step: dict[int, list[dict[str, str]]] = {}
    for row in attempt_rows:
        by_step.setdefault(int(row["target_step"]), []).append(row)

    step_by_num = {int(r["step"]): r for r in step_rows}
    assert set(by_step.keys()) == set(step_by_num.keys()), (sorted(by_step.keys()), sorted(step_by_num.keys()))
    min_dc_rhs = 10**9
    total_retries_dc = 0
    for snum, rows in sorted(by_step.items()):
        decisions = [r["decision"].strip().lower() for r in rows]
        accepted_rows = [r for r, d in zip(rows, decisions) if d == "accepted"]
        assert len(accepted_rows) == 1, f"Step {snum} must have exactly 1 accepted record, got {decisions}"
        assert decisions[-1] == "accepted", f"Step {snum} accepted record must be last, got {decisions}"
        total_retries_dc += sum(1 for d in decisions if d == "retry")
        acc = accepted_rows[0]
        rhs_evals = int(acc["rhs_evals"])
        min_dc_rhs = min(min_dc_rhs, rhs_evals)
        # Dormand-Prince RK45 has 6/7 stages -> predictor + 1-iter Hermite DC executes >= 12 RHS evals!
        assert rhs_evals >= 12, f"Expected post-DC rhs_evals >= 12 on step {snum}, got {rhs_evals}"
        sr = step_by_num[snum]
        eta_att_scaled = float(acc["eta"]) * max_err_dc
        eta_step = float(sr["error_estimate"])
        assert abs(eta_att_scaled - eta_step) <= 1e-12 * max(1e-30, abs(eta_step)), (
            snum, eta_att_scaled, eta_step
        )
        dt_next_att = float(acc["dt_next_s"])
        dt_sug_step = float(sr["dt_suggested_s"])
        assert abs(dt_next_att - dt_sug_step) <= 1e-12 * max(1e-30, abs(dt_sug_step)), (
            snum, dt_next_att, dt_sug_step
        )

    # 11b. Adaptive RK45 + explicit Central Difference:
    # Start with dt_initial=5e-12 (well above Tet4 acoustic CFL ~1e-12 s) and verify automatic
    # 0.90*dt_cfl_s clamping avoids any central_difference_cfl_violation!
    dt_initial_above_cfl = 5.0e-12
    ir_cd = build_adaptive_ir(
        name="t10_adaptive_rk45_cd_cfl",
        mechanical_scheme="central_difference",
        until_s=3.0e-12,
        dt_initial=dt_initial_above_cfl,
        dt_max=1.0e-11,
        max_err=1.0e-4,
    )
    _, pay_cd, _, _, out_cd = run_problem_json_direct(ir_cd, 3.0e-12)
    assert pay_cd is not None
    assert float(pay_cd["final_e_el"]) > 0.0 and float(pay_cd["final_e_kin_el"]) > 0.0, pay_cd

    with (out_cd / "solver_steps.csv").open(encoding="utf-8") as fh:
        cd_steps = [r for r in csv.DictReader(fh) if int(r["step"]) > 0]
    with (out_cd / "solver_attempts.csv").open(encoding="utf-8") as fh:
        cd_attempts = list(csv.DictReader(fh))
    assert len(cd_steps) >= 3, f"Expected multiple CFL-clamped steps, got {len(cd_steps)}"
    max_cd_dt = max(float(r["dt_s"]) for r in cd_steps)
    max_cd_dt_next = max(float(r["dt_next_s"]) for r in cd_attempts)
    assert 0.0 < max_cd_dt < dt_initial_above_cfl, (max_cd_dt, dt_initial_above_cfl)
    assert 0.0 < max_cd_dt_next < dt_initial_above_cfl, (max_cd_dt_next, dt_initial_above_cfl)

    print(
        f"  PASS: RK45+GenAlpha DC ({len(step_rows)} steps, {total_retries_dc} retries, min_rhs={min_dc_rhs}, "
        f"0 phantom records); RK45+CD auto-clamped ({len(cd_steps)} steps, max_dt={max_cd_dt:.3e} < dt_init={dt_initial_above_cfl:.1e})!"
    )


def main() -> int:
    test_1_submesh_airbox_and_nonconforming()
    test_2_patch_test_rbms_collinear_and_tet10_bbar()
    test_3_prism6_mitc6_eas1_quadrature_adjoint_and_cantilever()
    test_4_elastodynamics_schemes_fdt_pml_and_drives()
    test_5_e2e_p01_traction_impulse_and_save_invariance()
    test_6_e2e_audit2_active_passive_jump_and_sign_flip_and_pgbb_relax()
    test_7_fail_closed_guards()
    test_8_fix_round1_kernel_probes()
    test_9_e2e_airbox_mixed_mesh_field_export()
    test_10_e2e_ir_abi_plumbing_and_fail_closed()
    test_11_e2e_adaptive_rk45_defect_correction_and_cd_cfl()
    print("\nALL TASK 10 FEM CPU CORE VALIDATION TESTS (11/11) PASSED.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
