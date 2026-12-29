"""Integration checks against a saved two-core archive supplied by the operator."""
import os
from pathlib import Path
import sys

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parent / "analysis"))
from analyze_real_two_cores import analyze


def test_recorded_two_core_domains():
    path = os.environ.get("FULLMAG_TWO_CORES_ZARR")
    if not path:
        pytest.skip("Set FULLMAG_TWO_CORES_ZARR to the saved two-core archive")
    report = analyze(Path(path))
    assert report["sample_count"] == 17
    assert report["duration_ps"] == pytest.approx(320)
    assert report["dt_ps"] == pytest.approx(20)
    assert report["field_shape"] == [17, 3200, 3]
    assert len(report["tracks"]) == 2
    for track in report["tracks"]:
        assert track["net_displacement_nm"] == pytest.approx(0.881211, abs=1e-5)
        assert -1.01 < track["q_range"][0] <= track["q_range"][1] < -0.95
    assert not report["msd"]["lab_is_diffusive_qualified"]
    assert not report["msd"]["comoving_is_diffusive_qualified"]
    assert report["msd"]["lab_diffusion_m2_s"] is None
    assert report["msd"]["comoving_diffusion_m2_s"] is None
    assert len(report["lab_msd_nm2"]) == len(report["lag_ps"]) == 4
    assert not report["r04"]["qualified"]
    assert "insufficient_sampling" in report["r04"]["worker_rejection"]
    assert len(report["r04"]["spatial_guard_rejections"]) == 2
    assert not report["core_energy"]["qualified"]
    assert "core_energy" in report["core_energy"]["reason"]
