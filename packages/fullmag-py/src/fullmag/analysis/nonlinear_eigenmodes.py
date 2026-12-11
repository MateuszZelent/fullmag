"""Conservative nonlinear LLG orbits for small reference problems."""

from __future__ import annotations

from dataclasses import dataclass
from math import gcd
from typing import Callable

import numpy as np
from numpy.typing import ArrayLike, NDArray

FloatArray = NDArray[np.float64]
EffectiveField = Callable[[FloatArray, FloatArray], FloatArray]


class OrbitConvergenceError(RuntimeError):
    """The nonlinear solve did not produce a certified periodic orbit."""


@dataclass(frozen=True)
class ConservativeOrbit:
    """A periodic full-LLG orbit on a fixed Lambert chart."""

    angular_frequency_rad_s: float
    action_j_s: float
    relative_llg_residual: float
    projected_residual: float
    unfolding_parameter: float
    harmonics: int
    phase_samples: int
    validation_samples: int
    _coefficients: FloatArray
    _reference_m: FloatArray
    _tangent_frame: FloatArray

    @property
    def period_s(self) -> float:
        return 2 * np.pi / self.angular_frequency_rad_s

    def magnetization(self, phase_rad: ArrayLike) -> FloatArray:
        """Evaluate dimensionless magnetic spins at arbitrary finite phases."""
        phase = np.asarray(phase_rad, dtype=float)
        if phase.ndim > 1 or not np.isfinite(phase).all():
            raise ValueError("phase_rad must be a scalar or a finite one-dimensional array")
        basis, _ = _trig_basis(np.atleast_1d(phase), self.harmonics)
        q = _synthesize(basis, self._coefficients)
        m = _lambert(q, self._reference_m, self._tangent_frame)[0]
        return m[0] if phase.ndim == 0 else m


def _trig_basis(phase: FloatArray, harmonics: int) -> tuple[FloatArray, FloatArray]:
    """Orthonormal for the mean over a period, with interleaved cosine and sine."""
    h = np.arange(1, harmonics + 1)
    angle = phase[:, None] * h
    cos, sin = np.sqrt(2) * np.cos(angle), np.sqrt(2) * np.sin(angle)
    basis = np.empty((len(phase), 2 * harmonics + 1))
    derivative = np.empty_like(basis)
    basis[:, 0], basis[:, 1::2], basis[:, 2::2] = 1, cos, sin
    derivative[:, 0], derivative[:, 1::2], derivative[:, 2::2] = 0, -h * sin, h * cos
    return basis, derivative


def _synthesize(basis: FloatArray, coefficients: FloatArray) -> FloatArray:
    return (basis @ coefficients.reshape(len(coefficients), -1)).reshape(
        len(basis), *coefficients.shape[1:]
    )


def _project(basis: FloatArray, samples: FloatArray) -> FloatArray:
    return (basis.T @ samples.reshape(len(samples), -1) / len(samples)).reshape(
        basis.shape[1], *samples.shape[1:]
    )


def _lambert(
    q: FloatArray, reference: FloatArray, frame: FloatArray,
) -> tuple[FloatArray, FloatArray, FloatArray]:
    norm_sq = np.sum(q * q, axis=-1, keepdims=True)
    margin = 1 - norm_sq / 4
    if not np.all(margin > 0):
        raise OrbitConvergenceError("Lambert chart reached its antipode during the solve")
    scale = np.sqrt(margin)
    transverse = np.einsum("nij,pnj->pni", frame, q)
    return scale * transverse + (1 - norm_sq / 2) * reference, scale, transverse


def _action_density(q: FloatArray, qp: FloatArray, weights: FloatArray) -> float:
    return float(np.mean((q[..., 0] * qp[..., 1] - q[..., 1] * qp[..., 0]) @ weights) / 2)


def solve_conservative_orbit(
    effective_field: EffectiveField,
    seed_m: ArrayLike,
    *,
    reference_m: ArrayLike,
    gamma0_m_per_a_s: float,
    spin_action_j_s: ArrayLike,
    frequency_seed_rad_s: float,
    harmonics: int = 8,
    phase_samples: int | None = None,
    action_j_s: float | None = None,
    residual_rtol: float = 1e-8,
    max_evaluations: int = 2000,
) -> ConservativeOrbit:
    """Find a finite-amplitude periodic orbit without an equilibrium eigensolve.

    This CPU reference uses a dense corrector for small problems. The seed has
    shape (phase, spin, 3) on a uniform grid starting at zero. The chart poles
    have shape (spin, 3). The callback maps dimensionless magnetization to
    conservative effective field in A/m. It may couple spins or use the uniform
    phase grid for spatial phase translations of a travelling wave. A periodic
    drive is outside this contract.

    The positive spin weights in J s are scalar or per-spin. With no explicit
    action target the solver uses the action of the Fourier-projected seed.
    The returned frequency is angular. Failure to pass the full-LLG residual
    check raises OrbitConvergenceError.
    """
    from scipy.optimize import root

    seed = np.asarray(seed_m, dtype=float)
    reference = np.array(reference_m, dtype=float, copy=True)
    if type(harmonics) is not int or harmonics < 1:
        raise ValueError("harmonics must be a positive integer")
    if seed.ndim != 3 or seed.shape[1] == 0 or seed.shape[2] != 3:
        raise ValueError("seed_m must have shape (phase, spin, 3) with at least one spin")
    if len(seed) < 2 * harmonics + 1 or reference.shape != seed.shape[1:]:
        raise ValueError("provide at least 2K+1 seed phases and one reference vector per spin")
    seed_norm = np.linalg.norm(seed, axis=-1, keepdims=True)
    reference_norm = np.linalg.norm(reference, axis=-1, keepdims=True)
    if not all(np.allclose(norm, 1.0, atol=1e-10, rtol=0) for norm in (seed_norm, reference_norm)):
        raise ValueError("seed_m and reference_m must contain finite unit vectors")
    # Restore the unit sphere within input roundoff before testing the pole.
    seed = seed / seed_norm
    reference /= reference_norm
    if not np.isfinite(gamma0_m_per_a_s) or gamma0_m_per_a_s <= 0:
        raise ValueError("gamma0_m_per_a_s must be positive and finite")
    if not np.isfinite(frequency_seed_rad_s) or frequency_seed_rad_s <= 0:
        raise ValueError("frequency_seed_rad_s must be positive and finite")
    if not np.isfinite(residual_rtol) or not 0 < residual_rtol < 1:
        raise ValueError("residual_rtol must be between zero and one")
    if type(max_evaluations) is not int or max_evaluations < 1:
        raise ValueError("max_evaluations must be a positive integer")

    weights_j_s = np.asarray(spin_action_j_s, dtype=float)
    if weights_j_s.ndim == 0:
        weights_j_s = np.full(seed.shape[1], weights_j_s)
    if weights_j_s.shape != (seed.shape[1],) or not np.isfinite(weights_j_s).all() or np.any(weights_j_s <= 0):
        raise ValueError("spin_action_j_s must supply positive finite weights")
    total_weight = float(np.sum(weights_j_s))
    if not np.isfinite(total_weight):
        raise ValueError("the sum of spin action weights must be finite")
    weights = weights_j_s / total_weight

    axes = np.eye(3)[np.argmin(np.abs(reference), axis=1)]
    e1 = axes - np.sum(axes * reference, axis=1, keepdims=True) * reference
    e1 /= np.linalg.norm(e1, axis=1, keepdims=True)
    frame = np.stack((e1, np.cross(reference, e1)), axis=-1)
    projection = np.sum(seed * reference, axis=-1, keepdims=True)
    if np.any(projection <= -1 + 1e-12):
        raise ValueError("seed_m intersects the antipode of its Lambert chart")
    tangent = np.einsum("pni,nij->pnj", seed, frame)
    # Use the well-conditioned hemisphere of the inverse Lambert map.
    # Near the south pole 1 + cos(theta) loses significant digits.
    factor = np.sqrt(2 / (1 + projection))
    south = projection[..., 0] < 0
    factor[south] = np.sqrt(2 * (1 - projection[south])) / np.linalg.norm(
        tangent[south], axis=-1, keepdims=True,
    )
    q_seed = tangent * factor
    basis, _ = _trig_basis(2 * np.pi * np.arange(len(seed)) / len(seed), harmonics)
    coefficients_seed = _project(basis, q_seed)

    count = max(8 * harmonics + 1, 64) if phase_samples is None else phase_samples
    if type(count) is not int or count < 4 * harmonics + 1:
        raise ValueError("phase_samples must be an integer of at least 4K+1")
    phase = 2 * np.pi * np.arange(count) / count
    basis, derivative = _trig_basis(phase, harmonics)
    qs, qps = _synthesize(basis, coefficients_seed), _synthesize(derivative, coefficients_seed)
    seed_action = _action_density(qs, qps, weights)
    target = seed_action if action_j_s is None else action_j_s / total_weight
    if not np.isfinite(target) or target <= 0:
        raise ValueError("a finite positive action is required")
    phase_speed = np.sqrt(np.mean(np.sum(qps**2, axis=-1) @ weights))
    if phase_speed <= 1e-12:
        raise ValueError("the seed must contain a nonstationary periodic orbit")
    orbit_scale = min(phase_speed, 1.0)

    def get_field(m: FloatArray, phases: FloatArray) -> FloatArray:
        field = np.asarray(effective_field(m, phases), dtype=float)
        if field.shape != m.shape or not np.isfinite(field).all():
            raise ValueError("effective_field must return a finite field with the shape of magnetization")
        return field

    def residual(state: FloatArray) -> FloatArray:
        coeff = state[:-2].reshape(coefficients_seed.shape)
        q, qp = _synthesize(basis, coeff), _synthesize(derivative, coeff)
        m, scale, transverse = _lambert(q, reference, frame)
        field = get_field(m, phase) * (gamma0_m_per_a_s / frequency_seed_rad_s)
        field_q = scale * np.einsum("pni,nij->pnj", field, frame) - q * (
            np.sum(field * reference, axis=-1, keepdims=True)
            + np.sum(field * transverse, axis=-1, keepdims=True) / (4 * scale)
        )
        action_gradient = np.stack((qp[..., 1], -qp[..., 0]), axis=-1)
        canonical = -field_q - state[-2] * action_gradient + state[-1] * qp
        phase_condition = np.mean(np.sum((q - qs) * qps, axis=-1) @ weights) / phase_speed
        return np.r_[
            _project(basis, canonical).ravel() / orbit_scale,
            phase_condition / orbit_scale,
            (_action_density(q, qp, weights) - target) / target,
        ]

    def jacobian(state: FloatArray) -> FloatArray:
        # Fourier coefficients forbidden by a symmetry can sit at roundoff.
        # An absolute step floor keeps the corresponding columns resolvable.
        jac = np.empty((len(state), len(state)))
        trial = state.copy()
        coeff = state[:-2].reshape(coefficients_seed.shape)
        q = _synthesize(basis, coeff)
        # A basis column has peak <= sqrt(2). Keep both finite-difference
        # probes strictly in the chart, even for near-antipodal orbits.
        chart_step = (2 - np.max(np.linalg.norm(q, axis=-1))) / (2 * np.sqrt(2))
        for i, value in enumerate(state[:-2]):
            step = min(1e-5 * max(1.0, abs(value)), chart_step)
            if step <= 0 or value + step == value or value - step == value:
                raise OrbitConvergenceError("Lambert chart has no resolvable Jacobian step")
            trial[i] = value + step
            plus = residual(trial)
            trial[i] = value - step
            jac[:, i] = (plus - residual(trial)) / (2 * step)
            trial[i] = value
        qp = _synthesize(derivative, coeff)
        jac[:-2, -2] = frequency_column(qp).ravel()
        jac[:-2, -1] = _project(basis, qp).ravel() / orbit_scale
        jac[-2:, -2:] = 0
        return jac

    def frequency_column(qp: FloatArray) -> FloatArray:
        return _project(basis, np.stack((-qp[..., 1], qp[..., 0]), axis=-1)) / orbit_scale

    initial = np.r_[coefficients_seed.ravel(), 1.0, 0.0]
    projected_tolerance = min(1e-10, 0.01 * residual_rtol)
    initial_error = residual(initial)
    # At fixed coefficients the frequency column is exact. A weighted
    # least-squares step avoids a dense solve for a pure period mismatch.
    column = frequency_column(qps)
    weighted_column = column * weights[None, :, None]
    correction = np.sum(initial_error[:-2].reshape(column.shape) * weighted_column) / np.sum(
        column * weighted_column
    )
    if np.isfinite(correction) and correction < 1:
        initial[-2] -= correction
        initial_error[:-2] -= correction * column.ravel()
    if np.max(np.abs(initial_error)) <= projected_tolerance:
        state = initial
    else:
        solved = root(
            residual, initial, jac=jacobian, method="hybr",
            options={"xtol": 1e-11, "maxfev": max_evaluations, "factor": 0.1},
        )
        state = solved.x
    projected_error = float(np.max(np.abs(residual(state))))
    if not np.isfinite(projected_error) or projected_error > projected_tolerance or state[-2] <= 0:
        raise OrbitConvergenceError(f"projected harmonic balance residual {projected_error:.3e} exceeded tolerance or frequency was nonpositive")

    coefficients = state[:-2].reshape(coefficients_seed.shape)
    frequency = float(state[-2] * frequency_seed_rad_s)
    validation_count = 2 * count + 1
    validation_phase = 2 * np.pi * (np.arange(validation_count) + 0.37) / validation_count
    validation_basis, validation_derivative = _trig_basis(validation_phase, harmonics)
    q = _synthesize(validation_basis, coefficients)
    qp = _synthesize(validation_derivative, coefficients)
    action = _action_density(q, qp, weights)
    action_error = abs(action - target) / target
    if not np.isfinite(action_error) or action_error > residual_rtol:
        raise OrbitConvergenceError(
            f"relative orbit action error {action_error:.3e} exceeds {residual_rtol:.3e}"
        )
    m, scale, transverse = _lambert(q, reference, frame)
    qqp = np.sum(q * qp, axis=-1, keepdims=True)
    mp = (
        scale * np.einsum("nij,pnj->pni", frame, qp)
        - transverse * qqp / (4 * scale)
        - reference * qqp
    )
    velocity = frequency * mp
    defect = velocity + gamma0_m_per_a_s * np.cross(m, get_field(m, validation_phase))
    velocity_norm_sq = float(np.mean(np.sum(velocity**2, axis=-1) @ weights))
    relative = (
        float(np.sqrt(np.mean(np.sum(defect**2, axis=-1) @ weights) / velocity_norm_sq))
        if velocity_norm_sq > 0 else np.inf
    )
    if not np.isfinite(relative) or relative > residual_rtol:
        raise OrbitConvergenceError(
            f"unprojected LLG residual {relative:.3e} exceeds {residual_rtol:.3e}; "
            "resolve with more harmonics or finer phase quadrature"
        )
    amplitude_sq = np.sum(
        (coefficients[1::2]**2 + coefficients[2::2]**2) * weights[None, :, None], axis=(1, 2)
    )
    significant = np.flatnonzero(amplitude_sq > np.max(amplitude_sq) * 1e-20) + 1
    if not len(significant) or gcd(*significant.tolist()) != 1:
        raise OrbitConvergenceError("the computed interval is not a fundamental period")

    for array in (coefficients, reference, frame):
        array.setflags(write=False)
    return ConservativeOrbit(
        frequency, action * total_weight, relative, projected_error,
        float(state[-1]), harmonics, count, validation_count, coefficients, reference, frame,
    )
