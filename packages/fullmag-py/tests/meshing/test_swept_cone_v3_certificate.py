"""Unit and integration tests for frustum Cone swept-prism meshing and v3 certificates."""

from __future__ import annotations

from dataclasses import replace
import json
import math
from pathlib import Path

import numpy as np
import pytest

from fullmag.meshing._gmsh_swept import (
    CoaxialStackLayerSpec,
    classify_sweepability,
    generate_swept_cone_mesh,
    generate_swept_frustum_stack_mesh,
    generate_swept_mesh,
    should_use_swept,
)
from fullmag.meshing._gmsh_types import (
    AirboxOptions,
    ExactSweepEvidenceV2,
    MIXED_CERTIFICATE_V3_SCHEMA_VERSION,
    MIXED_V3_STRATEGY_BODY_ONLY,
    MIXED_V3_STRATEGY_SHARED_AIRBOX,
    MeshData,
    MeshOptions,
    MixedLayerTopologyCertificateV3,
    _mixed_v3_certificate_digest_from_summary,
    _mixed_v3_scalar_tie_pairs_digest,
)
from fullmag.meshing.asset_pipeline import (
    realize_fem_domain_mesh_asset_from_components_with_report,
)
from fullmag.model.discretization import FEM
from fullmag.model.geometry import Cone, Cylinder, Translate


def _material(ms: float, aex: float = 1.3e-11, alpha: float = 0.01, ku1: float = 0.0) -> dict[str, object]:
    return {
        "Ms": float(ms),
        "Aex": float(aex),
        "alpha": float(alpha),
        "Ku1": float(ku1),
        "anisotropy_axis": [0.0, 0.0, 1.0],
    }


def test_cone_frustum_sweepability_and_fail_closed_rejections() -> None:
    thin_frustum = Cone(radius_bottom=150e-9, radius_top=120e-9, height=20e-9, name="fl_frustum")
    res = classify_sweepability(thin_frustum)
    assert res.sweepable is True
    assert res.thin_axis == 2
    assert should_use_swept(thin_frustum, MeshOptions(through_thickness_elements=4)) is True

    translated = Translate(thin_frustum, (0.0, 0.0, 45e-9))
    res_t = classify_sweepability(translated)
    assert res_t.sweepable is True
    assert res_t.thin_axis == 2

    tall_frustum = Cone(radius_bottom=80e-9, radius_top=60e-9, height=200e-9, name="tall_frustum")
    assert classify_sweepability(tall_frustum).sweepable is False
    assert should_use_swept(tall_frustum, MeshOptions(mesh_strategy="swept_prism")) is True

    apex_top = Cone(radius_bottom=100e-9, radius_top=0.0, height=40e-9, name="apex_top")
    apex_bot = Cone(radius_bottom=0.0, radius_top=100e-9, height=40e-9, name="apex_bot")
    for apex in (apex_top, apex_bot):
        assert classify_sweepability(apex).sweepable is False
        with pytest.raises(ValueError, match="apex"):
            should_use_swept(apex, MeshOptions(mesh_strategy="swept_prism"))
        with pytest.raises(ValueError, match="apex|positive"):
            generate_swept_cone_mesh(
                apex.radius_bottom, apex.radius_top, apex.height, 25e-9, 2, use_gmsh_2d=False
            )

    tilted = Cone(radius_bottom=120e-9, radius_top=100e-9, height=20e-9, axis=(1.0, 0.0, 0.0), name="tilted")
    assert classify_sweepability(tilted).sweepable is False
    with pytest.raises(ValueError, match="Z-axis"):
        should_use_swept(tilted, MeshOptions(mesh_strategy="swept_prism"))

    with pytest.raises(ValueError, match="sweep_direction='z'"):
        generate_swept_mesh(
            thin_frustum,
            50e-9,
            2,
            options=MeshOptions(mesh_strategy="swept_prism", sweep_direction="x"),
        )


def test_swept_cone_exact_frustum_radii_and_arbitrary_nz() -> None:
    r_bot = 150e-9
    r_top = 105e-9
    height = 80e-9
    center = (10e-9, -5e-9, 40e-9)
    n_layers = 24  # Strictly exceeds legacy v2 1..3 layer cap.

    mesh = generate_swept_cone_mesh(
        radius_bottom=r_bot,
        radius_top=r_top,
        height=height,
        hmax=55e-9,
        n_layers=n_layers,
        center=center,
        geometry_name="cofesib_frustum",
        material_values=_material(1.0e6, 1.5e-11, 0.008),
        use_gmsh_2d=False,
    )
    mesh.validate_strict(require_positive_orientation=True)
    cert = mesh.mixed_layer_topology_certificate
    assert isinstance(cert, MixedLayerTopologyCertificateV3)
    assert cert.schema_version == MIXED_CERTIFICATE_V3_SCHEMA_VERSION
    assert cert.strategy == MIXED_V3_STRATEGY_BODY_ONLY
    assert len(cert.magnetic_regions) == 1
    region = cert.magnetic_regions[0]
    assert region.geometry_kind == "cone_frustum"
    assert region.frustum_radii_m == (r_bot, r_top)
    assert region.exact_sweep is not None
    assert region.exact_sweep.realized_layer_count == n_layers
    assert len(region.exact_sweep.magnetic_plane_coordinates_m) == n_layers + 1
    assert cert.scaled_jacobian_p05_by_family["prism6"] >= 0.5

    # Verify exact linear radius R(z_k) on every single z-plane.
    z0 = center[2] - 0.5 * height
    for k, z_k in enumerate(region.exact_sweep.magnetic_plane_coordinates_m):
        expected_z = z0 + height * k / n_layers
        assert math.isclose(z_k, expected_z, rel_tol=1e-12, abs_tol=1e-20)
        on_plane = np.abs(mesh.nodes[:, 2] - z_k) <= 1e-15
        xy_shift = mesh.nodes[on_plane, :2] - np.array(center[:2])
        max_r = float(np.max(np.linalg.norm(xy_shift, axis=1)))
        expected_r = r_bot + (r_top - r_bot) * (k / n_layers)
        assert math.isclose(max_r, expected_r, rel_tol=1e-12, abs_tol=1e-20)

    ir_payload = mesh.to_ir("cofesib_frustum")
    assert ir_payload["mixed_layer_topology_certificate"]["schema_version"] == MIXED_CERTIFICATE_V3_SCHEMA_VERSION


def test_vpw34_tj8562_multilayer_tapered_mtj_stack_v3_certificate(tmp_path: Path) -> None:
    """Full 4-FM + 3-spacer tapered pillar with matched facet pairs, single-sided EB, and tamper checks."""
    z_breaks = [
        0.0,
        2.5e-9,    # CoFe30 (2.5 nm)
        3.35e-9,   # Ru spacer (0.85 nm)
        5.95e-9,   # CoFeB_RL (2.6 nm)
        6.95e-9,   # MgO barrier (1.0 nm)
        8.75e-9,   # CoFeB_FL (1.8 nm)
        9.05e-9,   # Ta spacer (0.3 nm)
        89.05e-9,  # CoFeSiB vortex layer (80 nm)
    ]
    r_bottom_pillar = 250e-9
    r_top_pillar = 210e-9
    total_h = z_breaks[-1]

    def radius_at(z: float) -> float:
        return r_bottom_pillar + (r_top_pillar - r_bottom_pillar) * (z / total_h)

    specs = [
        CoaxialStackLayerSpec(
            object_id="CoFe30",
            z_bottom_m=z_breaks[0],
            z_top_m=z_breaks[1],
            radius_bottom_m=radius_at(z_breaks[0]),
            radius_top_m=radius_at(z_breaks[1]),
            n_layers=1,
            body_marker=1,
            material_marker=1,
            material_values=_material(1.4e6, 2.0e-11, 0.01),
            bottom_interface_name="Gamma_IrMn",
        ),
        CoaxialStackLayerSpec(
            object_id="Ru_spacer",
            z_bottom_m=z_breaks[1],
            z_top_m=z_breaks[2],
            radius_bottom_m=radius_at(z_breaks[1]),
            radius_top_m=radius_at(z_breaks[2]),
            n_layers=1,
            body_marker=0,
            material_marker=0,
            is_spacer=True,
            spacer_kind="metallic_ohmic",
            top_interface_name="Gamma_Ru",
        ),
        CoaxialStackLayerSpec(
            object_id="CoFeB_RL",
            z_bottom_m=z_breaks[2],
            z_top_m=z_breaks[3],
            radius_bottom_m=radius_at(z_breaks[2]),
            radius_top_m=radius_at(z_breaks[3]),
            n_layers=1,
            body_marker=2,
            material_marker=2,
            material_values=_material(1.15e6, 1.5e-11, 0.01, ku1=3.0e5),
            contact_with_below="spacer_coupled",
        ),
        CoaxialStackLayerSpec(
            object_id="MgO_barrier",
            z_bottom_m=z_breaks[3],
            z_top_m=z_breaks[4],
            radius_bottom_m=radius_at(z_breaks[3]),
            radius_top_m=radius_at(z_breaks[4]),
            n_layers=1,
            body_marker=0,
            material_marker=0,
            is_spacer=True,
            spacer_kind="tunnel_barrier",
            top_interface_name="Gamma_MgO",
        ),
        CoaxialStackLayerSpec(
            object_id="CoFeB_FL",
            z_bottom_m=z_breaks[4],
            z_top_m=z_breaks[5],
            radius_bottom_m=radius_at(z_breaks[4]),
            radius_top_m=radius_at(z_breaks[5]),
            n_layers=1,
            body_marker=3,
            material_marker=3,
            material_values=_material(1.15e6, 1.5e-11, 0.008, ku1=4.5e5),
            contact_with_below="spacer_coupled",
        ),
        CoaxialStackLayerSpec(
            object_id="Ta_spacer",
            z_bottom_m=z_breaks[5],
            z_top_m=z_breaks[6],
            radius_bottom_m=radius_at(z_breaks[5]),
            radius_top_m=radius_at(z_breaks[6]),
            n_layers=1,
            body_marker=0,
            material_marker=0,
            is_spacer=True,
            spacer_kind="metallic_ohmic",
            top_interface_name="Gamma_Ta",
        ),
        CoaxialStackLayerSpec(
            object_id="CoFeSiB",
            z_bottom_m=z_breaks[6],
            z_top_m=z_breaks[7],
            radius_bottom_m=radius_at(z_breaks[6]),
            radius_top_m=radius_at(z_breaks[7]),
            n_layers=24,
            body_marker=4,
            material_marker=4,
            material_values=_material(0.95e6, 1.4e-11, 0.007),
            contact_with_below="spacer_coupled",
        ),
    ]

    mesh = generate_swept_frustum_stack_mesh(
        specs,
        hmax=120e-9,
        use_gmsh_2d=False,
    )
    mesh.validate_strict(require_positive_orientation=True)
    cert = mesh.mixed_layer_topology_certificate
    assert isinstance(cert, MixedLayerTopologyCertificateV3)
    assert len(cert.magnetic_regions) == 4
    assert len(cert.spacer_regions) == 3
    assert len(cert.body_separation_pairs) == 6
    assert len(cert.interface_markers) == 4
    assert cert.nonconforming_face_count == 0
    assert cert.orphan_face_count == 0
    assert cert.nonmanifold_face_count == 0
    assert cert.coincident_interface_face_count == 0
    assert cert.scalar_potential_tie_pairs == ()
    assert cert.scalar_potential_tie_pairs_digest is None

    # Verify named interface pairing and distinct markers >= 101.
    gamma_irmn = cert.interface_marker_by_name("Gamma_IrMn")
    assert gamma_irmn is not None
    assert gamma_irmn.pairing_kind == "single_sided"
    assert gamma_irmn.minus_facet_marker >= 101
    assert gamma_irmn.plus_facet_marker is None
    assert len(gamma_irmn.single_sided_facets) == gamma_irmn.facet_count

    for iface_name in ("Gamma_Ru", "Gamma_MgO", "Gamma_Ta"):
        iface = cert.interface_marker_by_name(iface_name)
        assert iface is not None
        assert iface.pairing_kind == "matched_facet_pair"
        assert iface.minus_facet_marker >= 101
        assert iface.plus_facet_marker is not None and iface.plus_facet_marker >= 101
        assert iface.minus_facet_marker != iface.plus_facet_marker
        assert len(iface.facet_pairs) == iface.facet_count
        # Tapered pillar produces small nonzero in-plane centroid shift across spacer.
        assert iface.max_in_plane_offset_m > 0.0

    # Verify JSON round-trip & MeshData save/load round-trip.
    serialized = json.loads(json.dumps(cert.to_dict()))
    restored_cert = MixedLayerTopologyCertificateV3.from_dict(serialized)
    assert restored_cert == cert
    mesh_json_path = tmp_path / "vpw34_stack.json"
    mesh.save(mesh_json_path)
    loaded = MeshData.load(mesh_json_path)
    assert loaded.mixed_layer_topology_certificate == cert

    # Tamper detection: stale certificate digest fails closed.
    tampered_dict = cert.to_dict()
    tampered_dict["certificate_digest"] = "sha256:" + "f" * 64
    with pytest.raises(ValueError, match="certificate_digest"):
        MixedLayerTopologyCertificateV3.from_dict(tampered_dict)

    # Tamper detection: mutating Ms without updating field_digest fails MeshData validation.
    bad_fields = list(cert.body_material_fields)
    altered_vals = dict(bad_fields[0].values)
    altered_vals["Ms"] = 2.0e6
    bad_fields[0] = replace(bad_fields[0], values=altered_vals)
    bad_cert = replace(cert, body_material_fields=tuple(bad_fields))
    with pytest.raises(ValueError, match="field digest|stale"):
        replace(mesh, mixed_layer_topology_certificate=bad_cert)


def test_touching_conformal_requires_element_dg0_and_preserves_shared_nodes() -> None:
    specs_ok = [
        CoaxialStackLayerSpec(
            object_id="CoFeB_FL",
            z_bottom_m=0.0,
            z_top_m=2.0e-9,
            radius_bottom_m=100e-9,
            radius_top_m=98e-9,
            n_layers=1,
            body_marker=1,
            material_marker=1,
            material_values=_material(1.15e6, 1.5e-11, 0.008),
        ),
        CoaxialStackLayerSpec(
            object_id="CoFeSiB",
            z_bottom_m=2.0e-9,
            z_top_m=12.0e-9,
            radius_bottom_m=98e-9,
            radius_top_m=90e-9,
            n_layers=4,
            body_marker=2,
            material_marker=2,
            material_values=_material(0.95e6, 1.4e-11, 0.007),
            contact_with_below="touching_conformal",
            bottom_interface_name="Gamma_FL_CoFeSiB",
        ),
    ]
    mesh = generate_swept_frustum_stack_mesh(specs_ok, hmax=50e-9, use_gmsh_2d=False)
    mesh.validate_strict(require_positive_orientation=True)
    cert = mesh.mixed_layer_topology_certificate
    assert isinstance(cert, MixedLayerTopologyCertificateV3)
    pair = cert.body_pair_contact("CoFeB_FL", "CoFeSiB")
    assert pair is not None
    assert pair.contact_state == "touching_conformal"
    assert pair.min_gap_m == 0.0
    assert pair.shared_node_count > 0
    assert all(r.material_basis == "element_dg0" for r in cert.magnetic_regions)
    assert all(f.field_basis == "element_dg0" for f in cert.body_material_fields)
    iface = cert.interface_marker_by_name("Gamma_FL_CoFeSiB")
    assert iface is not None and iface.pairing_kind == "conformal_shared"

    # Explicitly forcing body_owned_p1 across a touching_conformal interface must fail closed.
    specs_bad = [
        replace(specs_ok[0], material_basis="body_owned_p1"),
        specs_ok[1],
    ]
    with pytest.raises(ValueError, match="element_dg0"):
        generate_swept_frustum_stack_mesh(specs_bad, hmax=50e-9, use_gmsh_2d=False)


def test_touching_split_interface_emits_scalar_potential_tie_pairs() -> None:
    specs = [
        CoaxialStackLayerSpec(
            object_id="layer_a",
            z_bottom_m=0.0,
            z_top_m=3.0e-9,
            radius_bottom_m=80e-9,
            radius_top_m=80e-9,
            n_layers=1,
            body_marker=1,
            material_marker=1,
            material_values=_material(1.2e6),
        ),
        CoaxialStackLayerSpec(
            object_id="layer_b",
            z_bottom_m=3.0e-9,
            z_top_m=8.0e-9,
            radius_bottom_m=80e-9,
            radius_top_m=80e-9,
            n_layers=2,
            body_marker=2,
            material_marker=2,
            material_values=_material(0.8e6),
            contact_with_below="touching_split_interface",
            bottom_interface_name="Gamma_split",
        ),
    ]
    mesh = generate_swept_frustum_stack_mesh(specs, hmax=45e-9, use_gmsh_2d=False)
    mesh.validate_strict(require_positive_orientation=True)
    cert = mesh.mixed_layer_topology_certificate
    assert isinstance(cert, MixedLayerTopologyCertificateV3)
    pair = cert.body_pair_contact("layer_a", "layer_b")
    assert pair is not None
    assert pair.contact_state == "touching_split_interface"
    assert pair.shared_node_count == 0
    assert pair.min_gap_m == 0.0
    assert len(cert.scalar_potential_tie_pairs) > 0
    assert cert.scalar_potential_tie_pairs_digest == _mixed_v3_scalar_tie_pairs_digest(
        cert.scalar_potential_tie_pairs
    )
    for u, v in cert.scalar_potential_tie_pairs:
        assert u != v
        assert np.allclose(mesh.nodes[u], mesh.nodes[v], atol=1e-18)

    # Dropping a tie pair and re-signing cert must still be rejected against the mesh.
    truncated_ties = cert.scalar_potential_tie_pairs[:-1]
    truncated_digest = _mixed_v3_scalar_tie_pairs_digest(truncated_ties)
    bad_payload = cert.to_dict()
    bad_payload["scalar_potential_tie_pairs"] = [[a, b] for a, b in truncated_ties]
    bad_payload["scalar_potential_tie_pairs_digest"] = truncated_digest
    bad_payload["certificate_digest"] = _mixed_v3_certificate_digest_from_summary(
        schema_version=cert.schema_version,
        strategy=cert.strategy,
        topology_fingerprint_version=cert.topology_fingerprint_version,
        topology_fingerprint=cert.topology_fingerprint,
        magnetic_regions=cert.magnetic_regions,
        spacer_regions=cert.spacer_regions,
        body_separation_pairs=cert.body_separation_pairs,
        interface_markers=cert.interface_markers,
        body_material_fields=cert.body_material_fields,
        scalar_potential_tie_pairs_digest=truncated_digest,
    )
    bad_cert = MixedLayerTopologyCertificateV3.from_dict(bad_payload)
    with pytest.raises(ValueError, match="missing tie pair"):
        replace(mesh, mixed_layer_topology_certificate=bad_cert)


def _assert_c4v_outer_rings(mesh: MeshData, z_tol: float = 1e-13) -> None:
    """Verify outer lateral rings of magnetic prism6 bodies have 8*k C4v-symmetric nodes."""
    mag_nodes = np.unique(
        np.concatenate(
            [
                mesh.cell_node_ids(i)
                for i in range(mesh.n_elements)
                if int(mesh.element_markers[i]) > 0
            ]
        )
    )
    coords = mesh.nodes[mag_nodes]
    r = np.hypot(coords[:, 0], coords[:, 1])
    z_vals = np.unique(np.round(coords[:, 2] / z_tol) * z_tol)
    assert len(z_vals) >= 2
    for z0 in z_vals:
        mask = np.abs(coords[:, 2] - z0) <= z_tol
        plane_r = r[mask]
        plane_xy = coords[mask, :2]
        outer = plane_xy[plane_r >= np.max(plane_r) - 1e-12]
        assert len(outer) >= 8 and len(outer) % 8 == 0, (
            f"expected C4v 8*k outer lateral ring nodes at z={z0}, got {len(outer)}"
        )
        for x, y in outer:
            for tx, ty in ((-y, x), (-x, -y), (y, -x), (x, -y), (-x, y), (y, x)):
                dists = np.hypot(outer[:, 0] - tx, outer[:, 1] - ty)
                assert float(np.min(dists)) <= 1e-13


def test_asset_pipeline_swept_prism_coaxial_cylinder_and_cone_exclusive_v3() -> None:
    pytest.importorskip("gmsh")
    study_universe = {
        "mode": "manual",
        "size": [400e-9, 400e-9, 120e-9],
        "center": [0.0, 0.0, 4e-9],
        "airbox_hmax": 120e-9,
    }
    workflow = {
        "mesh_options": {
            "mesh_strategy": "swept_prism",
            "through_thickness_elements": 1,
            "through_thickness_distribution": "fixed",
        }
    }

    cyl_geoms = [
        Translate(Cylinder(radius=80e-9, height=2e-9, name="pl"), (0.0, 0.0, 1e-9), name="pl"),
        Translate(Cylinder(radius=80e-9, height=2e-9, name="rl"), (0.0, 0.0, 4e-9), name="rl"),
        Translate(Cylinder(radius=80e-9, height=4e-9, name="fl"), (0.0, 0.0, 8e-9), name="fl"),
    ]
    cone_geoms = [
        Translate(
            Cone(radius_bottom=85e-9, radius_top=80e-9, height=2e-9, name="pl"),
            (0.0, 0.0, 1e-9),
            name="pl",
        ),
        Translate(
            Cone(radius_bottom=78e-9, radius_top=73e-9, height=2e-9, name="rl"),
            (0.0, 0.0, 4e-9),
            name="rl",
        ),
        Translate(
            Cone(radius_bottom=70e-9, radius_top=62e-9, height=4e-9, name="fl"),
            (0.0, 0.0, 8e-9),
            name="fl",
        ),
    ]
    mat_fields = {
        "pl": _material(1.2e6, aex=18e-12),
        "rl": _material(1.0e6, aex=16e-12),
        "fl": _material(0.8e6, aex=14e-12),
    }

    for label, geoms in (("cylinder", cyl_geoms), ("cone", cone_geoms)):
        mesh, region_markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
            geoms,
            FEM(order=1, maximum_element_size=50e-9),
            study_universe=study_universe,
            mesh_workflow=workflow,
            body_material_fields=mat_fields,
        )
        assert report.build_mode == "coaxial_swept_frustum_stack_v3", label
        assert len(region_markers) == 3, label
        assert report.mixed_layer_topology_certificate is None, label
        assert report.mixed_layer_topology_certificate_v2 is None, label
        assert report.mixed_layer_topology_certificate_v3 is not None, label
        assert (
            report.mixed_layer_topology_certificate_v3["schema_version"]
            == MIXED_CERTIFICATE_V3_SCHEMA_VERSION
        ), label
        assert isinstance(mesh.mixed_layer_topology_certificate, MixedLayerTopologyCertificateV3)
        assert mesh.mixed_layer_topology_certificate.strategy == MIXED_V3_STRATEGY_SHARED_AIRBOX
        assert {"prism6", "pyramid5", "tet4"}.issubset(set(mesh.cell_types.tolist())), label

    # Deterministic concentric-ring mode (use_gmsh_2d=False) directly emits 8*k C4v lateral nodes.
    ring_specs = [
        CoaxialStackLayerSpec(
            object_id="pl",
            z_bottom_m=0.0,
            z_top_m=2e-9,
            radius_bottom_m=80e-9,
            radius_top_m=80e-9,
            n_layers=1,
            body_marker=1,
            material_marker=1,
            material_values=_material(1.2e6, aex=18e-12),
        ),
        CoaxialStackLayerSpec(
            object_id="rl_spacer",
            z_bottom_m=2e-9,
            z_top_m=3e-9,
            radius_bottom_m=80e-9,
            radius_top_m=80e-9,
            n_layers=1,
            body_marker=0,
            material_marker=0,
            is_spacer=True,
            spacer_kind="metallic_ohmic",
        ),
        CoaxialStackLayerSpec(
            object_id="rl",
            z_bottom_m=3e-9,
            z_top_m=5e-9,
            radius_bottom_m=80e-9,
            radius_top_m=80e-9,
            n_layers=1,
            body_marker=2,
            material_marker=2,
            material_values=_material(1.0e6, aex=16e-12),
        ),
    ]
    c4v_mesh = generate_swept_frustum_stack_mesh(ring_specs, hmax=35e-9, use_gmsh_2d=False)
    _assert_c4v_outer_rings(c4v_mesh)


def test_v2_schema_remains_immutable_with_1_to_3_layer_cap() -> None:
    """Confirm v2 ExactSweepEvidenceV2 keeps its legacy 1..3 layer cap intact."""
    with pytest.raises(ValueError, match="exact sweep|layer"):
        ExactSweepEvidenceV2(
            sweep_direction_requested="z",
            sweep_direction_resolved="z",
            requested_layer_count=4,
            realized_layer_count=4,
            magnetic_plane_coordinates_m=(0.0, 1e-9, 2e-9, 3e-9, 4e-9),
            plane_tolerance_m=1e-15,
            topology_fingerprint_version="v3",
            topology_fingerprint="sha256:" + "a" * 64,
            node_order_digest="sha256:" + "b" * 64,
        )


def test_gmsh_2d_frustum_cone_and_conforming_pyramid_tet_airbox() -> None:
    gmsh = pytest.importorskip("gmsh")
    if str(getattr(gmsh, "__version__", "unknown")) != "4.15.2":
        pytest.skip(f"qualified Gmsh 4.15.2 required; found {getattr(gmsh, '__version__', 'unknown')}")

    cone = Cone(radius_bottom=120e-9, radius_top=90e-9, height=30e-9, name="tapered_pillar")
    body_mesh = generate_swept_mesh(
        cone,
        hmax=60e-9,
        n_layers=4,
        options=MeshOptions(mesh_strategy="swept_prism"),
    )
    body_mesh.validate_strict(require_positive_orientation=True)
    assert isinstance(body_mesh.mixed_layer_topology_certificate, MixedLayerTopologyCertificateV3)
    assert body_mesh.mixed_layer_topology_certificate.strategy == MIXED_V3_STRATEGY_BODY_ONLY

    saf_specs = [
        CoaxialStackLayerSpec(
            object_id="CoFe30",
            z_bottom_m=0.0,
            z_top_m=4.0e-9,
            radius_bottom_m=100e-9,
            radius_top_m=96e-9,
            n_layers=1,
            body_marker=1,
            material_marker=1,
            material_values=_material(1.4e6, 2.0e-11),
            bottom_interface_name="Gamma_IrMn",
        ),
        CoaxialStackLayerSpec(
            object_id="Ru",
            z_bottom_m=4.0e-9,
            z_top_m=5.0e-9,
            radius_bottom_m=96e-9,
            radius_top_m=95e-9,
            n_layers=1,
            body_marker=0,
            material_marker=0,
            is_spacer=True,
            spacer_kind="metallic_ohmic",
            top_interface_name="Gamma_Ru",
        ),
        CoaxialStackLayerSpec(
            object_id="CoFeB",
            z_bottom_m=5.0e-9,
            z_top_m=9.0e-9,
            radius_bottom_m=95e-9,
            radius_top_m=91e-9,
            n_layers=1,
            body_marker=2,
            material_marker=2,
            material_values=_material(1.15e6, 1.5e-11),
            contact_with_below="spacer_coupled",
        ),
    ]
    shared_mesh = generate_swept_frustum_stack_mesh(
        saf_specs,
        hmax=55e-9,
        airbox=AirboxOptions(size=(500e-9, 500e-9, 240e-9), boundary_marker=99, grading_ratio=1.5),
        use_gmsh_2d=True,
    )
    shared_mesh.validate_strict(require_positive_orientation=True)
    cert = shared_mesh.mixed_layer_topology_certificate
    assert isinstance(cert, MixedLayerTopologyCertificateV3)
    assert cert.strategy == MIXED_V3_STRATEGY_SHARED_AIRBOX
    assert set(shared_mesh.cell_types.tolist()) == {"prism6", "pyramid5", "tet4"}
    assert cert.nonconforming_face_count == 0
    assert cert.orphan_face_count == 0
    assert cert.nonmanifold_face_count == 0
    assert cert.coincident_interface_face_count == 0
    assert cert.transition_shell_interface_tri3_count > 0
    assert all(val >= 0.1 for val in cert.scaled_jacobian_p05_by_family.values())


def test_touching_split_interface_with_conforming_airbox() -> None:
    gmsh = pytest.importorskip("gmsh")
    if str(getattr(gmsh, "__version__", "unknown")) != "4.15.2":
        pytest.skip(f"qualified Gmsh 4.15.2 required; found {getattr(gmsh, '__version__', 'unknown')}")

    split_specs = [
        CoaxialStackLayerSpec(
            object_id="rl",
            z_bottom_m=0.0,
            z_top_m=3.0e-9,
            radius_bottom_m=80e-9,
            radius_top_m=80e-9,
            n_layers=1,
            body_marker=1,
            material_marker=1,
            material_values=_material(1.2e6),
        ),
        CoaxialStackLayerSpec(
            object_id="fl",
            z_bottom_m=3.0e-9,
            z_top_m=7.0e-9,
            radius_bottom_m=80e-9,
            radius_top_m=76e-9,
            n_layers=1,
            body_marker=2,
            material_marker=2,
            material_values=_material(0.8e6),
            contact_with_below="touching_split_interface",
            bottom_interface_name="Gamma_split",
        ),
    ]
    split_air_mesh = generate_swept_frustum_stack_mesh(
        split_specs,
        hmax=55e-9,
        airbox=AirboxOptions(size=(460e-9, 460e-9, 220e-9), boundary_marker=99, grading_ratio=1.5),
        use_gmsh_2d=True,
    )
    split_air_mesh.validate_strict(require_positive_orientation=True)
    cert = split_air_mesh.mixed_layer_topology_certificate
    assert isinstance(cert, MixedLayerTopologyCertificateV3)
    assert cert.strategy == MIXED_V3_STRATEGY_SHARED_AIRBOX
    assert set(split_air_mesh.cell_types.tolist()) == {"prism6", "pyramid5", "tet4"}
    assert cert.nonconforming_face_count == 0
    assert cert.orphan_face_count == 0
    assert cert.nonmanifold_face_count == 0
    assert cert.coincident_interface_face_count == 0
    pair = cert.body_pair_contact("rl", "fl")
    assert pair is not None
    assert pair.contact_state == "touching_split_interface"
    assert pair.shared_node_count == 0
    assert len(cert.scalar_potential_tie_pairs) > 0
    assert cert.scalar_potential_tie_pairs_digest == _mixed_v3_scalar_tie_pairs_digest(
        cert.scalar_potential_tie_pairs
    )
    for u, v in cert.scalar_potential_tie_pairs:
        assert u != v
        assert np.allclose(split_air_mesh.nodes[u], split_air_mesh.nodes[v], atol=1e-18)
