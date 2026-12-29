"""Rectangular FM/spacer/FM stacks and their v3 topology certificates."""

from dataclasses import replace
from pathlib import Path

import numpy as np
import pytest

from fullmag.meshing._gmsh_swept import generate_swept_frustum_stack_mesh
from fullmag.meshing._gmsh_types import (
    MIXED_CERTIFICATE_V3_SCHEMA_VERSION,
    MIXED_V3_STRATEGY_BODY_ONLY,
    MIXED_V3_STRATEGY_SHARED_AIRBOX,
    MeshOptions,
)
from fullmag.meshing.asset_pipeline import (
    _resolve_coaxial_swept_frustum_stack,
    realize_fem_domain_mesh_asset_from_components_with_report,
)
from fullmag.model.discretization import FEM
from fullmag.model.geometry import Box, Cylinder, Translate
from fullmag.runtime.loader import load_problem_from_script


def _stack():
    return [
        Translate(Box(20e-9, 12e-9, 2e-9, name="lower"), (3e-9, -4e-9, 1e-9), name="lower"),
        Translate(Box(20e-9, 12e-9, 1e-9, name="ru"), (3e-9, -4e-9, 2.5e-9), name="ru"),
        Translate(Box(20e-9, 12e-9, 3e-9, name="upper"), (3e-9, -4e-9, 4.5e-9), name="upper"),
    ]


def _materials():
    return {
        name: {"Ms": 8e5, "Aex": 1.3e-11, "alpha": 0.1, "Ku1": 0.0,
               "anisotropy_axis": [0.0, 0.0, 1.0]}
        for name in ("lower", "upper")
    }


def _resolve(geometries):
    return _resolve_coaxial_swept_frustum_stack(
        geometries, surface_mesh_options=MeshOptions(mesh_strategy="swept_prism"),
        body_material_fields=_materials(), auxiliary_geometry_roles={"ru": "conductor"},
        spacer_kinds_by_pair={("lower", "upper"): "metallic_ohmic"},
    )


@pytest.mark.parametrize("use_gmsh", [False, True])
def test_box_stack_certifies_physical_spacer_and_facets(use_gmsh):
    if use_gmsh:
        pytest.importorskip("gmsh")
    resolved = _resolve(_stack())
    assert resolved is not None
    specs, center, markers = resolved
    assert markers == [("lower", 1), ("upper", 2)]
    assert center == pytest.approx((3e-9, -4e-9))
    mesh = generate_swept_frustum_stack_mesh(
        specs, hmax=6e-9, center_xy=center, use_gmsh_2d=use_gmsh,
    )
    mesh.validate_strict(require_positive_orientation=True)
    cert = mesh.mixed_layer_topology_certificate
    assert cert.schema_version == MIXED_CERTIFICATE_V3_SCHEMA_VERSION
    assert cert.strategy == MIXED_V3_STRATEGY_BODY_ONLY
    assert {r.geometry_kind for r in cert.magnetic_regions} == {"box"}
    assert all(r.frustum_radii_m is None for r in cert.magnetic_regions)
    spacer, = cert.spacer_regions
    assert spacer.spacer_id == "ru"
    assert spacer.spacer_kind == "metallic_ohmic"
    assert spacer.thickness_m == pytest.approx(1e-9, rel=1e-12, abs=0)
    assert spacer.volume_m3 == pytest.approx(20e-9 * 12e-9 * 1e-9, rel=1e-12, abs=0)
    assert spacer.prism_element_count == int(np.count_nonzero(mesh.element_markers == 0))
    assert cert.magnetic_volume_m3 == pytest.approx(20e-9 * 12e-9 * 5e-9, rel=1e-12, abs=0)
    iface, = cert.interface_markers
    assert iface.pairing_kind == "matched_facet_pair"
    assert iface.area_m2 == pytest.approx(20e-9 * 12e-9, rel=1e-12, abs=0)
    assert all(v == 0 for v in (cert.nonconforming_face_count, cert.orphan_face_count,
                                cert.nonmanifold_face_count, cert.coincident_interface_face_count))
    assert mesh.to_ir("stack")["mixed_layer_topology_certificate"]["schema_version"] == MIXED_CERTIFICATE_V3_SCHEMA_VERSION


@pytest.mark.parametrize("translated", [False, True])
def test_single_box_keeps_thin_film_mesher(translated):
    film = Box(500e-9, 125e-9, 3e-9, name="film")
    if translated:
        film = Translate(film, (0.0, 0.0, 1.5e-9), name="film")
    # SP4 uses a single swept thin film with local size fields. Only a
    # multi-layer box should enter the stack-specific validation path.
    assert _resolve_coaxial_swept_frustum_stack(
        [film],
        surface_mesh_options=MeshOptions(mesh_strategy="swept_prism"),
        body_material_fields={"film": _materials()["lower"]},
    ) is None


def test_box_stack_pipeline_with_airbox():
    pytest.importorskip("gmsh")
    mesh, markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
        _stack(), FEM(order=1, maximum_element_size=6e-9),
        study_universe={"mode": "manual", "size": [40e-9, 32e-9, 26e-9],
                        "center": [3e-9, -4e-9, 3e-9], "airbox_hmax": 8e-9},
        mesh_workflow={"mesh_options": {"mesh_strategy": "swept_prism",
                                        "through_thickness_elements": 2}},
        body_material_fields=_materials(), auxiliary_geometry_roles={"ru": "conductor"},
        spacer_kinds_by_pair={("lower", "upper"): "metallic_ohmic"},
    )
    mesh.validate_strict(require_positive_orientation=True)
    cert = mesh.mixed_layer_topology_certificate
    assert report.mixed_layer_topology_certificate_v3 is not None
    assert cert.strategy == MIXED_V3_STRATEGY_SHARED_AIRBOX
    assert {r.geometry_kind for r in cert.magnetic_regions} == {"box"}
    assert len(markers) == 2
    assert cert.spacer_regions[0].prism_element_count > 0
    assert {"prism6", "pyramid5", "tet4"}.issubset(set(mesh.cell_types.tolist()))


@pytest.mark.parametrize("bad", [
    Translate(Box(19e-9, 12e-9, 1e-9, name="ru"), (3e-9, -4e-9, 2.5e-9), name="ru"),
    Translate(Box(20e-9, 12e-9, 1e-9, name="ru"), (3.1e-9, -4e-9, 2.5e-9), name="ru"),
    Translate(Box(20e-9, 12e-9, 1e-9, name="ru"), (3e-9, -4e-9, 2.6e-9), name="ru"),
    Translate(Box(20e-9, 12e-9, 1e-9, name="ru"), (3e-9, -4e-9, 2.4e-9), name="ru"),
    Translate(Cylinder(6e-9, 1e-9, name="ru"), (3e-9, -4e-9, 2.5e-9), name="ru"),
])
def test_box_stack_rejects_nonmatching_geometry(bad):
    geoms = _stack()
    geoms[1] = bad
    assert _resolve(geoms) is None


def test_generator_rejects_inconsistent_box_footprints():
    specs, center, _ = _resolve(_stack())
    specs[1] = replace(specs[1], box_size_xy_m=(19e-9, 12e-9))
    with pytest.raises(ValueError, match="same XY footprint"):
        generate_swept_frustum_stack_mesh(specs, hmax=6e-9, center_xy=center, use_gmsh_2d=False)


def test_rkky_example_switch_to_fem_builds_shared_certified_stack():
    pytest.importorskip("gmsh")
    root = Path(__file__).resolve().parents[4]
    path = root / "examples" / "rkky_ru.py"
    source = path.read_text(encoding="utf-8").replace('study.engine("fdm")', 'study.engine("fem")')
    loaded = load_problem_from_script(path, source_bytes=source.encode("utf-8"))
    assets = loaded.problem.to_ir()["geometry_assets"]
    assert assets["fdm_grid_assets"] == []
    assert assets["fem_mesh_assets"] == []
    domain = assets["fem_domain_mesh_asset"]
    cert = domain["mesh"]["mixed_layer_topology_certificate"]
    assert cert["schema_version"] == MIXED_CERTIFICATE_V3_SCHEMA_VERSION
    assert cert["strategy"] == MIXED_V3_STRATEGY_BODY_ONLY
    assert {r["geometry_kind"] for r in cert["magnetic_regions"]} == {"box"}
    spacer, = cert["spacer_regions"]
    assert (spacer["spacer_id"], spacer["spacer_kind"]) == ("ru", "metallic_ohmic")
    assert spacer["thickness_m"] == pytest.approx(1e-9, rel=1e-12, abs=0)
    assert domain["build_report"]["mixed_layer_topology_certificate_v3"] == cert


def test_rkky_explicit_universe_is_preserved(tmp_path):
    pytest.importorskip("gmsh")
    source = """
import fullmag as fm
study = fm.study("explicit-iec-universe")
study.engine("fem")
study.device("cpu")
study.mode("strict")
study.cell(6e-9, 6e-9, 2e-9)
study.universe(mode="manual", size=(40e-9, 32e-9, 26e-9), center=(3e-9, -4e-9, 3e-9))
a = study.geometry(fm.Box(20e-9, 12e-9, 2e-9).translate((3e-9, -4e-9, 1e-9)), name="a")
b = study.geometry(fm.Box(20e-9, 12e-9, 3e-9).translate((3e-9, -4e-9, 4.5e-9)), name="b")
for layer in (a, b):
    layer.Ms = 8e5
    layer.Aex = 1.3e-11
    layer.alpha = 0.1
study.geometry_object(fm.Box(20e-9, 12e-9, 1e-9).translate((3e-9, -4e-9, 2.5e-9)),
                      name="Ru", type="conductor", object_id="ru", geometry_name="ru_volume")
study.exchange()
study.disable_demag()
study.couplings.interlayer_exchange(a, b, surface_selector="auto_facing",
                                   J1=-0.5e-3, spacer="ru", spacer_material="Ru",
                                   spacer_thickness_m=1e-9)
"""
    path = tmp_path / "explicit_universe.py"
    path.write_text(source, encoding="utf-8")
    loaded = load_problem_from_script(path)
    domain = loaded.problem.to_ir()["geometry_assets"]["fem_domain_mesh_asset"]
    cert = domain["mesh"]["mixed_layer_topology_certificate"]
    assert cert["strategy"] == MIXED_V3_STRATEGY_SHARED_AIRBOX
    assert cert["airbox_bounds_min_m"] == pytest.approx((-17e-9, -20e-9, -10e-9), abs=1e-19)
    assert cert["airbox_bounds_max_m"] == pytest.approx((23e-9, 12e-9, 16e-9), abs=1e-19)


def test_box_stack_rejects_non_z_sweep_direction():
    specs, center, _ = _resolve(_stack())
    with pytest.raises(ValueError, match="sweep_direction"):
        generate_swept_frustum_stack_mesh(
            specs, hmax=6e-9, center_xy=center, use_gmsh_2d=False, requested_direction="x",
        )


def test_automatic_box_spacer_route_rejects_misaligned_stack():
    geoms = _stack()
    geoms[1] = Translate(Box(20e-9, 12e-9, 1e-9, name="ru"), (4e-9, -4e-9, 2.5e-9), name="ru")
    with pytest.raises(ValueError, match="aligned XY footprints"):
        realize_fem_domain_mesh_asset_from_components_with_report(
            geoms, FEM(order=1, maximum_element_size=6e-9),
            study_universe={"mode": "auto", "_implicit_iec_body_only": True},
            body_material_fields=_materials(), auxiliary_geometry_roles={"ru": "conductor"},
            spacer_kinds_by_pair={("lower", "upper"): "metallic_ohmic"},
        )
