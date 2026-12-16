"""Unit tests for Tasks 1-6 strained vdW curvilinear wrinkle shell Python DSL & IR."""

from __future__ import annotations

import math

import numpy as np
import pytest

import fullmag as fm


@pytest.fixture(autouse=True)
def _reset_fullmag_world():
    fm.reset()
    yield
    fm.reset()


def test_wrinkle_shell_rejects_focal_singularity() -> None:
    """Normal-offset shell violates (h/2)*max|kappa| < 1 when thickness exceeds 2*R_min."""
    with pytest.raises(ValueError, match="focal_singularity"):
        fm.WrinkleShell(
            width=200e-9,
            period_y=100e-9,
            thickness=60e-9,
            profile="80e-9 * exp(-(x / 40e-9)**2)",
        )


def test_wrinkle_shell_cgt_outer_crest_tensile_strain() -> None:
    """Outer crest of a CGT nanowrinkle has positive tensile Kirchhoff-Love strain ~1.3-2.5%."""
    shell = fm.WrinkleShell(
        width=600e-9,
        period_y=200e-9,
        thickness=25e-9,
        profile="50e-9 * exp(-(x**2) / (2.0 * (180e-9)**2))",
        membrane_strain=0.002,
        c13_over_c33=0.25,
    )
    # Outer crest (x=0, z=50nm + 12.5nm = 62.5nm): eps_ss = 0.002 + 12.5*50/180^2 = 0.02129
    eps_top = shell.evaluate_strain(0.0, 0.0, 62.5e-9)
    assert isinstance(eps_top, float)
    assert 0.013 <= eps_top <= 0.025
    expected = 0.002 + 12.5e-9 * (50e-9 / (180e-9**2))
    assert math.isclose(eps_top, expected, rel_tol=1e-6, abs_tol=1e-9)

    # Inner trough at x=0 (z = 50nm - 12.5nm = 37.5nm) is compressive (negative bending)
    eps_bot = shell.evaluate_strain(0.0, 0.0, 37.5e-9)
    expected_bot = 0.002 - 12.5e-9 * (50e-9 / (180e-9**2))
    assert math.isclose(eps_bot, expected_bot, rel_tol=1e-6, abs_tol=1e-9)

    # Out-of-plane Poisson relaxation eps_nn = -(C13/C33) * eps_eff
    eps_nn = shell.evaluate_strain(0.0, 0.0, 62.5e-9, component="nn")
    assert math.isclose(eps_nn, -0.25 * expected, rel_tol=1e-6, abs_tol=1e-9)

    # Top surface elevation matches crest height z0(0) + h/2 and stays above mid-surface
    assert math.isclose(shell.top_surface_z(0.0, 0.0), 62.5e-9, rel_tol=1e-12, abs_tol=1e-15)
    xs = np.linspace(-300e-9, 300e-9, 41)
    z_top = shell.top_surface_z(xs, np.zeros_like(xs))
    z_mid = shell.mid_surface_z(xs, np.zeros_like(xs))
    assert np.all(z_top > z_mid)


def test_wrinkle_shell_ir_round_trip_and_strain_field() -> None:
    shell = fm.WrinkleShell(
        width=600e-9,
        period_y=80e-9,
        thickness=25e-9,
        profile="50e-9 * exp(-(x*x) / (2.0 * (215e-9)**2))",
        membrane_strain=0.0015,
        c13_over_c33=0.25,
        z0=5e-9,
        name="cgt_wrinkle",
    )
    ir = shell.to_ir()
    assert ir == {
        "name": "cgt_wrinkle",
        "kind": "wrinkle_shell",
        "width": 600e-9,
        "period_y": 80e-9,
        "thickness": 25e-9,
        "profile_expr": "50e-9 * exp(-(x*x) / (2.0 * (215e-9)**2))",
        "membrane_strain": 0.0015,
        "c13_over_c33": 0.25,
        "z0": 5e-9,
    }
    strain_field = shell.kirchhoff_love_strain_field()
    strain_ir = strain_field.to_ir()
    assert strain_ir["kind"] == "function"
    assert strain_ir["unit"] == "1"


def test_study_vdw_llb_thermodynamics_and_tip_field_ir_lowering() -> None:
    """End-to-end DSL -> ProblemIR lowering for Tasks 1-6 (LLB + Callen-Callen + DipolarTipField)."""
    fm.reset()
    study = fm.study("cgt_llb_contract")
    study.engine("fem")
    study.device("gpu", precision="double")
    study.mode("strict")
    study.pbc(x=False, y=True, z=False, demag="open")

    shell = fm.WrinkleShell(
        width=600e-9,
        period_y=80e-9,
        thickness=25e-9,
        profile="50e-9 * exp(-(x*x) / (2.0 * (215e-9)**2))",
        membrane_strain=0.0015,
        name="cgt_wrinkle",
    )
    body = study.geometry(shell, name="cgt")
    normal = fm.fields.surface_normal(polarity="outward")
    body.Ms = 1.8e5
    body.Aex = 1.5e-12
    body.A_perp = 1.5e-13
    body.Ku1 = 5.0e4
    body.anisU = normal
    body.Dind = fm.fields.function("5e-5 + 2.5e-4 * exp(-(x*x) / (2.0 * (120e-9)**2))")
    body.dmi_interface_normal = normal
    body.Tc_field = fm.fields.function("61.0 + 65.0 * exp(-(x*x) / (2.0 * (75e-9)**2))")
    body.alpha = 0.05
    body.m = fm.texture.uniform(0.05, 0.0, 0.998749217771909)

    study.exchange()
    study.demag(model="airbox", variant="robin")
    study.llb(
        temperature=75.0,
        spin_s=1.5,
        lambda_damp=0.05,
        mu_at=2.0 * 9.2740100783e-24 * 1.5,
        integrator="heun",
        dt=5.0e-14,
    )
    study.dipolar_tip_field(
        position_m=(0.0, 0.0, 102.5e-9),
        moment_Am2=(0.0, 0.0, -1.5e-16),
        monopole_Am=0.0,
        id="mfm_tip_down",
    )

    ir = study.to_ir(include_geometry_assets=False)
    assert ir["geometry"]["entries"][0]["kind"] == "wrinkle_shell"
    mat = ir["materials"][0]
    assert mat["exchange_stiffness"] == pytest.approx(1.5e-12)
    assert mat["exchange_stiffness_perp"] == pytest.approx(1.5e-13)

    param_names = {entry["parameter"] for entry in ir["material_parameter_fields"]}
    assert {"anisotropy_axis", "dind", "tc"}.issubset(param_names)

    dynamics = ir["study"]["dynamics"]
    assert dynamics["kind"] == "llb"
    assert dynamics["temperature_k"] == pytest.approx(75.0)
    assert dynamics["spin_s"] == pytest.approx(1.5)
    assert dynamics["lambda_damp"] == pytest.approx(0.05)
    assert dynamics["fixed_timestep"] == pytest.approx(5.0e-14)
    assert dynamics["integrator"] == "heun"

    energy_kinds = [term["kind"] for term in ir["energy_terms"]]
    assert "interfacial_dmi" in energy_kinds
    assert "dipolar_tip_field" in energy_kinds
    tip_term = next(t for t in ir["energy_terms"] if t["kind"] == "dipolar_tip_field")
    assert tip_term["id"] == "mfm_tip_down"
    assert tip_term["position_m"] == [0.0, 0.0, 102.5e-9]
    assert tip_term["moment_Am2"] == [0.0, 0.0, -1.5e-16]
    assert tip_term["monopole_Am"] == 0.0


def test_study_callen_callen_thermodynamics_and_fdm_t0_alias() -> None:
    """Level-4A StrainThermodynamicLaw + study.boundary_correction('T0') lower to IR cleanly."""
    fm.reset()
    study = fm.study("cgt_cc_fdm")
    study.engine("fdm")
    study.device("gpu", precision="double")
    study.cell(10e-9, 20e-9, 12.5e-9)
    study.pbc(x=False, y=True, z=False, demag="truncated_images", images=(0, 6, 0))
    study.boundary_correction("T0")

    shell = fm.WrinkleShell(
        width=600e-9,
        period_y=80e-9,
        thickness=25e-9,
        profile="50e-9 * exp(-(x*x) / (2.0 * (215e-9)**2))",
    )
    body = study.geometry(shell, name="cgt")
    body.Ms = 1.8e5
    body.Aex = 1.5e-12
    body.A_perp = fm.fields.function("1.5e-13 + 0.0 * x")
    body.Tc_field = fm.fields.function("61.0 + 65.0 * exp(-(x*x) / (2.0 * (75e-9)**2))")
    body.alpha = 0.05
    body.m = fm.texture.uniform(0.0, 0.0, 1.0)

    study.thermodynamics.scaling = fm.StrainThermodynamicLaw(
        tc0_k=61.0,
        nu_a=1.8,
        nu_k=3.0,
        nu_d=1.8,
        temperature_k=75.0,
        allow_zero_ms=True,
    )

    ir = study.to_ir(include_geometry_assets=False)
    assert ir["backend_policy"]["discretization_hints"]["fdm"]["boundary_correction"] == "volume"
    thermo = ir["thermodynamics"]
    assert thermo["allow_zero_ms"] is True
    assert thermo["scaling"]["tc0_k"] == pytest.approx(61.0)
    assert thermo["scaling"]["temperature_k"] == pytest.approx(75.0)
    assert thermo["scaling"]["nu_a"] == pytest.approx(1.8)
    param_names = {entry["parameter"] for entry in ir["material_parameter_fields"]}
    assert {"aex_perp", "tc"}.issubset(param_names)


def test_wrinkle_shell_periodic_occ_mesh_when_gmsh_available() -> None:
    """OCC periodic shell mesh matches y = +/- period_y/2 seam nodes conformally."""
    pytest.importorskip("gmsh")
    from fullmag.meshing.gmsh_bridge import MeshOptions, generate_mesh

    shell = fm.WrinkleShell(
        width=300e-9,
        period_y=80e-9,
        thickness=25e-9,
        profile="30e-9 * exp(-(x*x) / (2.0 * (120e-9)**2))",
        name="wrinkle_occ_test",
    )
    mesh = generate_mesh(
        shell,
        hmax=20e-9,
        order=1,
        options=MeshOptions(
            periodic_pair_ids=["y_faces"],
            algorithm_2d=6,
            algorithm_3d=1,
            compute_quality=False,
            per_element_quality=False,
        ),
    )
    assert len(mesh.nodes) > 0
    assert len(mesh.elements) > 0
    assert len(mesh.periodic_node_pairs) > 0
    # Verify every periodic node pair matches in (x, z) and shifts by exact period_y
    nodes = np.asarray(mesh.nodes, dtype=np.float64)
    for pair in mesh.periodic_node_pairs:
        idx_a = int(pair["node_a"])
        idx_b = int(pair["node_b"])
        dx = abs(nodes[idx_b, 0] - nodes[idx_a, 0])
        dy = abs(abs(nodes[idx_b, 1] - nodes[idx_a, 1]) - 80e-9)
        dz = abs(nodes[idx_b, 2] - nodes[idx_a, 2])
        assert dx < 1e-11
        assert dy < 1e-11
        assert dz < 1e-11


def test_wrinkle_shell_shared_periodic_airbox_domain_mesh() -> None:
    """Full Fig. 2g shared airbox + periodic y_faces WrinkleShell domain mesh builds cleanly."""
    pytest.importorskip("gmsh")

    fm.reset()
    study = fm.study("wrinkle_periodic_airbox_mesh")
    study.engine("fem")
    study.device("gpu", precision="double")
    study.pbc(x=False, y=True, z=False, demag="open")
    study.universe(
        mode="auto",
        size=(400e-9, 80e-9, 180e-9),
        center=(0.0, 0.0, 20e-9),
        padding=(0.0, 0.0, 0.0),
    )
    study.universe.mesh(maximum_element_size=50e-9)
    periodic_bc = fm.PeriodicBC(["y_faces"]).to_ir()
    study.objects.mesh.defaults(
        periodic_pair_ids=periodic_bc["pair_ids"],
        algorithm_2d=6,
        algorithm_3d=1,
        compute_quality=False,
        per_element_quality=False,
    )
    shell = fm.WrinkleShell(
        width=240e-9,
        period_y=80e-9,
        thickness=25e-9,
        profile="30e-9 * exp(-(x*x) / (2.0 * (100e-9)**2))",
        name="cgt_wrinkle",
    )
    body = study.geometry(shell, name="cgt")
    body.Ms = 1.8e5
    body.Aex = 1.5e-12
    body.A_perp = 1.5e-13
    body.alpha = 0.05
    body.m = fm.texture.uniform(0.0, 0.0, 1.0)
    body.mesh(maximum_element_size=25e-9, minimum_element_size=12e-9, order=1)
    study.demag(model="airbox", variant="robin")
    study.build_domain_mesh()

    ir = study.to_ir(include_geometry_assets=True)
    mesh_assets = ir.get("geometry_assets") or {}
    assert mesh_assets, "build_domain_mesh must populate geometry_assets"

