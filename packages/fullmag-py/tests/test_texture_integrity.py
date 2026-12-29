"""Regression tests for safe publication, resume, periodic geometry and live inputs."""
from __future__ import annotations

import os
from pathlib import Path

import numpy as np
import pytest

from fullmag.analysis.textures import (
    TextureConfigV1, load_texture_result, open_texture_source, track_textures,
)
from fullmag.analysis.textures.collective import (
    CollectiveSpectrumConfig, analyze_collective_modes, reconstruct_collective_mode_at_peak,
)
from fullmag.analysis.textures.lattice import (
    _minimum_image_delta, analyze_chain_order, analyze_lattice, compute_strain_field,
    LatticeAnalysisConfig,
)
from fullmag.analysis.textures.models import TextureSupportV1
from fullmag.analysis.textures.periodic import PeriodicDomain2D
from fullmag.analysis.textures.storage import resolve_textures_output_path
from fullmag.analysis.textures.support import build_fem_support_triangulation, UnsupportedGeometryError


def _stream(data: np.ndarray, times=None):
    return open_texture_source(
        data, cell_size_m=(1e-9, 1e-9, 1e-9),
        times_s=times if times is not None else [float(i) * 1e-9 for i in range(len(data))],
    )


def test_publication_failure_restores_previous_result(tmp_path: Path, monkeypatch):
    field = np.zeros((2, 1, 8, 8, 3))
    field[..., 2] = 1
    out = tmp_path / "result.textures.zarr"
    track_textures(_stream(field), output_path=out)
    before = load_texture_result(out)
    from fullmag.analysis.textures import storage
    real_rename = storage._rename_atomic

    def fail_publish(parent_fd, src, dst, *, exchange):
        if exchange:
            raise OSError("injected publication failure")
        return real_rename(parent_fd, src, dst, exchange=exchange)

    monkeypatch.setattr(storage, "_rename_atomic", fail_publish)
    with pytest.raises(OSError, match="injected"):
        track_textures(_stream(field), output_path=out)
    assert load_texture_result(out).data_hashes == before.data_hashes
    assert not list(tmp_path.glob(".*.staging.*"))
    with pytest.raises(ValueError):
        resolve_textures_output_path(out / "input.zarr", tmp_path)
    other = tmp_path / "unrelated"
    other.mkdir()
    with pytest.raises(ValueError, match="non-result"):
        track_textures(_stream(field), output_path=other)
    assert other.is_dir()


def test_resume_checks_every_committed_frame_and_configuration(tmp_path: Path):
    field = np.zeros((4, 1, 8, 8, 3))
    field[..., 2] = 1
    out = tmp_path / "partial.textures.zarr"
    with pytest.raises(RuntimeError, match="interrupted"):
        track_textures(_stream(field), output_path=out, interrupt_after_frames=2)
    assert not load_texture_result(out).complete
    changed = field.copy()
    changed[1, 0, 3, 3] = [1, 0, 0]
    with pytest.raises(ValueError, match="Source frame 1 changed"):
        track_textures(_stream(changed), output_path=out, resume=True)
    assert not load_texture_result(out).complete
    with pytest.raises(ValueError, match="configuration changed"):
        track_textures(_stream(field), output_path=out, resume=True,
                       config=TextureConfigV1(core_threshold_mn=0.8))
    result = track_textures(_stream(field), output_path=out, resume=True)
    assert result.complete and len(result.frame_summaries) == 4


def test_oblique_minimum_image_and_periodic_strain():
    basis = np.array([[1.0, 0.0], [0.5, np.sqrt(3) / 2]])
    delta = np.array([0.49, 0.49]) @ basis
    nearest = _minimum_image_delta(delta, basis, (True, True))
    assert np.linalg.norm(nearest) == pytest.approx(np.sqrt(0.2503))
    domain = PeriodicDomain2D(periodic_axes=(True, True), period_vectors_uv_m=tuple(map(tuple, basis)))
    actual = domain.minimum_image_displacement((0, 0), delta)
    assert actual.distance_m == pytest.approx(np.linalg.norm(nearest))
    ref = np.array([(x, y) for y in range(4) for x in range(4)], dtype=float)
    current = (ref + [0.8, 0]) % 4
    strain = compute_strain_field(current, reference_positions_m=ref,
                                  period_vectors_m=[[4, 0], [0, 4]], periodic_axes=(True, True))
    np.testing.assert_allclose(strain.global_deformation_gradient, np.eye(2), atol=1e-12)
    np.testing.assert_allclose(strain.local_small_strains, 0, atol=1e-12)


def test_periodic_chain_includes_closing_gap():
    pts = np.array([[0., 0.], [1., 0.], [3., 0.]])
    cfg = LatticeAnalysisConfig(expected_symmetry="chain", period_vectors_m=[[4, 0], [0, 4]],
                                periodic_axes=(True, False))
    chain = analyze_lattice(pts, config=cfg).chain_order
    assert chain is not None
    np.testing.assert_allclose(np.sort(chain.spacings_m), [1, 1, 2])
    assert chain.mean_spacing_m == pytest.approx(4 / 3)


def test_collective_vector_reconstruction_retains_y_and_z():
    n = 64
    t = np.arange(n) * 1e-12
    pos = np.broadcast_to(np.array([[0., 0.], [1e-8, 0.]]), (n, 2, 2)).copy()
    dm = np.zeros((n, 2, 3))
    dm[:, :, 1] = np.cos(2 * np.pi * 5 * np.arange(n)[:, None] / n)
    dm[:, :, 2] = 2 * dm[:, :, 1]
    result = analyze_collective_modes(pos, times_s=t, k_vectors_rad_m=[[0, 0]], delta_m=dm,
                                      config=CollectiveSpectrumConfig(window="rectangular"))
    mode = reconstruct_collective_mode_at_peak(result, channel="delta_m", k_index=0, frequency_index=5)
    np.testing.assert_allclose(mode.amplitudes[:, 1], 1, atol=1e-12)
    np.testing.assert_allclose(mode.amplitudes[:, 2], 2, atol=1e-12)
    np.testing.assert_allclose(mode.amplitudes[:, 0], 0, atol=1e-12)


def test_fem_periodic_edges_are_stitched_and_field_checked():
    uv = np.array([[0., 0.], [1., 0.], [1., 1.], [0., 1.]])
    sup = TextureSupportV1(
        support_id="cut", discretization="fem_p1", slice_mode="fem_exact_plane",
        vertices_uv_m=uv, vertices_xyz_m=np.column_stack((uv, np.zeros(4))),
        triangles=np.array([[0, 1, 2], [0, 2, 3]]),
        periodic_axes=(True, True), period_vectors_uv_m=((1., 0.), (0., 1.)),
    )
    mag = np.tile([0., 0., 1.], (4, 1))
    tri = build_fem_support_triangulation(sup, mag)
    assert len(tri.boundary_edges) == 0
    assert sum(shift != (0, 0) for row in tri.triangle_neighbors for _, shift in row) == 4
    mag[1] = [1., 0., 0.]
    with pytest.raises(UnsupportedGeometryError, match="periodic FEM seam"):
        build_fem_support_triangulation(sup, mag)


def test_active_snapshot_needs_geometry_and_preserves_selection():
    snap = {
        "kind": "active_session_snapshot", "session_id": "session", "session_epoch": 3,
        "field_revision": 9, "grid": {"nx": 6, "ny": 4, "nz": 1},
        "latest_magnetization": np.tile([0., 0., 1.], 24).tolist(),
        "cell_size_m": [2e-9, 3e-9, 4e-9], "origin_m": [1e-8, 2e-8, 3e-8],
        "periodic_axes": [True, False], "object_id": "film", "object_is_full_grid": True,
        "plane": "xy", "layer": 0, "time_s": 1e-9, "step": 23, "sequence": 7,
    }
    stream = open_texture_source(snap)
    frame = next(iter(stream))
    assert frame.magnetization.shape == (4, 6, 3)
    assert frame.sequence == 7 and frame.source_step == 23 and frame.field_revision == 9
    assert frame.support.object_id == "film"
    assert frame.support.origin_m == (1e-8, 2e-8, 3e-8)
    assert frame.support.period_vectors_uv_m[0] == pytest.approx((12e-9, 0))
    with pytest.raises(ValueError, match="requires cell_size_m"):
        open_texture_source({k: v for k, v in snap.items() if k != "cell_size_m"})

def test_inline_trajectory_does_not_invent_observables():
    from fullmag.analysis.textures import open_textures
    import pytest

    with pytest.raises(ValueError, match="explicit time_s"):
        open_textures({"samples": [{"x_m": 1.0, "y_m": 2.0}]})
    with pytest.raises(ValueError, match="Unknown inline trajectory status"):
        open_textures({"samples": [{"time_s": 0.0, "x_m": 1.0, "y_m": 2.0, "status": "garbage"}]})
    with pytest.raises(ValueError, match="strictly increasing"):
        open_textures({"samples": [{"time_s": 0.0}, {"time_s": 0.0}]})
    result = open_textures({"samples": [{"time_s": 0.0, "x_m": 1.0, "y_m": 2.0}]})
    assert result.detections[0].q_local is None
    assumed = open_textures({"time_kind": "assumed_1ps", "samples": [
        {"time_s": 0.0, "x_m": 1.0, "y_m": 2.0}
    ]})
    assert assumed.frame_summaries[0].time_kind == "assumed_1ps"

def test_override_swaps_overlapping_tracks_and_recomputes_velocity():
    from dataclasses import replace
    from fullmag.analysis.textures.events import apply_event_assignment_override
    from fullmag.analysis.textures.models import TextureTrackSampleV1

    field = np.zeros((2, 1, 8, 8, 3))
    field[..., 2] = 1.0
    base = track_textures(_stream(field))
    samples = []
    for frame in base.frame_summaries:
        for tid, x in (("a", 0.0), ("b", 10e-9)):
            samples.append(TextureTrackSampleV1(
                analysis_id=base.analysis_id, track_id=tid, segment_id=tid,
                frame_id=frame.frame_id, sequence=frame.sequence, time_s=frame.time_s,
                object_id="default", detection_id=f"{tid}-{frame.sequence}", texture_class="skyrmion",
                wrapped_m=(x + frame.sequence * 1e-9, 0.0),
                unwrapped_m=(x + frame.sequence * 1e-9, 0.0),
                predecessor_sample_id="old" if frame.sequence else None,
            ))
    base = replace(base, tracks=tuple(samples))
    fixed = apply_event_assignment_override(base, from_track_id="a", to_track_id="b",
                                            from_sequence=1, reason="Verified crossing")
    a0, a1 = sorted(fixed.get_track("a"), key=lambda s: s.sequence)
    b0, b1 = sorted(fixed.get_track("b"), key=lambda s: s.sequence)
    assert a1.detection_id == "b-1" and b1.detection_id == "a-1"
    assert a1.predecessor_sample_id == a0.sample_id and b1.predecessor_sample_id == b0.sample_id
    assert a1.velocity_m_s[0] == pytest.approx(11.0)
    assert b1.velocity_m_s[0] == pytest.approx(-9.0)
    assert fixed.provenance["override_history"][-1]["mode"] == "swap_suffixes"
    assert base.tracks[1].track_id == "b"
    with pytest.raises(ValueError, match="must differ"):
        apply_event_assignment_override(base, from_track_id="a", to_track_id="a",
                                        from_sequence=1, reason="Invalid")

def test_active_fem_selects_only_owned_tetrahedra():
    nodes = np.array([
        [0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1],
        [10, 0, 0], [11, 0, 0], [10, 1, 0], [10, 0, 1],
    ]) * 1e-9
    snapshot = {
        "kind": "active_fem_snapshot", "session_id": "s", "session_epoch": 1,
        "nodes_world_m": nodes.tolist(), "elements": [[0, 1, 2, 3], [4, 5, 6, 7]],
        "element_object_ids": ["left", "right"], "object_id": "right",
        "magnetization": [[0.0, 0.0, 1.0]] * 8, "plane": "xy",
        "slice_coordinate_m": 0.5e-9, "periodic_axes": [False, False],
        "time_s": 1e-12, "time_kind": "physical_s", "step": 42, "sequence": 3,
    }
    stream = open_texture_source(snapshot)
    frame, = list(stream)
    assert stream.support.object_id == "right"
    assert np.min(stream.support.vertices_uv_m[:, 0]) >= 10e-9
    assert frame.source_step == 42 and frame.sequence == 3
    with pytest.raises(ValueError, match="No tetrahedra owned"):
        open_texture_source({**snapshot, "object_id": "absent"})
    with pytest.raises(ValueError, match="element_object_ids"):
        open_texture_source({k: v for k, v in snapshot.items() if k != "element_object_ids"})


def _publication_field():
    field = np.zeros((2, 1, 8, 8, 3))
    field[..., 2] = 1
    return field


def test_replaced_output_is_preserved_after_writer_initialization(tmp_path, monkeypatch):
    from fullmag.analysis.textures import storage
    field = _publication_field()
    out = tmp_path / "result.textures.zarr"
    track_textures(_stream(field), output_path=out)
    saved = tmp_path / "original"
    publish = storage.IncrementalTextureStore._publish_staging

    def replace_before_publish(writer):
        out.rename(saved)
        out.mkdir()
        (out / "foreign").write_text("keep")
        return publish(writer)

    monkeypatch.setattr(storage.IncrementalTextureStore, "_publish_staging", replace_before_publish)
    with pytest.raises(ValueError, match="output directory changed"):
        track_textures(_stream(field), output_path=out)
    assert (out / "foreign").read_text() == "keep"
    assert load_texture_result(saved).complete


def test_replaced_staging_is_never_deleted(tmp_path, monkeypatch):
    from fullmag.analysis.textures import storage
    out = tmp_path / "result.textures.zarr"
    stage = []
    saved = tmp_path / "original-stage"
    publish = storage.IncrementalTextureStore._publish_staging

    def replace_before_publish(writer):
        stage.append(writer._work_path)
        writer._work_path.rename(saved)
        writer._work_path.mkdir()
        (writer._work_path / "foreign").write_text("keep")
        return publish(writer)

    monkeypatch.setattr(storage.IncrementalTextureStore, "_publish_staging", replace_before_publish)
    with pytest.warns(RuntimeWarning, match="Preserving texture directory"):
        with pytest.raises(ValueError, match="staging directory changed"):
            track_textures(_stream(_publication_field()), output_path=out)
    assert (stage[0] / "foreign").read_text() == "keep"
    assert saved.is_dir()
    assert not out.exists()


@pytest.mark.skipif(not __import__("sys").platform.startswith("linux"), reason="Linux renameat2")
def test_exchange_race_restores_displaced_foreign_directory(tmp_path, monkeypatch):
    from fullmag.analysis.textures import storage
    out = tmp_path / "result.textures.zarr"
    field = _publication_field()
    track_textures(_stream(field), output_path=out)
    saved = tmp_path / "original"
    rename = storage._rename_atomic
    raced = False

    def race(parent_fd, src, dst, *, exchange):
        nonlocal raced
        if exchange and not raced:
            raced = True
            out.rename(saved)
            out.mkdir()
            (out / "foreign").write_text("keep")
        return rename(parent_fd, src, dst, exchange=exchange)

    monkeypatch.setattr(storage, "_rename_atomic", race)
    with pytest.raises(ValueError, match="changed during atomic publication"):
        track_textures(_stream(field), output_path=out)
    assert (out / "foreign").read_text() == "keep"
    assert load_texture_result(saved).complete


@pytest.mark.skipif(not hasattr(os, "fork") or not __import__("sys").platform.startswith("linux"),
                    reason="Linux fork and renameat2")
def test_sigkill_after_exchange_keeps_published_and_previous_results(tmp_path):
    import signal
    from fullmag.analysis.textures import storage
    out = tmp_path / "result.textures.zarr"
    field = _publication_field()
    track_textures(_stream(field), output_path=out)
    pid = os.fork()
    if pid == 0:
        rename = storage._rename_atomic

        def kill_after_exchange(parent_fd, src, dst, *, exchange):
            rename(parent_fd, src, dst, exchange=exchange)
            if exchange:
                os.kill(os.getpid(), signal.SIGKILL)

        storage._rename_atomic = kill_after_exchange
        try:
            track_textures(_stream(field, times=[5e-9, 6e-9]), output_path=out)
        except BaseException:
            os._exit(90)
        os._exit(91)
    _, status = os.waitpid(pid, 0)
    assert os.WIFSIGNALED(status) and os.WTERMSIG(status) == signal.SIGKILL
    published = load_texture_result(out)
    assert published.complete and published.frame_summaries[0].time_s == pytest.approx(5e-9)
    previous = list(tmp_path.glob(".*.staging.*"))
    assert len(previous) == 1
    assert load_texture_result(previous[0]).frame_summaries[0].time_s == 0
