from __future__ import annotations

import numpy as np
import pytest

from examples.validation.compare_fem_nonlinear_branches import _orbit_error, _spectrum_error


def test_only_autonomous_orbits_may_choose_a_time_origin():
    def samples(origin):
        theta = 2*np.pi*np.arange(32) / 32 + origin
        return np.stack((np.cos(theta), np.sin(theta), 0.1*np.cos(2*theta)), axis=-1)[:, None, :]

    a, b = samples(0.0), samples(0.37)
    raw, aligned, shift = _orbit_error(a, b, True)
    assert raw > 0.3 and aligned < 1.e-14 and shift == pytest.approx(-0.37)
    assert _orbit_error(a, b, False) == (raw, raw, 0.0)


def test_one_phase_for_every_spin_cannot_hide_counterrotation():
    t = 2*np.pi*np.arange(32) / 32
    spin = np.stack((np.cos(t), np.sin(t), np.zeros_like(t)), axis=-1)
    reference = np.stack((spin, spin), axis=1)
    other = reference.copy()
    other[:, 1, 1] *= -1
    assert _orbit_error(reference, other, True)[1] > 1.99


def test_spectrum_match_respects_complex_phase_and_multiplicity():
    cpu = np.array([1.0, 1.0, 0.7j, -0.7j])
    assert _spectrum_error(cpu, cpu[[3, 0, 2, 1]]) == 0
    assert _spectrum_error(cpu, np.array([1.0, -0.7j, 0.7j, -0.7j])) > 1.0
    assert _spectrum_error(cpu, np.abs(cpu)) > 0.9
    with pytest.raises(ValueError, match="multiplicity"):
        _spectrum_error(cpu, cpu[1:])
    with pytest.raises(ValueError, match="non-finite"):
        _spectrum_error(cpu, np.array([1.0, 1.0, 0.7j, np.nan]))
