"""Comprehensive tests for first-class Material Classes and the 10-material built-in library."""
from __future__ import annotations

from dataclasses import replace
import math
import pytest

import fullmag as fm
from fullmag._material_versions import (
    MaterialCatalogUnavailableError,
    PublishedMaterialVersion,
    _bind_catalog,
    _bind_unavailable_catalog,
)


# ── 1. Public Exports & Material Class Discriminators ─────────────────────────


def test_public_exports_and_material_class_discriminators() -> None:
    for symbol in ("Material", "ElasticMaterial", "MagnetoelasticMaterial", "NonMagneticSolid"):
        assert hasattr(fm, symbol)
        assert symbol in fm.__all__
        assert hasattr(fm.model, symbol)
        assert symbol in fm.model.__all__

    py = fm.Material("Py", Ms=8.0e5, A=1.3e-11, alpha=0.01, Dind=-1.0e-3)
    assert py.material_class == "ferromagnet"
    assert py.to_catalog_properties() == {
        "Ms": 8.0e5,
        "Aex": 1.3e-11,
        "alpha": 0.01,
        "Dind": -1.0e-3,
        "Dbulk": None,
    }

    assert fm.ElasticMaterial.material_class == "elastic_solid"
    assert fm.MagnetoelasticMaterial.material_class == "magnetoelastic"


# ── 2. ElasticMaterial v1 Compatibility + v2 Multi-Symmetry ──────────────────


def test_elastic_material_v1_cubic_positional_and_keyword_compatibility() -> None:
    # Exact v1 positional signature
    el_pos = fm.ElasticMaterial("YIG_el", 269e9, 107.7e9, 76.4e9, 5170.0)
    assert el_pos.material_class == "elastic_solid"
    assert el_pos.symmetry == "cubic"
    assert el_pos.rho == 5170.0
    assert el_pos.C11 == 269e9
    assert el_pos.C12 == 107.7e9
    assert el_pos.C44 == 76.4e9
    assert el_pos.eta_mech is None
    assert el_pos.damping is None
    assert el_pos.to_ir() == {
        "name": "YIG_el",
        "c11": 269e9,
        "c12": 107.7e9,
        "c44": 76.4e9,
        "density": 5170.0,
    }

    # Exact v1 keyword signature with eta_mech
    el_kw = fm.ElasticMaterial(
        "YIG_el",
        C11=269e9,
        C12=107.7e9,
        C44=76.4e9,
        rho=5170.0,
        eta_mech=1.0e4,
    )
    assert el_kw.eta_mech == 1.0e4
    assert isinstance(el_kw.damping, fm.MassProportionalDamping)
    assert el_kw.damping.eta_m_per_s == 1.0e4
    assert el_kw.to_ir() == {
        "name": "YIG_el",
        "c11": 269e9,
        "c12": 107.7e9,
        "c44": 76.4e9,
        "density": 5170.0,
        "mechanical_damping": 1.0e4,
    }
    mod_ir = el_kw.to_module_ir("yig-id")
    assert mod_ir["object_id"] == "yig-id"
    assert mod_ir["density_kg_m3"] == 5170.0
    assert mod_ir["stiffness"] == {
        "symmetry": "cubic",
        "c11_pa": 269e9,
        "c12_pa": 107.7e9,
        "c44_pa": 76.4e9,
    }
    assert mod_ir["damping"] == {"kind": "mass_proportional", "eta_m_per_s": 1.0e4}


def test_elastic_material_v2_all_symmetries_options_and_catalog_roundtrip() -> None:
    # 1. Isotropic (inferred symmetry)
    sio2 = fm.ElasticMaterial("SiO2", rho=2200.0, E=73.0e9, nu=0.17)
    assert sio2.symmetry == "isotropic"
    sio2_props = sio2.to_catalog_properties()
    assert "alpha" not in sio2_props
    assert sio2_props == {
        "Ms": None,
        "Aex": None,
        "Dind": None,
        "Dbulk": None,
        "density_kg_m3": 2200.0,
        "elastic_symmetry": "isotropic",
        "youngs_modulus_pa": 73.0e9,
        "poissons_ratio": 0.17,
    }
    assert fm.ElasticMaterial.from_catalog_properties("SiO2", sio2_props) == sio2

    # 2. Cubic with damping
    ggg = fm.ElasticMaterial(
        "GGG",
        symmetry="cubic",
        rho=7080.0,
        C11=285.7e9,
        C12=114.9e9,
        C44=90.2e9,
        eta_mech=2.5e3,
    )
    ggg_props = ggg.to_catalog_properties()
    assert ggg_props["mechanical_damping_eta_m_per_s"] == 2.5e3
    assert fm.ElasticMaterial.from_catalog_properties("GGG", ggg_props) == ggg

    # 3. Hexagonal (inferred symmetry)
    co_el = fm.ElasticMaterial(
        "Co_el",
        rho=8900.0,
        C11=307.0e9,
        C12=165.0e9,
        C13=103.0e9,
        C33=358.0e9,
        C44=75.5e9,
    )
    assert co_el.symmetry == "hexagonal"
    assert fm.ElasticMaterial.from_catalog_properties("Co_el", co_el.to_catalog_properties()) == co_el

    # 4. Trigonal 3m (inferred + trigonal3m alias in catalog)
    linbo3 = fm.ElasticMaterial(
        "YZ-LiNbO3",
        rho=4647.0,
        C11=203.0e9,
        C12=53.0e9,
        C13=75.0e9,
        C14=9.0e9,
        C33=245.0e9,
        C44=60.0e9,
    )
    assert linbo3.symmetry == "trigonal_3m"
    assert linbo3.to_module_ir("ln-id")["stiffness"]["symmetry"] == "trigonal3m"
    ln_props = linbo3.to_catalog_properties()
    assert ln_props["elastic_symmetry"] == "trigonal_3m"
    assert fm.ElasticMaterial.from_catalog_properties("YZ-LiNbO3", ln_props) == linbo3
    alias_props = {**ln_props, "elastic_symmetry": "trigonal3m"}
    assert fm.ElasticMaterial.from_catalog_properties("YZ-LiNbO3", alias_props) == linbo3

    # 5. General anisotropic (voigt_21) + crystal_axes + RayleighDamping + thermal_bath + ABL
    spd_21 = [
        200e9, 50e9, 40e9, 5e9, 0.0, 0.0,
        210e9, 45e9, -5e9, 0.0, 0.0,
        220e9, 0.0, 0.0, 0.0,
        70e9, 0.0, 0.0,
        75e9, 5e9,
        80e9,
    ]
    orient = fm.CrystalOrientation.miller(x=(1, -1, 0), z=(1, 1, 1))
    abl = fm.SpatialAbsorbingLayer(
        layer_id="abl-1",
        name="abl-1",
        geometry=fm.AbsorbingGeometry.faces(("x+",)),
        total_width_m=500e-9,
        ramp_width_m=400e-9,
        max_damping=0.0,
        target_reflection=1e-4,
    )
    aniso = fm.ElasticMaterial(
        "Aniso",
        symmetry="general_anisotropic",
        rho=5500.0,
        voigt_21=spd_21,
        crystal_axes=orient,
        damping=fm.RayleighDamping(alpha_r_per_s=1e5, beta_r_s=1e-14),
        thermal_bath=True,
        absorbing_boundary=abl,
    )
    assert aniso.symmetry == "anisotropic"
    assert aniso.thermal_bath is True
    assert aniso.absorbing_boundary is abl
    assert aniso.to_module_ir("a")["stiffness"]["symmetry"] == "anisotropic_voigt21"
    aniso_props = aniso.to_catalog_properties()
    assert aniso_props["elastic_symmetry"] == "anisotropic"
    assert aniso_props["voigt_21_pa"] == [float(v) for v in spd_21]
    assert aniso_props["crystal_rotation_so3"] == orient.to_ir()
    assert aniso_props["mechanical_damping"] == {
        "kind": "rayleigh",
        "alpha_r_per_s": 1e5,
        "beta_r_s": 1e-14,
    }
    assert "mechanical_damping_eta_m_per_s" not in aniso_props
    aniso_catalog = fm.ElasticMaterial(
        "Aniso",
        symmetry="anisotropic",
        rho=5500.0,
        voigt_21=spd_21,
        crystal_axes=orient,
        damping=fm.RayleighDamping(alpha_r_per_s=1e5, beta_r_s=1e-14),
    )
    assert fm.ElasticMaterial.from_catalog_properties("Aniso", aniso_props) == aniso_catalog
    for alias in ("anisotropic_voigt21", "anisotropic_voigt_21", "general_anisotropic"):
        assert (
            fm.ElasticMaterial.from_catalog_properties("Aniso", {**aniso_props, "elastic_symmetry": alias})
            == aniso_catalog
        )

    # 6. Wrapping an existing Elasticity directly
    raw_el = fm.Elasticity.cubic(rho=7080.0, C11=285.7e9, C12=114.9e9, C44=90.2e9)
    wrapped = fm.ElasticMaterial("GGG_wrapped", elasticity=raw_el)
    assert wrapped.to_elasticity() is raw_el
    assert wrapped.rho == 7080.0


def test_elastic_material_validation_and_born_stability_errors() -> None:
    # Immutability
    el = fm.ElasticMaterial("SiO2", rho=2200.0, E=73e9, nu=0.17)
    with pytest.raises(AttributeError):
        el.rho = 3000.0  # type: ignore[misc]

    # Conflicting kwargs
    with pytest.raises(ValueError, match="either eta_mech or damping"):
        fm.ElasticMaterial(
            "bad",
            rho=2200.0,
            E=73e9,
            nu=0.17,
            eta_mech=1e3,
            damping=fm.MassProportionalDamping(1e3),
        )
    with pytest.raises(ValueError, match="cannot combine elasticity"):
        fm.ElasticMaterial("bad", elasticity=el.to_elasticity(), rho=2200.0)

    # Born stability violations
    with pytest.raises(ValueError):
        fm.ElasticMaterial("bad_iso_nu", rho=2200.0, E=73e9, nu=0.5)
    with pytest.raises(ValueError):
        fm.ElasticMaterial("bad_iso_e", rho=2200.0, E=-10e9, nu=0.2)
    with pytest.raises(ValueError):
        fm.ElasticMaterial("bad_cubic", C11=100e9, C12=120e9, C44=50e9, rho=5000.0)
    with pytest.raises(ValueError):
        fm.ElasticMaterial("bad_hex", rho=5000.0, C11=100e9, C12=50e9, C13=100e9, C33=100e9, C44=50e9)
    with pytest.raises(ValueError):
        fm.ElasticMaterial(
            "bad_tri",
            rho=4647.0,
            C11=203e9,
            C12=53e9,
            C13=75e9,
            C14=90e9,
            C33=245e9,
            C44=60e9,
        )

    # Reject magnetic / magnetoelastic fields in from_catalog_properties
    with pytest.raises(ValueError, match="forbids non-elastic field"):
        fm.ElasticMaterial.from_catalog_properties(
            "bad",
            {
                "Ms": 1.4e5,
                "density_kg_m3": 7080.0,
                "elastic_symmetry": "cubic",
                "c11_pa": 285.7e9,
                "c12_pa": 114.9e9,
                "c44_pa": 90.2e9,
            },
        )


# ── 3. MagnetoelasticMaterial (Composed + Flat SI Kwargs) ────────────────────


def test_magnetoelastic_material_composed_and_flat_all_coupling_kinds() -> None:
    # Form A: Composed
    yig_a = fm.MagnetoelasticMaterial(
        name="YIG",
        magnetic=fm.Material("YIG", Ms=1.4e5, A=3.7e-12, alpha=1.0e-4),
        elasticity=fm.Elasticity.cubic(rho=5170.0, C11=269.0e9, C12=107.7e9, C44=76.4e9),
        coupling=fm.MagnetoelasticCoupling.cubic(B1=0.348e6, B2=0.696e6, name="YIG_mel"),
    )
    # Form B: Flat SI kwargs (cubic B1/B2, using Aex)
    yig_b = fm.MagnetoelasticMaterial(
        "YIG",
        Ms=1.4e5,
        Aex=3.7e-12,
        alpha=1.0e-4,
        symmetry="cubic",
        rho=5170.0,
        C11=269.0e9,
        C12=107.7e9,
        C44=76.4e9,
        magnetoelastic_kind="cubic",
        B1=0.348e6,
        B2=0.696e6,
        anisotropy_reference="stress_free",
        include_rotation=True,
    )
    assert yig_a == yig_b
    assert yig_a.material_class == "magnetoelastic"
    assert yig_a.Ms == 1.4e5
    assert yig_a.A == 3.7e-12
    assert yig_a.Aex == 3.7e-12
    assert yig_a.alpha == 1.0e-4
    assert yig_a.rho == 5170.0
    assert yig_a.symmetry == "cubic"
    assert yig_a.magnetoelastic_kind == "cubic"
    assert yig_a.to_magnetic_material() == fm.Material("YIG", Ms=1.4e5, A=3.7e-12, alpha=1.0e-4)

    props = yig_a.to_catalog_properties()
    assert props == {
        "Ms": 1.4e5,
        "Aex": 3.7e-12,
        "alpha": 1.0e-4,
        "Dind": None,
        "Dbulk": None,
        "density_kg_m3": 5170.0,
        "elastic_symmetry": "cubic",
        "c11_pa": 269.0e9,
        "c12_pa": 107.7e9,
        "c44_pa": 76.4e9,
        "magnetoelastic_kind": "cubic",
        "b1_j_m3": 0.348e6,
        "b2_j_m3": 0.696e6,
        "anisotropy_reference": "stress_free",
        "include_lattice_rotation": True,
    }
    assert fm.MagnetoelasticMaterial.from_catalog_properties("YIG", props) == yig_a

    # Form B: Isotropic (inferred symmetry & magnetoelastic_kind)
    py_mel = fm.MagnetoelasticMaterial(
        "Py",
        Ms=8.0e5,
        A=1.3e-11,
        alpha=0.01,
        rho=8700.0,
        E=200.0e9,
        nu=0.30,
        lambda_s=1.0e-6,
    )
    assert py_mel.symmetry == "isotropic"
    assert py_mel.magnetoelastic_kind == "isotropic"
    assert fm.MagnetoelasticMaterial.from_catalog_properties("Py", py_mel.to_catalog_properties()) == py_mel

    # Form B: Cubic via (lambda_100, lambda_111) -> exact B1/B2 conversion
    lam_mel = fm.MagnetoelasticMaterial(
        "CubicLambda",
        Ms=8.0e5,
        A=1.3e-11,
        alpha=0.01,
        rho=5170.0,
        C11=250.0e9,
        C12=150.0e9,
        C44=80.0e9,
        lambda_100=20.0e-6,
        lambda_111=10.0e-6,
    )
    law = lam_mel.to_coupling().resolve_law_ir(lam_mel.to_elasticity(), default_name="lam")
    assert law["b1"] == pytest.approx(-3.0e6, rel=1e-12)
    assert law["b2"] == pytest.approx(-2.4e6, rel=1e-12)
    lam_props = lam_mel.to_catalog_properties()
    assert lam_props["lambda_100"] == 20.0e-6
    assert lam_props["lambda_111"] == 10.0e-6
    assert "b1_j_m3" not in lam_props
    assert fm.MagnetoelasticMaterial.from_catalog_properties("CubicLambda", lam_props) == lam_mel

    # Form B: Hexagonal (inferred symmetry & magnetoelastic_kind)
    co_mel = fm.MagnetoelasticMaterial(
        "Co_hcp",
        Ms=1.4e6,
        Aex=3.0e-11,
        alpha=0.01,
        rho=8900.0,
        C11=307.0e9,
        C12=165.0e9,
        C13=103.0e9,
        C33=358.0e9,
        C44=75.5e9,
        B1=-8.1e6,
        B2=-29.0e6,
        B3=28.2e6,
        B4=-2.5e7,
        anisotropy_reference="clamped",
        include_rotation=False,
    )
    assert co_mel.symmetry == "hexagonal"
    assert co_mel.magnetoelastic_kind == "hexagonal"
    assert co_mel.to_coupling().anisotropy_reference == "clamped"
    assert co_mel.to_coupling().include_rotation is False
    assert fm.MagnetoelasticMaterial.from_catalog_properties("Co_hcp", co_mel.to_catalog_properties()) == co_mel


def test_magnetoelastic_material_validation_and_incompatibility_errors() -> None:
    # Conflicting A and Aex
    with pytest.raises(ValueError, match="conflicting A"):
        fm.MagnetoelasticMaterial(
            "bad",
            Ms=8e5,
            A=1.3e-11,
            Aex=1.4e-11,
            alpha=0.01,
            rho=8700.0,
            E=200e9,
            nu=0.30,
            lambda_s=1e-6,
        )

    # Isotropic coupling with cubic elasticity MUST fail closed
    with pytest.raises(ValueError, match="isotropic magnetoelastic coupling requires isotropic elasticity"):
        fm.MagnetoelasticMaterial(
            "bad_iso_cubic",
            Ms=1.4e5,
            A=3.7e-12,
            alpha=1e-4,
            symmetry="cubic",
            rho=5170.0,
            C11=269e9,
            C12=107.7e9,
            C44=76.4e9,
            magnetoelastic_kind="isotropic",
            lambda_s=1e-6,
        )

    # Cubic lambda_100/lambda_111 with hexagonal elasticity MUST fail closed eagerly
    with pytest.raises(ValueError, match="requires cubic or isotropic elasticity"):
        fm.MagnetoelasticMaterial(
            "bad_hex_lambda",
            Ms=1.4e6,
            A=3.0e-11,
            alpha=0.01,
            rho=8900.0,
            C11=307e9,
            C12=165e9,
            C13=103e9,
            C33=358e9,
            C44=75.5e9,
            magnetoelastic_kind="cubic",
            lambda_100=1e-5,
            lambda_111=1e-5,
        )

    # Born stability failure inside MagnetoelasticMaterial
    with pytest.raises(ValueError, match="Born stability"):
        fm.MagnetoelasticMaterial(
            "unstable",
            Ms=1.4e5,
            A=3.7e-12,
            alpha=1e-4,
            rho=5170.0,
            C11=100e9,
            C12=120e9,
            C44=50e9,
            B1=0.348e6,
            B2=0.696e6,
        )

    # Mixing composed and flat kwargs
    with pytest.raises(ValueError, match="cannot mix composed"):
        fm.MagnetoelasticMaterial(
            "mixed",
            magnetic=fm.Material("YIG", Ms=1.4e5, A=3.7e-12, alpha=1e-4),
            elasticity=fm.Elasticity.cubic(rho=5170.0, C11=269e9, C12=107.7e9, C44=76.4e9),
            coupling=fm.MagnetoelasticCoupling.cubic(B1=0.348e6, B2=0.696e6),
            Ms=1.4e5,
        )
    for extra_kw in (
        {"thermal_bath": True},
        {"anisotropy_reference": "clamped"},
        {"include_rotation": False},
        {"include_shape_rotation": True},
        {"include_barnett_field": True},
    ):
        with pytest.raises(ValueError, match="cannot mix composed"):
            fm.MagnetoelasticMaterial(
                "mixed_flags",
                magnetic=fm.Material("YIG", Ms=1.4e5, A=3.7e-12, alpha=1e-4),
                elasticity=fm.Elasticity.cubic(rho=5170.0, C11=269e9, C12=107.7e9, C44=76.4e9),
                coupling=fm.MagnetoelasticCoupling.cubic(B1=0.348e6, B2=0.696e6),
                **extra_kw,  # type: ignore[arg-type]
            )

    # Half-specified cubic coupling MUST fail closed (lambda_100 without B2/lambda_111 and vice versa)
    with pytest.raises(ValueError, match="requires B2 or lambda_111"):
        fm.MagnetoelasticCoupling(kind="cubic", lambda_100=-1.44e-6)
    with pytest.raises(ValueError, match="requires B1 or lambda_100"):
        fm.MagnetoelasticCoupling(kind="cubic", lambda_111=-2.4e-6)

    half_cubic_props = {
        "Ms": 1.4e5,
        "Aex": 3.7e-12,
        "alpha": 1.0e-4,
        "Dind": None,
        "Dbulk": None,
        "density_kg_m3": 5170.0,
        "elastic_symmetry": "cubic",
        "c11_pa": 269.0e9,
        "c12_pa": 107.7e9,
        "c44_pa": 76.4e9,
        "magnetoelastic_kind": "cubic",
        "lambda_100": -1.44e-6,
    }
    with pytest.raises(ValueError, match="b2_j_m3 or lambda_111"):
        fm.MagnetoelasticMaterial.from_catalog_properties("BadYIG", half_cubic_props)

    half_cubic_props_2 = {
        **{k: v for k, v in half_cubic_props.items() if k != "lambda_100"},
        "lambda_111": -2.4e-6,
    }
    with pytest.raises(ValueError, match="b1_j_m3 or lambda_100"):
        fm.MagnetoelasticMaterial.from_catalog_properties("BadYIG2", half_cubic_props_2)

    # Mixed cubic (B1 + lambda_111) and (lambda_100 + B2) remain valid
    mixed_1 = fm.MagnetoelasticCoupling.cubic(B1=0.348e6, lambda_111=-2.4e-6)
    mixed_2 = fm.MagnetoelasticCoupling.cubic(lambda_100=-1.44e-6, B2=0.696e6)
    assert mixed_1.B1 == 0.348e6 and mixed_1.lambda_111 == -2.4e-6
    assert mixed_2.lambda_100 == -1.44e-6 and mixed_2.B2 == 0.696e6


# ── 4. 10-Entry Built-in Catalog & PublishedMaterialVersion ──────────────────


def test_builtin_10_material_catalog_exact_si_values_and_accessors() -> None:
    expected_magnetoelastic = {
        "permalloy": (8.0e5, 1.3e-11, 0.01, 8700.0, "isotropic", "isotropic", "https://doi.org/10.1063/1.3072096"),
        "cofeb": (1.0e6, 1.5e-11, 0.008, 7700.0, "isotropic", "isotropic", "https://doi.org/10.1063/1.2711781"),
        "yig": (1.4e5, 3.7e-12, 1.0e-4, 5170.0, "cubic", "cubic", "https://doi.org/10.1109/TMAG.1988.194098"),
        "nickel": (4.85e5, 8.0e-12, 0.03, 8908.0, "cubic", "cubic", "https://doi.org/10.1103/RevModPhys.17.15"),
        "iron": (1.7e6, 2.1e-11, 0.002, 7874.0, "cubic", "cubic", "https://doi.org/10.1063/1.1724669"),
    }
    for fam, (ms, aex, alpha, rho, sym, mel_kind, ref0_url) in expected_magnetoelastic.items():
        v = getattr(getattr(fm.materials, fam), "v1")
        b = getattr(fm.materials.builtins, fam)
        assert v is b
        assert isinstance(v, PublishedMaterialVersion)
        assert v.material_class == "magnetoelastic"
        assert v.Ms == ms
        assert v.Aex == aex
        assert v.alpha == alpha
        assert v.Dind is None
        assert v.Dbulk is None
        assert v.rho == rho
        assert v.elastic_symmetry == sym
        assert v._source["catalog_id"] == f"builtin:{fam}"
        assert v._source["kind"] == "builtin"
        assert v._source["references"][0]["url"] == ref0_url
        assert len(v._source["references"]) >= 2

        mag = v.to_magnetic_material()
        assert isinstance(mag, fm.Material)
        assert mag.Ms == ms and mag.A == aex and mag.alpha == alpha
        el = v.to_elasticity()
        assert isinstance(el, fm.Elasticity)
        assert el.symmetry == sym and el.rho == rho
        cpl = v.to_coupling()
        assert isinstance(cpl, fm.MagnetoelasticCoupling)
        assert cpl.kind == mel_kind
        mat = v.to_material()
        assert isinstance(mat, fm.MagnetoelasticMaterial)

    expected_solids = {
        "ggg": (7080.0, "cubic", "https://doi.org/10.1063/1.1659195"),
        "sio2": (2200.0, "isotropic", "https://doi.org/10.1007/978-3-662-06938-7"),
        "silicon": (2329.0, "cubic", "https://doi.org/10.1109/JMEMS.2009.2039697"),
        "aluminum": (2700.0, "isotropic", "https://doi.org/10.1063/1.3253150"),
        "yz_linbo3": (4647.0, "trigonal_3m", "https://doi.org/10.1121/1.1910709"),
    }
    for fam, (rho, sym, ref0_url) in expected_solids.items():
        v = getattr(getattr(fm.materials, fam), "v1")
        b = getattr(fm.materials.builtins, fam)
        assert v is b
        assert v.material_class == "elastic_solid"
        # Safe None magnetic accessors on elastic_solid
        assert v.Ms is None
        assert v.Aex is None
        assert v.alpha is None
        assert v.Dind is None
        assert v.Dbulk is None
        assert v.rho == rho
        assert v.elastic_symmetry == sym
        assert v._source["references"][0]["url"] == ref0_url
        with pytest.raises(ValueError, match="elastic_solid"):
            v.to_magnetic_material()
        with pytest.raises(ValueError, match="does not define magnetoelastic coupling"):
            v.to_coupling()
        el = v.to_elasticity()
        assert isinstance(el, fm.Elasticity)
        assert el.symmetry == sym and el.rho == rho
        mat = v.to_material()
        assert isinstance(mat, fm.ElasticMaterial)
        assert mat.symmetry == sym and mat.rho == rho

    # Verify exact YIG, Ni, Fe, CoFeB, Py, GGG, YZ-LiNbO3 numbers
    assert fm.materials.cofeb.v1.properties["lambda_s"] == 30.0e-6
    assert fm.materials.nickel.v1.properties["b1_j_m3"] == 6.831e6
    assert fm.materials.nickel.v1.properties["b2_j_m3"] == 8.784e6
    assert fm.materials.iron.v1.properties["b1_j_m3"] == -3.43e6
    assert fm.materials.iron.v1.properties["b2_j_m3"] == 7.83e6
    assert fm.materials.yz_linbo3.v1.properties["c14_pa"] == 9.0e9
    assert fm.materials.yz_linbo3.v1.properties["c33_pa"] == 245.0e9


def test_user_published_version_precedence_and_unavailable_catalog() -> None:
    custom_yig_v1 = {
        "source": {
            "catalog_id": "custom:published:yig:v1",
            "catalog_revision": 4,
            "name": "Lab YIG v1",
            "kind": "custom",
            "properties": {
                "Ms": 1.55e5,
                "Aex": 3.9e-12,
                "alpha": 2.0e-4,
                "Dind": None,
                "Dbulk": None,
            },
            "references": [],
            "version": {"family": "yig", "version": "v1"},
        },
        "display_name": "Lab YIG v1",
        "archived": False,
    }
    # Default resolves built-in YIG
    assert fm.materials.yig.v1.material_class == "magnetoelastic"
    assert fm.materials.yig.v1.Ms == 1.4e5

    # Bound user-published yig.v1 overrides built-in fallback
    with _bind_catalog([custom_yig_v1]):
        user_yig = fm.materials.yig.v1
        assert user_yig.material_class == "ferromagnet"
        assert user_yig.Ms == 1.55e5
        assert user_yig.display_name == "Lab YIG v1"
        with pytest.raises(ValueError, match="does not define elastic properties"):
            user_yig.to_elasticity()
        with pytest.raises(ValueError, match="does not define magnetoelastic coupling"):
            user_yig.to_coupling()
        assert isinstance(user_yig.to_material(), fm.Material)
        # Other builtins still resolve via fallback
        assert fm.materials.ggg.v1.material_class == "elastic_solid"

    # Restored after context exit
    assert fm.materials.yig.v1.Ms == 1.4e5

    # Unavailable catalog blocks all lookups
    with _bind_unavailable_catalog():
        with pytest.raises(MaterialCatalogUnavailableError):
            _ = fm.materials.yig.v1
        with pytest.raises(MaterialCatalogUnavailableError):
            _ = fm.materials.builtins.ggg


# ── 5. World (MagnetHandle + SolidHandle) Authoring & Cross-Class Guards ─────


def test_world_magnet_and_solid_material_assignment_and_ir() -> None:
    fm.reset()
    study = fm.study("yig_ggg_first_class")
    study.engine("fem")
    study.mode("strict")

    ggg = study.solid(
        fm.Box(2.0e-6, 1.0e-6, 500e-9).translate((0.0, 0.0, -250e-9)),
        name="GGG",
        object_id="ggg-id",
    )
    yig = study.geometry(
        fm.Box(2.0e-6, 1.0e-6, 100e-9).translate((0.0, 0.0, 50e-9)),
        name="YIG",
        object_id="yig-id",
    )
    yig.m = fm.texture.uniform(1.0, 0.0, 0.0)

    # Assign first-class materials via fm.materials.*.v1
    ggg.material = fm.materials.ggg.v1
    yig.material = fm.materials.yig.v1
    assert ggg.material is fm.materials.ggg.v1
    assert yig.material is fm.materials.yig.v1
    assert ggg.elasticity is not None and ggg.elasticity.rho == 7080.0
    assert yig.Ms == 1.4e5 and yig.Aex == 3.7e-12
    assert yig.elasticity is not None and yig.elasticity.rho == 5170.0
    assert yig.magnetoelastic is not None and yig.magnetoelastic.B1 == 0.348e6

    ir = study.to_ir(include_geometry_assets=False)
    el_by_obj = {m["object_id"]: m for m in ir["elasticity_modules"]}
    assert set(el_by_obj) == {"yig-id", "ggg-id"}
    assert el_by_obj["ggg-id"]["density_kg_m3"] == 7080.0
    assert el_by_obj["yig-id"]["density_kg_m3"] == 5170.0
    assert len(ir["magnetoelastic_modules"]) == 1
    assert ir["magnetoelastic_modules"][0]["law"] == {
        "kind": "cubic",
        "name": "YIG_mel",
        "b1": 0.348e6,
        "b2": 0.696e6,
    }

    # Explicit overrides after body.material = ... remain 100% compatible
    custom_el = fm.Elasticity.cubic(rho=5200.0, C11=270e9, C12=108e9, C44=77e9)
    custom_cpl = fm.MagnetoelasticCoupling.cubic(B1=0.4e6, B2=0.8e6)
    yig.elasticity = custom_el
    yig.magnetoelastic = custom_cpl
    ir2 = study.to_ir(include_geometry_assets=False)
    el_by_obj2 = {m["object_id"]: m for m in ir2["elasticity_modules"]}
    assert el_by_obj2["yig-id"]["density_kg_m3"] == 5200.0
    assert ir2["magnetoelastic_modules"][0]["law"]["b1"] == 0.4e6


def test_world_material_escape_hatch_pure_magnetic_and_pure_elastic_only() -> None:
    # 1. Pure magnetic from magnetoelastic builtin via to_magnetic_material()
    fm.reset()
    study = fm.study("yig_pure_mag")
    study.engine("fem")
    yig = study.geometry(fm.Box(1e-6, 1e-6, 50e-9), name="YIG", object_id="yig-id")
    yig.material = fm.materials.yig.v1.to_magnetic_material()
    assert isinstance(yig.material, fm.Material)
    assert yig.elasticity is None
    assert yig.magnetoelastic is None
    ir = study.to_ir(include_geometry_assets=False)
    assert "elasticity_modules" not in ir
    assert "magnetoelastic_modules" not in ir

    # 2. Pure elastic_only study using solid.material = fm.materials.yz_linbo3.v1
    fm.reset()
    el_study = fm.study("pure_saw")
    el_study.engine("fem")
    el_study.mode("strict")
    sub = el_study.solid(fm.Box(4e-6, 1e-6, 500e-9), name="LiNbO3", object_id="ln-id")
    sub.material = fm.materials.yz_linbo3.v1
    sub.mechanical_bc.clamped(faces=("z-",))
    el_study.stages.add_eigenmodes(stage_id="modes", count=6, include_demag=False, include_mechanics=True)
    el_ir = el_study.to_ir(stage_index=0, include_geometry_assets=False)
    assert el_ir["magnets"] == []
    assert len(el_ir["elasticity_modules"]) == 1
    assert el_ir["elasticity_modules"][0]["stiffness"]["symmetry"] == "trigonal3m"
    assert el_ir["elasticity_modules"][0]["stiffness"]["c14_pa"] == 9.0e9

    # 3. solid.material = None clears material/version but keeps explicit elasticity
    explicit_el = fm.Elasticity.isotropic(rho=2200.0, E=73e9, nu=0.17)
    sub.elasticity = explicit_el
    sub.material = None
    assert sub.material is None
    assert sub.elasticity is explicit_el


def test_world_cross_class_material_rejection() -> None:
    fm.reset()
    study = fm.study("cross_class")
    mag = study.geometry(fm.Box(1e-6, 1e-6, 50e-9), name="mag", object_id="mag-id")
    sol = study.solid(fm.Box(1e-6, 1e-6, 500e-9), name="sol", object_id="sol-id")

    ggg_el = fm.ElasticMaterial("GGG", rho=7080.0, C11=285.7e9, C12=114.9e9, C44=90.2e9)
    py_mag = fm.Material("Py", Ms=8e5, A=1.3e-11, alpha=0.01)
    yig_mel = fm.materials.yig.v1.to_material()

    # Magnet rejects elastic_solid
    with pytest.raises(TypeError, match="elastic_solid"):
        mag.material = ggg_el  # type: ignore[assignment]
    with pytest.raises(ValueError, match="elastic_solid"):
        mag.material = fm.materials.ggg.v1

    # Solid rejects ferromagnet & magnetoelastic
    with pytest.raises(TypeError, match="ElasticMaterial"):
        sol.material = py_mag  # type: ignore[assignment]
    with pytest.raises(TypeError, match="ElasticMaterial"):
        sol.material = yig_mel  # type: ignore[assignment]
    with pytest.raises(ValueError, match="elastic_solid"):
        sol.material = fm.materials.yig.v1

    # Direct MagnetoelasticMaterial assignment on MagnetHandle and ElasticMaterial on SolidHandle succeed
    mag.material = yig_mel
    sol.material = ggg_el
    assert mag.material is yig_mel
    assert sol.material is ggg_el


# ── 6. Low-Level Ferromagnet, NonMagneticSolid, and Problem Auto-Derivation ──


def test_problem_auto_derives_modules_from_first_class_materials_and_fails_on_duplicates() -> None:
    yig_mel = fm.MagnetoelasticMaterial(
        "YIG",
        Ms=1.4e5,
        Aex=3.7e-12,
        alpha=1.0e-4,
        rho=5170.0,
        C11=269.0e9,
        C12=107.7e9,
        C44=76.4e9,
        B1=0.348e6,
        B2=0.696e6,
    )
    ggg_el = fm.ElasticMaterial(
        "GGG",
        rho=7080.0,
        C11=285.7e9,
        C12=114.9e9,
        C44=90.2e9,
    )
    box_fm = fm.Box(1e-6, 1e-6, 50e-9, name="yig_geom")
    box_nm = fm.Box(1e-6, 1e-6, 500e-9, name="ggg_geom")

    # Ferromagnet rejects ElasticMaterial
    with pytest.raises(TypeError, match="ElasticMaterial"):
        fm.Ferromagnet("bad", box_fm, ggg_el)  # type: ignore[arg-type]

    # NonMagneticSolid rejects Material / MagnetoelasticMaterial
    with pytest.raises(TypeError, match="ElasticMaterial"):
        fm.NonMagneticSolid("bad", box_nm, material=yig_mel)  # type: ignore[arg-type]

    mag = fm.Ferromagnet("yig", box_fm, yig_mel, object_id="yig-id")
    assert isinstance(mag.material, fm.Material)
    assert mag.material.Ms == 1.4e5
    assert mag._magnetoelastic_material is yig_mel

    sol = fm.NonMagneticSolid("ggg", box_nm, material=ggg_el, object_id="ggg-id")
    assert sol.id == "ggg-id"

    prob = fm.Problem(
        name="coupled_lowlevel",
        magnets=(mag,),
        solids=(sol,),
        energy=(fm.Exchange(),),
        study=fm.Relaxation(outputs=(), mechanics="quasistatic"),
    )
    ir = prob.to_ir(include_geometry_assets=False)
    el_by_oid = {m["object_id"]: m for m in ir["elasticity_modules"]}
    assert set(el_by_oid) == {"yig-id", "ggg-id"}
    assert len(ir["magnetoelastic_modules"]) == 1
    assert ir["magnetoelastic_modules"][0]["object_id"] == "yig-id"
    assert any(obj["object_id"] == "ggg-id" and obj["type"] == "solid" for obj in ir["physics_objects"])

    # dataclasses.replace(prob, ...) MUST work without triggering duplicate error
    replaced = replace(prob, study=fm.TimeEvolution(dynamics=fm.LLG(), outputs=(), mechanics="elastodynamics"))
    assert len(replaced.elasticity_modules) == 2
    assert len(replaced.magnetoelastic_modules) == 1

    # Pure elastic_only Problem via NonMagneticSolid(material=...)
    el_only_prob = fm.Problem(
        name="elastic_only_lowlevel",
        magnets=(),
        solids=(sol,),
        energy=(),
        study=fm.Eigenmodes(outputs=(fm.SaveSpectrum(),), count=4, include_demag=False, include_mechanics=True),
    )
    el_only_ir = el_only_prob.to_ir(include_geometry_assets=False)
    assert el_only_ir["magnets"] == []
    assert len(el_only_ir["elasticity_modules"]) == 1
    assert el_only_ir["elasticity_modules"][0]["object_id"] == "ggg-id"

    # Fail closed on duplicate explicit ObjectElasticityModule for Ferromagnet
    dup_el = fm.ObjectElasticityModule(
        id="dup-el",
        object_id="yig-id",
        elasticity=yig_mel.to_elasticity(),
    )
    with pytest.raises(ValueError, match="Duplicate elasticity module"):
        fm.Problem(
            name="dup_fm_el",
            magnets=(mag,),
            energy=(fm.Exchange(),),
            elasticity_modules=(dup_el,),
            study=fm.Relaxation(outputs=()),
        )

    # Fail closed on duplicate explicit ObjectMagnetoelasticModule for Ferromagnet
    dup_mel = fm.ObjectMagnetoelasticModule(
        id="dup-mel",
        object_id="yig-id",
        coupling=yig_mel.to_coupling(),
    )
    with pytest.raises(ValueError, match="Duplicate magnetoelastic module"):
        fm.Problem(
            name="dup_fm_mel",
            magnets=(mag,),
            energy=(fm.Exchange(),),
            magnetoelastic_modules=(dup_mel,),
            study=fm.Relaxation(outputs=()),
        )

    # Fail closed on duplicate explicit ObjectElasticityModule for NonMagneticSolid
    dup_solid_el = fm.ObjectElasticityModule(
        id="dup-solid-el",
        object_id="ggg-id",
        elasticity=ggg_el.to_elasticity(),
    )
    with pytest.raises(ValueError, match="Duplicate elasticity definition for solid"):
        fm.Problem(
            name="dup_solid",
            magnets=(),
            solids=(sol,),
            energy=(),
            elasticity_modules=(dup_solid_el,),
            study=fm.Eigenmodes(outputs=(fm.SaveSpectrum(),), count=4, include_demag=False, include_mechanics=True),
        )


# ── 7. v2.1 Full 7-Symmetry, SO(3) Orientation, and 5-Damping Catalog Round-Trip ──


def test_v21_all_seven_symmetries_orientation_and_five_damping_catalog_roundtrip() -> None:
    orient_111 = fm.CrystalOrientation.miller(x=(1, -1, 0), z=(1, 1, 1))
    s2 = math.sqrt(0.5)
    orient_45 = fm.CrystalOrientation.from_matrix(((s2, s2, 0.0), (-s2, s2, 0.0), (0.0, 0.0, 1.0)))

    spd_21 = [
        215e9, 55e9, 42e9, 6e9, -2e9, 1e9,
        225e9, 48e9, -6e9, 1e9, 0.0,
        240e9, 0.0, 2e9, 0.0,
        72e9, 1e9, 0.0,
        78e9, 4e9,
        84e9,
    ]
    visc_psd_21 = [0.0] * 21
    for idx, val in ((0, 0.012), (6, 0.012), (11, 0.014), (15, 0.004), (18, 0.004), (20, 0.005)):
        visc_psd_21[idx] = val

    # 1. All 7 elastic symmetries on ElasticMaterial (lossless to/from catalog)
    elastic_cases = [
        fm.ElasticMaterial("Iso", symmetry="isotropic", rho=2200.0, E=73e9, nu=0.17),
        fm.ElasticMaterial("Cub", symmetry="cubic", rho=7080.0, C11=285.7e9, C12=114.9e9, C44=90.2e9),
        fm.ElasticMaterial(
            "Hex",
            symmetry="hexagonal",
            rho=8900.0,
            C11=307e9,
            C12=165e9,
            C13=103e9,
            C33=358e9,
            C44=75.5e9,
            crystal_axes=orient_45,
        ),
        fm.ElasticMaterial(
            "Tri",
            symmetry="trigonal_3m",
            rho=4647.0,
            C11=203e9,
            C12=53e9,
            C13=75e9,
            C14=9e9,
            C33=245e9,
            C44=60e9,
            crystal_axes=orient_111,
        ),
        fm.ElasticMaterial(
            "Tet",
            symmetry="tetragonal_4mmm",
            rho=4250.0,
            C11=270e9,
            C12=176e9,
            C13=149e9,
            C33=480e9,
            C44=124e9,
            C66=192e9,
            crystal_axes=orient_111,
        ),
        fm.ElasticMaterial(
            "Ortho",
            symmetry="orthorhombic",
            rho=3900.0,
            C11=210e9,
            C12=62e9,
            C13=54e9,
            C22=235e9,
            C23=58e9,
            C33=260e9,
            C44=74e9,
            C55=81e9,
            C66=88e9,
            crystal_axes=orient_45,
        ),
        fm.ElasticMaterial(
            "Aniso21",
            symmetry="anisotropic",
            rho=5100.0,
            voigt_21=spd_21,
            crystal_axes=orient_111,
        ),
    ]
    for mat in elastic_cases:
        props = mat.to_catalog_properties()
        assert props["elastic_symmetry"] == mat.symmetry
        rebuilt = fm.ElasticMaterial.from_catalog_properties(mat.name, props)
        assert rebuilt == mat

    # Verify tetragonal4mmm alias
    tet_props = elastic_cases[4].to_catalog_properties()
    assert (
        fm.ElasticMaterial.from_catalog_properties("Tet", {**tet_props, "elastic_symmetry": "tetragonal4mmm"})
        == elastic_cases[4]
    )

    # 2. All 5 mechanical damping models (including KelvinVoigt from_fQ & Rayleigh from_Q_window)
    damping_cases = [
        ("none_default", None, {}, None),
        ("none_explicit", fm.NoMechanicalDamping(), {}, None),
        ("mass_pos", fm.MassProportionalDamping(2.5e3), {"mechanical_damping_eta_m_per_s": 2.5e3}, None),
        ("mass_zero", fm.MassProportionalDamping(0.0), {"mechanical_damping_eta_m_per_s": 0.0}, None),
        (
            "kv_direct",
            fm.KelvinVoigtDamping(viscosity_voigt_pa_s=visc_psd_21),
            {},
            {"kind": "kelvin_voigt", "viscosity_voigt_pa_s": visc_psd_21},
        ),
        (
            "kv_fq",
            fm.KelvinVoigtDamping.from_fQ(fQ_longitudinal=1.0e13, fQ_transverse=5.0e12),
            {},
            {"kind": "kelvin_voigt", "fq_longitudinal_hz": 1.0e13, "fq_transverse_hz": 5.0e12},
        ),
        (
            "rayleigh_qwin",
            fm.RayleighDamping.from_Q_window(f1_hz=1.0e9, f2_hz=5.0e9, Q=500.0),
            {},
            "rayleigh",
        ),
        (
            "combined",
            fm.CombinedMechanicalDamping(eta_m_per_s=1.5e3, viscosity_voigt_pa_s=visc_psd_21),
            {},
            {"kind": "combined", "eta_m_per_s": 1.5e3, "viscosity_voigt_pa_s": visc_psd_21},
        ),
    ]
    for label, damp, expected_legacy, expected_md in damping_cases:
        mat = fm.ElasticMaterial(
            f"GGG_{label}",
            symmetry="cubic",
            rho=7080.0,
            C11=285.7e9,
            C12=114.9e9,
            C44=90.2e9,
            crystal_axes=orient_111,
            damping=damp,
        )
        props = mat.to_catalog_properties()
        if expected_legacy:
            assert props["mechanical_damping_eta_m_per_s"] == expected_legacy["mechanical_damping_eta_m_per_s"]
            assert "mechanical_damping" not in props
        elif expected_md is None:
            assert "mechanical_damping_eta_m_per_s" not in props
            assert "mechanical_damping" not in props
        elif expected_md == "rayleigh":
            assert "mechanical_damping_eta_m_per_s" not in props
            assert props["mechanical_damping"]["kind"] == "rayleigh"
            assert props["mechanical_damping"]["alpha_r_per_s"] == pytest.approx(damp.alpha_r_per_s)
            assert props["mechanical_damping"]["beta_r_s"] == pytest.approx(damp.beta_r_s)
        else:
            assert "mechanical_damping_eta_m_per_s" not in props
            assert props["mechanical_damping"] == expected_md

        rebuilt = fm.ElasticMaterial.from_catalog_properties(mat.name, props)
        assert rebuilt == mat
        if label == "kv_fq":
            assert isinstance(rebuilt.damping, fm.KelvinVoigtDamping)
            assert rebuilt.damping.viscosity_voigt_pa_s is None
            assert rebuilt.damping.fQ_longitudinal == 1.0e13
            assert rebuilt.damping.fQ_transverse == 5.0e12

    # 3. MagnetoelasticMaterial with tetragonal_4mmm, orthorhombic, anisotropic + orientation + v2 damping
    mel_cases = [
        fm.MagnetoelasticMaterial(
            "TetMel",
            Ms=1.1e6,
            Aex=1.8e-11,
            alpha=0.01,
            symmetry="tetragonal_4mmm",
            rho=8200.0,
            C11=270e9,
            C12=176e9,
            C13=149e9,
            C33=480e9,
            C44=124e9,
            C66=192e9,
            crystal_axes=orient_111,
            damping=fm.KelvinVoigtDamping.from_fQ(fQ_longitudinal=1.0e13, fQ_transverse=5.0e12),
            magnetoelastic_kind="cubic",
            B1=-4.0e6,
            B2=6.0e6,
        ),
        fm.MagnetoelasticMaterial(
            "OrthoMel",
            Ms=9.0e5,
            Aex=1.4e-11,
            alpha=0.005,
            symmetry="orthorhombic",
            rho=7500.0,
            C11=210e9,
            C12=62e9,
            C13=54e9,
            C22=235e9,
            C23=58e9,
            C33=260e9,
            C44=74e9,
            C55=81e9,
            C66=88e9,
            crystal_axes=orient_45,
            damping=fm.RayleighDamping.from_Q_window(f1_hz=1.0e9, f2_hz=4.0e9, Q=400.0),
            magnetoelastic_kind="hexagonal",
            B1=-8.0e6,
            B2=-25.0e6,
            B3=22.0e6,
            B4=-18.0e6,
        ),
        fm.MagnetoelasticMaterial(
            "AnisoMel",
            Ms=5.0e5,
            Aex=8.0e-12,
            alpha=0.002,
            symmetry="anisotropic",
            rho=6200.0,
            voigt_21=spd_21,
            crystal_axes=orient_111,
            damping=fm.CombinedMechanicalDamping(eta_m_per_s=2.0e3, viscosity_voigt_pa_s=visc_psd_21),
            magnetoelastic_kind="cubic",
            B1=0.5e6,
            B2=0.9e6,
        ),
    ]
    for mel in mel_cases:
        props = mel.to_catalog_properties()
        rebuilt = fm.MagnetoelasticMaterial.from_catalog_properties(mel.name, props)
        assert rebuilt == mel

    # Tetragonal/orthorhombic/anisotropic reject isotropic coupling & cubic lambda_100/lambda_111
    with pytest.raises(ValueError, match="isotropic magnetoelastic coupling requires isotropic elasticity"):
        fm.MagnetoelasticMaterial(
            "BadTetIso",
            Ms=1e6,
            A=1e-11,
            alpha=0.01,
            symmetry="tetragonal_4mmm",
            rho=8000.0,
            C11=270e9,
            C12=176e9,
            C13=149e9,
            C33=480e9,
            C44=124e9,
            C66=192e9,
            magnetoelastic_kind="isotropic",
            lambda_s=1e-6,
        )
    with pytest.raises(ValueError, match="requires cubic or isotropic elasticity"):
        fm.MagnetoelasticMaterial(
            "BadAnisoLam",
            Ms=1e6,
            A=1e-11,
            alpha=0.01,
            symmetry="anisotropic",
            rho=6000.0,
            voigt_21=spd_21,
            magnetoelastic_kind="cubic",
            lambda_100=1e-5,
            lambda_111=1e-5,
        )


def test_v21_catalog_validation_born_spd_so3_psd_and_damping_coexistence() -> None:
    from fullmag.runtime.material_assets import validate_material_properties_for_class

    base_cubic = {
        "density_kg_m3": 7080.0,
        "elastic_symmetry": "cubic",
        "c11_pa": 285.7e9,
        "c12_pa": 114.9e9,
        "c44_pa": 90.2e9,
    }

    # 1. Born SPD boundary failures for tetragonal_4mmm, orthorhombic (3x3 det < 0), anisotropic
    with pytest.raises(ValueError, match="Born SPD"):
        validate_material_properties_for_class(
            "elastic_solid",
            {
                "density_kg_m3": 4250.0,
                "elastic_symmetry": "tetragonal_4mmm",
                "c11_pa": 270e9,
                "c12_pa": 176e9,
                "c13_pa": 149e9,
                "c33_pa": 480e9,
                "c44_pa": 124e9,
                "c66_pa": 0.0,
            },
        )
    with pytest.raises(ValueError, match="Born SPD"):
        validate_material_properties_for_class(
            "elastic_solid",
            {
                "density_kg_m3": 4250.0,
                "elastic_symmetry": "tetragonal_4mmm",
                "c11_pa": 100e9,
                "c12_pa": 50e9,
                "c13_pa": 100e9,
                "c33_pa": 100e9,
                "c44_pa": 50e9,
                "c66_pa": 50e9,
            },
        )
    # Orthorhombic with positive diagonals & positive 2x2 minors, but negative 3x3 determinant -> pivot 3 fails!
    with pytest.raises(ValueError, match="pivot 3"):
        validate_material_properties_for_class(
            "elastic_solid",
            {
                "density_kg_m3": 3900.0,
                "elastic_symmetry": "orthorhombic",
                "c11_pa": 100e9,
                "c22_pa": 100e9,
                "c33_pa": 100e9,
                "c12_pa": 70e9,
                "c13_pa": 70e9,
                "c23_pa": -70e9,
                "c44_pa": 50e9,
                "c55_pa": 50e9,
                "c66_pa": 50e9,
            },
        )
    # General anisotropic with negative eigenvalue
    bad_v21 = [
        100e9, 90e9, 0.0, 0.0, 0.0, 0.0,
        80e9, 0.0, 0.0, 0.0, 0.0,
        100e9, 0.0, 0.0, 0.0,
        50e9, 0.0, 0.0,
        50e9, 0.0,
        50e9,
    ]
    with pytest.raises(ValueError, match="Born SPD"):
        validate_material_properties_for_class(
            "elastic_solid",
            {
                "density_kg_m3": 5000.0,
                "elastic_symmetry": "anisotropic",
                "voigt_21_pa": bad_v21,
            },
        )

    # 2. Stiffness field exclusivity
    with pytest.raises(ValueError, match="forbids stiffness constant"):
        validate_material_properties_for_class("elastic_solid", {**base_cubic, "c66_pa": 90.0e9})
    with pytest.raises(ValueError, match="forbids stiffness constant"):
        validate_material_properties_for_class("elastic_solid", {**base_cubic, "voigt_21_pa": [0.0] * 21})

    # 3. SO(3) crystal_rotation_so3 validation
    with pytest.raises(ValueError, match="det\\(R\\) == \\+1"):
        validate_material_properties_for_class(
            "elastic_solid",
            {**base_cubic, "crystal_rotation_so3": [[-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]},
        )
    with pytest.raises(ValueError, match="orthonormal"):
        validate_material_properties_for_class(
            "elastic_solid",
            {
                **base_cubic,
                "crystal_rotation_so3": [[1.0 + 2e-12, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            },
        )

    # 4. Mechanical damping validation + legacy coexistence rules (Section 2.2)
    # Consistent pair: none + eta=0.0 -> valid, omits both
    res_none_zero = validate_material_properties_for_class(
        "elastic_solid",
        {**base_cubic, "mechanical_damping": {"kind": "none"}, "mechanical_damping_eta_m_per_s": 0.0},
    )
    assert "mechanical_damping" not in res_none_zero
    assert "mechanical_damping_eta_m_per_s" not in res_none_zero

    # Consistent pair: mass_proportional(2500) + eta=2500 -> valid, canonicalizes to scalar eta
    res_mass_pair = validate_material_properties_for_class(
        "elastic_solid",
        {
            **base_cubic,
            "mechanical_damping": {"kind": "mass_proportional", "eta_m_per_s": 2500.0},
            "mechanical_damping_eta_m_per_s": 2500.0,
        },
    )
    assert res_mass_pair["mechanical_damping_eta_m_per_s"] == 2500.0
    assert "mechanical_damping" not in res_mass_pair

    # Structured mass_proportional alone -> accepted and canonicalized
    res_mass_only = validate_material_properties_for_class(
        "elastic_solid",
        {**base_cubic, "mechanical_damping": {"kind": "mass_proportional", "eta_m_per_s": 3100.0}},
    )
    assert res_mass_only["mechanical_damping_eta_m_per_s"] == 3100.0
    assert "mechanical_damping" not in res_mass_only

    # Conflicting pairs MUST reject with exact error message
    for bad_pair in (
        {"mechanical_damping": {"kind": "none"}, "mechanical_damping_eta_m_per_s": 1.0},
        {"mechanical_damping": {"kind": "mass_proportional", "eta_m_per_s": 2500.0}, "mechanical_damping_eta_m_per_s": 2600.0},
        {"mechanical_damping": {"kind": "rayleigh", "alpha_r_per_s": 1e4, "beta_r_s": 1e-13}, "mechanical_damping_eta_m_per_s": 0.0},
    ):
        with pytest.raises(
            ValueError,
            match="conflicting mechanical_damping and mechanical_damping_eta_m_per_s; specify only one",
        ):
            validate_material_properties_for_class("elastic_solid", {**base_cubic, **bad_pair})

    # Kelvin-Voigt strict XOR and PSD check
    valid_visc = [0.01, 0.0, 0.0, 0.0, 0.0, 0.0, 0.01, 0.0, 0.0, 0.0, 0.0, 0.01, 0.0, 0.0, 0.0, 0.005, 0.0, 0.0, 0.005, 0.0, 0.005]
    with pytest.raises(ValueError, match="not both"):
        validate_material_properties_for_class(
            "elastic_solid",
            {
                **base_cubic,
                "mechanical_damping": {
                    "kind": "kelvin_voigt",
                    "viscosity_voigt_pa_s": valid_visc,
                    "fq_longitudinal_hz": 1e13,
                    "fq_transverse_hz": 5e12,
                },
            },
        )
    with pytest.raises(ValueError, match="fq_longitudinal_hz"):
        validate_material_properties_for_class(
            "elastic_solid",
            {**base_cubic, "mechanical_damping": {"kind": "kelvin_voigt", "fq_longitudinal_hz": 1e13}},
        )
    non_psd_visc = list(valid_visc)
    non_psd_visc[1] = 0.02  # off-diagonal 0.02 > sqrt(0.01 * 0.01) => indefinite
    with pytest.raises(ValueError, match="positive semi-definite"):
        validate_material_properties_for_class(
            "elastic_solid",
            {
                **base_cubic,
                "mechanical_damping": {"kind": "kelvin_voigt", "viscosity_voigt_pa_s": non_psd_visc},
            },
        )

    # 5. Ferromagnet forbids all 7 new mechanical keys
    base_fm = {"Ms": 8e5, "Aex": 1.3e-11, "alpha": 0.01, "Dind": None, "Dbulk": None}
    for key, val in (
        ("c22_pa", 200e9),
        ("c23_pa", 50e9),
        ("c55_pa", 75e9),
        ("c66_pa", 80e9),
        ("voigt_21_pa", [0.0] * 21),
        ("crystal_rotation_so3", [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]),
        ("mechanical_damping", {"kind": "none"}),
    ):
        with pytest.raises(ValueError, match="forbidden for ferromagnet"):
            validate_material_properties_for_class("ferromagnet", {**base_fm, key: val})


def test_reconcile_material_assets_property_signature_and_offline_script_roundtrip_v21(tmp_path) -> None:
    from fullmag.runtime.material_assets import (
        MATERIAL_ASSETS_VERSION,
        _property_signature,
        reconcile_material_assets,
    )
    from fullmag.runtime.scene_document import build_scene_document_from_builder
    from fullmag.runtime.script_builder import (
        export_builder_draft,
        render_scene_document_as_script,
    )

    orient = fm.CrystalOrientation.miller(x=(1, -1, 0), z=(1, 1, 1))
    orient_rot = orient.to_ir()
    spd_21 = [
        215e9, 55e9, 42e9, 6e9, -2e9, 1e9,
        225e9, 48e9, -6e9, 1e9, 0.0,
        240e9, 0.0, 2e9, 0.0,
        72e9, 1e9, 0.0,
        78e9, 4e9,
        84e9,
    ]
    visc_psd_21 = [0.0] * 21
    for idx, val in ((0, 0.012), (6, 0.012), (11, 0.014), (15, 0.004), (18, 0.004), (20, 0.005)):
        visc_psd_21[idx] = val

    # 1. _property_signature must be hashable for nested list/matrix/dict fields
    aniso_solid = fm.ElasticMaterial(
        "AnisoSolid",
        symmetry="anisotropic",
        rho=5100.0,
        voigt_21=spd_21,
        crystal_axes=orient,
        damping=fm.CombinedMechanicalDamping(eta_m_per_s=1.2e3, viscosity_voigt_pa_s=visc_psd_21),
    )
    aniso_props = aniso_solid.to_catalog_properties()
    sig = _property_signature("elastic_solid", aniso_props)
    assert isinstance(hash(sig), int)

    # 2. reconcile_material_assets deduplicates & forks cleanly without unhashable TypeError
    shared_meta = {
        "version": MATERIAL_ASSETS_VERSION,
        "materials": [
            {
                "id": "mat:shared-aniso",
                "name": "Shared Aniso",
                "material_class": "elastic_solid",
                "properties": aniso_props,
                "references": [],
            }
        ],
        "assignments": {"s0": "mat:shared-aniso", "s1": "mat:shared-aniso"},
        "object_ids": {"S0": "s0", "S1": "s1"},
    }
    mod_s0 = aniso_solid.to_module_ir("s0")
    edited_spd_21 = list(spd_21)
    edited_spd_21[0] = 220e9
    mod_s1 = fm.ElasticMaterial(
        "AnisoSolidEdited",
        symmetry="anisotropic",
        rho=5100.0,
        voigt_21=edited_spd_21,
        crystal_axes=orient,
        damping=fm.CombinedMechanicalDamping(eta_m_per_s=1.2e3, viscosity_voigt_pa_s=visc_psd_21),
    ).to_module_ir("s1")
    reconciled = reconcile_material_assets(
        shared_meta,
        [{"name": "S0", "object_id": "s0", "role": "solid"}, {"name": "S1", "object_id": "s1", "role": "solid"}],
        elasticity_modules=[mod_s0, mod_s1],
    )
    assert reconciled["assignments"]["s0"] == "mat:shared-aniso"
    assert reconciled["assignments"]["s1"] != "mat:shared-aniso"
    mats_by_id = {m["id"]: m for m in reconciled["materials"]}
    assert mats_by_id[reconciled["assignments"]["s0"]]["properties"]["voigt_21_pa"][0] == 215e9
    assert mats_by_id[reconciled["assignments"]["s1"]]["properties"]["voigt_21_pa"][0] == 220e9
    assert mats_by_id[reconciled["assignments"]["s1"]]["properties"]["crystal_rotation_so3"] == orient_rot
    assert mats_by_id[reconciled["assignments"]["s1"]]["properties"]["mechanical_damping"]["kind"] == "combined"

    # 3. Full world.py + script_builder offline round-trip for published anisotropic + from_fQ + tetragonal + Rayleigh
    published_catalog = [
        {
            "source": {
                "catalog_id": "custom:published:aniso_sub:v1",
                "catalog_revision": 1,
                "name": "Aniso Substrate",
                "kind": "custom",
                "material_class": "elastic_solid",
                "properties": {
                    "Ms": None,
                    "Aex": None,
                    "Dind": None,
                    "Dbulk": None,
                    "density_kg_m3": 5100.0,
                    "elastic_symmetry": "anisotropic",
                    "voigt_21_pa": spd_21,
                    "crystal_rotation_so3": orient_rot,
                    "mechanical_damping": {
                        "kind": "kelvin_voigt",
                        "fq_longitudinal_hz": 1.0e13,
                        "fq_transverse_hz": 5.0e12,
                    },
                },
                "references": [],
                "version": {"family": "aniso_sub", "version": "v1"},
            },
            "display_name": "Aniso Substrate",
            "archived": False,
        },
        {
            "source": {
                "catalog_id": "custom:published:tet_film:v1",
                "catalog_revision": 1,
                "name": "Tetragonal Film",
                "kind": "custom",
                "material_class": "magnetoelastic",
                "properties": {
                    "Ms": 1.1e6,
                    "Aex": 1.8e-11,
                    "alpha": 0.01,
                    "Dind": None,
                    "Dbulk": None,
                    "density_kg_m3": 8200.0,
                    "elastic_symmetry": "tetragonal_4mmm",
                    "c11_pa": 270e9,
                    "c12_pa": 176e9,
                    "c13_pa": 149e9,
                    "c33_pa": 480e9,
                    "c44_pa": 124e9,
                    "c66_pa": 192e9,
                    "crystal_rotation_so3": orient_rot,
                    "mechanical_damping": {
                        "kind": "rayleigh",
                        "alpha_r_per_s": 5.0e4,
                        "beta_r_s": 2.0e-14,
                    },
                    "magnetoelastic_kind": "cubic",
                    "b1_j_m3": -4.0e6,
                    "b2_j_m3": 6.0e6,
                    "anisotropy_reference": "stress_free",
                    "include_lattice_rotation": True,
                },
                "references": [],
                "version": {"family": "tet_film", "version": "v1"},
            },
            "display_name": "Tetragonal Film",
            "archived": False,
        },
    ]
    source = tmp_path / "v21_roundtrip.py"
    source.write_text(
        "import fullmag as fm\n"
        "study = fm.study('v21_full_elastic')\n"
        "study.engine('fem')\n"
        "study.mode('strict')\n"
        "sub = study.solid(fm.Box(2e-6, 1e-6, 400e-9).translate((0, 0, -200e-9)), name='Sub', object_id='sub-id')\n"
        "film = study.geometry(fm.Box(2e-6, 1e-6, 80e-9).translate((0, 0, 40e-9)), name='Film', object_id='film-id')\n"
        "sub.material = fm.materials.aniso_sub.v1\n"
        "film.material = fm.materials.tet_film.v1\n"
        "film.m = fm.texture.uniform(1, 0, 0)\n"
        "sub.mechanical_bc.clamped(faces=('z-',))\n",
        encoding="utf-8",
    )
    loaded = fm.load_problem_from_script(
        source, lightweight_assets=True, material_catalog=published_catalog
    )
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    script = render_scene_document_as_script(scene)
    assert "fm.materials." not in script

    offline = tmp_path / "v21_offline.py"
    offline.write_text(script, encoding="utf-8")
    replayed = fm.load_problem_from_script(
        offline, lightweight_assets=True, material_catalog_unavailable=True
    )
    rebuilt = build_scene_document_from_builder(export_builder_draft(replayed))

    assert rebuilt["materials"] == scene["materials"]
    assert rebuilt["elasticity_modules"] == scene["elasticity_modules"]
    assert rebuilt["magnetoelastic_modules"] == scene["magnetoelastic_modules"]
    mats_by_class = {m["material_class"]: m for m in rebuilt["materials"]}
    assert mats_by_class["elastic_solid"]["properties"]["elastic_symmetry"] == "anisotropic"
    assert mats_by_class["elastic_solid"]["properties"]["crystal_rotation_so3"] == orient_rot
    assert mats_by_class["elastic_solid"]["properties"]["mechanical_damping"] == {
        "kind": "kelvin_voigt",
        "fq_longitudinal_hz": 1.0e13,
        "fq_transverse_hz": 5.0e12,
    }
    assert mats_by_class["magnetoelastic"]["properties"]["elastic_symmetry"] == "tetragonal_4mmm"
    assert mats_by_class["magnetoelastic"]["properties"]["c66_pa"] == 192e9
    assert mats_by_class["magnetoelastic"]["properties"]["crystal_rotation_so3"] == orient_rot
    assert mats_by_class["magnetoelastic"]["properties"]["mechanical_damping"] == {
        "kind": "rayleigh",
        "alpha_r_per_s": 5.0e4,
        "beta_r_s": 2.0e-14,
    }


def test_exact_zero_determinant_born_boundaries_rejected() -> None:
    """Exact zero-determinant Born boundaries must fail even when FP64 sqrt rounds up by 0.5 ULP."""
    with pytest.raises(ValueError, match="Born stability"):
        fm.Elasticity(
            symmetry="hexagonal",
            rho=5000.0,
            C11=20e9,
            C12=0.0,
            C13=10e9,
            C33=10e9,
            C44=50e9,
        )
    with pytest.raises(ValueError, match="Born stability"):
        fm.Elasticity(
            symmetry="tetragonal_4mmm",
            rho=5000.0,
            C11=20e9,
            C12=0.0,
            C13=10e9,
            C33=10e9,
            C44=50e9,
            C66=50e9,
        )
    with pytest.raises(ValueError, match="Born stability"):
        fm.Elasticity(
            symmetry="trigonal_3m",
            rho=5000.0,
            C11=20e9,
            C12=0.0,
            C13=10e9,
            C14=0.0,
            C33=10e9,
            C44=50e9,
        )
    with pytest.raises(ValueError, match="Born stability"):
        fm.ElasticMaterial(
            name="SingularHex",
            rho=5000.0,
            symmetry="hexagonal",
            C11=20e9,
            C12=0.0,
            C13=10e9,
            C33=10e9,
            C44=50e9,
        )
