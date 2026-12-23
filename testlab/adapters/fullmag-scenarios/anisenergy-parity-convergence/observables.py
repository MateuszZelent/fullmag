"""Compare both uniaxial-anisotropy stages with the exact macrospin trajectory.

The energy-ratio check alone accepts any solver that conserves energy, whatever the strength,
law or direction of the anisotropy torque. For uniform m and H = (2 Ku1 / (mu0 Ms)) m_z z the
LLG equation has a closed solution, which fixes the field, gamma, damping and precession sense:

    s(t) = s0 exp(alpha w t / (1 + alpha^2)),  m_z = s / sqrt(1 + s^2),  w = gamma_LL 2 Ku1 / Ms
    phi(t) = [asinh(s) - asinh(s0)] / alpha,  or w m_z(0) t when alpha = 0
"""

from __future__ import annotations

import math
from typing import Any

MS = 1.0e6
KU1 = 1.0e6
GAMMA_LL = 1.7595e11
DURATION_S = 1.0e-9
DAMPING = (1.0, 0.0)
_NORM = math.hypot(1.0, 0.1)
MX0, MZ0 = 1.0 / _NORM, 0.1 / _NORM
OMEGA = GAMMA_LL * 2.0 * KU1 / MS


def exact_magnetization(t_s: float, alpha: float) -> tuple[float, float, float]:
    s0 = MZ0 / MX0
    if alpha == 0.0:
        mz, phase = MZ0, OMEGA * MZ0 * t_s
    else:
        s = s0 * math.exp(alpha * OMEGA * t_s / (1.0 + alpha * alpha))
        mz, phase = s / math.hypot(1.0, s), (math.asinh(s) - math.asinh(s0)) / alpha
    transverse = math.sqrt(max(0.0, 1.0 - mz * mz))
    return transverse * math.cos(phase), transverse * math.sin(phase), mz


def _value(step: Any, name: str) -> float:
    value = step[name] if isinstance(step, dict) else getattr(step, name)
    if isinstance(value, bool) or not math.isfinite(float(value)):
        raise ValueError(f"Non-finite {name} in the anisotropy trajectory")
    return float(value)


def trajectory_error(steps: list[Any], alpha: float) -> float:
    """Largest component deviation over the whole stage, in the stage-local time."""
    times = [_value(step, "time") for step in steps]
    if len(times) < 100 or any(b <= a for a, b in zip(times, times[1:])):
        raise ValueError("The anisotropy trajectory needs at least 100 ordered samples")
    if not math.isclose(times[-1] - times[0], DURATION_S, rel_tol=1e-6):
        raise ValueError("The anisotropy stage does not cover 1 ns")
    return max(
        abs(_value(step, name) - exact)
        for t, step in zip(times, steps)
        for name, exact in zip(("mx", "my", "mz"), exact_magnetization(t - times[0], alpha))
    )


def compute_observables(results: list[dict[str, Any]], script_globals: dict[str, Any]) -> dict[str, Any]:
    del script_globals
    if len(results) != 2:
        raise ValueError("The anisotropy study requires two stages")
    damped, undamped = (
        trajectory_error(stage["steps"], alpha) for stage, alpha in zip(results, DAMPING)
    )
    return {"observables": {"damped_trajectory_error": damped, "undamped_trajectory_error": undamped}}
