"""Exercise the API acceptance checks without requiring a solver or network."""
from types import SimpleNamespace

import numpy as np
import pytest

from verify_magnetic_waveguide_readout import check_screen


def _case():
    result = {"result_id": "id", "summary": {"selected_track_id": "a", "bicoherence_evidence": {
        "signal_kind": "recorded_readout", "source_binding_verified": True,
        "recorded_source": {"drive": {"spatial_rank": 1, "decoded_sha256": "a"*64}},
        "axisymmetric_symmetry_verified": False, "candidate_qualifications": [{"confirmed_3ms": False}]}},
        "bicoherence_3ms": {"segment_count": 11, "detected_channels": [{"confirmed_3ms": False}]}}
    axis = np.arange(3) * 1e9
    matrix = np.arange(9).reshape(3, 3) * 0.1
    expected = SimpleNamespace(segment_count=11, detected_channels=[{}],
                               f_axis_hz=axis.copy(), bicoherence_sq=matrix.ravel().copy())
    return result, "a", axis, matrix, expected


def test_readout_verification_compares_cells_and_full_matrix():
    args = _case()
    assert check_screen(*args)["max_abs_b2_difference"] == 0
    args[3][0, 0] += 0.1
    with pytest.raises(ValueError, match="Squared bicoherence"):
        check_screen(*args)


@pytest.mark.parametrize("change", [{"signal_kind": "track_x"}, {"source_binding_verified": False},
                                     {"axisymmetric_symmetry_verified": True},
                                     {"candidate_qualifications": [{"confirmed_3ms": True}]}])
def test_readout_requires_measured_field_and_conditional_screen(change):
    args = _case()
    args[0]["summary"]["bicoherence_evidence"].update(change)
    with pytest.raises(ValueError, match="unbound"):
        check_screen(*args)
