"""Tests for the offline signed-density skyrmion tracker."""

import json
import math

import numpy as np
import pytest

from fullmag.analysis import SkyrmionFrame, track_skyrmion


def texture(x_m: float, y_m: float, *, sign: float = 1.0) -> np.ndarray:
    """Belavin–Polyakov texture sampled at rectangular cell centres."""
    dx = dy = 1.0e-9
    x = (np.arange(181) + 0.5) * dx - x_m
    y = (np.arange(151) + 0.5) * dy - y_m
    xx, yy = np.meshgrid(x, y)
    radius2 = xx * xx + yy * yy
    lam = 7.0e-9
    return sign * np.stack((2 * lam * xx, 2 * lam * yy, radius2 - lam * lam), axis=-1) / (
        radius2 + lam * lam
    )[..., None]


def run(frames, *, layer=0):
    return track_skyrmion(frames, cell_size_m=(1.0e-9, 1.0e-9), source="fixture", layer=layer)


def test_translation_signed_charge_and_irregular_time():
    times = (0.0, 0.5e-9, 1.5e-9)
    centres = ((80e-9, 70e-9), (85e-9, 68e-9), (95e-9, 64e-9))
    results = []
    for sign in (1.0, -1.0):
        frames = (
            SkyrmionFrame(t, texture(x, y, sign=sign), e)
            for t, (x, y), e in zip(times, centres, (1e-20, None, 2e-20))
        )
        report = run(frames)
        assert report["schema"] == "fullmag.skyrmion.v1"
        assert report["source"] == "fixture"
        assert report["layer"] == 0
        assert json.loads(json.dumps(report, allow_nan=False)) == report
        samples = report["samples"]
        assert [s["status"] for s in samples] == ["ok"] * 3
        assert [s["energy_J"] for s in samples] == [1e-20, None, 2e-20]
        assert samples[0]["vx_m_s"] is None and samples[0]["vy_m_s"] is None
        for sample, (x, y) in zip(samples, centres):
            assert sample["x_m"] == pytest.approx(x, abs=0.4e-9)
            assert sample["y_m"] == pytest.approx(y, abs=0.4e-9)
            assert abs(sample["q"]) > 0.98
        for sample in samples[1:]:
            assert sample["vx_m_s"] == pytest.approx(10.0, abs=0.2)
            assert sample["vy_m_s"] == pytest.approx(-4.0, abs=0.2)
        results.append(samples)
    for a, b in zip(*results):
        assert a["q"] == pytest.approx(-b["q"], abs=1e-12)
        assert a["x_m"] == pytest.approx(b["x_m"], abs=1e-20)
        assert a["y_m"] == pytest.approx(b["y_m"], abs=1e-20)
    assert results[0][0]["q"] < 0.0


def test_fixed_layer_and_stationary_control():
    plane = texture(80e-9, 70e-9)
    uniform = np.zeros_like(plane)
    uniform[..., 2] = 1.0
    stack = np.stack((uniform, plane))
    report = run((SkyrmionFrame(t, stack) for t in (0.0, 1e-9)), layer=1)
    assert report["layer"] == 1
    assert [s["status"] for s in report["samples"]] == ["ok", "ok"]
    assert report["samples"][1]["vx_m_s"] == 0.0
    assert report["samples"][1]["vy_m_s"] == 0.0
    assert run([SkyrmionFrame(0.0, uniform)])["samples"][0]["status"] == "topology_lost"


def test_topology_loss_is_terminal_and_charge_is_retained():
    plane = texture(80e-9, 70e-9)
    uniform = np.zeros_like(plane)
    uniform[..., 2] = 1.0
    samples = run(
        SkyrmionFrame(float(t), m) for t, m in enumerate((plane, uniform, plane))
    )["samples"]
    assert [s["status"] for s in samples] == ["ok", "topology_lost", "topology_lost"]
    assert abs(samples[1]["q"]) < 1e-12
    assert samples[2]["q"] < -0.98
    for s in samples[1:]:
        assert all(s[k] is None for k in ("x_m", "y_m", "vx_m_s", "vy_m_s"))


def test_sign_change_is_topology_loss():
    plane = texture(80e-9, 70e-9)
    samples = run(
        SkyrmionFrame(float(t), m) for t, m in enumerate((plane, -plane, plane))
    )["samples"]
    assert [s["status"] for s in samples] == ["ok", "topology_lost", "topology_lost"]
    assert samples[1]["q"] > 0.98
    assert samples[2]["x_m"] is None


def test_invalid_and_under_resolved_frames_break_velocity_without_inventing_positions():
    plane = texture(80e-9, 70e-9)
    bad = plane.copy()
    bad[0, 0] = 0.0
    samples = run(
        SkyrmionFrame(float(t), m)
        for t, m in enumerate((plane, bad, plane, plane))
    )["samples"]
    assert [s["status"] for s in samples] == ["ok", "invalid", "ok", "ok"]
    assert samples[1]["q"] is None and samples[1]["x_m"] is None
    assert samples[2]["vx_m_s"] is None and samples[2]["vy_m_s"] is None
    assert samples[3]["vx_m_s"] == 0.0 and samples[3]["vy_m_s"] == 0.0

    rough = np.zeros((2, 2, 3))
    rough[..., 2] = 1.0
    rough[0, 0] = (1.0, 0.0, 0.0)
    samples = run([SkyrmionFrame(0.0, rough)])["samples"]
    assert samples[0]["status"] == "under_resolved"
    assert math.isfinite(samples[0]["q"])
    assert samples[0]["x_m"] is None


def test_antipodal_exception_is_invalid_and_not_zero_charge():
    field = np.zeros((2, 2, 3))
    field[..., 2] = 1.0
    field[0, 1, 2] = -1.0
    sample = run([SkyrmionFrame(0.0, field)])["samples"][0]
    assert sample["status"] == "invalid"
    assert sample["q"] is None and sample["x_m"] is None


@pytest.mark.parametrize("bad", [np.nan, np.inf, 0.0, 1e-14])
def test_nonfinite_or_nonmagnetic_sample_invalidates_whole_plane(bad):
    field = np.zeros((2, 2, 3))
    field[..., 2] = 1.0
    field[0, 0] = (0.0, 0.0, bad)
    sample = run([SkyrmionFrame(0.0, field)])["samples"][0]
    assert sample["status"] == "invalid"
    assert sample["q"] is None


def test_large_finite_magnetization_is_normalized_without_overflow():
    field = np.full((2, 2, 3), 1e308)
    sample = run([SkyrmionFrame(0.0, field)])["samples"][0]
    assert sample["status"] == "topology_lost"
    assert abs(sample["q"]) < 1e-12


@pytest.mark.parametrize("times", [(0.0, 0.0), (1.0, 0.0), (0.0, math.nan), (0.0, math.inf)])
def test_time_must_be_finite_and_strictly_increasing(times):
    plane = texture(80e-9, 70e-9)
    with pytest.raises(ValueError, match="time"):
        run(SkyrmionFrame(t, plane) for t in times)


def test_report_metadata_and_grid_are_validated():
    field = np.ones((2, 2, 3))
    frame = SkyrmionFrame(0.0, field, math.nan)
    assert run([frame])["samples"][0]["energy_J"] is None
    with pytest.raises(ValueError, match="source"):
        track_skyrmion([frame], cell_size_m=(1.0, 1.0), source=" ")
    with pytest.raises(ValueError, match="cell_size"):
        track_skyrmion([frame], cell_size_m=(1.0, 0.0), source="fixture")
    with pytest.raises(ValueError, match="layer"):
        run([frame], layer=-1)
    with pytest.raises(ValueError, match="layer"):
        run([SkyrmionFrame(0.0, field[None])], layer=1)
    with pytest.raises(ValueError, match="shape"):
        run([SkyrmionFrame(0.0, np.zeros((2, 2)))])
    with pytest.raises(ValueError, match="shape"):
        run([frame, SkyrmionFrame(1.0, np.ones((3, 2, 3)))])


def test_rectangular_cells_scale_positions_and_velocity_independently():
    planes = (texture(80e-9, 70e-9), texture(85e-9, 68e-9))
    reference = run(SkyrmionFrame(t, m) for t, m in enumerate(planes))["samples"]
    stretched = track_skyrmion(
        (SkyrmionFrame(t, m) for t, m in enumerate(planes)),
        cell_size_m=(2e-9, 1e-9),
        source="fixture",
    )["samples"]
    for a, b in zip(reference, stretched):
        assert b["q"] == a["q"]
        assert b["x_m"] == pytest.approx(2 * a["x_m"], rel=1e-14)
        assert b["y_m"] == a["y_m"]
    assert stretched[1]["vx_m_s"] == pytest.approx(2 * reference[1]["vx_m_s"], rel=1e-12)
    assert stretched[1]["vy_m_s"] == reference[1]["vy_m_s"]


def test_under_resolved_frame_breaks_velocity():
    plane = texture(80e-9, 70e-9)
    rough = plane.copy()
    rough[0, 0] = (0.0, 0.0, -1.0)
    samples = run(
        SkyrmionFrame(float(t), m) for t, m in enumerate((plane, rough, plane, plane))
    )["samples"]
    assert [s["status"] for s in samples] == ["ok", "under_resolved", "ok", "ok"]
    assert samples[1]["q"] is not None and samples[1]["x_m"] is None
    assert samples[2]["vx_m_s"] is None and samples[2]["vy_m_s"] is None
    assert samples[3]["vx_m_s"] == 0.0 and samples[3]["vy_m_s"] == 0.0
