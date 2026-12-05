"""Regression tests for Issue #584 Finding 1: Gmsh determinism & tet4 quality recertification."""
from __future__ import annotations

import os
from unittest.mock import patch

import numpy as np
import pytest

import fullmag as fm
from fullmag.meshing._gmsh_extraction import recertify_tet4_quality_reports
from fullmag.meshing._gmsh_infra import _configure_gmsh_threads, _resolve_gmsh_thread_count
from fullmag.meshing._gmsh_occ import generate_shared_domain_mesh_via_occ
from fullmag.meshing._gmsh_types import (
    AirboxOptions,
    MeshData,
    MeshOptions,
    MeshQualityReport,
)
from fullmag.meshing.asset_pipeline import (
    MeshQualityUnavailableError,
    _drop_degenerate_tetrahedra,
)


def test_resolve_gmsh_thread_count_defaults_to_deterministic_single_thread(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.delenv("FULLMAG_GMSH_THREADS", raising=False)
    monkeypatch.delenv("OMPI_COMM_WORLD_SIZE", raising=False)
    monkeypatch.delenv("PMI_SIZE", raising=False)
    monkeypatch.delenv("PMIX_SIZE", raising=False)
    monkeypatch.delenv("MV2_COMM_WORLD_SIZE", raising=False)
    monkeypatch.setenv("FULLMAG_CPU_THREADS", "4")

    # Default meshing must stay deterministic (1 thread) regardless of CPU thread budget.
    assert _resolve_gmsh_thread_count() == 1
    assert _resolve_gmsh_thread_count(requested_threads=None) == 1

    # Explicit caller or FULLMAG_GMSH_THREADS opt-in is still respected.
    assert _resolve_gmsh_thread_count(requested_threads=2) == 2
    monkeypatch.setenv("FULLMAG_GMSH_THREADS", "3")
    assert _resolve_gmsh_thread_count() == 3

    # Under MPI without FULLMAG_GMSH_THREADS, threading stays forced to 1.
    monkeypatch.delenv("FULLMAG_GMSH_THREADS", raising=False)
    monkeypatch.setenv("OMPI_COMM_WORLD_SIZE", "2")
    assert _resolve_gmsh_thread_count(requested_threads=4) == 1


def test_configure_gmsh_threads_sets_deterministic_seed_and_reproducible(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.delenv("FULLMAG_GMSH_THREADS", raising=False)
    monkeypatch.setenv("FULLMAG_CPU_THREADS", "8")

    recorded: dict[str, float] = {}

    class _DummyOption:
        def setNumber(self, key: str, value: float) -> None:
            recorded[key] = value

    class _DummyGmsh:
        option = _DummyOption()

    threads = _configure_gmsh_threads(_DummyGmsh(), requested_threads=None)
    assert threads == 1
    assert recorded["General.NumThreads"] == 1.0
    assert recorded["Mesh.MaxNumThreads1D"] == 1.0
    assert recorded["Mesh.MaxNumThreads2D"] == 1.0
    assert recorded["Mesh.MaxNumThreads3D"] == 1.0
    assert recorded["Mesh.RandomSeed"] == 1.0
    assert recorded["Mesh.Reproducible"] == 1.0


def test_recertify_tet4_quality_matches_gmsh_exact_metrics() -> None:
    result = generate_shared_domain_mesh_via_occ(
        [fm.Box((40e-9, 40e-9, 10e-9), name="magnet")],
        hmax=12e-9,
        airbox=AirboxOptions(
            size=(120e-9, 120e-9, 60e-9),
            center=(0.0, 0.0, 0.0),
            minimum_element_size=12e-9,
            maximum_element_size=40e-9,
        ),
        options=MeshOptions(compute_quality=True, per_element_quality=True),
    )
    mesh = result.mesh
    assert mesh.quality is not None
    assert mesh.quality.quality_source == "gmsh"

    recertified, per_domain = recertify_tet4_quality_reports(
        mesh.nodes,
        mesh.elements,
        mesh.element_markers,
        source_quality=mesh.quality,
    )
    assert recertified.quality_source == "gmsh"
    assert recertified.n_elements == mesh.quality.n_elements
    assert recertified.sicn_min == pytest.approx(mesh.quality.sicn_min, rel=1e-12, abs=1e-12)
    assert recertified.sicn_max == pytest.approx(mesh.quality.sicn_max, rel=1e-12, abs=1e-12)
    assert recertified.sicn_mean == pytest.approx(mesh.quality.sicn_mean, rel=1e-12, abs=1e-12)
    assert recertified.sicn_p5 == pytest.approx(mesh.quality.sicn_p5, rel=1e-12, abs=1e-12)
    assert recertified.sicn_histogram == mesh.quality.sicn_histogram
    assert recertified.gamma_min == pytest.approx(mesh.quality.gamma_min, rel=1e-12, abs=1e-12)
    assert recertified.gamma_mean == pytest.approx(mesh.quality.gamma_mean, rel=1e-12, abs=1e-12)
    assert recertified.gamma_histogram == mesh.quality.gamma_histogram
    assert recertified.volume_min == pytest.approx(mesh.quality.volume_min, rel=1e-12, abs=0.0)
    assert recertified.volume_max == pytest.approx(mesh.quality.volume_max, rel=1e-12, abs=0.0)
    assert recertified.volume_mean == pytest.approx(mesh.quality.volume_mean, rel=1e-12, abs=0.0)
    assert recertified.volume_std == pytest.approx(mesh.quality.volume_std, rel=1e-12, abs=0.0)
    assert recertified.avg_quality == pytest.approx(mesh.quality.avg_quality, rel=1e-12, abs=1e-12)
    np.testing.assert_allclose(recertified.element_sicn, mesh.quality.element_sicn, rtol=1e-12, atol=1e-12)
    np.testing.assert_allclose(recertified.element_gamma, mesh.quality.element_gamma, rtol=1e-12, atol=1e-12)
    np.testing.assert_allclose(recertified.element_volume, mesh.quality.element_volume, rtol=1e-12, atol=0.0)
    assert recertified.element_tags == mesh.quality.element_tags
    assert set(per_domain.keys()) == set(mesh.per_domain_quality.keys())
    for marker, ref_dom in mesh.per_domain_quality.items():
        got_dom = per_domain[marker]
        assert got_dom.n_elements == ref_dom.n_elements
        assert got_dom.sicn_min == pytest.approx(ref_dom.sicn_min, rel=1e-12, abs=1e-12)
        assert got_dom.gamma_min == pytest.approx(ref_dom.gamma_min, rel=1e-12, abs=1e-12)
        assert got_dom.volume_mean == pytest.approx(ref_dom.volume_mean, rel=1e-12, abs=0.0)


def _mesh_with_one_degenerate_tet(
    *,
    quality_source: str = "gmsh",
    include_per_element: bool = True,
) -> MeshData:
    nodes = np.asarray(
        [
            # Domain 1 valid right tetrahedron: V = (1e-8)^3 / 6
            [0.0, 0.0, 0.0],
            [1e-8, 0.0, 0.0],
            [0.0, 1e-8, 0.0],
            [0.0, 0.0, 1e-8],
            # Domain 2 valid right tetrahedron: V = (2e-8)^3 / 6
            [5e-8, 0.0, 0.0],
            [7e-8, 0.0, 0.0],
            [5e-8, 2e-8, 0.0],
            [5e-8, 0.0, 2e-8],
            # Domain 2 coplanar degenerate sliver: V = 0
            [9e-8, 0.0, 0.0],
            [10e-8, 0.0, 0.0],
            [9e-8, 1e-8, 0.0],
            [10e-8, 1e-8, 0.0],
        ],
        dtype=np.float64,
    )
    elements = np.asarray([[0, 1, 2, 3], [4, 5, 6, 7], [8, 9, 10, 11]], dtype=np.int32)
    markers = np.asarray([1, 2, 2], dtype=np.int32)
    quality = MeshQualityReport(
        n_elements=3,
        sicn_min=0.0,
        sicn_max=0.84,
        sicn_mean=0.56,
        sicn_p5=0.0,
        sicn_histogram=[1, 0, 0, 0, 0, 0, 0, 0, 2, 0],
        gamma_min=0.0,
        gamma_mean=0.47,
        gamma_histogram=[1, 0, 0, 0, 0, 0, 0, 2, 0, 0],
        volume_min=0.0,
        volume_max=8e-24 / 6.0,
        volume_mean=9e-24 / 18.0,
        volume_std=1e-24,
        avg_quality=0.56,
        element_sicn=[0.84, 0.84, 0.0] if include_per_element else None,
        element_gamma=[0.71, 0.71, 0.0] if include_per_element else None,
        element_volume=[1e-24 / 6.0, 8e-24 / 6.0, 0.0] if include_per_element else None,
        element_tags=[101, 202, 303] if include_per_element else None,
        quality_source=quality_source,
    )
    return MeshData.from_legacy_tet4(
        nodes=nodes,
        elements=elements,
        element_markers=markers,
        boundary_faces=np.empty((0, 3), dtype=np.int32),
        boundary_markers=np.empty((0,), dtype=np.int32),
        quality=quality,
        per_domain_quality={1: quality, 2: quality},
    )


@pytest.mark.parametrize("include_per_element", [True, False])
def test_drop_degenerate_tetrahedra_recertifies_quality_instead_of_dropping(
    include_per_element: bool,
) -> None:
    mesh = _mesh_with_one_degenerate_tet(
        quality_source="gmsh",
        include_per_element=include_per_element,
    )
    fallbacks: list[str] = []
    cleaned = _drop_degenerate_tetrahedra(
        mesh,
        context="unit_test",
        fallbacks_triggered=fallbacks,
    )
    assert "shared_domain_degenerate_tetra_cleanup" in fallbacks
    assert cleaned.n_elements == 2
    assert cleaned.quality is not None
    assert cleaned.quality.quality_source == "gmsh"
    assert cleaned.quality.n_elements == 2
    assert cleaned.quality.sicn_min > 0.8
    assert cleaned.quality.gamma_min > 0.7
    assert cleaned.quality.volume_min == pytest.approx((1e-8) ** 3 / 6.0, rel=1e-12)
    assert cleaned.quality.volume_max == pytest.approx((2e-8) ** 3 / 6.0, rel=1e-12)
    if include_per_element:
        assert cleaned.quality.element_tags == [101, 202]
        assert cleaned.quality.element_sicn is not None and len(cleaned.quality.element_sicn) == 2
        assert cleaned.quality.element_gamma is not None and len(cleaned.quality.element_gamma) == 2
        assert cleaned.quality.element_volume is not None and len(cleaned.quality.element_volume) == 2
    else:
        assert cleaned.quality.element_tags is None
        assert cleaned.quality.element_sicn is None

    assert set(cleaned.per_domain_quality.keys()) == {1, 2}
    assert cleaned.per_domain_quality[1].n_elements == 1
    assert cleaned.per_domain_quality[2].n_elements == 1
    assert cleaned.per_domain_quality[1].volume_mean == pytest.approx((1e-8) ** 3 / 6.0, rel=1e-12)
    assert cleaned.per_domain_quality[2].volume_mean == pytest.approx((2e-8) ** 3 / 6.0, rel=1e-12)


def test_drop_degenerate_tetrahedra_fails_closed_for_non_gmsh_quality_source() -> None:
    mesh = _mesh_with_one_degenerate_tet(quality_source="synthetic")
    with pytest.raises(MeshQualityUnavailableError, match="quality_unavailable_after_topology_mutation"):
        _drop_degenerate_tetrahedra(
            mesh,
            context="unit_test",
            fallbacks_triggered=[],
        )


def test_repeated_occ_mesh_builds_are_bit_identical_under_multicore_env(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.delenv("FULLMAG_GMSH_THREADS", raising=False)
    monkeypatch.setenv("FULLMAG_CPU_THREADS", "4")

    def _build_once() -> MeshData:
        return generate_shared_domain_mesh_via_occ(
            [fm.Box((80e-9, 80e-9, 20e-9), name="magnet")],
            hmax=10e-9,
            airbox=AirboxOptions(
                size=(240e-9, 240e-9, 120e-9),
                center=(0.0, 0.0, 0.0),
                minimum_element_size=10e-9,
                maximum_element_size=40e-9,
            ),
            options=MeshOptions(compute_quality=True),
        ).mesh

    first = _build_once()
    second = _build_once()

    np.testing.assert_array_equal(first.nodes, second.nodes)
    np.testing.assert_array_equal(first.elements, second.elements)
    np.testing.assert_array_equal(first.element_markers, second.element_markers)
    np.testing.assert_array_equal(first.boundary_faces, second.boundary_faces)
    assert first.quality is not None and second.quality is not None
    assert first.quality == second.quality
