from __future__ import annotations

import copy
import inspect
import json
import math
from pathlib import Path

import numpy as np
import pytest

import fullmag as fm
from fullmag.runtime.loader import load_problem_from_script
from fullmag.runtime.scene_document import (
    build_builder_from_scene_document,
    build_scene_document_from_builder,
)
from fullmag.runtime.scene_document_ir import scene_document_to_problem_ir
from fullmag.runtime.script_builder import (
    export_builder_draft,
    render_loaded_problem_as_script,
    render_scene_document_as_script,
)
from fullmag.runtime.script_builder.domains.stages import _stage_signature


def _norm_ir_for_roundtrip(ir: dict[str, object]) -> dict[str, object]:
    """Extract canonical physics/mechanics fields insensitive to temp script paths."""
    return {
        "magnets": ir.get("magnets"),
        "physics_objects": ir.get("physics_objects"),
        "elasticity_modules": ir.get("elasticity_modules"),
        "magnetoelastic_modules": ir.get("magnetoelastic_modules"),
        "acoustic_drives": ir.get("acoustic_drives"),
        "mechanical_bcs": ir.get("mechanical_bcs"),
        "study": ir.get("study"),
    }


def _hexagonal_energy_density_analytic(
    *,
    b1: float,
    b2: float,
    b3: float,
    b4: float,
    m: tuple[float, float, float],
    strain_voigt: tuple[float, float, float, float, float, float],
) -> float:
    """Reference hexagonal magnetoelastic energy density (02 §3.5.1 eq. 471-473)."""
    e11, e22, e33, g23, g13, g12 = strain_voigt
    m1, m2, m3 = m
    return (
        b1 * (e11 * m1 * m1 + g12 * m1 * m2 + e22 * m2 * m2 - (e11 + e22) / 3.0)
        + b2 * (e11 + e22) * (m3 * m3 - 1.0 / 3.0)
        + b3 * e33 * (m3 * m3 - 1.0 / 3.0)
        + b4 * (g13 * m1 * m3 + g23 * m2 * m3)
    )


def test_yig_ggg_bilayer_orientation_default_damping_and_modules() -> None:
    fm.reset()
    study = fm.study("yig_ggg_bilayer")
    study.engine("fem")
    study.mode("strict")

    ggg = study.solid(
        fm.Box(8.0e-6, 1.0e-6, 1.5e-6).translate((0.0, 0.0, -0.75e-6)),
        name="GGG_substrate",
        object_id="ggg-id",
    )
    yig = study.geometry(
        fm.Box(6.0e-6, 1.0e-6, 100e-9).translate((0.0, 0.0, 50e-9)),
        name="YIG_film",
        object_id="yig-id",
    )
    yig.Ms = 140e3
    yig.Aex = 3.7e-12
    yig.alpha = 2.0e-4
    yig.m = fm.texture.uniform(1.0, 0.0, 0.0)

    orient_111 = fm.CrystalOrientation.miller(x=(1, -1, 0), z=(1, 1, 1))
    rot = np.asarray(orient_111.to_ir(), dtype=float)
    assert rot.shape == (3, 3)
    assert np.allclose(rot.T @ rot, np.eye(3), atol=1e-15, rtol=0.0)
    assert abs(float(np.linalg.det(rot)) - 1.0) <= 1e-15
    x_hat = np.array([1.0, -1.0, 0.0]) / math.sqrt(2.0)
    z_hat = np.array([1.0, 1.0, 1.0]) / math.sqrt(3.0)
    assert np.allclose(rot @ x_hat, np.array([1.0, 0.0, 0.0]), atol=1e-15)
    assert np.allclose(rot @ z_hat, np.array([0.0, 0.0, 1.0]), atol=1e-15)

    # Default damping MUST be strictly zero / MechanicalDampingIR::None.
    yig.elasticity = fm.Elasticity(
        symmetry="cubic",
        rho=5170.0,
        C11=269.0e9,
        C12=107.7e9,
        C44=76.4e9,
        crystal_axes=orient_111,
    )
    ggg.elasticity = fm.Elasticity(
        symmetry="cubic",
        rho=7080.0,
        C11=285.7e9,
        C12=114.9e9,
        C44=90.2e9,
        crystal_axes=orient_111,
        damping=fm.KelvinVoigtDamping.from_fQ(
            fQ_longitudinal=3.0e13,
            fQ_transverse=1.5e13,
        ),
    )
    yig.elasticity.absorbing_boundary(
        total_width=800e-9,
        ramp_width=650e-9,
        target_reflection=1e-4,
        faces=("x+", "x-"),
        profile="smootherstep",
    )
    yig.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic",
        name="yig_mel",
        B1=3.48e5,
        B2=6.96e5,
        include_rotation=True,
        anisotropy_reference="stress_free",
    )
    ggg.mechanical_bc.clamped(faces=("z-",))
    study.acoustic_drives.add_idt(
        drive_id="idt-left",
        target=ggg,
        surface="z+",
        center_m=(-3.2e-6, 0.0, 0.0),
        direction=(1.0, 0.0, 0.0),
        pitch_m=250e-9,
        finger_pairs=4,
        metallization_ratio=0.5,
        aperture_m=800e-9,
        traction_amplitude_pa=(2.0e6, 0.0, 5.0e6),
        frequency_hz=4.5e9,
        phase_rad=0.25,
        envelope=fm.PulseEnvelope(amplitude=1.0, t_on_s=0.0, t_off_s=4.0e-9),
    )

    ir = study.to_ir(include_geometry_assets=False)

    # Non-magnetic solid object serialized as physics_objects[].type == "solid"
    physics_objects = {obj["object_id"]: obj for obj in ir["physics_objects"]}
    assert physics_objects["ggg-id"]["type"] == "solid"
    assert physics_objects["ggg-id"]["name"] == "GGG_substrate"

    elasticity_by_obj = {m["object_id"]: m for m in ir["elasticity_modules"]}
    assert set(elasticity_by_obj) == {"yig-id", "ggg-id"}
    assert elasticity_by_obj["yig-id"]["damping"] == {"kind": "none"}
    assert elasticity_by_obj["yig-id"]["thermal_bath_enabled"] is False
    assert elasticity_by_obj["yig-id"]["absorbing_boundary"] is not None
    assert elasticity_by_obj["yig-id"]["absorbing_boundary"]["geometry"] == {
        "kind": "faces",
        "faces": ["x+", "x-"],
    }

    ggg_damp = elasticity_by_obj["ggg-id"]["damping"]
    assert ggg_damp["kind"] == "kelvin_voigt"
    visc = ggg_damp["viscosity_voigt_pa_s"]
    assert len(visc) == 21
    assert math.isclose(visc[0], 285.7e9 / (2.0 * math.pi * 3.0e13), rel_tol=1e-12)
    assert math.isclose(visc[15], 90.2e9 / (2.0 * math.pi * 1.5e13), rel_tol=1e-12)

    assert len(ir["magnetoelastic_modules"]) == 1
    mel = ir["magnetoelastic_modules"][0]
    assert mel["object_id"] == "yig-id"
    assert mel["law"] == {"kind": "cubic", "name": "yig_mel", "b1": 3.48e5, "b2": 6.96e5}
    assert mel["include_lattice_rotation"] is True
    assert mel["include_shape_rotation"] is False
    assert mel["include_barnett_gyromagnetic"] is False
    assert mel["anisotropy_reference"] == "stress_free"

    assert len(ir["mechanical_bcs"]) == 1
    assert ir["mechanical_bcs"][0] == {"kind": "clamped", "surface": "ggg-id:z-"}

    assert len(ir["acoustic_drives"]) == 1
    idt = ir["acoustic_drives"][0]
    assert idt["kind"] == "idt_surface_traction"
    assert idt["drive_id"] == "idt-left"
    assert idt["object_id"] == "ggg-id"
    assert idt["pitch_m"] == 250e-9
    assert idt["finger_pairs"] == 4
    assert idt["metallization_ratio"] == 0.5
    assert idt["aperture_m"] == 800e-9
    assert idt["frequency_hz"] == 4.5e9
    assert idt["phase_rad"] == 0.25
    assert idt["envelope"] == {
        "kind": "pulse",
        "amplitude": 1.0,
        "t_on_s": 0.0,
        "t_off_s": 4.0e-9,
    }

    # Physics graph nodes and elasticity -> magnetoelastic edge
    graph_modules = {m["kind"] for m in ir["physics_graph"]["modules"]}
    assert {"elasticity", "magnetoelastic", "acoustic_drive"}.issubset(graph_modules)
    graph_edges = ir["physics_graph"]["edges"]
    assert any(
        edge["kind"] == "elasticity_to_magnetoelastic"
        and edge["status"] == "active"
        for edge in graph_edges
    )


def test_co_linbo3_hexagonal_b4_roundtrip_and_energy_sensitivity(tmp_path: Path) -> None:
    def _build_and_roundtrip_co_linbo3(b4_value: float, tag: str) -> tuple[dict[str, object], float]:
        script = f"""import fullmag as fm

study = fm.study("co_linbo3_{tag}")
study.engine("fem")
study.mode("strict")

ln = study.solid(
    fm.Box(2.0e-6, 1.0e-6, 500e-9).translate((0.0, 0.0, -250e-9)),
    name="LiNbO3",
    object_id="linbo3-id",
)
co = study.geometry(
    fm.Box(1.5e-6, 1.0e-6, 40e-9).translate((0.0, 0.0, 20e-9)),
    name="Co_hcp",
    object_id="co-id",
)
co.Ms = 1.4e6
co.Aex = 3.0e-11
co.alpha = 0.01
co.m = fm.texture.uniform(0.7071067811865476, 0.0, 0.7071067811865476)

ln.elasticity = fm.Elasticity(
    symmetry="trigonal_3m",
    rho=4647.0,
    C11=203.0e9,
    C12=53.0e9,
    C13=75.0e9,
    C14=9.0e9,
    C33=245.0e9,
    C44=60.0e9,
    damping=fm.RayleighDamping(alpha_r_per_s=1.0e6, beta_r_s=2.0e-14),
)
co.elasticity = fm.Elasticity(
    symmetry="hexagonal",
    rho=8900.0,
    C11=307.0e9,
    C12=165.0e9,
    C13=103.0e9,
    C33=358.0e9,
    C44=75.5e9,
)
co.magnetoelastic = fm.MagnetoelasticCoupling(
    kind="hexagonal",
    name="co_hex_{tag}",
    B1=-8.1e6,
    B2=-29.0e6,
    B3=28.2e6,
    B4={b4_value!r},
    include_rotation=True,
    anisotropy_reference="clamped",
)
ln.mechanical_bc.clamped(faces=("z-",))
study.stages.add_relax(stage_id="relax_eq", dt=1e-13, mechanics="quasistatic", elastic_rtol=1e-11)
"""
        path = tmp_path / f"co_linbo3_{tag}.py"
        path.write_text(script, encoding="utf-8")
        loaded = load_problem_from_script(path, lightweight_assets=True)
        builder = export_builder_draft(loaded)
        scene = build_scene_document_from_builder(builder)
        exported_script = render_scene_document_as_script(scene)

        reloaded_path = tmp_path / f"co_linbo3_{tag}_reloaded.py"
        reloaded_path.write_text(exported_script, encoding="utf-8")
        reloaded = load_problem_from_script(reloaded_path, lightweight_assets=True)
        ir = reloaded.stages[0].problem.to_ir(include_geometry_assets=False)

        # Verify trigonal_3m C14 != 0 survives verbatim
        el_by_obj = {m["object_id"]: m for m in ir["elasticity_modules"]}
        assert el_by_obj["linbo3-id"]["stiffness"]["symmetry"] == "trigonal3m"
        assert el_by_obj["linbo3-id"]["stiffness"]["c14_pa"] == pytest.approx(9.0e9, rel=1e-15)
        assert el_by_obj["linbo3-id"]["damping"] == {
            "kind": "rayleigh",
            "alpha_r_per_s": 1.0e6,
            "beta_r_s": 2.0e-14,
        }
        assert el_by_obj["co-id"]["stiffness"]["symmetry"] == "hexagonal"
        assert el_by_obj["co-id"]["damping"] == {"kind": "none"}

        # Evaluate reloaded hexagonal coupling energy density at pure xz shear + m_x * m_z != 0
        mel_module = reloaded.stages[0].problem.magnetoelastic_modules[0]
        m_vec = (1.0 / math.sqrt(2.0), 0.0, 1.0 / math.sqrt(2.0))
        eps_xz = 1.0e-4
        strain_voigt = (0.0, 0.0, 0.0, 0.0, 2.0 * eps_xz, 0.0)
        energy = mel_module.coupling.energy_density(m_vec, strain_voigt)
        return ir, energy

    ir_a, energy_a = _build_and_roundtrip_co_linbo3(-2.5e7, "a")
    ir_b, energy_b = _build_and_roundtrip_co_linbo3(+1.5e7, "b")

    law_a = ir_a["magnetoelastic_modules"][0]["law"]
    law_b = ir_b["magnetoelastic_modules"][0]["law"]
    assert law_a["kind"] == "hexagonal"
    assert law_b["kind"] == "hexagonal"
    assert law_a["b4_pa"] == pytest.approx(-2.5e7, rel=1e-15)
    assert law_b["b4_pa"] == pytest.approx(+1.5e7, rel=1e-15)
    assert law_a["b4_pa"] != law_b["b4_pa"]

    # Check exact analytic B4 sensitivity: e_mel = 2 * B4 * eps_xz * m_x * m_z
    m_vec = (1.0 / math.sqrt(2.0), 0.0, 1.0 / math.sqrt(2.0))
    strain_voigt = (0.0, 0.0, 0.0, 0.0, 2.0e-4, 0.0)
    expected_a = _hexagonal_energy_density_analytic(
        b1=-8.1e6, b2=-29.0e6, b3=28.2e6, b4=-2.5e7, m=m_vec, strain_voigt=strain_voigt
    )
    expected_b = _hexagonal_energy_density_analytic(
        b1=-8.1e6, b2=-29.0e6, b3=28.2e6, b4=+1.5e7, m=m_vec, strain_voigt=strain_voigt
    )
    assert energy_a == pytest.approx(expected_a, rel=1e-12)
    assert energy_b == pytest.approx(expected_b, rel=1e-12)
    assert energy_a != energy_b
    assert (energy_b - energy_a) == pytest.approx(
        2.0 * (1.5e7 - (-2.5e7)) * 1.0e-4 * 0.5, rel=1e-12
    )


def test_lazy_lambda_to_b1_b2_conversion_sign_and_missing_elasticity_error() -> None:
    fm.reset()
    study = fm.study("lazy_lambda_sign")
    film = study.geometry(fm.Box(100e-9, 100e-9, 10e-9), name="film", object_id="film-id")
    film.Ms = 800e3
    film.Aex = 13e-12
    film.alpha = 0.01

    # Assign magnetoelastic BEFORE elasticity to prove lazy resolution in to_ir().
    film.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic",
        lambda_100=20.0e-6,
        lambda_111=10.0e-6,
    )
    film.elasticity = fm.Elasticity(
        symmetry="cubic",
        rho=5170.0,
        C11=250.0e9,
        C12=150.0e9,
        C44=80.0e9,
    )

    ir = study.to_ir(include_geometry_assets=False)
    law = ir["magnetoelastic_modules"][0]["law"]
    assert law["kind"] == "cubic"
    # Review Focus #2: B1 = -3/2 * lambda_100 * (C11 - C12) = -3.0e6 Pa < 0
    assert law["b1"] == pytest.approx(-3.0e6, rel=1e-12)
    assert law["b1"] < 0.0
    # B2 = -3 * lambda_111 * C44 = -2.4e6 Pa < 0
    assert law["b2"] == pytest.approx(-2.4e6, rel=1e-12)
    assert law["b2"] < 0.0

    # Missing .elasticity when lambda_100 is given MUST raise a clear ValueError in to_ir().
    fm.reset()
    study_missing = fm.study("missing_elasticity")
    film2 = study_missing.geometry(fm.Box(100e-9, 100e-9, 10e-9), name="film2", object_id="film2-id")
    film2.Ms = 800e3
    film2.Aex = 13e-12
    film2.alpha = 0.01
    film2.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic",
        lambda_100=20.0e-6,
        lambda_111=10.0e-6,
    )
    with pytest.raises(ValueError, match="elasticity"):
        study_missing.to_ir(include_geometry_assets=False)


def test_born_cholesky_positivity_all_seven_symmetries() -> None:
    # 1. Isotropic
    iso = fm.Elasticity(symmetry="isotropic", rho=7800.0, E=200e9, nu=0.3)
    assert iso.stiffness_to_ir()["symmetry"] == "isotropic"
    with pytest.raises(ValueError):
        fm.Elasticity(symmetry="isotropic", rho=7800.0, E=200e9, nu=0.55)

    # 2. Cubic
    cub = fm.Elasticity(symmetry="cubic", rho=5170.0, C11=269e9, C12=107.7e9, C44=76.4e9)
    assert cub.stiffness_to_ir()["symmetry"] == "cubic"
    with pytest.raises(ValueError):
        fm.Elasticity(symmetry="cubic", rho=5170.0, C11=100e9, C12=120e9, C44=50e9)

    # 3. Hexagonal
    hx = fm.Elasticity(
        symmetry="hexagonal", rho=8900.0, C11=307e9, C12=165e9, C13=103e9, C33=358e9, C44=75.5e9
    )
    assert hx.stiffness_to_ir()["symmetry"] == "hexagonal"
    with pytest.raises(ValueError):
        fm.Elasticity(
            symmetry="hexagonal", rho=8900.0, C11=100e9, C12=50e9, C13=100e9, C33=100e9, C44=50e9
        )

    # 4. Trigonal 3m (Born condition: (C11 - C12) * C44 > 2 * C14^2)
    tri = fm.Elasticity(
        symmetry="trigonal_3m",
        rho=4647.0,
        C11=203e9,
        C12=53e9,
        C13=75e9,
        C14=9e9,
        C33=245e9,
        C44=60e9,
    )
    assert tri.stiffness_to_ir()["symmetry"] == "trigonal3m"
    with pytest.raises(ValueError):
        fm.Elasticity(
            symmetry="trigonal_3m",
            rho=4647.0,
            C11=203e9,
            C12=53e9,
            C13=75e9,
            C14=90e9,  # 2*C14^2 = 16200e18 > (150e9)*(60e9) = 9000e18
            C33=245e9,
            C44=60e9,
        )

    # 5. Tetragonal 4/mmm
    tet = fm.Elasticity(
        symmetry="tetragonal_4mmm",
        rho=7500.0,
        C11=220e9,
        C12=100e9,
        C13=90e9,
        C33=240e9,
        C44=70e9,
        C66=80e9,
    )
    assert tet.stiffness_to_ir()["symmetry"] == "tetragonal4mmm"
    with pytest.raises(ValueError):
        fm.Elasticity(
            symmetry="tetragonal_4mmm",
            rho=7500.0,
            C11=100e9,
            C12=50e9,
            C13=120e9,
            C33=100e9,
            C44=70e9,
            C66=80e9,
        )

    # 6. Orthorhombic
    ortho = fm.Elasticity(
        symmetry="orthorhombic",
        rho=6000.0,
        C11=200e9,
        C12=60e9,
        C13=50e9,
        C22=210e9,
        C23=55e9,
        C33=220e9,
        C44=70e9,
        C55=75e9,
        C66=80e9,
    )
    assert ortho.stiffness_to_ir()["symmetry"] == "orthorhombic"
    with pytest.raises(ValueError):
        fm.Elasticity(
            symmetry="orthorhombic",
            rho=6000.0,
            C11=100e9,
            C12=95e9,
            C13=95e9,
            C22=100e9,
            C23=95e9,
            C33=100e9,
            C44=70e9,
            C55=75e9,
            C66=-10e9,
        )

    # 7. General anisotropic (21 upper-triangular Voigt entries)
    spd_21 = [
        200e9, 50e9, 40e9, 5e9, 0.0, 0.0,
        210e9, 45e9, -5e9, 0.0, 0.0,
        220e9, 0.0, 0.0, 0.0,
        70e9, 0.0, 0.0,
        75e9, 5e9,
        80e9,
    ]
    aniso = fm.Elasticity(symmetry="anisotropic", rho=5500.0, voigt_21=spd_21)
    assert aniso.stiffness_to_ir()["symmetry"] == "anisotropic_voigt21"
    non_spd_21 = list(spd_21)
    non_spd_21[1] = 250e9  # C12 > sqrt(C11 * C22) => violates Cholesky SPD
    with pytest.raises(ValueError):
        fm.Elasticity(symmetry="anisotropic", rho=5500.0, voigt_21=non_spd_21)


def test_solid_handle_rejects_magnetoelastic_assignment() -> None:
    fm.reset()
    study = fm.study("solid_rejection")
    ggg = study.solid(fm.Box(1e-6, 1e-6, 1e-6), name="GGG", object_id="ggg-id")
    assert not hasattr(ggg, "magnetoelastic")
    with pytest.raises((TypeError, AttributeError, ValueError)):
        ggg.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=3.48e5, B2=6.96e5)


def test_picosecond_strain_drive_and_stage_mechanics_api_backward_compat() -> None:
    fm.reset()
    study = fm.study("stages_and_drives")
    sub = study.solid(fm.Box(1e-6, 1e-6, 500e-9).translate((0, 0, -250e-9)), name="sub", object_id="sub-id")
    film = study.geometry(fm.Box(1e-6, 1e-6, 50e-9).translate((0, 0, 25e-9)), name="film", object_id="film-id")
    film.Ms = 800e3
    film.Aex = 13e-12
    film.alpha = 0.01
    film.m = fm.texture.uniform(1.0, 0.0, 0.0)
    sub.elasticity = fm.Elasticity(symmetry="isotropic", rho=7000.0, E=200e9, nu=0.3)
    film.elasticity = fm.Elasticity(symmetry="cubic", rho=8900.0, C11=250e9, C12=150e9, C44=80e9)
    film.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=-3.0e6, B2=-2.4e6)

    study.acoustic_drives.add_picosecond_strain(
        drive_id="laser-pump",
        target=film,
        surface="z+",
        sigma_peak_pa=-1.2e9,
        absorption_depth_m=15e-9,
        spot_radius_m=200e-9,
        t0_s=0.5e-12,
        tau_rise_s=0.1e-12,
        tau_cool_s=50e-12,
    )

    # Backward compatibility: add_run() without until still raises TypeError
    with pytest.raises(TypeError, match="until"):
        study.stages.add_run()

    study.stages.add_relax(
        stage_id="relax_coupled",
        dt=1e-13,
        mechanics="quasistatic",
        elastic_rtol=1e-11,
        mechanical_solver="iterative",
    )
    study.stages.add_run(
        2.0e-9,
        stage_id="run_coupled",
        mechanics="elastodynamics",
        mechanical_scheme="verlet",
        mechanical_solver="direct",
    )
    study.stages.add_eigenmodes(
        stage_id="eigen_coupled",
        count=8,
        target="nearest",
        target_frequency=5.0e9,
        include_mechanics=True,
    )
    study.stages.add_frequency_response(
        frequencies_hz=[4.0e9, 4.5e9, 5.0e9],
        include_mechanics=True,
    )

    ir_relax = study.to_ir(stage_index=0, include_geometry_assets=False)
    assert ir_relax["study"]["kind"] == "relaxation"
    assert ir_relax["study"]["mechanics"] == {
        "kind": "quasistatic_elasticity",
        "max_picard_iterations": 50,
        "picard_tolerance": 1e-11,
    }
    assert ir_relax["acoustic_drives"] == [
        {
            "kind": "picosecond_laser_strain",
            "drive_id": "laser-pump",
            "object_id": "film-id",
            "surface": "z+",
            "sigma_peak_pa": -1.2e9,
            "absorption_depth_m": 15e-9,
            "spot_radius_m": 200e-9,
            "t0_s": 0.5e-12,
            "tau_rise_s": 0.1e-12,
            "tau_cool_s": 50e-12,
        }
    ]

    ir_run = study.to_ir(stage_index=1, include_geometry_assets=False)
    assert ir_run["study"]["kind"] == "time_evolution"
    assert ir_run["study"]["mechanics"] == {"kind": "elastodynamics"}

    ir_eigen = study.to_ir(stage_index=2, include_geometry_assets=False)
    assert ir_eigen["study"]["kind"] == "eigenmodes"
    assert ir_eigen["study"]["target"] == {"kind": "nearest", "frequency_hz": 5.0e9}
    assert ir_eigen["study"]["include_mechanics"] is True

    ir_freq = study.to_ir(stage_index=3, include_geometry_assets=False)
    assert ir_freq["study"]["kind"] == "frequency_response"
    assert ir_freq["study"]["include_mechanics"] is True


def test_full_lossless_study_scene_document_script_exec_roundtrip(tmp_path: Path) -> None:
    source_script = """import fullmag as fm

study = fm.study("yig_ggg_roundtrip")
study.engine("fem")
study.mode("strict")

ggg = study.solid(
    fm.Box(8.0e-6, 1.0e-6, 1.5e-6).translate((0.0, 0.0, -0.75e-6)),
    name="GGG_substrate",
    object_id="ggg-id",
)
yig = study.geometry(
    fm.Box(6.0e-6, 1.0e-6, 100e-9).translate((0.0, 0.0, 50e-9)),
    name="YIG_film",
    object_id="yig-id",
)
yig.Ms = 140e3
yig.Aex = 3.7e-12
yig.alpha = 2.0e-4
yig.m = fm.texture.uniform(0.6, 0.8, 0.0)

orient = fm.CrystalOrientation.miller(x=(1, -1, 0), z=(1, 1, 1))
yig.elasticity = fm.Elasticity(
    symmetry="cubic",
    rho=5170.0,
    C11=269.0e9,
    C12=107.7e9,
    C44=76.4e9,
    crystal_axes=orient,
    damping=fm.KelvinVoigtDamping.from_fQ(fQ_longitudinal=2.5e13, fQ_transverse=2.5e13),
)
yig.elasticity.absorbing_boundary(
    total_width=800e-9,
    ramp_width=650e-9,
    target_reflection=1e-4,
    faces=("x+", "x-"),
    profile="smootherstep",
)
ggg.elasticity = fm.Elasticity(
    symmetry="cubic",
    rho=7080.0,
    C11=285.7e9,
    C12=114.9e9,
    C44=90.2e9,
    crystal_axes=orient,
)
yig.magnetoelastic = fm.MagnetoelasticCoupling(
    kind="cubic",
    name="yig_cubic_mel",
    B1=3.48e5,
    B2=6.96e5,
    include_rotation=True,
    anisotropy_reference="stress_free",
)
ggg.mechanical_bc.clamped(faces=("z-",))
study.acoustic_drives.add_idt(
    drive_id="idt-left",
    target=ggg,
    surface="z+",
    center_m=(-3.2e-6, 0.0, 0.0),
    direction=(1.0, 0.0, 0.0),
    pitch_m=250e-9,
    finger_pairs=4,
    metallization_ratio=0.5,
    aperture_m=800e-9,
    traction_amplitude_pa=(2.0e6, 0.0, 5.0e6),
    frequency_hz=4.5e9,
    phase_rad=0.0,
    envelope=fm.PulseEnvelope(amplitude=1.0, t_on_s=0.0, t_off_s=3.0e-9),
)
study.acoustic_drives.add_picosecond_strain(
    drive_id="pump-1",
    target=yig,
    surface="z+",
    sigma_peak_pa=-5.0e8,
    absorption_depth_m=20e-9,
    spot_radius_m=None,
    t0_s=1.0e-12,
    tau_rise_s=0.2e-12,
    tau_cool_s=40e-12,
)
study.b_ext(0.085, theta=90.0, phi=45.0)
study.solver(fix_dt=1e-13)
study.stages.add_relax(
    stage_id="relax_coupled",
    algorithm="llg_overdamped",
    tolA=1e-2,
    dt=1e-13,
    mechanics="quasistatic",
    elastic_rtol=1e-10,
    mechanical_solver="auto",
)
study.stages.add_run(
    8.0e-9,
    stage_id="saw_propagation",
    mechanics="elastodynamics",
    mechanical_scheme="verlet",
    mechanical_solver="iterative",
)
study.stages.add_eigenmodes(
    stage_id="magnon_polaron",
    count=12,
    target="nearest",
    target_frequency=4.5e9,
    include_mechanics=True,
)
study.stages.add_frequency_response(
    frequencies_hz=[4.0e9, 4.5e9, 5.0e9],
    include_mechanics=True,
)
"""
    original_path = tmp_path / "original.py"
    original_path.write_text(source_script, encoding="utf-8")

    loaded_1 = load_problem_from_script(original_path, lightweight_assets=True)
    ir_stages_1 = [
        _norm_ir_for_roundtrip(stage.problem.to_ir(include_geometry_assets=False))
        for stage in loaded_1.stages
    ]

    # LoadedProblem -> builder draft -> SceneDocument JSON -> builder -> script
    builder_1 = export_builder_draft(loaded_1)
    scene_1 = build_scene_document_from_builder(builder_1)
    scene_json = json.dumps(scene_1)
    scene_reloaded = json.loads(scene_json)

    # Verify SceneDocument builder adapter preserves all new collections
    builder_2 = build_builder_from_scene_document(scene_reloaded)
    assert len(builder_2["elasticity_modules"]) == 2
    assert len(builder_2["magnetoelastic_modules"]) == 1
    assert len(builder_2["acoustic_drives"]) == 2
    assert len(builder_2["mechanical_bcs"]) == 1

    # Render canonical script from SceneDocument and from LoadedProblem directly
    rendered_from_scene = render_scene_document_as_script(scene_reloaded)
    rendered_from_loaded = render_loaded_problem_as_script(loaded_1)
    assert "study.solid(" in rendered_from_scene
    assert ".elasticity = fm.Elasticity(" in rendered_from_scene
    assert ".magnetoelastic = fm.MagnetoelasticCoupling(" in rendered_from_scene
    assert "study.acoustic_drives.add_idt(" in rendered_from_scene
    assert "study.acoustic_drives.add_picosecond_strain(" in rendered_from_scene
    assert ".mechanical_bc.clamped(" in rendered_from_scene

    # Reload rendered script via load_problem_from_script AND direct exec()
    roundtrip_path = tmp_path / "roundtrip.py"
    roundtrip_path.write_text(rendered_from_scene, encoding="utf-8")
    loaded_2 = load_problem_from_script(roundtrip_path, lightweight_assets=True)
    ir_stages_2 = [
        _norm_ir_for_roundtrip(stage.problem.to_ir(include_geometry_assets=False))
        for stage in loaded_2.stages
    ]
    assert len(ir_stages_2) == len(ir_stages_1) == 4
    assert ir_stages_2 == ir_stages_1

    # Also verify direct exec(script) produces identical ProblemIR
    fm.reset()
    namespace: dict[str, object] = {}
    exec(compile(rendered_from_scene, "<roundtrip>", "exec"), namespace)
    exec_study = namespace["study"]
    assert isinstance(exec_study, fm.StudyBuilder)
    for idx, expected_stage_ir in enumerate(ir_stages_1):
        actual_exec_ir = _norm_ir_for_roundtrip(
            exec_study.to_ir(stage_index=idx, include_geometry_assets=False)
        )
        assert actual_exec_ir == expected_stage_ir

    # Also verify render_loaded_problem_as_script produces identical IR
    direct_path = tmp_path / "direct_render.py"
    direct_path.write_text(rendered_from_loaded, encoding="utf-8")
    loaded_3 = load_problem_from_script(direct_path, lightweight_assets=True)
    ir_stages_3 = [
        _norm_ir_for_roundtrip(stage.problem.to_ir(include_geometry_assets=False))
        for stage in loaded_3.stages
    ]
    assert ir_stages_3 == ir_stages_1

    # Verify scene_document_to_problem_ir lowers cleanly without unknown-field errors
    lowered_ir = scene_document_to_problem_ir(
        scene_reloaded,
        requested_backend="fem",
        requested_device="cpu",
        requested_precision="double",
        requested_mode="strict",
    )
    assert len(lowered_ir["elasticity_modules"]) == 2
    assert len(lowered_ir["magnetoelastic_modules"]) == 1
    assert len(lowered_ir["acoustic_drives"]) == 2
    assert len(lowered_ir["mechanical_bcs"]) == 1


def test_elasticity_rejects_incompatible_constants_per_symmetry() -> None:
    spd_21 = [
        200e9, 50e9, 40e9, 5e9, 0.0, 0.0,
        210e9, 45e9, -5e9, 0.0, 0.0,
        220e9, 0.0, 0.0, 0.0,
        70e9, 0.0, 0.0,
        75e9, 5e9,
        80e9,
    ]
    # Isotropic rejects incompatible extras alongside (E, nu), (C11, C12), and (C12, C44)
    with pytest.raises(ValueError):
        fm.Elasticity(symmetry="isotropic", rho=7000.0, E=200e9, nu=0.3, C11=250e9)
    with pytest.raises(ValueError):
        fm.Elasticity(symmetry="isotropic", rho=7000.0, C11=260e9, C12=110e9, C13=50e9)
    with pytest.raises(ValueError):
        fm.Elasticity(symmetry="isotropic", rho=7000.0, C11=260e9, C12=110e9, voigt_21=spd_21)
    with pytest.raises(ValueError):
        fm.Elasticity(symmetry="isotropic", rho=7000.0, C12=110e9, C44=75e9, C13=50e9)

    # Cubic rejects non-cubic constants
    with pytest.raises(ValueError):
        fm.Elasticity(symmetry="cubic", rho=5170.0, C11=269e9, C12=107.7e9, C44=76.4e9, C14=1e9)
    with pytest.raises(ValueError):
        fm.Elasticity(symmetry="cubic", rho=5170.0, C11=269e9, C12=107.7e9, C44=76.4e9, C66=76.4e9)
    with pytest.raises(ValueError):
        fm.Elasticity(symmetry="cubic", rho=5170.0, C11=269e9, C12=107.7e9, C44=76.4e9, E=200e9)

    # Hexagonal rejects dependent/irrelevant constants (e.g. C66, C14)
    with pytest.raises(ValueError):
        fm.Elasticity(
            symmetry="hexagonal", rho=8900.0, C11=307e9, C12=165e9, C13=103e9, C33=358e9, C44=75.5e9, C66=71e9
        )
    with pytest.raises(ValueError):
        fm.Elasticity(
            symmetry="hexagonal", rho=8900.0, C11=307e9, C12=165e9, C13=103e9, C33=358e9, C44=75.5e9, C14=5e9
        )

    # Trigonal 3m rejects dependent/irrelevant constants (e.g. C66, C55)
    with pytest.raises(ValueError):
        fm.Elasticity(
            symmetry="trigonal_3m",
            rho=4647.0,
            C11=203e9,
            C12=53e9,
            C13=75e9,
            C14=9e9,
            C33=245e9,
            C44=60e9,
            C66=75e9,
        )

    # Tetragonal 4/mmm rejects C14, C22
    with pytest.raises(ValueError):
        fm.Elasticity(
            symmetry="tetragonal_4mmm",
            rho=7500.0,
            C11=220e9,
            C12=100e9,
            C13=90e9,
            C33=240e9,
            C44=70e9,
            C66=80e9,
            C14=5e9,
        )

    # Orthorhombic rejects C14, E
    with pytest.raises(ValueError):
        fm.Elasticity(
            symmetry="orthorhombic",
            rho=6000.0,
            C11=200e9,
            C12=60e9,
            C13=50e9,
            C22=210e9,
            C23=55e9,
            C33=220e9,
            C44=70e9,
            C55=75e9,
            C66=80e9,
            C14=1e9,
        )

    # Anisotropic rejects scalar constants alongside voigt_21
    with pytest.raises(ValueError):
        fm.Elasticity(symmetry="anisotropic", rho=5500.0, voigt_21=spd_21, C11=200e9)
    with pytest.raises(ValueError):
        fm.Elasticity(symmetry="anisotropic", rho=5500.0, voigt_21=spd_21, E=200e9)


def test_isotropic_elasticity_bit_exact_roundtrip_non_dyadic_and_near_incompressible(
    tmp_path: Path,
) -> None:
    source_script = """import fullmag as fm

study = fm.study("isotropic_bit_exact")
study.engine("fem")
study.mode("strict")

sub_non_dyadic = study.solid(
    fm.Box(1.0e-6, 1.0e-6, 500e-9).translate((0.0, 0.0, -250e-9)),
    name="IsoNonDyadic",
    object_id="iso-nondyadic-id",
)
sub_near_incomp = study.solid(
    fm.Box(1.0e-6, 1.0e-6, 500e-9).translate((0.0, 0.0, -750e-9)),
    name="IsoNearIncompressible",
    object_id="iso-incomp-id",
)
film = study.geometry(
    fm.Box(1.0e-6, 1.0e-6, 50e-9).translate((0.0, 0.0, 25e-9)),
    name="Film",
    object_id="film-id",
)
film.Ms = 800e3
film.Aex = 13e-12
film.alpha = 0.01
film.m = fm.texture.uniform(1.0, 0.0, 0.0)

# Non-dyadic (C11, C12) and near-incompressible (nu = 0.495) isotropic solids
sub_non_dyadic.elasticity = fm.Elasticity(
    symmetry="isotropic", rho=7123.0, C11=260.0e9, C12=110.0e9
)
sub_near_incomp.elasticity = fm.Elasticity(
    symmetry="isotropic", rho=1200.0, E=200.0e9, nu=0.495
)
study.stages.add_relax(stage_id="relax_eq", tolA=1e-2, dt=1e-13, mechanics="quasistatic")
"""
    src_path = tmp_path / "iso_original.py"
    src_path.write_text(source_script, encoding="utf-8")

    loaded_1 = load_problem_from_script(src_path, lightweight_assets=True)
    ir_original = _norm_ir_for_roundtrip(
        loaded_1.stages[0].problem.to_ir(include_geometry_assets=False)
    )

    # Verify Elasticity.from_module_ir preserves exact IEEE-754 lambda_pa and mu_pa
    for mod_ir in ir_original["elasticity_modules"]:
        _, _, rebuilt_el = fm.Elasticity.from_module_ir(mod_ir)
        assert rebuilt_el.stiffness_to_ir() == mod_ir["stiffness"]

    # Full SceneDocument -> script_builder -> load_problem_from_script & exec() round-trip
    scene = json.loads(json.dumps(build_scene_document_from_builder(export_builder_draft(loaded_1))))
    rendered = render_scene_document_as_script(scene)

    rt_path = tmp_path / "iso_roundtrip.py"
    rt_path.write_text(rendered, encoding="utf-8")
    loaded_2 = load_problem_from_script(rt_path, lightweight_assets=True)
    ir_reloaded = _norm_ir_for_roundtrip(
        loaded_2.stages[0].problem.to_ir(include_geometry_assets=False)
    )
    assert ir_reloaded == ir_original

    fm.reset()
    ns: dict[str, object] = {}
    exec(compile(rendered, "<iso_roundtrip>", "exec"), ns)
    exec_study = ns["study"]
    assert isinstance(exec_study, fm.StudyBuilder)
    ir_exec = _norm_ir_for_roundtrip(exec_study.to_ir(stage_index=0, include_geometry_assets=False))
    assert ir_exec == ir_original


def test_stage_signature_resolves_lazy_magnetoelastic_lambda() -> None:
    box = fm.Box(100e-9, 100e-9, 10e-9, name="film_geom")
    mat = fm.Material(name="film_mat", Ms=800e3, A=13e-12, alpha=0.01)
    magnet = fm.Ferromagnet(
        name="film",
        geometry=box,
        material=mat,
        m0=fm.texture.uniform(1.0, 0.0, 0.0),
        object_id="film-id",
    )
    elasticity_mod = fm.ObjectElasticityModule(
        id="film-id:elasticity",
        object_id="film-id",
        elasticity=fm.Elasticity(symmetry="cubic", rho=5170.0, C11=250.0e9, C12=150.0e9, C44=80.0e9),
    )
    lazy_mel_mod = fm.ObjectMagnetoelasticModule(
        id="film-id:magnetoelastic",
        object_id="film-id",
        coupling=fm.MagnetoelasticCoupling(kind="cubic", lambda_100=20.0e-6, lambda_111=10.0e-6),
        resolved_law=None,
    )
    problem = fm.Problem(
        name="lazy_stage_sig",
        magnets=(magnet,),
        energy=(fm.Exchange(),),
        study=fm.TimeEvolution(dynamics=fm.LLG(), outputs=(), constraints=()),
        elasticity_modules=(elasticity_mod,),
        magnetoelastic_modules=(lazy_mel_mod,),
    )
    sig = _stage_signature(problem)
    mel_sigs = sig["magnetoelastic_modules"]
    assert len(mel_sigs) == 1
    assert mel_sigs[0]["law"]["b1"] == pytest.approx(-3.0e6, rel=1e-12)
    assert mel_sigs[0]["law"]["b2"] == pytest.approx(-2.4e6, rel=1e-12)


def test_scene_document_script_keeps_auxiliaries_out_of_magnet_and_mechanics_handles(
    tmp_path: Path,
) -> None:
    source_script = """import fullmag as fm

study = fm.study("aux_handle_isolation")
study.engine("fem")
study.mode("strict")

film = study.geometry(
    fm.Box(200e-9, 200e-9, 20e-9).translate((0.0, 0.0, 10e-9)),
    name="Film",
    object_id="film-id",
)
film.Ms = 800e3
film.Aex = 13e-12
film.alpha = 0.01
film.m = fm.texture.uniform(1.0, 0.0, 0.0)
sub = study.solid(
    fm.Box(200e-9, 200e-9, 100e-9).translate((0.0, 0.0, -50e-9)),
    name="Substrate",
    object_id="sub-id",
)
ant = study.antenna_object(
    fm.Box(20e-9, 200e-9, 10e-9).translate((0.0, 0.0, 30e-9)),
    name="Antenna",
    object_id="ant-id",
)
study.stages.add_run(1.0e-9, stage_id="run_1")
"""
    path = tmp_path / "aux_iso.py"
    path.write_text(source_script, encoding="utf-8")
    loaded = load_problem_from_script(path, lightweight_assets=True)
    base_scene = build_scene_document_from_builder(export_builder_draft(loaded))

    # 1. Magnet-only stage guards must reject solid and antenna IDs
    for bad_id in ("sub-id", "ant-id"):
        scene_damp = copy.deepcopy(base_scene)
        scene_damp["study"]["study_pipeline"]["nodes"][0]["payload"]["gilbert_damping_by_object"] = {
            bad_id: 0.05
        }
        with pytest.raises(ValueError, match="unknown magnetic object"):
            render_scene_document_as_script(scene_damp)

        scene_mag = copy.deepcopy(base_scene)
        scene_mag["study"]["study_pipeline"]["version"] = "study_pipeline.v2"
        scene_mag["study"]["study_pipeline"]["nodes"][0]["payload"]["magnetization_assignments"] = {
            "schema_version": "fullmag.magnetization-assignments.v1",
            "assignments": [
                {
                    "object_id": bad_id,
                    "region_id": None,
                    "initializer": {"kind": "uniform", "direction": [1.0, 0.0, 0.0]},
                }
            ],
        }
        with pytest.raises(ValueError, match="unknown magnetization assignment object"):
            render_scene_document_as_script(scene_mag)

    # 2. Non-mechanical antenna auxiliary must be rejected by elasticity, magnetoelastic, and acoustic_drives
    scene_ant_el = copy.deepcopy(base_scene)
    scene_ant_el["elasticity_modules"] = [
        {
            "id": "ant-id:elasticity",
            "object_id": "ant-id",
            "density_kg_m3": 8900.0,
            "stiffness": {"symmetry": "isotropic", "lambda_pa": 1.0e11, "mu_pa": 5.0e10},
            "damping": {"kind": "none"},
            "thermal_bath_enabled": False,
        }
    ]
    with pytest.raises(ValueError, match="ant-id"):
        render_scene_document_as_script(scene_ant_el)

    scene_ant_drive = copy.deepcopy(base_scene)
    scene_ant_drive["acoustic_drives"] = [
        {
            "kind": "picosecond_laser_strain",
            "drive_id": "bad-drive",
            "object_id": "ant-id",
            "surface": "z+",
            "sigma_peak_pa": 1.0e8,
            "absorption_depth_m": 15e-9,
            "spot_radius_m": None,
            "t0_s": 1e-12,
            "tau_rise_s": 0.2e-12,
            "tau_cool_s": 20e-12,
        }
    ]
    with pytest.raises(ValueError, match="ant-id"):
        render_scene_document_as_script(scene_ant_drive)

    # 3. Solid and antenna must both be rejected by magnetoelastic_modules
    for non_mag_id in ("sub-id", "ant-id"):
        scene_mel = copy.deepcopy(base_scene)
        scene_mel["magnetoelastic_modules"] = [
            {
                "id": f"{non_mag_id}:mel",
                "object_id": non_mag_id,
                "law": {"kind": "cubic", "name": "bad", "b1": 1e5, "b2": 1e5},
                "include_lattice_rotation": True,
                "include_shape_rotation": False,
                "include_barnett_gyromagnetic": False,
                "anisotropy_reference": "stress_free",
            }
        ]
        with pytest.raises(ValueError, match=non_mag_id):
            render_scene_document_as_script(scene_mel)


def test_magnetoelastic_coupling_requires_keyword_only_arguments() -> None:
    sig = inspect.signature(fm.MagnetoelasticCoupling)
    assert all(
        param.kind is inspect.Parameter.KEYWORD_ONLY for param in sig.parameters.values()
    )
    with pytest.raises(TypeError):
        fm.MagnetoelasticCoupling("cubic")  # type: ignore[misc]


def test_kelvin_voigt_and_combined_damping_enforce_full_6x6_psd() -> None:
    # Identity plus eta12 = eta21 = 2 has eigenvalues {-1, 3, 1, 1, 1, 1} -> non-PSD!
    non_psd = [0.0] * 21
    for diag_idx in (0, 6, 11, 15, 18, 20):
        non_psd[diag_idx] = 1.0
    non_psd[1] = 2.0
    with pytest.raises(ValueError, match="positive semi-definite"):
        fm.KelvinVoigtDamping(viscosity_voigt_pa_s=non_psd)
    with pytest.raises(ValueError, match="positive semi-definite"):
        fm.CombinedMechanicalDamping(eta_m_per_s=1.0e5, viscosity_voigt_pa_s=non_psd)

    # Zero matrix and rank-1 singular PSD matrix (lambda_min == 0) must be accepted
    zero_21 = [0.0] * 21
    assert fm.KelvinVoigtDamping(viscosity_voigt_pa_s=zero_21).viscosity_voigt_pa_s == tuple(zero_21)
    assert fm.CombinedMechanicalDamping(eta_m_per_s=0.0, viscosity_voigt_pa_s=zero_21).viscosity_voigt_pa_s == tuple(zero_21)

    rank1_psd = [0.0] * 21
    rank1_psd[0] = 1.0  # eta11 = 1
    rank1_psd[1] = 1.0  # eta12 = 1
    rank1_psd[6] = 1.0  # eta22 = 1 -> eigenvalues {2, 0, 0, 0, 0, 0}
    kv_rank1 = fm.KelvinVoigtDamping(viscosity_voigt_pa_s=rank1_psd)
    assert kv_rank1.viscosity_voigt_pa_s[1] == 1.0


@pytest.mark.parametrize("scale", [1e-300, 1e-14, 1.0, 1e300])
def test_viscosity_passivity_is_independent_of_tensor_scale(scale: float) -> None:
    entries = [0.0] * 21
    entries[0] = entries[6] = scale
    entries[1] = scale
    assert fm.KelvinVoigtDamping(viscosity_voigt_pa_s=entries).viscosity_voigt_pa_s == tuple(entries)
    entries[1] = 2.0 * scale
    with pytest.raises(ValueError, match="positive semi-definite"):
        fm.KelvinVoigtDamping(viscosity_voigt_pa_s=entries)
    with pytest.raises(ValueError, match="positive semi-definite"):
        fm.CombinedMechanicalDamping(eta_m_per_s=0.0, viscosity_voigt_pa_s=entries)


def test_isotropic_law_on_cubic_crystal_uses_one_voigt_coupling() -> None:
    elastic = fm.Elasticity(symmetry="cubic", rho=8000.0, C11=200e9, C12=100e9, C44=80e9)
    law = fm.MagnetoelasticCoupling(kind="isotropic", lambda_s=20e-6)
    b = -4.08e6
    diagonal = law.energy_density((1, 0, 0), (1e-3, 0, 0, 0, 0, 0), elasticity=elastic)
    shear = law.energy_density((0.6, 0.8, 0), (0, 0, 0, 0, 0, 1e-3), elasticity=elastic)
    assert diagonal == pytest.approx((2.0 / 3.0) * b * 1e-3, rel=1e-14)
    assert shear == pytest.approx(0.48 * b * 1e-3, rel=1e-14)


def test_magnetoelastic_energy_density_canonical_traceless_v2_and_fd_derivatives() -> None:
    # Cubic: pure hydrostatic strain e11=e22=e33=a MUST give exact 0.0 for any unit m
    mel_cubic = fm.MagnetoelasticCoupling(kind="cubic", B1=3.48e5, B2=6.96e5)
    for m in ((1.0, 0.0, 0.0), (0.0, 1.0, 0.0), (1.0 / math.sqrt(3.0),) * 3, (0.6, 0.8, 0.0)):
        e_hyd = mel_cubic.energy_density(m, [1.0e-3, 1.0e-3, 1.0e-3, 0.0, 0.0, 0.0])
        assert abs(e_hyd) <= 1.0e-12

    # Finite-difference check of dw/dm and dw/deps for cubic
    m0 = (0.3, -0.5, math.sqrt(1.0 - 0.09 - 0.25))
    eps0 = [1.2e-4, -0.7e-4, 0.4e-4, 2.0e-4, -1.5e-4, 0.9e-4]
    h = 1.0e-7
    b1, b2 = 3.48e5, 6.96e5
    analytic_dm = (
        2.0 * b1 * eps0[0] * m0[0] + b2 * (eps0[5] * m0[1] + eps0[4] * m0[2]),
        2.0 * b1 * eps0[1] * m0[1] + b2 * (eps0[5] * m0[0] + eps0[3] * m0[2]),
        2.0 * b1 * eps0[2] * m0[2] + b2 * (eps0[4] * m0[0] + eps0[3] * m0[1]),
    )
    for k in range(3):
        mp = list(m0)
        mm = list(m0)
        mp[k] += h
        mm[k] -= h
        fd = (mel_cubic.energy_density(mp, eps0) - mel_cubic.energy_density(mm, eps0)) / (2.0 * h)
        assert math.isclose(fd, analytic_dm[k], rel_tol=1.0e-7, abs_tol=1.0e-6)

    analytic_deps = (
        b1 * (m0[0] * m0[0] - 1.0 / 3.0),
        b1 * (m0[1] * m0[1] - 1.0 / 3.0),
        b1 * (m0[2] * m0[2] - 1.0 / 3.0),
        b2 * m0[1] * m0[2],
        b2 * m0[0] * m0[2],
        b2 * m0[0] * m0[1],
    )
    for k in range(6):
        ep = list(eps0)
        em = list(eps0)
        ep[k] += h
        em[k] -= h
        fd = (mel_cubic.energy_density(m0, ep) - mel_cubic.energy_density(m0, em)) / (2.0 * h)
        assert math.isclose(fd, analytic_deps[k], rel_tol=1.0e-7, abs_tol=1.0e-6)

    # Isotropic: pure hydrostatic strain ALSO gives exact 0.0
    iso_el = fm.Elasticity(symmetry="isotropic", rho=8000.0, E=200e9, nu=0.3)
    mel_iso = fm.MagnetoelasticCoupling(kind="isotropic", lambda_s=20e-6)
    for m in ((1.0, 0.0, 0.0), (0.6, -0.8, 0.0)):
        assert abs(
            mel_iso.energy_density(m, [2.0e-3, 2.0e-3, 2.0e-3, 0.0, 0.0, 0.0], elasticity=iso_el)
        ) <= 1.0e-12


def test_elastic_absorbing_boundary_separates_target_reflection_from_max_damping_roundtrip(
    tmp_path: Path,
) -> None:
    el = fm.Elasticity(symmetry="cubic", rho=5170.0, C11=269e9, C12=107.7e9, C44=76.4e9)
    # Specifying both max_damping and target_reflection must fail closed
    with pytest.raises(ValueError, match="not both"):
        el.absorbing_boundary(total_width=100e-9, ramp_width=80e-9, max_damping=1.0e9, target_reflection=1e-4)

    layer = el.absorbing_boundary(
        total_width=100e-9,
        ramp_width=80e-9,
        target_reflection=1.0e-4,
        faces=("x+", "x-"),
    )
    assert layer.max_damping == 0.0
    assert layer.target_reflection == 1.0e-4
    ir = layer.to_ir()
    assert ir["max_damping"] == 0.0
    assert ir["target_reflection"] == 1.0e-4
    rebuilt = fm.SpatialAbsorbingLayer.from_ir(ir)
    assert rebuilt == layer

    # Round-trip through SceneDocument -> script_builder -> load_problem_from_script
    src = """import fullmag as fm

study = fm.study("abl_refl_roundtrip")
study.engine("fdm")
study.mode("strict")
film = study.geometry(fm.Box(200e-9, 100e-9, 20e-9), name="YIG", object_id="yig-id")
film.Ms = 140e3
film.Aex = 3.7e-12
film.alpha = 1e-4
film.m = fm.texture.uniform(1.0, 0.0, 0.0)
film.elasticity = fm.Elasticity(symmetry="cubic", rho=5170.0, C11=269e9, C12=107.7e9, C44=76.4e9)
film.elasticity.absorbing_boundary(
    total_width=40e-9,
    ramp_width=30e-9,
    target_reflection=1.0e-4,
    faces=("x+", "x-"),
)
film.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=3.48e5, B2=6.96e5)
study.stages.add_run(1e-12, stage_id="dyn", mechanics="elastodynamics")
"""
    p1 = tmp_path / "abl_refl.py"
    p1.write_text(src, encoding="utf-8")
    loaded_1 = load_problem_from_script(p1, lightweight_assets=True)
    ir_1 = _norm_ir_for_roundtrip(loaded_1.stages[0].problem.to_ir(include_geometry_assets=False))
    abl_ir = ir_1["elasticity_modules"][0]["absorbing_boundary"]
    assert abl_ir["max_damping"] == 0.0
    assert abl_ir["target_reflection"] == 1.0e-4

    scene = json.loads(json.dumps(build_scene_document_from_builder(export_builder_draft(loaded_1))))
    rendered = render_scene_document_as_script(scene)
    p2 = tmp_path / "abl_refl_rt.py"
    p2.write_text(rendered, encoding="utf-8")
    loaded_2 = load_problem_from_script(p2, lightweight_assets=True)
    ir_2 = _norm_ir_for_roundtrip(loaded_2.stages[0].problem.to_ir(include_geometry_assets=False))
    assert ir_2 == ir_1


def test_elastic_only_zero_magnet_study_roundtrip_and_defaults(tmp_path: Path) -> None:
    src = """import fullmag as fm
study = fm.study("elastic_only_unit_rt")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
plate = study.solid(fm.Box(80e-9, 80e-9, 40e-9), name="SiO2_plate", object_id="sio2")
plate.elasticity = fm.Elasticity(symmetry="isotropic", rho=2200.0, E=73e9, nu=0.17)
plate.mechanical_bc.traction_free(faces=("z-", "z+"))
study.pbc(x=1, y=1, z=0)
study.cell(20e-9, 20e-9, 10e-9)
study.save("u", every=1e-12)
study.save("E_el", every=1e-12)
study.stages.add_run(5e-12, stage_id="dyn", mechanics="elastodynamics", mechanical_dt=5e-13)
"""
    p1 = tmp_path / "elastic_only_1.py"
    p1.write_text(src, encoding="utf-8")
    loaded_1 = load_problem_from_script(p1, lightweight_assets=True)
    ir_1 = _norm_ir_for_roundtrip(loaded_1.stages[0].problem.to_ir(include_geometry_assets=False))
    assert ir_1["magnets"] == []
    assert len(ir_1["elasticity_modules"]) == 1

    scene = json.loads(json.dumps(build_scene_document_from_builder(export_builder_draft(loaded_1))))
    rendered = render_scene_document_as_script(scene)
    p2 = tmp_path / "elastic_only_2.py"
    p2.write_text(rendered, encoding="utf-8")
    loaded_2 = load_problem_from_script(p2, lightweight_assets=True)
    ir_2 = _norm_ir_for_roundtrip(loaded_2.stages[0].problem.to_ir(include_geometry_assets=False))
    assert ir_2 == ir_1

    # Also verify StudyBuilder.to_problem() and .to_ir() with default stage_index=None
    fm.reset()
    s_def = fm.study("elastic_only_default_to_problem")
    s_def.engine("fdm")
    s_def.device("cpu", precision="double")
    s_def.mode("strict")
    sol_def = s_def.solid(fm.Box(40e-9, 40e-9, 40e-9), name="SiO2_def", object_id="sio2_def")
    sol_def.elasticity = fm.Elasticity(symmetry="isotropic", rho=2200.0, E=73e9, nu=0.17)
    s_def.cell(10e-9, 10e-9, 10e-9)
    # Before declaring any stage: stage_index=None materializes valid elastic_only Problem & IR
    prob_no_stage = s_def.to_problem()
    ir_no_stage = s_def.to_ir(include_geometry_assets=False)
    assert len(prob_no_stage.magnets) == 0
    assert ir_no_stage["magnets"] == []
    assert ir_no_stage["study"]["mechanics"]["kind"] == "elastodynamics"
    # After declaring a stage: stage_index=None materializes latest solver stage cleanly
    s_def.stages.add_relax(mechanics="quasistatic")
    prob_with_stage = s_def.to_problem()
    ir_with_stage = s_def.to_ir(include_geometry_assets=False)
    assert len(prob_with_stage.magnets) == 0
    assert ir_with_stage["magnets"] == []
    assert ir_with_stage["study"]["kind"] == "relaxation"


def test_elastic_only_fail_closed_rejects_magnetic_terms_couplings_and_outputs() -> None:
    from fullmag.model.energy import BulkDMI, Demag, Exchange, InterfacialDMI, Zeeman
    from fullmag.model.mechanics import (
        Elasticity,
        MagnetoelasticCoupling,
        ObjectElasticityModule,
        ObjectMagnetoelasticModule,
    )
    from fullmag.model.problem import Problem
    from fullmag.model.study import LLG, SaveField, SaveScalar, TimeEvolution

    solid_box = fm.Box(40e-9, 40e-9, 40e-9, name="sio2_geom")
    el_mod = ObjectElasticityModule(
        id="sio2:elasticity",
        object_id="sio2",
        elasticity=Elasticity(symmetry="isotropic", rho=2200.0, E=73e9, nu=0.17),
    )

    def make_prob(**overrides: object) -> Problem:
        kw = dict(
            name="elastic_only_fc",
            magnets=(),
            energy=(),
            study=TimeEvolution(
                dynamics=LLG(fixed_timestep=1e-13),
                outputs=[SaveField(field="u", every=1e-12)],
                mechanics="elastodynamics",
            ),
            auxiliary_geometries=(solid_box,),
            auxiliary_geometry_roles={"sio2_geom": "solid"},
            auxiliary_geometry_object_ids={"sio2_geom": "sio2"},
            elasticity_modules=(el_mod,),
        )
        kw.update(overrides)
        return Problem(**kw)  # type: ignore[arg-type]

    assert make_prob().to_ir(include_geometry_assets=False)["magnets"] == []

    for term in (Exchange(), Demag(), Zeeman(B=(0.0, 0.0, 0.1)), InterfacialDMI(D=1e-3), BulkDMI(D=1e-3)):
        with pytest.raises(ValueError, match="elastic_only"):
            make_prob(energy=(term,))

    with pytest.raises(ValueError, match="elastic_only"):
        make_prob(
            magnetoelastic_modules=(
                ObjectMagnetoelasticModule(
                    id="sio2:mel",
                    object_id="sio2",
                    coupling=MagnetoelasticCoupling(kind="cubic", name="mel", B1=1e5, B2=1e5),
                ),
            )
        )

    from fullmag.model.outputs import SaveQuantity, Snapshot
    from fullmag.model.study import FieldAutosave, Relaxation, StageAutosave, TableAutosave

    for bad_out in (
        SaveField(field="m", every=1e-12),
        SaveField(field="H_demag", every=1e-12),
        SaveScalar(scalar="E_ex", every=1e-12),
        Snapshot(field="m", component="z", every=1e-12),
        SaveQuantity(quantity_id="m", every=1e-12),
        SaveQuantity(quantity_id="E_ex", every=1e-12),
    ):
        with pytest.raises(ValueError, match="elastic_only"):
            make_prob(
                study=TimeEvolution(
                    dynamics=LLG(fixed_timestep=1e-13),
                    outputs=[bad_out],
                    mechanics="elastodynamics",
                )
            )

    # Reject TimeEvolution(mechanics="none"/None), TimeEvolution("prescribed_strain"), Relaxation("prescribed_strain")
    with pytest.raises(ValueError, match="elastic_only"):
        make_prob(
            study=TimeEvolution(
                dynamics=LLG(fixed_timestep=1e-13),
                outputs=[SaveField(field="u", every=1e-12)],
                mechanics="none",
            )
        )
    with pytest.raises(ValueError, match="elastic_only"):
        make_prob(
            study=TimeEvolution(
                dynamics=LLG(fixed_timestep=1e-13),
                outputs=[SaveField(field="u", every=1e-12)],
                mechanics="prescribed_strain",
            )
        )
    with pytest.raises(ValueError, match="elastic_only"):
        make_prob(
            study=Relaxation(
                outputs=[SaveField(field="u", every=1e-12)],
                mechanics="prescribed_strain",
            )
        )

    # Reject magnetic stage_autosave field / table in StudyBuilder elastic_only
    fm.reset()
    s_bad_auto = fm.study("elastic_only_bad_stage_autosave")
    s_bad_auto.engine("fdm")
    s_bad_auto.cell(10e-9, 10e-9, 10e-9)
    sol = s_bad_auto.solid(fm.Box(40e-9, 40e-9, 40e-9), name="SiO2_as", object_id="sio2_as")
    sol.elasticity = Elasticity(symmetry="isotropic", rho=2200.0, E=73e9, nu=0.17)
    with pytest.raises(ValueError, match="elastic_only"):
        s_bad_auto.stages.add_run(1e-12, mechanics="elastodynamics").autosave(
            StageAutosave(fields=(FieldAutosave(quantity="m", every=1e-13),))
        )
    with pytest.raises(ValueError, match="elastic_only"):
        s_bad_auto.stages.add_run(1e-12, mechanics="elastodynamics").autosave(
            StageAutosave(table=TableAutosave(t_sampl=1e-13, quantities=("mx",)))
        )
