"""Regression tests for explicit OerstedField OE-F1/OE-F2 realization and facet_roles preservation."""

from __future__ import annotations

import numpy as np
import pytest

import fullmag as fm
from fullmag.meshing import asset_pipeline
from fullmag.meshing._gmsh_types import MeshData
from fullmag.runtime.scene_document import _decode_oersted_field
from fullmag.runtime.script_builder.domains.transport_spin import _render_oersted_entry


def test_oersted_field_realization_round_trip_and_fail_closed() -> None:
    default_term = fm.OerstedField(source="charge_drive")
    assert default_term.realization is None
    default_ir = default_term.to_ir()
    assert "realization" not in default_ir
    assert _decode_oersted_field(default_ir) == default_term
    assert "realization=" not in _render_oersted_entry(default_ir)

    for realization in ("direct_tetra_quadrature", "fem_vector_potential"):
        term = fm.OerstedField(source="charge_drive", realization=realization)
        assert term.realization == realization
        ir = term.to_ir()
        assert ir["realization"] == realization
        assert _decode_oersted_field(ir) == term
        rendered = _render_oersted_entry(ir)
        assert f'realization="{realization}"' in rendered

    with pytest.raises(ValueError, match="OerstedField realization must be one of"):
        fm.OerstedField(source="charge_drive", realization="infinite_cylinder")


def test_drop_degenerate_tetrahedra_preserves_facet_roles() -> None:
    # One healthy tet + one zero-volume degenerate tet sharing nodes, with mixed facet_roles.
    nodes = np.asarray(
        [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.5, 0.5, 0.0],  # coplanar with (0, 1, 2) -> zero volume tet
        ],
        dtype=np.float64,
    )
    elements = np.asarray(
        [
            [0, 1, 2, 3],  # positive volume = 1/6
            [0, 1, 2, 4],  # degenerate volume = 0
        ],
        dtype=np.int32,
    )
    element_markers = np.asarray([1, 0], dtype=np.uint32)
    boundary_faces = np.asarray(
        [
            [0, 1, 2],
            [0, 1, 3],
            [0, 2, 3],
            [1, 2, 3],
            [0, 1, 4],  # belongs only to dropped degenerate tet
        ],
        dtype=np.int32,
    )
    boundary_markers = np.asarray([10, 20, 21, 2, 99], dtype=np.uint32)
    facet_roles = np.asarray(
        ["material_interface", "periodic_seam", "periodic_seam", "exterior", "exterior"],
        dtype=np.str_,
    )
    mesh = MeshData.from_legacy_tet4(
        nodes=nodes,
        elements=elements,
        element_markers=element_markers,
        boundary_faces=boundary_faces,
        boundary_markers=boundary_markers,
        facet_roles=facet_roles,
    )
    fallbacks: list[str] = []
    cleaned = asset_pipeline._drop_degenerate_tetrahedra(
        mesh,
        context="unit_test_mixed_roles",
        fallbacks_triggered=fallbacks,
    )
    assert cleaned.n_elements == 1
    assert fallbacks == ["shared_domain_degenerate_tetra_cleanup"]
    assert cleaned.facet_roles.tolist() == [
        "material_interface",
        "periodic_seam",
        "periodic_seam",
        "exterior",
    ]
    assert cleaned.boundary_markers.tolist() == [10, 20, 21, 2]
