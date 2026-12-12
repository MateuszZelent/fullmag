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
    reduced_tangent_dimension: int | None = None
    seed_action_projection_delta_j_s: float = 0.0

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


def _motion_defects(
    velocity: FloatArray, rhs: FloatArray, spin_weights: FloatArray,
) -> tuple[float, float, float, float]:
    """Return weighted RMS speed, force and defect, and peak local relative defect."""
    # Dividing the square roots separately keeps small positive weights
    # representable for large validation grids.
    scales = np.sqrt(spin_weights)[None, :] / np.sqrt(len(velocity))

    def weighted_rms(lengths: FloatArray) -> float:
        return float(np.hypot.reduce(scales * lengths, axis=None))

    speed = np.hypot.reduce(velocity, axis=-1)
    rate = np.hypot.reduce(rhs, axis=-1)
    error = np.hypot.reduce(velocity - rhs, axis=-1)
    rms_speed = weighted_rms(speed)
    # A stationary site uses the orbit scale. A moving spin must pass
    # independently of its share of the magnetic volume.
    local_scale = np.maximum(np.maximum(speed, rate), rms_speed)
    local = np.divide(error, local_scale, out=np.zeros_like(error), where=local_scale > 0)
    return rms_speed, weighted_rms(rate), weighted_rms(error), float(np.max(local))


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


def _modal_trial_and_test(
    tangent_modes: ArrayLike, reference: FloatArray, frame: FloatArray, weights: FloatArray,
) -> tuple[FloatArray, FloatArray]:
    vectors = np.asarray(tangent_modes)
    if np.iscomplexobj(vectors):
        raise ValueError("tangent_modes must supply real vectors; split complex modes into quadratures")
    modes = np.asarray(vectors, dtype=float)
    if modes.ndim != 3 or modes.shape[1:] != reference.shape or not np.isfinite(modes).all():
        raise ValueError("tangent_modes must have finite shape (mode, spin, 3)")
    dimension = len(modes)
    if dimension < 2 or dimension > 2 * len(reference) or dimension % 2:
        raise ValueError("tangent_modes must have an even dimension between 2 and 2 times the spin count")
    radial = np.einsum("mni,ni->mn", modes, reference)
    if np.any(np.abs(radial) > 1e-10 * np.linalg.norm(modes, axis=-1)):
        raise ValueError("tangent_modes must be tangent to the chart poles at each spin")

    sqrt_weights = np.repeat(np.sqrt(weights), 2)
    if np.any(sqrt_weights == 0):
        raise ValueError("tangent_modes require representable positive normalized spin weights")
    chart_modes = np.einsum("mni,nij->mnj", modes, frame).reshape(dimension, -1)
    weighted = chart_modes * sqrt_weights
    norms = np.linalg.norm(weighted, axis=1)
    if not np.all(np.isfinite(norms) & (norms > 0)):
        raise ValueError("tangent_modes require a positive finite norm for every vector")
    basis, singular_values, _ = np.linalg.svd((weighted / norms[:, None]).T, full_matrices=False)
    if singular_values[-1] <= 1e-10 * singular_values[0]:
        raise ValueError("tangent_modes must be linearly independent")
    # Apply the canonical J to the weighted orthonormal columns and verify
    # that the restricted symplectic form is nonsingular.
    pairs = basis.reshape(-1, 2, dimension)
    j_basis = np.stack((pairs[:, 1, :], -pairs[:, 0, :]), axis=1).reshape(basis.shape)
    symplectic_values = np.linalg.svd(basis.T @ j_basis, compute_uv=False)
    if symplectic_values[-1] <= 1e-10:
        raise ValueError("tangent_modes must span a nondegenerate symplectic subspace")
    return basis / sqrt_weights[:, None], basis * sqrt_weights[:, None]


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
    tangent_modes: ArrayLike | None = None,
) -> ConservativeOrbit:
    """Find a finite-amplitude periodic orbit without an equilibrium eigensolve.

    This CPU reference uses a dense corrector for small problems. The seed has
    shape (phase, spin, 3) on a uniform grid starting at zero. The chart poles
    have shape (spin, 3). The callback maps dimensionless magnetization to
    conservative effective field in A/m. It may couple spins or use the uniform
    phase grid for spatial phase translations of a travelling wave. A periodic
    drive is outside this contract.

    The positive spin weights in J s are scalar or per-spin. The default action
    target is computed from the Fourier-projected seed before any spatial modal
    projection; the result reports the signed action change caused by that
    projection. The returned frequency is angular. Failure to pass the full-LLG
    residual check raises OrbitConvergenceError. The returned error bounds both
    the action-weighted RMS and the local defect at every spin and validation phase.

    If tangent_modes is supplied, its real vectors have shape (mode, spin, 3)
    and are tangent to reference_m. The corrector uses this spatial subspace.
    Field evaluation and the acceptance residual use all original spins.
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
    seed_basis, _ = _trig_basis(2 * np.pi * np.arange(len(seed)) / len(seed), harmonics)
    full_coefficients_seed = _project(seed_basis, q_seed)
    trial, test = (
        (None, None) if tangent_modes is None else _modal_trial_and_test(
            tangent_modes, reference, frame, weights,
        )
    )

    def encode(full: FloatArray) -> FloatArray:
        if test is None:
            return full
        return full.reshape(len(full), -1) @ test

    def decode(coefficients: FloatArray) -> FloatArray:
        if trial is None:
            return coefficients
        return (coefficients @ trial.T).reshape(len(coefficients), len(reference), 2)

    coefficients_seed = encode(full_coefficients_seed)
    full_seed = decode(coefficients_seed)
    # A modal coefficient can move a low-weight spin by more than one.
    peak = None if trial is None else np.max(
        np.linalg.norm(trial.reshape(len(reference), 2, -1), axis=1), axis=0
    )
    count = max(8 * harmonics + 1, 64) if phase_samples is None else phase_samples
    if type(count) is not int or count < 4 * harmonics + 1:
        raise ValueError("phase_samples must be an integer of at least 4K+1")
    phase = 2 * np.pi * np.arange(count) / count
    basis, derivative = _trig_basis(phase, harmonics)
    qs, qps = _synthesize(basis, full_seed), _synthesize(derivative, full_seed)
    if trial is None:
        full_qs, full_qps = qs, qps
    else:
        full_qs = _synthesize(basis, full_coefficients_seed)
        full_qps = _synthesize(derivative, full_coefficients_seed)
    seed_action = _action_density(full_qs, full_qps, weights)
    modal_seed_action = _action_density(qs, qps, weights)
    seed_action_projection_delta_j_s = (seed_action - modal_seed_action) * total_weight
    target = seed_action if action_j_s is None else action_j_s / total_weight
    if not np.isfinite(target) or target <= 0:
        raise ValueError("a finite positive action is required")
    phase_speed = np.sqrt(np.mean(np.sum(qps**2, axis=-1) @ weights))
    if phase_speed <= 1e-12:
        if trial is not None:
            raise OrbitConvergenceError(
                "modal ROM removed all seed motion and cannot initialize target action "
                f"{target * total_weight:.6g} J s (full projected seed action "
                f"{seed_action * total_weight:.6g} J s, projection delta "
                f"{seed_action_projection_delta_j_s:.6g} J s)"
            )
        raise ValueError("the seed must contain a nonstationary periodic orbit")
    orbit_scale = min(phase_speed, 1.0)

    def get_field(m: FloatArray, phases: FloatArray) -> FloatArray:
        field = np.asarray(effective_field(m, phases), dtype=float)
        if field.shape != m.shape or not np.isfinite(field).all():
            raise ValueError("effective_field must return a finite field with the shape of magnetization")
        return field

    def residual(state: FloatArray) -> FloatArray:
        coeff = decode(state[:-2].reshape(coefficients_seed.shape))
        q, qp = _synthesize(basis, coeff), _synthesize(derivative, coeff)
        try:
            m, scale, transverse = _lambert(q, reference, frame)
        except OrbitConvergenceError as exc:
            if trial is None:
                raise
            raise OrbitConvergenceError(
                "modal ROM left the Lambert chart while enforcing target action "
                f"{target * total_weight:.6g} J s; enrich tangent_modes or request "
                "a smaller explicit action_j_s"
            ) from exc
        field = get_field(m, phase) * (gamma0_m_per_a_s / frequency_seed_rad_s)
        field_q = scale * np.einsum("pni,nij->pnj", field, frame) - q * (
            np.sum(field * reference, axis=-1, keepdims=True)
            + np.sum(field * transverse, axis=-1, keepdims=True) / (4 * scale)
        )
        action_gradient = np.stack((qp[..., 1], -qp[..., 0]), axis=-1)
        canonical = -field_q - state[-2] * action_gradient + state[-1] * qp
        phase_condition = np.mean(np.sum((q - qs) * qps, axis=-1) @ weights) / phase_speed
        return np.r_[
            encode(_project(basis, canonical)).ravel() / orbit_scale,
            phase_condition / orbit_scale,
            (_action_density(q, qp, weights) - target) / target,
        ]

    def jacobian(state: FloatArray) -> FloatArray:
        # Fourier coefficients forbidden by a symmetry can sit at roundoff.
        # An absolute step floor keeps the corresponding columns resolvable.
        jac = np.empty((len(state), len(state)))
        probe = state.copy()
        coeff = decode(state[:-2].reshape(coefficients_seed.shape))
        q = _synthesize(basis, coeff)
        # A basis column has peak <= sqrt(2). Keep both finite-difference
        # probes strictly in the chart, even for near-antipodal orbits.
        chart_step = (2 - np.max(np.linalg.norm(q, axis=-1))) / (2 * np.sqrt(2))
        for i, value in enumerate(state[:-2]):
            limit = chart_step if peak is None else chart_step / peak[i % len(peak)]
            step = min(1e-5 * max(1.0, abs(value)), limit)
            if step <= 0 or value + step == value or value - step == value:
                raise OrbitConvergenceError("Lambert chart has no resolvable Jacobian step")
            probe[i] = value + step
            plus = residual(probe)
            probe[i] = value - step
            jac[:, i] = (plus - residual(probe)) / (2 * step)
            probe[i] = value
        qp = _synthesize(derivative, coeff)
        jac[:-2, -2] = frequency_column(qp).ravel()
        jac[:-2, -1] = encode(_project(basis, qp)).ravel() / orbit_scale
        jac[-2:, -2:] = 0
        return jac

    def frequency_column(qp: FloatArray) -> FloatArray:
        return encode(_project(basis, np.stack((-qp[..., 1], qp[..., 0]), axis=-1))) / orbit_scale

    initial = np.r_[coefficients_seed.ravel(), 1.0, 0.0]
    projected_tolerance = min(1e-10, 0.01 * residual_rtol)
    initial_error = residual(initial)
    # At fixed coefficients the frequency column is exact. A weighted
    # least-squares step avoids a dense solve for a pure period mismatch.
    column = frequency_column(qps)
    weighted_column = column if test is not None else column * weights[None, :, None]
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
    if not np.isfinite(projected_error) or projected_error > projected_tolerance:
        modal_context = (
            f"modal ROM did not certify target action {target * total_weight:.6g} J s "
            f"(full projected seed action {seed_action * total_weight:.6g} J s, "
            f"action after modal projection {modal_seed_action * total_weight:.6g} J s, "
            f"projection delta {seed_action_projection_delta_j_s:.6g} J s); "
            "enrich tangent_modes if the target action surface is outside this trial space; "
            if trial is not None else ""
        )
        raise OrbitConvergenceError(
            f"{modal_context}projected harmonic balance residual {projected_error:.3e} "
            f"exceeded tolerance {projected_tolerance:.3e}"
        )
    if state[-2] <= 0:
        raise OrbitConvergenceError("corrected frequency was nonpositive")

    coefficients = decode(state[:-2].reshape(coefficients_seed.shape))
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
    rhs = -gamma0_m_per_a_s * np.cross(m, get_field(m, validation_phase))
    speed, rate, error, peak = _motion_defects(velocity, rhs, weights)
    if not np.isfinite((speed, rate, error, peak)).all() or speed == 0.0:
        raise OrbitConvergenceError("nonfinite or stationary unprojected LLG residual")
    relative = max(error / speed, peak)
    if not np.isfinite(relative) or relative > residual_rtol:
        raise OrbitConvergenceError(
            f"unprojected LLG residual {relative:.3e} exceeds {residual_rtol:.3e}; "
            "resolve with a larger trial space, more harmonics or finer phase quadrature"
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
        reduced_tangent_dimension=trial.shape[1] if trial is not None else None,
        seed_action_projection_delta_j_s=seed_action_projection_delta_j_s,
    )
