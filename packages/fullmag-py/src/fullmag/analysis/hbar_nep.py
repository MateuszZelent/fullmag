"""Exact isotropic SH HBAR layer and a small contour NEP reference solver.

This module is a CPU reference implementation. It does not participate in the
Fullmag StudyIR planner or native FEM runtime.
"""
from __future__ import annotations

from dataclasses import dataclass
from math import isfinite, pi
from typing import Callable, Literal

import numpy as np


MatrixFunction = Callable[[complex], np.ndarray]
BottomBoundary = Literal["free", "clamped"]


def _finite_complex(value: complex, label: str) -> complex:
    result = complex(value)
    if not isfinite(result.real) or not isfinite(result.imag):
        raise ValueError(f"{label} must be finite")
    return result


def _cos_sqrt(argument: complex) -> complex:
    """Evaluate cos(sqrt(argument)), an entire function of argument."""
    value = complex(argument)
    if abs(value) < 1.0e-8:
        return 1.0 - value / 2.0 + value * value / 24.0 - value**3 / 720.0
    return complex(np.cos(np.sqrt(value)))


def _sinc_sqrt(argument: complex) -> complex:
    """Evaluate sin(sqrt(argument))/sqrt(argument), including at zero."""
    value = complex(argument)
    if abs(value) < 1.0e-8:
        return 1.0 - value / 6.0 + value * value / 120.0 - value**3 / 5040.0
    root = np.sqrt(value)
    return complex(np.sin(root) / root)


@dataclass(frozen=True, slots=True)
class HBARSHLayer:
    """Homogeneous isotropic SH layer terminated by a free or fixed backing.

    Parameters use SI units. The phase convention is exp(+i omega t), so a
    passive Kelvin-Voigt material has positive imaginary shear modulus for a
    positive real frequency. ``surface_mass_kg_m2`` is a nonnegative areal
    mass attached at the interface.
    """

    density_kg_m3: float
    shear_speed_m_s: float
    thickness_m: float
    kelvin_voigt_time_s: float = 0.0
    parallel_wave_number_rad_m: float = 0.0
    surface_mass_kg_m2: float = 0.0
    bottom_boundary: BottomBoundary = "free"

    def __post_init__(self) -> None:
        positive = {
            "density_kg_m3": self.density_kg_m3,
            "shear_speed_m_s": self.shear_speed_m_s,
            "thickness_m": self.thickness_m,
        }
        for name, value in positive.items():
            if not isfinite(float(value)) or float(value) <= 0.0:
                raise ValueError(f"{name} must be finite and positive")
        nonnegative = {
            "kelvin_voigt_time_s": self.kelvin_voigt_time_s,
            "surface_mass_kg_m2": self.surface_mass_kg_m2,
        }
        for name, value in nonnegative.items():
            if not isfinite(float(value)) or float(value) < 0.0:
                raise ValueError(f"{name} must be finite and nonnegative")
        if not isfinite(float(self.parallel_wave_number_rad_m)):
            raise ValueError("parallel_wave_number_rad_m must be finite")
        if self.bottom_boundary not in ("free", "clamped"):
            raise ValueError("bottom_boundary must be 'free' or 'clamped'")

    def shear_modulus_pa(self, omega_rad_s: complex) -> complex:
        """Return C*(omega)=rho*c_s**2*(1+i*omega*tau_KV)."""
        omega = _finite_complex(omega_rad_s, "omega_rad_s")
        modulus = self.density_kg_m3 * self.shear_speed_m_s**2 * (
            1.0 + 1j * omega * self.kelvin_voigt_time_s
        )
        if not isfinite(modulus.real) or not isfinite(modulus.imag) or abs(modulus) == 0.0:
            raise ValueError("Kelvin-Voigt shear modulus is singular at this frequency")
        return complex(modulus)

    def wave_number_squared_per_m2(self, omega_rad_s: complex) -> complex:
        """Return q**2=rho*omega**2/C*(omega)-k_parallel**2."""
        omega = _finite_complex(omega_rad_s, "omega_rad_s")
        modulus = self.shear_modulus_pa(omega)
        q_squared = (
            self.density_kg_m3 * omega * omega / modulus
            - self.parallel_wave_number_rad_m**2
        )
        if not isfinite(q_squared.real) or not isfinite(q_squared.imag):
            raise ValueError("SH wave number is not finite at this frequency")
        return complex(q_squared)

    def transfer_coefficients(self, omega_rad_s: complex) -> tuple[complex, complex]:
        """Return interface displacement and traction coefficients.

        For a free backing these are exactly ``(cos(qL), -C*q*sin(qL))`` for
        unit displacement amplitude at the free face. The clamped form is
        divided in both entries by qL; this removes a common removable zero and
        keeps the transfer function analytic in q**2 at normal incidence.
        """
        omega = _finite_complex(omega_rad_s, "omega_rad_s")
        modulus = self.shear_modulus_pa(omega)
        q2 = self.wave_number_squared_per_m2(omega)
        q2_l2 = q2 * self.thickness_m**2
        cosine = _cos_sqrt(q2_l2)
        sinc = _sinc_sqrt(q2_l2)
        if self.bottom_boundary == "free":
            displacement = cosine
            traction = -modulus * q2 * self.thickness_m * sinc
        else:
            displacement = sinc
            traction = (modulus / self.thickness_m) * cosine
        if not all(isfinite(value.real) and isfinite(value.imag) for value in (displacement, traction)):
            raise ValueError("SH transfer coefficients overflowed")
        return displacement, traction

    def dynamic_stiffness_pa_per_m(self, omega_rad_s: complex) -> complex:
        """Return the exact transfer-form interface stiffness including sheet mass.

        The returned value is traction minus omega**2 times areal mass times
        interface displacement, all divided by the transfer amplitude. This
        form stays finite at poles of the impedance ratio.
        """
        omega = _finite_complex(omega_rad_s, "omega_rad_s")
        displacement, traction = self.transfer_coefficients(omega)
        return complex(traction - self.surface_mass_kg_m2 * omega * omega * displacement)

    def impedance_pa_per_m(self, omega_rad_s: complex, *, pole_tolerance: float = 1.0e-12) -> complex:
        """Return the DtN impedance ratio, rejecting a numerically exact pole.

        Use ``dynamic_stiffness_pa_per_m`` in a nonlinear eigenproblem so the
        transfer expression does not divide by a near-zero displacement.
        """
        if not isfinite(pole_tolerance) or pole_tolerance <= 0.0:
            raise ValueError("pole_tolerance must be finite and positive")
        displacement, _ = self.transfer_coefficients(omega_rad_s)
        if abs(displacement) <= pole_tolerance:
            raise ZeroDivisionError("HBAR DtN impedance has a pole; use transfer-form stiffness")
        return self.dynamic_stiffness_pa_per_m(omega_rad_s) / displacement

    def unloaded_acoustic_frequency_rad_s(self, mode_index: int) -> float:
        """Lossless layer frequency for the selected free/free or free/fixed mode."""
        if not isinstance(mode_index, int) or isinstance(mode_index, bool):
            raise TypeError("mode_index must be an integer")
        if self.bottom_boundary == "free":
            if mode_index < 1:
                raise ValueError("free-backed acoustic mode_index must be at least 1")
            qz = mode_index * pi / self.thickness_m
        else:
            if mode_index < 0:
                raise ValueError("clamped-backed acoustic mode_index must be nonnegative")
            qz = (mode_index + 0.5) * pi / self.thickness_m
        q_total = float(np.hypot(qz, self.parallel_wave_number_rad_m))
        return self.shear_speed_m_s * q_total


@dataclass(frozen=True, slots=True)
class HBARHybridOscillatorPencil:
    """Two-coordinate reference pencil coupled to one exact HBAR layer.

    The acoustic diagonal is the exact layer transfer stiffness, scaled so its
    derivative matches ``-2*omega_a`` at the selected unloaded acoustic mode.
    ``coupling_rad2_s2`` is consequently a normalized squared-frequency
    coupling, in s**-2. This reduced coupling reference currently requires a
    free-backed layer; it is not FEM assembly.
    """

    layer: HBARSHLayer
    magnetic_frequency_rad_s: float
    acoustic_mode_index: int
    coupling_rad2_s2: float
    magnetic_decay_rate_s: float = 0.0

    def __post_init__(self) -> None:
        if not isfinite(float(self.magnetic_frequency_rad_s)) or self.magnetic_frequency_rad_s <= 0.0:
            raise ValueError("magnetic_frequency_rad_s must be finite and positive")
        if not isfinite(float(self.coupling_rad2_s2)):
            raise ValueError("coupling_rad2_s2 must be finite")
        if not isfinite(float(self.magnetic_decay_rate_s)) or self.magnetic_decay_rate_s < 0.0:
            raise ValueError("magnetic_decay_rate_s must be finite and nonnegative")
        if self.layer.bottom_boundary != "free":
            raise ValueError("the hybrid oscillator reference requires bottom_boundary='free'")
        self.layer.unloaded_acoustic_frequency_rad_s(self.acoustic_mode_index)

    @property
    def acoustic_frequency_rad_s(self) -> float:
        return self.layer.unloaded_acoustic_frequency_rad_s(self.acoustic_mode_index)

    def _acoustic_normalization(self) -> float:
        rho_l = self.layer.density_kg_m3 * self.layer.thickness_m
        reference_mass = rho_l + self.layer.surface_mass_kg_m2
        modal_slope_mass = rho_l + 2.0 * self.layer.surface_mass_kg_m2
        index = self.acoustic_mode_index
        return 2.0 * ((-1.0) ** index) * reference_mass / modal_slope_mass

    def matrix(self, omega_rad_s: complex) -> np.ndarray:
        """Evaluate the pencil in the selected acoustic branch for nonzero coupling."""
        omega = _finite_complex(omega_rad_s, "omega_rad_s")
        if self.coupling_rad2_s2 != 0.0:
            # The transfer slope alternates sign between overtones. The fixed
            # coupling normalization is local to the two adjacent lossless DtN poles.
            n = self.acoustic_mode_index
            k = self.layer.parallel_wave_number_rad_m
            spacing = pi / self.layer.thickness_m
            lower = self.layer.shear_speed_m_s * np.hypot(k, (n - 0.5) * spacing)
            upper = self.layer.shear_speed_m_s * np.hypot(k, (n + 0.5) * spacing)
            if not lower < abs(omega.real) < upper:
                raise ValueError("coupled HBAR frequency lies outside the selected acoustic branch")
        magnetic = (
            self.magnetic_frequency_rad_s**2
            - omega * omega
            + 2j * self.magnetic_decay_rate_s * omega
        )
        reference_mass = (
            self.layer.density_kg_m3 * self.layer.thickness_m
            + self.layer.surface_mass_kg_m2
        )
        acoustic = (
            self._acoustic_normalization()
            * self.layer.dynamic_stiffness_pa_per_m(omega)
            / reference_mass
        )
        return np.asarray(
            [[magnetic, self.coupling_rad2_s2], [self.coupling_rad2_s2, acoustic]],
            dtype=np.complex128,
        )


@dataclass(frozen=True, slots=True)
class ComplexRectangle:
    """Axis-aligned closed contour used by the Beyn reference solver."""

    real_min: float
    real_max: float
    imag_min: float
    imag_max: float

    def __post_init__(self) -> None:
        values = (self.real_min, self.real_max, self.imag_min, self.imag_max)
        if not all(isfinite(float(value)) for value in values):
            raise ValueError("contour bounds must be finite")
        if self.real_min >= self.real_max or self.imag_min >= self.imag_max:
            raise ValueError("contour bounds must have positive width and height")

    @property
    def real_span(self) -> float:
        return self.real_max - self.real_min

    @property
    def imag_span(self) -> float:
        return self.imag_max - self.imag_min

    def contains(self, value: complex, *, padding: float = 0.0) -> bool:
        z = complex(value)
        return (
            self.real_min - padding <= z.real <= self.real_max + padding
            and self.imag_min - padding <= z.imag <= self.imag_max + padding
        )

    def midpoint_contour(self, points: int) -> tuple[np.ndarray, np.ndarray]:
        """Return midpoint-trapezoid nodes and normalized dz/(2*pi*i) weights."""
        if not isinstance(points, int) or isinstance(points, bool) or points < 8 or points % 4:
            raise ValueError("quadrature_points must be an integer >= 8 and divisible by 4")
        count = points // 4
        fractions = (np.arange(count, dtype=np.float64) + 0.5) / count
        return self._edge_quadrature(fractions, np.full(count, 1.0 / count))

    def _edge_quadrature(
        self, fractions: np.ndarray, weights: np.ndarray,
    ) -> tuple[np.ndarray, np.ndarray]:
        """Map one rule on [0, 1] to the four counterclockwise edges."""
        corners = (
            complex(self.real_min, self.imag_min),
            complex(self.real_max, self.imag_min),
            complex(self.real_max, self.imag_max),
            complex(self.real_min, self.imag_max),
            complex(self.real_min, self.imag_min),
        )
        edges = np.diff(corners)[:, None]
        nodes = np.asarray(corners[:-1])[:, None] + edges * fractions
        contour_weights = edges * weights / (2.0j * pi)
        return nodes.ravel(), contour_weights.ravel()


@dataclass(frozen=True, slots=True)
class BeynRoot:
    value: complex
    scaled_residual: float
    refinement_iterations: int


@dataclass(frozen=True, slots=True)
class BeynContourResult:
    roots: tuple[BeynRoot, ...]
    contour_rank: int
    quadrature_points: int


def _matrix_value(matrix_function: MatrixFunction, value: complex, expected_size: int | None = None) -> np.ndarray:
    matrix = np.asarray(matrix_function(complex(value)), dtype=np.complex128)
    if matrix.ndim != 2 or matrix.shape[0] != matrix.shape[1] or matrix.shape[0] == 0:
        raise ValueError("matrix_function must return a nonempty square matrix")
    if expected_size is not None and matrix.shape != (expected_size, expected_size):
        raise ValueError("matrix_function changed its matrix shape")
    if not np.all(np.isfinite(matrix.real)) or not np.all(np.isfinite(matrix.imag)):
        raise ValueError("matrix_function returned non-finite entries")
    return matrix


def _equilibrate(
    matrix_function: MatrixFunction, contour: ComplexRectangle,
) -> tuple[MatrixFunction, int]:
    """Choose constant row and column scales so the pencil stays holomorphic."""
    midpoints, _ = contour._edge_quadrature(np.array([0.5]), np.array([1.0]))
    envelope = np.abs(_matrix_value(matrix_function, midpoints[0]))
    size = envelope.shape[0]
    for point in midpoints[1:]:
        np.maximum(envelope, np.abs(_matrix_value(matrix_function, point, size)), out=envelope)
    rows = np.max(envelope, axis=1, keepdims=True)
    if not np.all(np.isfinite(rows)):
        raise ValueError("matrix magnitude overflowed during contour equilibration")
    if np.any(rows == 0.0):
        raise ValueError("contour intersects a singular matrix value")
    columns = np.max(envelope / rows, axis=0)
    if np.any(columns == 0.0):
        raise ValueError("contour intersects a singular matrix value")

    def balanced(value: complex) -> np.ndarray:
        # Validate before broadcasting: an invalid 1x1 callback must not
        # silently expand to the expected dimension.
        matrix = _matrix_value(matrix_function, value, size)
        with np.errstate(over="raise", divide="raise", invalid="raise"):
            try:
                return matrix / rows / columns
            except FloatingPointError as error:
                raise ValueError("matrix scaling failed during contour equilibration") from error

    return balanced, size


@dataclass(frozen=True, slots=True)
class _RefinedCandidate:
    root: BeynRoot
    left_vector: np.ndarray | None
    right_vector: np.ndarray | None
    frequency_uncertainty: float
    certified: bool


def _strictly_inside(contour: ComplexRectangle, value: complex) -> bool:
    candidate = complex(value)
    return (
        contour.real_min < candidate.real < contour.real_max
        and contour.imag_min < candidate.imag < contour.imag_max
    )


def _refine_root(
    matrix_function: MatrixFunction,
    initial: complex,
    *,
    contour: ComplexRectangle,
    residual_tolerance: float,
    max_iterations: int,
) -> _RefinedCandidate:
    value = complex(initial)
    frequency_scale = max(contour.real_span, contour.imag_span, 1.0)
    derivative_condition_tolerance = 100.0 * np.finfo(float).eps
    iterations = 0

    def evaluate(candidate: complex):
        if not _strictly_inside(contour, candidate):
            return None
        matrix_value = matrix_function(candidate)
        real_margin = min(
            candidate.real - contour.real_min,
            contour.real_max - candidate.real,
        )
        nominal_step = 1.0e-6 * max(abs(candidate), frequency_scale)
        step = min(nominal_step, 0.01 * real_margin)
        plus_point = candidate + step
        minus_point = candidate - step
        actual_step = (plus_point - minus_point).real
        if step <= 0.0 or actual_step <= 0.0:
            return None
        derivative_value = (matrix_function(plus_point) - matrix_function(minus_point)) / actual_step
        left_vectors, singular_values, right_adjoint = np.linalg.svd(matrix_value, full_matrices=False)
        left = left_vectors[:, -1]
        right = right_adjoint.conj().T[:, -1]
        numerator = np.vdot(left, matrix_value @ right)
        denominator = np.vdot(left, derivative_value @ right)
        derivative_scale = float(np.linalg.norm(derivative_value, ord=2))
        directional_condition = (
            abs(denominator) / derivative_scale if derivative_scale > 0.0 else 0.0
        )
        singular_value = float(singular_values[-1])
        residual_scale = abs(denominator) * max(abs(candidate), frequency_scale)
        matrix_scale = float(singular_values[0])
        total_scale = max(matrix_scale, residual_scale)
        residual = singular_value / total_scale if total_scale > 0.0 else 0.0
        uncertainty = (
            singular_value / abs(denominator) if abs(denominator) > 0.0 else float("inf")
        )
        boundary_distance = min(
            candidate.real - contour.real_min,
            contour.real_max - candidate.real,
            candidate.imag - contour.imag_min,
            contour.imag_max - candidate.imag,
        )
        # A large carrier frequency must not make an appreciable fraction
        # of a narrow window acceptable as an absolute Newton correction.
        location_tolerance = residual_tolerance * min(contour.real_span, contour.imag_span)
        roundoff = 8.0 * np.finfo(float).eps * max(abs(candidate), frequency_scale)
        uncertainty_limit = min(max(location_tolerance, roundoff), 0.25 * boundary_distance)
        derivative_conditioned = directional_condition > derivative_condition_tolerance
        localized = uncertainty <= uncertainty_limit
        return (
            residual,
            numerator,
            denominator,
            left,
            right,
            uncertainty,
            derivative_conditioned,
            uncertainty_limit,
            localized,
        )

    for iterations in range(1, max_iterations + 1):
        evaluated = evaluate(value)
        if evaluated is None:
            break
        (
            error,
            numerator,
            denominator,
            left,
            right,
            uncertainty,
            derivative_conditioned,
            uncertainty_limit,
            localized,
        ) = evaluated
        if error <= residual_tolerance and derivative_conditioned and localized:
            return _RefinedCandidate(
                BeynRoot(value, error, iterations - 1), left, right, uncertainty, True,
            )
        if not derivative_conditioned:
            break
        current_merit = max(
            error / residual_tolerance,
            uncertainty / uncertainty_limit,
        )
        correction = -numerator / denominator
        max_step = 0.5 * max(contour.real_span, contour.imag_span)
        if abs(correction) > max_step:
            correction *= max_step / abs(correction)
        accepted = False
        for _ in range(16):
            candidate = value + correction
            candidate_evaluation = evaluate(candidate)
            if candidate_evaluation is not None:
                candidate_error = candidate_evaluation[0]
                candidate_uncertainty = candidate_evaluation[5]
                candidate_derivative_conditioned = candidate_evaluation[6]
                candidate_uncertainty_limit = candidate_evaluation[7]
                candidate_localized = candidate_evaluation[8]
                candidate_merit = max(
                    candidate_error / residual_tolerance,
                    candidate_uncertainty / candidate_uncertainty_limit,
                )
                if candidate_derivative_conditioned and (
                    candidate_merit < current_merit
                    or (candidate_error <= residual_tolerance and candidate_localized)
                ):
                    value = candidate
                    accepted = True
                    break
            correction *= 0.5
        if not accepted:
            break
        if abs(correction) <= 10.0 * np.finfo(float).eps * max(abs(value), 1.0):
            break

    final = evaluate(value)
    if final is None:
        return _RefinedCandidate(
            BeynRoot(value, float("inf"), iterations), None, None, float("inf"), False,
        )
    (
        final_error,
        _,
        _,
        left,
        right,
        uncertainty,
        derivative_conditioned,
        _,
        localized,
    ) = final
    return _RefinedCandidate(
        BeynRoot(value, final_error, iterations),
        left,
        right,
        uncertainty,
        final_error <= residual_tolerance and derivative_conditioned and localized,
    )


def _same_refined_root(
    candidate: _RefinedCandidate,
    previous: _RefinedCandidate,
    *,
    frequency_scale: float,
) -> bool:
    if candidate.left_vector is None or candidate.right_vector is None:
        return False
    if previous.left_vector is None or previous.right_vector is None:
        return False
    roundoff = 100.0 * np.finfo(float).eps * max(
        abs(candidate.root.value), abs(previous.root.value), frequency_scale, 1.0,
    )
    uncertainty = candidate.frequency_uncertainty + previous.frequency_uncertainty + roundoff
    if abs(candidate.root.value - previous.root.value) > uncertainty:
        return False
    parallel_threshold = 1.0 - 100.0 * np.finfo(float).eps
    left_overlap = abs(np.vdot(candidate.left_vector, previous.left_vector))
    right_overlap = abs(np.vdot(candidate.right_vector, previous.right_vector))
    return left_overlap >= parallel_threshold and right_overlap >= parallel_threshold


def solve_beyn_contour(
    matrix_function: MatrixFunction,
    contour: ComplexRectangle,
    *,
    quadrature_points: int = 64,
    probe_count: int | None = None,
    rank_tolerance: float = 1.0e-8,
    residual_tolerance: float = 1.0e-9,
    max_refinement_iterations: int = 24,
) -> BeynContourResult:
    """Find simple nonlinear eigenvalues inside a contour using Beyn moments.

    The solver evaluates the exact supplied matrix function; it does not fit a
    rational model. By default the small dense problem uses a full probe
    basis. Even then the zeroth moment need not span every root direction.
    The Gauss-Legendre rule is applied on each edge. Constant row and column
    scaling is shared by the moments, Newton steps and reported residuals.
    Candidates are refined by a projected Newton step and returned only when
    the scaled singular-value residual, directional derivative, and estimated
    root-location uncertainty pass their checks. Finite-difference probes and
    Newton trials stay strictly inside the rectangle. The matrix must be
    analytic on and inside the contour, with no singular contour samples.
    """
    if not callable(matrix_function):
        raise TypeError("matrix_function must be callable")
    if not isinstance(contour, ComplexRectangle):
        raise TypeError("contour must be a ComplexRectangle")
    if not isinstance(quadrature_points, int) or isinstance(quadrature_points, bool) or quadrature_points < 8 or quadrature_points % 4:
        raise ValueError("quadrature_points must be an integer >= 8 and divisible by 4")
    if not isfinite(rank_tolerance) or not 0.0 < rank_tolerance < 1.0:
        raise ValueError("rank_tolerance must be finite and between 0 and 1")
    if not isfinite(residual_tolerance) or not 0.0 < residual_tolerance < 1.0:
        raise ValueError("residual_tolerance must be finite and between 0 and 1")
    if not isinstance(max_refinement_iterations, int) or isinstance(max_refinement_iterations, bool) or max_refinement_iterations < 1:
        raise ValueError("max_refinement_iterations must be a positive integer")

    balanced, size = _equilibrate(matrix_function, contour)
    if probe_count is None:
        probes = size
    else:
        if not isinstance(probe_count, int) or isinstance(probe_count, bool) or not 1 <= probe_count <= size:
            raise ValueError("probe_count must be an integer between 1 and matrix size")
        probes = probe_count
    if probes == size:
        probe = np.eye(size, dtype=np.complex128)
    else:
        generator = np.random.default_rng(20261212)
        probe = (
            generator.standard_normal((size, probes))
            + 1j * generator.standard_normal((size, probes))
        ) / np.sqrt(2.0)

    abscissae, weights = np.polynomial.legendre.leggauss(quadrature_points // 4)
    nodes, weights = contour._edge_quadrature(0.5 * (1.0 + abscissae), 0.5 * weights)
    center = complex(
        contour.real_min + 0.5 * contour.real_span,
        contour.imag_min + 0.5 * contour.imag_span,
    )
    moment_zero = np.zeros((size, probes), dtype=np.complex128)
    moment_one = np.zeros_like(moment_zero)
    cancellation_scale = 0.0
    for value, weight in zip(nodes, weights):
        matrix = balanced(complex(value))
        try:
            response = np.linalg.solve(matrix, probe)
        except np.linalg.LinAlgError as error:
            raise ValueError("contour intersects a singular matrix value") from error
        weighted_response = weight * response
        moment_zero += weighted_response
        moment_one += (value - center) * weighted_response
        cancellation_scale += abs(weight) * float(np.linalg.norm(response, ord=2))

    left_vectors, singular_values, right_adjoint = np.linalg.svd(moment_zero, full_matrices=False)
    leading = float(singular_values[0]) if singular_values.size else 0.0
    numerical_floor = 100.0 * np.finfo(float).eps * cancellation_scale
    rank_cutoff = max(rank_tolerance * leading, numerical_floor)
    rank = int(np.count_nonzero(singular_values > rank_cutoff))
    if rank == 0:
        return BeynContourResult((), 0, quadrature_points)

    left = left_vectors[:, :rank]
    right = right_adjoint.conj().T[:, :rank]
    reduced = left.conj().T @ moment_one @ right @ np.diag(1.0 / singular_values[:rank])
    projected_values = center + np.linalg.eigvals(reduced)
    refined: list[_RefinedCandidate] = []
    frequency_scale = max(contour.real_span, contour.imag_span, 1.0)
    for candidate in projected_values:
        if not _strictly_inside(contour, complex(candidate)):
            continue
        refined_candidate = _refine_root(
            balanced,
            complex(candidate),
            contour=contour,
            residual_tolerance=residual_tolerance,
            max_iterations=max_refinement_iterations,
        )
        if not refined_candidate.certified:
            continue
        if not contour.contains(refined_candidate.root.value):
            continue
        if any(
            _same_refined_root(
                refined_candidate, previous, frequency_scale=frequency_scale,
            )
            for previous in refined
        ):
            continue
        refined.append(refined_candidate)
    refined.sort(key=lambda candidate: (candidate.root.value.real, candidate.root.value.imag))
    return BeynContourResult(tuple(candidate.root for candidate in refined), rank, quadrature_points)
