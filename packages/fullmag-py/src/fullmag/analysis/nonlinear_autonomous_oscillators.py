"""CPU reference solver for autonomous current-controlled LLGS limit cycles."""

from __future__ import annotations

from dataclasses import dataclass
from math import gcd
from typing import Callable

import numpy as np
from numpy.typing import ArrayLike, NDArray
from scipy.optimize import minimize_scalar

from fullmag.analysis.nonlinear_eigenmodes import _project, _synthesize, _trig_basis

# Match the constants used by the native FEM CPP v2 and prescribed SOT kernels.
_ELEMENTARY_CHARGE_C = 1.602176634e-19
_HBAR_J_S = 1.054571817e-34
_MU0_H_PER_M = 1.2566370614359173e-6

FloatArray = NDArray[np.float64]
EffectiveField = Callable[[FloatArray, FloatArray], FloatArray]
DirectTorque = Callable[[FloatArray, float, FloatArray, float, FloatArray], FloatArray]


class OrbitConvergenceError(RuntimeError):
    """The projected solve or an independent full-equation certificate failed."""


def _spin_vector(values: ArrayLike, name: str, count: int, *, positive=False, nonnegative=False) -> FloatArray:
    array = np.asarray(values, dtype=float)
    if array.ndim == 0:
        array = np.full(count, float(array))
    if array.shape != (count,) or not np.isfinite(array).all():
        raise ValueError(f"{name} must be a finite scalar or vector of length spin_count")
    if positive and np.any(array <= 0.0):
        raise ValueError(f"{name} must be positive")
    if nonnegative and np.any(array < 0.0):
        raise ValueError(f"{name} must be nonnegative")
    return np.array(array, dtype=float, copy=True)


@dataclass(frozen=True)
class SlonczewskiCPP:
    """Gilbert-converted Slonczewski CPP torque matching FEM formula v2.

    drive_weights is an unnormalized spatial profile in [0, 1]; it multiplies
    the signed current density at each spin without renormalizing its integral.
    """

    saturation_magnetization_a_per_m: ArrayLike
    free_layer_thickness_m: float
    spin_polarization: ArrayLike
    polarization_efficiency: float
    lambda_: float
    epsilon_prime: float = 0.0
    degree: float = 1.0
    drive_weights: ArrayLike = 1.0

    def __post_init__(self) -> None:
        ms = np.asarray(self.saturation_magnetization_a_per_m, dtype=float)
        if ms.ndim > 1 or not np.isfinite(ms).all() or np.any(ms <= 0.0):
            raise ValueError("saturation_magnetization_a_per_m must be positive and finite")
        p = np.asarray(self.spin_polarization, dtype=float)
        if p.shape != (3,) or not np.isfinite(p).all() or not np.isclose(
            np.linalg.norm(p), 1.0, rtol=0.0, atol=1e-10
        ):
            raise ValueError("spin_polarization must be a finite unit vector")
        thickness = float(self.free_layer_thickness_m)
        efficiency = float(self.polarization_efficiency)
        lam = float(self.lambda_)
        epsilon = float(self.epsilon_prime)
        degree = float(self.degree)
        if not np.isfinite(thickness) or thickness <= 0.0:
            raise ValueError("free_layer_thickness_m must be positive and finite")
        if not np.isfinite(efficiency) or efficiency <= 0.0:
            raise ValueError("polarization_efficiency must be positive and finite")
        if not np.isfinite(lam) or lam <= 0.0:
            raise ValueError("lambda_ must be positive and finite")
        if not np.isfinite(epsilon):
            raise ValueError("epsilon_prime must be finite")
        if not np.isfinite(degree) or degree <= 0.0:
            raise ValueError("degree must be positive and finite")
        drive = np.asarray(self.drive_weights, dtype=float)
        if drive.ndim > 1 or not np.isfinite(drive).all():
            raise ValueError("drive_weights must be a finite scalar or per-spin vector")
        if np.any(drive < 0.0) or np.any(drive > 1.0) or not np.any(drive > 0.0):
            raise ValueError("drive_weights must lie in [0, 1] with at least one active spin")
        object.__setattr__(
            self, "saturation_magnetization_a_per_m",
            float(ms) if ms.ndim == 0 else tuple(float(value) for value in ms),
        )
        object.__setattr__(self, "spin_polarization", tuple(float(value) for value in p))
        object.__setattr__(self, "free_layer_thickness_m", thickness)
        object.__setattr__(self, "polarization_efficiency", efficiency)
        object.__setattr__(self, "lambda_", lam)
        object.__setattr__(self, "epsilon_prime", epsilon)
        object.__setattr__(self, "degree", degree)
        object.__setattr__(
            self, "drive_weights",
            float(drive) if drive.ndim == 0 else tuple(float(value) for value in drive),
        )

    def __call__(
        self,
        magnetization: FloatArray,
        current_density_a_per_m2: float,
        alpha: FloatArray,
        gamma0_m_per_a_s: float,
        phase_rad: FloatArray,
    ) -> FloatArray:
        """Return the local damping-like and field-like terms in s^-1."""
        del phase_rad
        m = np.asarray(magnetization, dtype=float)
        if m.ndim < 2 or m.shape[-1] != 3:
            raise ValueError("magnetization must have shape (..., spin, 3)")
        count = m.shape[-2]
        alpha_values = _spin_vector(alpha, "alpha", count, positive=True)
        ms_values = _spin_vector(
            self.saturation_magnetization_a_per_m,
            "saturation_magnetization_a_per_m",
            count,
            positive=True,
        )
        drive = _spin_vector(self.drive_weights, "drive_weights", count, nonnegative=True)
        if np.any(drive > 1.0) or not np.any(drive > 0.0):
            raise ValueError("drive_weights must lie in [0, 1] with at least one active spin")
        current = float(current_density_a_per_m2)
        gamma0 = float(gamma0_m_per_a_s)
        if not np.isfinite(current) or not np.isfinite(gamma0) or gamma0 <= 0.0:
            raise ValueError("current density must be finite and gamma0 must be positive")
        lead = (1,) * (m.ndim - 2)
        alpha_b = alpha_values.reshape(lead + (count,))
        ms_b = ms_values.reshape(lead + (count,))
        drive_b = drive.reshape(lead + (count,))
        p = np.asarray(self.spin_polarization)
        m_dot_p = np.sum(m * p, axis=-1)
        lam_sq = self.lambda_**2
        g = self.degree * self.polarization_efficiency * lam_sq / (
            (lam_sq + 1.0) + (lam_sq - 1.0) * m_dot_p
        )
        prefactor = (
            current * drive_b * _HBAR_J_S * gamma0
            / (_ELEMENTARY_CHARGE_C * _MU0_H_PER_M * ms_b * self.free_layer_thickness_m)
        )
        inv_gilbert = 1.0 / (1.0 + alpha_b**2)
        damping_like = prefactor * (
            g + alpha_b * self.epsilon_prime
        ) * inv_gilbert
        field_like = prefactor * (
            self.epsilon_prime - alpha_b * g
        ) * inv_gilbert
        m_cross_p = np.cross(m, p)
        return (
            damping_like[..., None] * np.cross(m, m_cross_p)
            + field_like[..., None] * m_cross_p
        )


@dataclass(frozen=True)
class SpinHallSOT:
    """Prescribed signed spin–orbit torque with the FEM v1 Gilbert convention."""

    saturation_magnetization_a_per_m: ArrayLike
    free_layer_thickness_m: float
    spin_polarization: ArrayLike
    damping_like_efficiency: float
    field_like_efficiency: float = 0.0
    drive_weights: ArrayLike = 1.0

    def __post_init__(self) -> None:
        sigma = _unit_vectors(self.spin_polarization, "spin_polarization", (3,))
        ms = np.asarray(self.saturation_magnetization_a_per_m, dtype=float)
        weights = np.asarray(self.drive_weights, dtype=float)
        thickness = float(self.free_layer_thickness_m)
        efficiency_dl = float(self.damping_like_efficiency)
        efficiency_fl = float(self.field_like_efficiency)
        if ms.ndim > 1 or not ms.size or not np.isfinite(ms).all() or np.any(ms <= 0.0):
            raise ValueError("saturation_magnetization_a_per_m must be positive and finite")
        if not np.isfinite(thickness) or thickness <= 0.0:
            raise ValueError("free_layer_thickness_m must be positive and finite")
        if not np.isfinite([efficiency_dl, efficiency_fl]).all():
            raise ValueError("SOT efficiencies must be finite")
        if weights.ndim > 1 or not np.isfinite(weights).all():
            raise ValueError("drive_weights must be a finite scalar or per-spin vector")
        if np.any(weights < 0.0) or np.any(weights > 1.0) or not np.any(weights > 0.0):
            raise ValueError("drive_weights must lie in [0, 1] with at least one active spin")
        object.__setattr__(self, "spin_polarization", tuple(float(value) for value in sigma))
        object.__setattr__(self, "free_layer_thickness_m", thickness)
        object.__setattr__(self, "damping_like_efficiency", efficiency_dl)
        object.__setattr__(self, "field_like_efficiency", efficiency_fl)
        object.__setattr__(
            self, "saturation_magnetization_a_per_m",
            float(ms) if ms.ndim == 0 else tuple(float(value) for value in ms),
        )
        object.__setattr__(
            self, "drive_weights",
            float(weights) if weights.ndim == 0 else tuple(float(value) for value in weights),
        )

    def __call__(
        self,
        magnetization: FloatArray,
        current_density_a_per_m2: float,
        alpha: FloatArray,
        gamma0_m_per_a_s: float,
        phase_rad: FloatArray,
    ) -> FloatArray:
        """Return the Gilbert-converted signed torque in s^-1."""
        del phase_rad
        m = np.asarray(magnetization, dtype=float)
        if m.ndim < 2 or m.shape[-1] != 3 or not np.isfinite(m).all():
            raise ValueError("magnetization must have finite shape (..., spin, 3)")
        count = m.shape[-2]
        alpha_values = _spin_vector(alpha, "alpha", count, positive=True)
        ms = _spin_vector(
            self.saturation_magnetization_a_per_m,
            "saturation_magnetization_a_per_m",
            count,
            positive=True,
        )
        weights = _spin_vector(self.drive_weights, "drive_weights", count, nonnegative=True)
        gamma0 = float(gamma0_m_per_a_s)
        current = float(current_density_a_per_m2)
        if not np.isfinite(current) or not np.isfinite(gamma0) or gamma0 <= 0.0:
            raise ValueError("current density must be finite and gamma0 must be positive")

        prefactor = gamma0 * _HBAR_J_S * current * weights / (
            2.0 * _MU0_H_PER_M * _ELEMENTARY_CHARGE_C * ms * self.free_layer_thickness_m
        )
        omega_dl = prefactor * self.damping_like_efficiency
        omega_fl = prefactor * self.field_like_efficiency
        inv_gilbert = 1.0 / (1.0 + alpha_values**2)
        damping_like = (omega_dl - alpha_values * omega_fl) * inv_gilbert
        field_like = (omega_fl + alpha_values * omega_dl) * inv_gilbert
        m_cross_sigma = np.cross(m, np.asarray(self.spin_polarization))
        return (
            -damping_like[..., None] * np.cross(m, m_cross_sigma)
            + field_like[..., None] * m_cross_sigma
        )


@dataclass(frozen=True)
class AutonomousOrbit:
    """One certified autonomous periodic orbit at a signed fixed current."""

    angular_frequency_rad_s: float
    current_density_a_per_m2: float
    relative_llgs_residual: float
    projected_residual: float
    gilbert_work_power_w: float
    current_work_power_w: float
    relative_power_imbalance: float
    harmonics: int
    phase_samples: int
    validation_samples: int
    fundamental_period_verified: bool
    _coefficients: FloatArray
    _reference_m: FloatArray
    _tangent_frame: FloatArray

    @property
    def period_s(self) -> float:
        return 2.0 * np.pi / self.angular_frequency_rad_s

    def magnetization(self, phase_rad: ArrayLike) -> FloatArray:
        """Evaluate dimensionless spins at arbitrary finite orbital phases."""
        phase = np.asarray(phase_rad, dtype=float)
        if phase.ndim > 1 or not np.isfinite(phase).all():
            raise ValueError("phase_rad must be a scalar or finite one-dimensional array")
        phases = np.atleast_1d(phase)
        basis, _ = _trig_basis(phases, self.harmonics)
        q = _synthesize(basis, self._coefficients)
        m, _ = _chart_differential(q, self._reference_m, self._tangent_frame)
        return m[0] if phase.ndim == 0 else m


@dataclass(frozen=True)
class AutonomousBranch:
    """Ordered certified 2C branch beginning at two independent anchors."""

    points: tuple[AutonomousOrbit, ...]
    accepted_arclength_steps: tuple[float, ...]
    anchor_phase_shift_rad: float


@dataclass
class _Problem:
    effective_field: EffectiveField
    direct_torque: DirectTorque
    reference_m: FloatArray
    tangent_frame: FloatArray
    gamma0_m_per_a_s: float
    alpha: FloatArray
    saturation_magnetization: FloatArray
    spin_volumes: FloatArray
    spin_weights: FloatArray
    harmonics: int
    phase_samples: int
    validation_samples: int
    residual_rtol: float
    power_balance_rtol: float
    max_evaluations: int
    phase_rad: FloatArray
    basis: FloatArray
    basis_derivative: FloatArray
    validation_phase_rad: FloatArray
    validation_basis: FloatArray
    validation_basis_derivative: FloatArray


def _unit_vectors(values: ArrayLike, name: str, shape: tuple[int, ...]) -> FloatArray:
    array = np.asarray(values, dtype=float)
    if array.shape != shape or not np.isfinite(array).all():
        raise ValueError(f"{name} must have finite shape {shape}")
    if not np.allclose(np.linalg.norm(array, axis=-1), 1.0, rtol=0.0, atol=1e-10):
        raise ValueError(f"{name} must contain unit vectors")
    return np.array(array, dtype=float, copy=True)


def _make_tangent_frame(reference_m: FloatArray) -> FloatArray:
    axes = np.eye(3)[np.argmin(np.abs(reference_m), axis=1)]
    first = axes - np.sum(axes * reference_m, axis=1, keepdims=True) * reference_m
    norm = np.linalg.norm(first, axis=1, keepdims=True)
    if not np.isfinite(norm).all() or np.any(norm <= 0.0):
        raise ValueError("reference_m must define a tangent frame")
    first = first / norm
    return np.stack((first, np.cross(reference_m, first)), axis=-1)


def _chart_differential(
    q: FloatArray, reference_m: FloatArray, tangent_frame: FloatArray,
) -> tuple[FloatArray, FloatArray]:
    """Map tangent coordinates to S2 and return its exact 3-by-2 differential."""
    values = np.asarray(q, dtype=float)
    norm_sq = np.sum(values * values, axis=-1)
    margin = 1.0 - norm_sq / 4.0
    if not np.isfinite(margin).all() or np.any(margin <= 0.0):
        raise OrbitConvergenceError("Lambert S2 chart reached its antipode")
    scale = np.sqrt(margin)
    transverse = np.einsum("nij,pnj->pni", tangent_frame, values)
    magnetization = (
        scale[..., None] * transverse
        + (1.0 - norm_sq / 2.0)[..., None] * reference_m[None, :, :]
    )
    differential = (
        scale[..., None, None] * tangent_frame[None, :, :, :]
        - transverse[..., None] * values[..., None, :]
        / (4.0 * scale[..., None, None])
        - reference_m[None, :, :, None] * values[..., None, :]
    )
    return magnetization, differential


def _prepare_problem(
    effective_field: EffectiveField,
    direct_torque: DirectTorque,
    *,
    spin_count: int,
    reference_m: ArrayLike,
    gamma0_m_per_a_s: float,
    alpha: ArrayLike,
    saturation_magnetization_a_per_m: ArrayLike,
    spin_volumes_m3: ArrayLike,
    harmonics: int,
    phase_samples: int | None,
    validation_samples: int | None,
    residual_rtol: float,
    power_balance_rtol: float,
    max_evaluations: int,
) -> _Problem:
    if not callable(effective_field) or not callable(direct_torque):
        raise ValueError("effective_field and direct_torque must be callable")
    if type(harmonics) is not int or harmonics < 1:
        raise ValueError("harmonics must be a positive integer")
    gamma0 = float(gamma0_m_per_a_s)
    if not np.isfinite(gamma0) or gamma0 <= 0.0:
        raise ValueError("gamma0_m_per_a_s must be positive and finite")
    alpha_values = _spin_vector(alpha, "alpha", spin_count, positive=True)
    ms_values = _spin_vector(
        saturation_magnetization_a_per_m, "saturation_magnetization_a_per_m",
        spin_count, positive=True,
    )
    volumes = _spin_vector(spin_volumes_m3, "spin_volumes_m3", spin_count, positive=True)
    if isinstance(direct_torque, (SlonczewskiCPP, SpinHallSOT)):
        torque_ms = _spin_vector(
            direct_torque.saturation_magnetization_a_per_m,
            "direct_torque.saturation_magnetization_a_per_m",
            spin_count,
            positive=True,
        )
        if not np.array_equal(torque_ms, ms_values):
            raise ValueError(
                "built-in direct_torque saturation_magnetization_a_per_m must match "
                "the solver value after scalar expansion"
            )
    moment_weights = ms_values * volumes
    total_weight = float(np.sum(moment_weights))
    if not np.isfinite(total_weight) or total_weight <= 0.0:
        raise ValueError("spin-volume magnetization weights must sum to a positive finite value")
    weights = moment_weights / total_weight
    residual_tol, power_tol = float(residual_rtol), float(power_balance_rtol)
    if not np.isfinite(residual_tol) or not 0.0 < residual_tol < 1.0:
        raise ValueError("residual_rtol must lie in (0, 1)")
    if not np.isfinite(power_tol) or not 0.0 < power_tol < 1.0:
        raise ValueError("power_balance_rtol must lie in (0, 1)")
    if type(max_evaluations) is not int or max_evaluations < 1:
        raise ValueError("max_evaluations must be a positive integer")
    reference = _unit_vectors(reference_m, "reference_m", (spin_count, 3))
    frame = _make_tangent_frame(reference)
    count = max(8 * harmonics + 1, 64) if phase_samples is None else phase_samples
    if type(count) is not int or count < 4 * harmonics + 1:
        raise ValueError("phase_samples must be an integer of at least 4K+1")
    validation_count = 2 * count + 1 if validation_samples is None else validation_samples
    if type(validation_count) is not int or validation_count < 4 * harmonics + 1:
        raise ValueError("validation_samples must be an integer of at least 4K+1")
    phase = 2.0 * np.pi * np.arange(count) / count
    basis, basis_derivative = _trig_basis(phase, harmonics)
    validation_phase = 2.0 * np.pi * (
        np.arange(validation_count) + 0.37
    ) / validation_count
    validation_basis, validation_derivative = _trig_basis(validation_phase, harmonics)
    return _Problem(
        effective_field, direct_torque, reference, frame, gamma0, alpha_values,
        ms_values, volumes, weights, harmonics, count, validation_count,
        residual_tol, power_tol, max_evaluations, phase, basis, basis_derivative,
        validation_phase, validation_basis, validation_derivative,
    )


def _seed_coefficients(seed_m: ArrayLike, problem: _Problem) -> FloatArray:
    seed = np.asarray(seed_m, dtype=float)
    count = len(problem.reference_m)
    if seed.ndim != 3 or seed.shape[1:] != (count, 3):
        raise ValueError("seed_m must have shape (phase, spin, 3)")
    if len(seed) < 2 * problem.harmonics + 1 or not np.isfinite(seed).all():
        raise ValueError("seed_m must be finite and contain at least 2K+1 phase samples")
    if not np.allclose(np.linalg.norm(seed, axis=-1), 1.0, rtol=0.0, atol=1e-10):
        raise ValueError("seed_m must contain unit vectors")
    projection = np.sum(seed * problem.reference_m[None, :, :], axis=-1, keepdims=True)
    if np.any(projection <= -1.0 + 1e-12):
        raise ValueError("seed_m intersects the antipode of its Lambert chart")
    q_seed = np.einsum("pni,nij->pnj", seed, problem.tangent_frame)
    q_seed *= np.sqrt(2.0 / (1.0 + projection))
    phase = 2.0 * np.pi * np.arange(len(seed)) / len(seed)
    seed_basis, _ = _trig_basis(phase, problem.harmonics)
    return _project(seed_basis, q_seed)


def _evaluate_field(problem: _Problem, m: FloatArray, phase: FloatArray) -> FloatArray:
    field = np.asarray(problem.effective_field(m, phase), dtype=float)
    if field.shape != m.shape or not np.isfinite(field).all():
        raise ValueError("effective_field must return a finite (phase, spin, 3) field")
    return field


def _evaluate_direct_torque(
    problem: _Problem, m: FloatArray, current: float, phase: FloatArray,
) -> FloatArray:
    torque = np.asarray(
        problem.direct_torque(m, float(current), problem.alpha,
                              problem.gamma0_m_per_a_s, phase),
        dtype=float,
    )
    if torque.shape != m.shape or not np.isfinite(torque).all():
        raise ValueError("direct_torque must return finite Gilbert-converted dmdt vectors")
    return torque


def _gilbert_rhs_from_values(
    problem: _Problem, m: FloatArray, field: FloatArray, torque: FloatArray,
) -> FloatArray:
    """Evaluate the unprojected three-component LLGS right-hand side."""
    alpha = problem.alpha[None, :, None]
    precession = np.cross(m, field)
    return -problem.gamma0_m_per_a_s / (1.0 + alpha**2) * (
        precession + alpha * np.cross(m, precession)
    ) + torque


def _gilbert_rhs(problem: _Problem, m: FloatArray, phase: FloatArray, current: float) -> FloatArray:
    """Evaluate explicit LLG and the already Gilbert-converted current torque."""
    return _gilbert_rhs_from_values(
        problem, m, _evaluate_field(problem, m, phase),
        _evaluate_direct_torque(problem, m, current, phase),
    )


def _phase_condition(q: FloatArray, gauge: FloatArray, problem: _Problem) -> float:
    gauge_q = _synthesize(problem.basis, gauge)
    _, basis_derivative = _trig_basis(problem.phase_rad, problem.harmonics)
    gauge_qp = _synthesize(basis_derivative, gauge)
    speed_sq = float(np.mean(
        np.sum(np.sum(gauge_qp**2, axis=-1) * problem.spin_weights[None, :], axis=1)
    ))
    if not np.isfinite(speed_sq) or speed_sq <= 1e-24:
        raise ValueError("phase anchor must be a nonstationary orbit")
    value = np.mean(
        np.sum((q - gauge_q) * gauge_qp, axis=-1) @ problem.spin_weights
    )
    return float(value / np.sqrt(speed_sq))


def _harmonic_residual(
    coefficients: FloatArray,
    frequency: float,
    current: float,
    gauge_coefficients: FloatArray,
    problem: _Problem,
    frequency_scale: float,
) -> FloatArray:
    q = _synthesize(problem.basis, coefficients)
    qp = _synthesize(problem.basis_derivative, coefficients)
    m, differential = _chart_differential(q, problem.reference_m, problem.tangent_frame)
    rhs = _gilbert_rhs(problem, m, problem.phase_rad, current)
    rhs_tangent = rhs - np.sum(m * rhs, axis=-1, keepdims=True) * m
    jt_rhs = np.einsum("pnci,pnc->pni", differential, rhs_tangent)
    metric = np.einsum("pnci,pncj->pnij", differential, differential)
    q_rhs = np.linalg.solve(metric, jt_rhs[..., None])[..., 0]
    projected = _project(problem.basis, frequency * qp - q_rhs) / frequency_scale
    return np.r_[projected.ravel(), _phase_condition(q, gauge_coefficients, problem)]


class _EvaluationBudgetExhausted(OrbitConvergenceError):
    """The safeguarded dense corrector reached its residual evaluation budget."""


def _central_difference_jacobian(
    state: FloatArray,
    residual_at_state: FloatArray,
    evaluate: Callable[[FloatArray], FloatArray],
) -> FloatArray:
    """Differentiate with a finite absolute floor and shrink probes at chart edges."""
    jacobian = np.empty((len(state), len(state)))
    trial = np.array(state, dtype=float, copy=True)
    for column, value in enumerate(state):
        step = 1e-5 * max(1.0, abs(float(value)))
        derivative = None
        for _ in range(24):
            trial[column] = value + step
            try:
                plus = evaluate(trial)
            except _EvaluationBudgetExhausted:
                raise
            except OrbitConvergenceError:
                plus = None
            trial[column] = value - step
            try:
                minus = evaluate(trial)
            except _EvaluationBudgetExhausted:
                raise
            except OrbitConvergenceError:
                minus = None
            trial[column] = value
            if plus is not None and minus is not None:
                derivative = (plus - minus) / (2.0 * step)
                break
            if plus is not None:
                derivative = (plus - residual_at_state) / step
                break
            if minus is not None:
                derivative = (residual_at_state - minus) / step
                break
            step *= 0.5
        if derivative is None:
            raise OrbitConvergenceError(
                "cannot form a Jacobian column without leaving the Lambert chart"
            )
        jacobian[:, column] = derivative
    if not np.isfinite(jacobian).all():
        raise OrbitConvergenceError("safeguarded Newton Jacobian is not finite")
    return jacobian


def _safeguarded_newton(
    residual: Callable[[FloatArray], FloatArray],
    initial: ArrayLike,
    *,
    tolerance: float,
    max_evaluations: int,
) -> FloatArray:
    """Solve a square residual using central differences and chart-aware damping."""
    state = np.array(initial, dtype=float, copy=True)
    evaluations = 0

    def evaluate(trial: FloatArray) -> FloatArray:
        nonlocal evaluations
        if evaluations >= max_evaluations:
            raise _EvaluationBudgetExhausted(
                "safeguarded Newton corrector reached max_evaluations"
            )
        evaluations += 1
        value = np.asarray(residual(trial), dtype=float)
        if value.shape != state.shape or not np.isfinite(value).all():
            raise OrbitConvergenceError(
                "Newton residual must be finite and have the same size as its state"
            )
        return value

    value = evaluate(state)
    while np.max(np.abs(value)) > tolerance:
        jacobian = _central_difference_jacobian(state, value, evaluate)
        try:
            direction = np.linalg.solve(jacobian, -value)
        except np.linalg.LinAlgError:
            direction, *_ = np.linalg.lstsq(jacobian, -value, rcond=None)
        if not np.isfinite(direction).all() or not np.any(direction):
            raise OrbitConvergenceError("safeguarded Newton direction is not finite")

        merit = 0.5 * float(np.dot(value, value))
        step = 1.0
        accepted = None
        for _ in range(60):
            trial = state + step * direction
            try:
                candidate = evaluate(trial)
            except _EvaluationBudgetExhausted:
                raise
            except OrbitConvergenceError:
                step *= 0.5
                continue
            candidate_merit = 0.5 * float(np.dot(candidate, candidate))
            if candidate_merit < merit * (1.0 - 1e-4 * step):
                accepted = trial, candidate
                break
            step *= 0.5
        if accepted is None:
            raise OrbitConvergenceError(
                "safeguarded Newton line search could not reduce the residual in the Lambert chart"
            )
        state, value = accepted
    return state


def _check_fundamental_period(coefficients: FloatArray) -> bool:
    powers = np.sum(
        coefficients[1::2] ** 2 + coefficients[2::2] ** 2,
        axis=(1, 2),
    )
    maximum = float(np.max(powers)) if len(powers) else 0.0
    if not np.isfinite(maximum) or maximum <= 0.0:
        return False
    indices = np.flatnonzero(powers > maximum * 1e-20) + 1
    return bool(len(indices) and gcd(*indices.tolist()) == 1)


def _certify_orbit(
    coefficients: FloatArray,
    frequency: float,
    current: float,
    projected_error: float,
    problem: _Problem,
) -> AutonomousOrbit:
    if not np.isfinite(frequency) or frequency <= 0.0:
        raise OrbitConvergenceError("autonomous orbit frequency must be positive and finite")
    if not _check_fundamental_period(coefficients):
        raise OrbitConvergenceError("computed interval is not a fundamental period")
    q = _synthesize(problem.validation_basis, coefficients)
    qp = _synthesize(problem.validation_basis_derivative, coefficients)
    m, differential = _chart_differential(q, problem.reference_m, problem.tangent_frame)
    m_phase_derivative = np.einsum("pnci,pni->pnc", differential, qp)
    velocity = frequency * m_phase_derivative

    def weighted_rms(lengths: FloatArray) -> float:
        weights = np.sqrt(problem.spin_weights[None, :] / len(lengths))
        return float(np.hypot.reduce(weights * lengths, axis=None))

    field = _evaluate_field(problem, m, problem.validation_phase_rad)
    torque = _evaluate_direct_torque(problem, m, current, problem.validation_phase_rad)
    torque_norm = np.linalg.norm(torque, axis=-1)
    radial_torque = np.abs(np.sum(m * torque, axis=-1))
    relative_radial_torque = np.divide(
        radial_torque,
        torque_norm,
        out=np.zeros_like(radial_torque),
        where=torque_norm > 0.0,
    )
    maximum_relative_radial_torque = float(np.max(relative_radial_torque))
    tangency_rtol = max(
        128.0 * np.finfo(float).eps, min(1e-10, problem.residual_rtol),
    )
    if (
        not np.isfinite(maximum_relative_radial_torque)
        or maximum_relative_radial_torque > tangency_rtol
    ):
        raise OrbitConvergenceError(
            "direct_torque is not tangent to the unit-sphere constraint: "
            f"maximum pointwise relative radial component "
            f"{maximum_relative_radial_torque:.3e} exceeds {tangency_rtol:.3e}"
        )
    rhs = _gilbert_rhs_from_values(problem, m, field, torque)
    defect = velocity - rhs
    speed = np.hypot.reduce(velocity, axis=-1)
    rhs_norm = np.hypot.reduce(rhs, axis=-1)
    error = np.hypot.reduce(defect, axis=-1)
    rms_speed = weighted_rms(speed)
    global_scale = max(rms_speed, weighted_rms(rhs_norm))
    # Keep a nearly static spin on the scale of the orbit. A moving spin
    # must pass independently of its share of the magnetic volume.
    local_scale = np.maximum(np.maximum(speed, rhs_norm), rms_speed)
    local = np.divide(error, local_scale, out=np.zeros_like(error), where=local_scale > 0)
    if not np.isfinite(global_scale) or not np.isfinite(local).all():
        raise OrbitConvergenceError("nonfinite full off-grid LLGS residual")
    relative_residual = max(
        weighted_rms(error) / global_scale if global_scale > 0 else 0.0,
        float(np.max(local)),
    )
    if not np.isfinite(relative_residual) or relative_residual > problem.residual_rtol:
        raise OrbitConvergenceError(
            f"full off-grid LLGS residual {relative_residual:.3e} exceeds "
            f"{problem.residual_rtol:.3e}"
        )
    field_cross_sq = np.sum(np.cross(m, field) ** 2, axis=-1)
    damping = problem.gamma0_m_per_a_s * problem.alpha / (1.0 + problem.alpha**2)
    moment_volume = problem.saturation_magnetization * problem.spin_volumes
    p_g = -_MU0_H_PER_M * np.mean(np.sum(
        field_cross_sq * (moment_volume * damping)[None, :], axis=1,
    ))
    p_j = -_MU0_H_PER_M * np.mean(np.sum(
        np.sum(field * torque, axis=-1) * moment_volume[None, :], axis=1,
    ))
    power_scale = max(abs(float(p_g)), abs(float(p_j)), np.finfo(float).tiny)
    power_error = abs(float(p_g + p_j)) / power_scale
    if p_g >= 0.0 or p_j <= 0.0:
        raise OrbitConvergenceError("cycle requires negative Gilbert work and positive current work")
    if not np.isfinite(power_error) or power_error > problem.power_balance_rtol:
        raise OrbitConvergenceError(
            f"full-orbit power imbalance {power_error:.3e} exceeds "
            f"{problem.power_balance_rtol:.3e}"
        )
    stored = [
        np.array(coefficients, dtype=float, copy=True),
        np.array(problem.reference_m, dtype=float, copy=True),
        np.array(problem.tangent_frame, dtype=float, copy=True),
    ]
    for array in stored:
        array.setflags(write=False)
    return AutonomousOrbit(
        float(frequency), float(current), float(relative_residual), float(projected_error),
        float(p_g), float(p_j), float(power_error), problem.harmonics,
        problem.phase_samples, problem.validation_samples, True,
        stored[0], stored[1], stored[2],
    )


def _solve_fixed_current(
    problem: _Problem,
    seed_coefficients: FloatArray,
    current: float,
    frequency_seed: float,
) -> AutonomousOrbit:
    current, frequency_scale = float(current), float(frequency_seed)
    if not np.isfinite(current) or current == 0.0:
        raise ValueError("current_density_a_per_m2 must be finite and nonzero")
    if not np.isfinite(frequency_scale) or frequency_scale <= 0.0:
        raise ValueError("frequency_seed_rad_s must be positive and finite")
    shape = seed_coefficients.shape
    projected_tolerance = min(1e-10, 0.01 * problem.residual_rtol, 0.01 * problem.power_balance_rtol)

    def residual(state: FloatArray) -> FloatArray:
        frequency = float(state[-1] * frequency_scale)
        if not np.isfinite(frequency) or frequency <= 0.0:
            raise OrbitConvergenceError("trial angular frequency must remain positive")
        return _harmonic_residual(
            state[:-1].reshape(shape), frequency,
            current, seed_coefficients, problem, frequency_scale,
        )

    initial = np.r_[seed_coefficients.ravel(), 1.0]
    if np.max(np.abs(residual(initial))) <= projected_tolerance:
        state = initial
    else:
        state = _safeguarded_newton(
            residual, initial, tolerance=projected_tolerance,
            max_evaluations=problem.max_evaluations,
        )
    projected_error = float(np.max(np.abs(residual(state))))
    if projected_error > projected_tolerance:
        raise OrbitConvergenceError(
            f"fixed-current harmonic residual {projected_error:.3e} exceeds "
            f"{projected_tolerance:.3e}"
        )
    return _certify_orbit(
        state[:-1].reshape(shape), float(state[-1] * frequency_scale),
        current, projected_error, problem,
    )


def solve_autonomous_current_orbit(
    effective_field: EffectiveField,
    direct_torque: DirectTorque,
    *,
    seed_m: ArrayLike,
    reference_m: ArrayLike,
    gamma0_m_per_a_s: float,
    alpha: ArrayLike,
    current_density_a_per_m2: float,
    frequency_seed_rad_s: float,
    saturation_magnetization_a_per_m: ArrayLike,
    spin_volumes_m3: ArrayLike,
    harmonics: int = 8,
    phase_samples: int | None = None,
    validation_samples: int | None = None,
    residual_rtol: float = 1e-8,
    power_balance_rtol: float = 1e-6,
    max_evaluations: int = 2000,
) -> AutonomousOrbit:
    """Solve one autonomous full-LLGS orbit at signed fixed current density."""
    seed = np.asarray(seed_m, dtype=float)
    if seed.ndim != 3 or seed.shape[1] == 0 or seed.shape[2] != 3:
        raise ValueError("seed_m must have shape (phase, spin, 3)")
    problem = _prepare_problem(
        effective_field, direct_torque, spin_count=seed.shape[1],
        reference_m=reference_m, gamma0_m_per_a_s=gamma0_m_per_a_s,
        alpha=alpha, saturation_magnetization_a_per_m=saturation_magnetization_a_per_m,
        spin_volumes_m3=spin_volumes_m3, harmonics=harmonics,
        phase_samples=phase_samples, validation_samples=validation_samples,
        residual_rtol=residual_rtol, power_balance_rtol=power_balance_rtol,
        max_evaluations=max_evaluations,
    )
    return _solve_fixed_current(
        problem, _seed_coefficients(seed, problem),
        current_density_a_per_m2, frequency_seed_rad_s,
    )


def _shift_fourier(coefficients: FloatArray, phase_shift: float) -> FloatArray:
    shifted = np.array(coefficients, copy=True)
    for h in range(1, (len(coefficients) - 1) // 2 + 1):
        ci, si = 2 * h - 1, 2 * h
        c, s = np.cos(h * phase_shift), np.sin(h * phase_shift)
        a, b = coefficients[ci].copy(), coefficients[si].copy()
        shifted[ci] = a * c + b * s
        shifted[si] = -a * s + b * c
    return shifted


def _align_anchor_phases(
    first: FloatArray, second: FloatArray, weights: FloatArray,
) -> tuple[float, FloatArray]:
    count = 128
    candidates = 2.0 * np.pi * np.arange(count) / count - np.pi

    def objective(delta: float) -> float:
        difference = first - _shift_fourier(second, delta)
        by_spin = np.sum(difference**2, axis=(0, 2))
        return float(np.dot(by_spin, weights) / len(first))

    scores = np.array([objective(delta) for delta in candidates])
    best = int(np.argmin(scores))
    step = 2.0 * np.pi / count
    result = minimize_scalar(
        objective,
        bounds=(candidates[best] - step, candidates[best] + step),
        method="bounded",
        options={"xatol": 1e-13},
    )
    delta = float((result.x + np.pi) % (2.0 * np.pi) - np.pi)
    return delta, _shift_fourier(second, delta)


def _state_inner(
    a: FloatArray, b: FloatArray, coefficient_shape: tuple[int, int, int],
    spin_weights: FloatArray,
) -> float:
    size = int(np.prod(coefficient_shape))
    aq, bq = a[:size].reshape(coefficient_shape), b[:size].reshape(coefficient_shape)
    q_inner = np.einsum("mni,mni,n->", aq, bq, spin_weights) / coefficient_shape[0]
    return float(q_inner + np.dot(a[size:], b[size:]))


def _normalize_tangent(
    tangent: FloatArray, coefficient_shape: tuple[int, int, int], weights: FloatArray,
) -> FloatArray:
    norm_sq = _state_inner(tangent, tangent, coefficient_shape, weights)
    if not np.isfinite(norm_sq) or norm_sq <= 0.0:
        raise OrbitConvergenceError("PALC anchors do not define a finite branch tangent")
    return tangent / np.sqrt(norm_sq)


def _branch_state(orbit: AutonomousOrbit, frequency_scale: float, current_scale: float) -> FloatArray:
    return np.r_[
        orbit._coefficients.ravel(),
        orbit.angular_frequency_rad_s / frequency_scale,
        orbit.current_density_a_per_m2 / current_scale,
    ]


def continue_autonomous_current_branch(
    effective_field: EffectiveField,
    direct_torque: DirectTorque,
    *,
    seed_m: ArrayLike,
    second_seed_m: ArrayLike,
    reference_m: ArrayLike,
    gamma0_m_per_a_s: float,
    alpha: ArrayLike,
    current_density_a_per_m2: float,
    second_current_density_a_per_m2: float,
    frequency_seed_rad_s: float,
    second_frequency_seed_rad_s: float,
    saturation_magnetization_a_per_m: ArrayLike,
    spin_volumes_m3: ArrayLike,
    harmonics: int = 8,
    phase_samples: int | None = None,
    validation_samples: int | None = None,
    residual_rtol: float = 1e-8,
    power_balance_rtol: float = 1e-6,
    max_evaluations: int = 2000,
    continuation_steps: int = 4,
    arclength_step: float = 0.1,
    current_scale_a_per_m2: float | None = None,
) -> AutonomousBranch:
    """Solve two independent fixed-current anchors and continue through current folds."""
    first_seed, second_seed = np.asarray(seed_m, dtype=float), np.asarray(second_seed_m, dtype=float)
    if (
        first_seed.ndim != 3 or first_seed.shape[1] == 0 or first_seed.shape[2] != 3
        or second_seed.ndim != 3 or second_seed.shape[1:] != first_seed.shape[1:]
    ):
        raise ValueError("both seeds must have shape (phase, same_spin_count, 3)")
    if type(continuation_steps) is not int or continuation_steps < 0:
        raise ValueError("continuation_steps must be a nonnegative integer")
    requested_step = float(arclength_step)
    if not np.isfinite(requested_step) or requested_step <= 0.0:
        raise ValueError("arclength_step must be positive and finite")
    current0, current1 = float(current_density_a_per_m2), float(second_current_density_a_per_m2)
    frequency0, frequency1 = float(frequency_seed_rad_s), float(second_frequency_seed_rad_s)
    if (
        not np.isfinite(current0) or not np.isfinite(current1)
        or current0 == 0.0 or current1 == 0.0 or current0 == current1
    ):
        raise ValueError("current anchors must be distinct finite nonzero signed values")
    if (
        not np.isfinite(frequency0) or not np.isfinite(frequency1)
        or frequency0 <= 0.0 or frequency1 <= 0.0
    ):
        raise ValueError("both anchor frequency seeds must be positive and finite")

    problem = _prepare_problem(
        effective_field, direct_torque, spin_count=first_seed.shape[1],
        reference_m=reference_m, gamma0_m_per_a_s=gamma0_m_per_a_s,
        alpha=alpha, saturation_magnetization_a_per_m=saturation_magnetization_a_per_m,
        spin_volumes_m3=spin_volumes_m3, harmonics=harmonics,
        phase_samples=phase_samples, validation_samples=validation_samples,
        residual_rtol=residual_rtol, power_balance_rtol=power_balance_rtol,
        max_evaluations=max_evaluations,
    )
    coeff0, coeff1 = _seed_coefficients(first_seed, problem), _seed_coefficients(second_seed, problem)
    anchor0 = _solve_fixed_current(problem, coeff0, current0, frequency0)
    anchor1 = _solve_fixed_current(problem, coeff1, current1, frequency1)
    phase_shift, aligned_coeff1 = _align_anchor_phases(
        anchor0._coefficients, anchor1._coefficients, problem.spin_weights,
    )
    anchor1 = _certify_orbit(
        aligned_coeff1, anchor1.angular_frequency_rad_s,
        anchor1.current_density_a_per_m2, anchor1.projected_residual, problem,
    )

    omega_scale = max(anchor0.angular_frequency_rad_s, anchor1.angular_frequency_rad_s)
    current_scale = (
        max(abs(current0), abs(current1))
        if current_scale_a_per_m2 is None else float(current_scale_a_per_m2)
    )
    if not np.isfinite(current_scale) or current_scale <= 0.0:
        raise ValueError("current_scale_a_per_m2 must be positive and finite")
    shape = anchor0._coefficients.shape
    coefficient_count = int(np.prod(shape))
    x0 = _branch_state(anchor0, omega_scale, current_scale)
    x1 = _branch_state(anchor1, omega_scale, current_scale)
    tangent = _normalize_tangent(x1 - x0, shape, problem.spin_weights)
    points, accepted_steps = [anchor0, anchor1], []
    tolerance = min(1e-10, 0.01 * problem.residual_rtol, 0.01 * problem.power_balance_rtol)

    for _ in range(continuation_steps):
        step, accepted, accepted_state = requested_step, None, None
        while step >= requested_step / 128.0:
            predictor = x1 + step * tangent

            def residual(state: FloatArray) -> FloatArray:
                coefficients = state[:coefficient_count].reshape(shape)
                frequency = float(state[coefficient_count] * omega_scale)
                current = float(state[coefficient_count + 1] * current_scale)
                if not np.isfinite(frequency) or frequency <= 0.0:
                    raise OrbitConvergenceError("trial angular frequency must remain positive")
                if not np.isfinite(current) or current == 0.0:
                    raise OrbitConvergenceError("trial signed current must remain nonzero")
                hb = _harmonic_residual(
                    coefficients, frequency, current, points[-1]._coefficients,
                    problem, omega_scale,
                )
                plane = _state_inner(
                    state - predictor, tangent, shape, problem.spin_weights,
                ) / step
                return np.r_[hb, plane]

            try:
                state = _safeguarded_newton(
                    residual, predictor, tolerance=tolerance,
                    max_evaluations=problem.max_evaluations,
                )
                full_residual = residual(state)
                if np.max(np.abs(full_residual)) > tolerance:
                    raise OrbitConvergenceError("PALC corrector projected residual exceeded tolerance")
                coeff = state[:coefficient_count].reshape(shape)
                frequency = float(state[coefficient_count] * omega_scale)
                current = float(state[coefficient_count + 1] * current_scale)
                accepted = _certify_orbit(
                    coeff, frequency, current,
                    float(np.max(np.abs(full_residual[:-1]))), problem,
                )
                accepted_state = state
                break
            except (OrbitConvergenceError, np.linalg.LinAlgError):
                step *= 0.5
        if accepted is None or accepted_state is None:
            raise OrbitConvergenceError("PALC corrector failed at the minimum arclength step")
        next_state = np.array(accepted_state, dtype=float, copy=True)
        next_tangent = next_state - x1
        if _state_inner(next_tangent, tangent, shape, problem.spin_weights) < 0.0:
            next_tangent = -next_tangent
        tangent = _normalize_tangent(next_tangent, shape, problem.spin_weights)
        points.append(accepted)
        accepted_steps.append(step)
        x0, x1 = x1, next_state

    return AutonomousBranch(tuple(points), tuple(accepted_steps), phase_shift)
