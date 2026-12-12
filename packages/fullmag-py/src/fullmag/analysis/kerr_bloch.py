"""CPU reference for the isolated-mode Kerr--Bloch perturbation."""

from __future__ import annotations

from dataclasses import dataclass
from typing import Callable

import numpy as np
from numpy.typing import ArrayLike, NDArray
from scipy.linalg import eig

MU0 = 4.0e-7 * np.pi
FloatArray = NDArray[np.float64]
ComplexArray = NDArray[np.complex128]
DemagTensor = ArrayLike | Callable[[float], ArrayLike] | None


class KerrBlochError(RuntimeError):
    """The selected state or perturbative mode does not satisfy its contract."""


class KerrBlochResonanceError(KerrBlochError):
    """The 2k, 2omega resolvent is singular or too close to resonance."""


def _finite_scalar(value: float, name: str, *, positive: bool = False,
                   nonnegative: bool = False) -> float:
    result = float(value)
    if not np.isfinite(result):
        raise ValueError(f"{name} must be finite")
    if positive and result <= 0.0:
        raise ValueError(f"{name} must be strictly positive")
    if nonnegative and result < 0.0:
        raise ValueError(f"{name} must be nonnegative")
    return result


def _vector3(value: ArrayLike, name: str) -> FloatArray:
    result = np.asarray(value, dtype=float)
    if result.shape != (3,) or not np.isfinite(result).all():
        raise ValueError(f"{name} must contain three finite values")
    return result.copy()


def _hermitian_tensor(value: ArrayLike, name: str) -> ComplexArray:
    result = np.asarray(value, dtype=np.complex128)
    if result.shape != (3, 3) or not np.isfinite(result).all():
        raise ValueError(f"{name} must be a finite 3 by 3 tensor")
    scale = max(float(np.linalg.norm(result, ord=2)), 1.0)
    if np.linalg.norm(result - result.conj().T, ord=2) > 2e-12 * scale:
        raise ValueError(f"{name} must be Hermitian")
    return result.copy()


@dataclass(frozen=True)
class QuadraticMicromagneticModel:
    """One effective spin with a quadratic Cartesian micromagnetic energy.

    ``demag_tensor`` is either a real, k-independent 3x3 tensor or a callable
    returning a Hermitian tensor for a signed wave number. A callable must
    satisfy ``N(-k) == N(k).conj()`` so the real-space field is real.
    """

    saturation_magnetization_a_per_m: float
    volume_m3: float
    gamma0_m_per_a_s: float
    bias_field_a_per_m: ArrayLike
    exchange_stiffness_j_per_m: float = 0.0
    uniaxial_anisotropy_j_per_m3: float = 0.0
    easy_axis: ArrayLike = (0.0, 0.0, 1.0)
    demag_tensor: DemagTensor = None

    def __post_init__(self) -> None:
        ms = _finite_scalar(
            self.saturation_magnetization_a_per_m,
            "saturation_magnetization_a_per_m", positive=True,
        )
        volume = _finite_scalar(self.volume_m3, "volume_m3", positive=True)
        gamma = _finite_scalar(self.gamma0_m_per_a_s, "gamma0_m_per_a_s", positive=True)
        exchange = _finite_scalar(
            self.exchange_stiffness_j_per_m, "exchange_stiffness_j_per_m", nonnegative=True,
        )
        anisotropy = _finite_scalar(
            self.uniaxial_anisotropy_j_per_m3, "uniaxial_anisotropy_j_per_m3",
        )
        bias = _vector3(self.bias_field_a_per_m, "bias_field_a_per_m")
        axis = _vector3(self.easy_axis, "easy_axis")
        axis_norm = float(np.linalg.norm(axis))
        if axis_norm <= np.finfo(float).tiny:
            raise ValueError("easy_axis must be nonzero")
        axis /= axis_norm

        demag = self.demag_tensor
        if demag is not None and not callable(demag):
            demag = _hermitian_tensor(demag, "demag_tensor")
            scale = max(float(np.linalg.norm(demag, ord=2)), 1.0)
            if np.linalg.norm(demag.imag, ord=2) > 2e-12 * scale:
                raise ValueError("a k-independent demag_tensor must be real symmetric")
            demag = demag.real.astype(np.complex128)

        object.__setattr__(self, "saturation_magnetization_a_per_m", ms)
        object.__setattr__(self, "volume_m3", volume)
        object.__setattr__(self, "gamma0_m_per_a_s", gamma)
        object.__setattr__(self, "bias_field_a_per_m", bias)
        object.__setattr__(self, "exchange_stiffness_j_per_m", exchange)
        object.__setattr__(self, "uniaxial_anisotropy_j_per_m3", anisotropy)
        object.__setattr__(self, "easy_axis", axis)
        object.__setattr__(self, "demag_tensor", demag)

    @property
    def spin_action_j_s(self) -> float:
        """Physical action scale ``mu0 * Ms * V / gamma0``."""
        return (
            MU0 * self.saturation_magnetization_a_per_m * self.volume_m3
            / self.gamma0_m_per_a_s
        )

    def demag_at(self, k_rad_per_m: float) -> ComplexArray:
        """Return and validate the self-adjoint tensor at a signed wave number."""
        k = _finite_scalar(k_rad_per_m, "k_rad_per_m")
        if self.demag_tensor is None:
            return np.zeros((3, 3), dtype=np.complex128)
        if not callable(self.demag_tensor):
            return np.asarray(self.demag_tensor, dtype=np.complex128).copy()

        current = _hermitian_tensor(self.demag_tensor(k), "demag_tensor(k)")
        opposite = _hermitian_tensor(self.demag_tensor(-k), "demag_tensor(-k)")
        scale = max(float(np.linalg.norm(current, ord=2)),
                    float(np.linalg.norm(opposite, ord=2)), 1.0)
        if np.linalg.norm(opposite - current.conj(), ord=2) > 2e-11 * scale:
            raise ValueError("demag_tensor must satisfy N(-k) == N(k).conj()")
        return current

    def quadratic_hessian(self, k_rad_per_m: float) -> ComplexArray:
        """Energy Hessian in one signed Fourier sector, in joules."""
        k = _finite_scalar(k_rad_per_m, "k_rad_per_m")
        ms = self.saturation_magnetization_a_per_m
        volume = self.volume_m3
        anisotropy = (
            -2.0 * self.uniaxial_anisotropy_j_per_m3 * volume
            * np.outer(self.easy_axis, self.easy_axis)
        )
        demag = MU0 * ms * ms * volume * self.demag_at(k)
        exchange = (
            2.0 * self.exchange_stiffness_j_per_m * volume * k * k * np.eye(3)
        )
        result = np.asarray(anisotropy + demag + exchange, dtype=np.complex128)
        scale = max(float(np.linalg.norm(result, ord=2)), np.finfo(float).tiny)
        if np.linalg.norm(result - result.conj().T, ord=2) > 3e-11 * scale:
            raise ValueError("quadratic_hessian(k) must be Hermitian")
        return result

    def effective_field(self, magnetization_fourier: ArrayLike,
                        k_rad_per_m: float) -> ComplexArray:
        """Apply the quadratic Cartesian effective field in a signed sector."""
        m = np.asarray(magnetization_fourier, dtype=np.complex128)
        if m.shape != (3,) or not np.isfinite(m).all():
            raise ValueError("magnetization_fourier must contain three finite values")
        k = _finite_scalar(k_rad_per_m, "k_rad_per_m")
        bias = (
            np.asarray(self.bias_field_a_per_m, dtype=np.complex128)
            if abs(k) <= np.finfo(float).tiny else np.zeros(3, dtype=np.complex128)
        )
        return (
            bias - self.quadratic_hessian(k) @ m
            / (MU0 * self.saturation_magnetization_a_per_m * self.volume_m3)
        )


def _tangent_frame(m0: FloatArray) -> FloatArray:
    seed = np.eye(3)[int(np.argmin(np.abs(m0)))]
    e1 = seed - float(np.dot(seed, m0)) * m0
    e1 /= np.linalg.norm(e1)
    e2 = np.cross(m0, e1)
    return np.column_stack((e1, e2))


def _convolutions(q_modes: dict[int, ComplexArray], frame: FloatArray,
                  m0: FloatArray) -> tuple[dict[int, ComplexArray],
                                           dict[int, ComplexArray],
                                           dict[int, ComplexArray]]:
    """Return the linear, quadratic, and cubic Lambert-map terms by harmonic."""
    linear = {h: frame @ value for h, value in q_modes.items()}
    q2: dict[int, complex] = {}
    q3: dict[int, ComplexArray] = {}
    items = tuple(q_modes.items())
    for h1, a in items:
        for h2, b in items:
            h = h1 + h2
            q2[h] = q2.get(h, 0.0j) + np.dot(a, b)
            for h3, c in items:
                h3_total = h + h3
                q3[h3_total] = q3.get(h3_total, np.zeros(3, dtype=np.complex128)) \
                    + np.dot(a, b) * (frame @ c)
    quadratic = {h: -0.5 * value * m0 for h, value in q2.items()}
    cubic = {h: -0.125 * value for h, value in q3.items()}
    return linear, quadratic, cubic


def _energy_orders(model: QuadraticMicromagneticModel, m0: FloatArray,
                   frame: FloatArray, k_rad_per_m: float,
                   q_modes: dict[int, ComplexArray]
                   ) -> tuple[float, float, float, dict[int, float]]:
    """Evaluate E2, E3, transverse E4 and longitudinal E4 by sector.

    The spin map is ``m0 + E q - |q|^2 m0/2 - |q|^2 E q/8 + O(q^5)``.
    Since the Cartesian energy is quadratic, these terms give its complete
    expansion through fourth order.
    """
    linear, quadratic, cubic = _convolutions(q_modes, frame, m0)
    a0 = model.quadratic_hessian(0.0)
    b = (
        MU0 * model.saturation_magnetization_a_per_m * model.volume_m3
        * np.asarray(model.bias_field_a_per_m)
    )
    gradient = a0 @ m0 - b
    gradient = np.asarray(np.real_if_close(gradient), dtype=np.complex128)
    harmonics = set(linear) | set(quadratic) | set(cubic)

    def matrix(harmonic: int) -> ComplexArray:
        return model.quadratic_hessian(harmonic * k_rad_per_m)

    e2 = float(np.real(np.vdot(gradient, quadratic.get(0, np.zeros(3)))
                       + 0.5 * sum(
                           np.vdot(value, matrix(h) @ value)
                           for h, value in linear.items()
                       )))
    e3 = float(np.real(np.vdot(gradient, cubic.get(0, np.zeros(3, dtype=complex)))
                       + sum(
                           np.vdot(value, matrix(h) @ quadratic.get(
                               h, np.zeros(3, dtype=np.complex128)))
                           for h, value in linear.items()
                       )))
    e4_transverse = float(np.real(sum(
        np.vdot(value, matrix(h) @ cubic.get(
            h, np.zeros(3, dtype=np.complex128)))
        for h, value in linear.items()
    )))
    e4_longitudinal = {
        h: float(0.5 * np.real(np.vdot(value, matrix(h) @ value)))
        for h, value in quadratic.items()
    }
    if not all(np.isfinite(value) for value in (e2, e3, e4_transverse,
                                                 *e4_longitudinal.values())):
        raise KerrBlochError("non-finite energy expansion")
    return e2, e3, e4_transverse, e4_longitudinal


def _add_real_profile_mode(base: dict[int, ComplexArray], harmonic: int,
                           coefficient: ComplexArray) -> dict[int, ComplexArray]:
    result = {h: value.copy() for h, value in base.items()}
    if harmonic == 0:
        result[0] = result.get(0, np.zeros(2, dtype=np.complex128)) + coefficient
    else:
        result[harmonic] = result.get(
            harmonic, np.zeros(2, dtype=np.complex128),
        ) + coefficient
        result[-harmonic] = result.get(
            -harmonic, np.zeros(2, dtype=np.complex128),
        ) + coefficient.conj()
    return result


def _cubic_linear_coefficient(model: QuadraticMicromagneticModel, m0: FloatArray,
                              frame: FloatArray, k_rad_per_m: float,
                              base: dict[int, ComplexArray], harmonic: int,
                              direction: ComplexArray) -> float:
    """Extract the linear coefficient of an exactly cubic polynomial."""
    def evaluate(scale: float) -> float:
        modes = _add_real_profile_mode(base, harmonic, scale * direction)
        return _energy_orders(model, m0, frame, k_rad_per_m, modes)[1]

    # For P(t)=a0+a1*t+a2*t^2+a3*t^3 this combination returns a1 exactly.
    d1 = evaluate(1.0) - evaluate(-1.0)
    d2 = evaluate(2.0) - evaluate(-2.0)
    return float((8.0 * d1 - d2) / 12.0)


@dataclass(frozen=True)
class KerrBlochResult:
    """One isolated positive-action mode and its three Kerr contributions."""

    k_rad_per_m: float
    angular_frequency_rad_s: float
    kerr_coefficient_rad_s: float
    direct_kerr_rad_s: float
    dc_kerr_rad_s: float
    second_harmonic_kerr_rad_s: float
    mode: ComplexArray
    action_normalization_j_s: float
    dc_forcing_j: FloatArray
    second_harmonic_forcing_j: ComplexArray
    dc_response: FloatArray
    second_harmonic_response: ComplexArray
    dc_relative_residual: float
    second_harmonic_relative_residual: float
    equilibrium_relative_residual: float
    dc_rank_ratio: float
    two_k_detuning_ratio: float
    two_k_min_singular_value_j: float

    @property
    def maximum_cone_factor(self) -> float:
        """Modal ellipse semiaxis in Lambert coordinates per sqrt(action)."""
        mode = self.mode
        radius_sq = 0.5 * (
            float(np.vdot(mode, mode).real) + abs(np.dot(mode, mode))
        )
        return float(np.sqrt(max(radius_sq, 0.0)))

    def action_for_cone(self, theta_rad: float) -> float:
        """Leading-order modal action for the requested maximum cone angle."""
        theta = _finite_scalar(theta_rad, "theta_rad")
        if theta < 0.0 or theta > np.pi:
            raise ValueError("theta_rad must lie in [0, pi]")
        factor = self.maximum_cone_factor
        if factor <= 0.0:
            raise KerrBlochError("mode has zero cone factor")
        return float(np.sin(theta / 2.0) ** 2 / (factor * factor))

    def frequency_at_action(self, action: float) -> float:
        """Return the first-order Kerr frequency, without higher-order terms."""
        p = _finite_scalar(action, "action")
        if p < 0.0:
            raise ValueError("action must be nonnegative")
        return self.angular_frequency_rad_s + self.kerr_coefficient_rad_s * p


def _require_resolvable_positive_curvature(
    hessian: ComplexArray, sector: str,
) -> NDArray[np.float64]:
    """Reject non-positive curvature that cannot be distinguished from FP64 roundoff."""
    curvatures = np.linalg.eigvalsh(hessian)
    if not np.isfinite(curvatures).all():
        raise KerrBlochError(f"{sector} tangent Hessian has non-finite curvature")
    scale = max(float(np.linalg.norm(hessian, ord=2)), np.finfo(float).tiny)
    roundoff_floor = 32.0 * np.finfo(float).eps * scale
    if curvatures[0] <= roundoff_floor:
        message = (
            "zero-wave-number equilibrium is not a strict local minimum"
            if sector == "DC" else f"{sector} tangent Hessian is not positive definite"
        )
        raise KerrBlochError(
            f"{message} at FP64 resolution "
            f"(minimum curvature {curvatures[0]:.3e} J, "
            f"roundoff floor {roundoff_floor:.3e} J)"
        )
    return curvatures


def _relative_residual(matrix: ComplexArray, solution: ComplexArray,
                       rhs: ComplexArray) -> float:
    numerator = float(np.linalg.norm(matrix @ solution - rhs))
    denominator = max(
        float(np.linalg.norm(rhs)),
        float(np.linalg.norm(matrix, ord=2) * np.linalg.norm(solution)),
        np.finfo(float).tiny,
    )
    return numerator / denominator


def compute_kerr_bloch(
    model: QuadraticMicromagneticModel,
    *,
    equilibrium_m: ArrayLike,
    k_rad_per_m: float,
    rank_rtol: float = 1e-12,
    resonance_rtol: float = 1e-10,
    residual_rtol: float = 1e-10,
) -> KerrBlochResult:
    """Compute the signed-k single-mode Kerr coefficient from three channels.

    The positive mode is normalized by ``phi.H @ (1j*J) @ phi = 2*s``.
    The direct quartic term and both second-order responses are evaluated from
    the exact sphere-map expansion. Near a static rank loss or a 3-magnon
    resonance, the calculation fails explicitly instead of fitting a curve.
    """
    for name, value in (("rank_rtol", rank_rtol),
                        ("resonance_rtol", resonance_rtol),
                        ("residual_rtol", residual_rtol)):
        checked = _finite_scalar(value, name, positive=True)
        if checked >= 1.0:
            raise ValueError(f"{name} must be less than one")
    k = _finite_scalar(k_rad_per_m, "k_rad_per_m")
    m0 = _vector3(equilibrium_m, "equilibrium_m")
    norm_m0 = float(np.linalg.norm(m0))
    if norm_m0 <= np.finfo(float).tiny:
        raise ValueError("equilibrium_m must be nonzero")
    m0 /= norm_m0
    frame = _tangent_frame(m0)

    a0 = model.quadratic_hessian(0.0)
    b = (
        MU0 * model.saturation_magnetization_a_per_m * model.volume_m3
        * np.asarray(model.bias_field_a_per_m)
    )
    gradient = np.asarray(a0 @ m0 - b, dtype=np.complex128)
    equilibrium_residual = float(
        np.linalg.norm(frame.T @ gradient)
        / max(float(np.linalg.norm(a0, ord=2)), float(np.linalg.norm(b)),
              np.finfo(float).tiny)
    )
    if equilibrium_residual > 1e-10:
        raise KerrBlochError(
            "equilibrium_m is not stationary for the zero-wave-number energy "
            f"(relative tangent gradient {equilibrium_residual:.3e})"
        )
    curvature = float(np.real(np.vdot(m0, gradient)))
    spin_action = model.spin_action_j_s
    action_norm = 2.0 * spin_action
    gyrotropic = spin_action * np.array([[0.0, 1.0], [-1.0, 0.0]])
    metric = 1j * gyrotropic

    def tangent_hessian(signed_k: float) -> ComplexArray:
        value = frame.T @ model.quadratic_hessian(signed_k) @ frame \
            - curvature * np.eye(2)
        scale = max(float(np.linalg.norm(value, ord=2)), np.finfo(float).tiny)
        if np.linalg.norm(value - value.conj().T, ord=2) > 3e-11 * scale:
            raise KerrBlochError("tangent Hessian is not Hermitian")
        if abs(signed_k) <= np.finfo(float).tiny:
            value = np.asarray(value.real, dtype=np.complex128)
        return value

    h0 = tangent_hessian(0.0)
    if np.linalg.norm(h0.imag, ord=2) > 3e-11 * max(
        float(np.linalg.norm(h0, ord=2)), np.finfo(float).tiny,
    ):
        raise KerrBlochError("the DC tangent Hessian must be real")
    h0 = np.asarray(h0.real, dtype=np.complex128)
    dc_singular_values = np.linalg.svd(h0, compute_uv=False)
    dc_rank_ratio = float(
        dc_singular_values[-1] / max(float(dc_singular_values[0]), np.finfo(float).tiny)
    )
    if dc_rank_ratio <= rank_rtol:
        raise KerrBlochError(
            "DC tangent Hessian is rank deficient at the requested rank_rtol "
            f"(singular-value ratio {dc_rank_ratio:.3e})"
        )
    _require_resolvable_positive_curvature(h0, "DC")

    h_k = tangent_hessian(k)
    _require_resolvable_positive_curvature(h_k, "k")
    try:
        eigenvalues, eigenvectors = eig(h_k, metric, check_finite=False)
    except Exception as exc:  # LAPACK may report a singular generalized pencil.
        raise KerrBlochError(f"linear Bloch eigensolve failed: {exc}") from exc
    modes: list[tuple[float, ComplexArray, float]] = []
    for index, value in enumerate(eigenvalues):
        real = float(value.real)
        if real <= 0.0 or abs(float(value.imag)) > 2e-9 * max(abs(real), 1.0):
            continue
        vector = np.asarray(eigenvectors[:, index], dtype=np.complex128)
        signature = np.vdot(vector, metric @ vector)
        if signature.real <= 0.0 or abs(float(signature.imag)) > 2e-9 * max(
            abs(float(signature.real)), np.finfo(float).tiny,
        ):
            continue
        modes.append((real, vector, float(signature.real)))
    if len(modes) != 1:
        raise KerrBlochError(
            "linear pencil must contain exactly one real positive-frequency "
            f"positive-action mode; found {len(modes)}"
        )
    omega0, mode, signature = modes[0]
    mode = mode * np.sqrt(action_norm / signature)
    pivot = int(np.argmax(np.abs(mode)))
    mode = mode * np.exp(-1j * np.angle(mode[pivot]))
    if np.real(np.vdot(mode, metric @ mode)) <= 0.0:
        raise KerrBlochError("selected mode has a non-positive action norm")

    base_modes = {1: mode.copy(), -1: mode.conj().copy()}

    dc_forcing = np.array([
        _cubic_linear_coefficient(
            model, m0, frame, k, base_modes, 0,
            np.eye(2, dtype=np.complex128)[index],
        )
        for index in range(2)
    ], dtype=float)
    try:
        dc_response = np.linalg.solve(h0.real, -dc_forcing)
    except np.linalg.LinAlgError as exc:
        raise KerrBlochError(f"DC dressing solve failed: {exc}") from exc
    dc_residual = _relative_residual(h0, dc_response, -dc_forcing)
    if not np.isfinite(dc_residual) or dc_residual > residual_rtol:
        raise KerrBlochError(
            f"DC dressing residual {dc_residual:.3e} exceeds residual_rtol"
        )

    f2_real = np.array([
        _cubic_linear_coefficient(
            model, m0, frame, k, base_modes, -2,
            np.eye(2, dtype=np.complex128)[index],
        )
        for index in range(2)
    ])
    f2_imag = np.array([
        _cubic_linear_coefficient(
            model, m0, frame, k, base_modes, -2,
            1j * np.eye(2, dtype=np.complex128)[index],
        )
        for index in range(2)
    ])
    second_forcing = 0.5 * (f2_real - 1j * f2_imag)

    h_2k = tangent_hessian(2.0 * k)
    two_k_operator = h_2k - 2j * omega0 * gyrotropic
    two_k_singular_values = np.linalg.svd(two_k_operator, compute_uv=False)
    two_k_detuning = float(
        two_k_singular_values[-1]
        / max(float(two_k_singular_values[0]), np.finfo(float).tiny)
    )
    if not np.isfinite(two_k_detuning) or two_k_detuning <= resonance_rtol:
        raise KerrBlochResonanceError(
            "2k, 2omega pencil is singular or too close to a three-magnon "
            f"resonance (singular-value ratio {two_k_detuning:.3e})"
        )
    _require_resolvable_positive_curvature(h_2k, "2k")
    try:
        second_response = np.linalg.solve(two_k_operator, -second_forcing)
    except np.linalg.LinAlgError as exc:
        raise KerrBlochResonanceError(f"2k, 2omega dressing solve failed: {exc}") from exc
    second_residual = _relative_residual(
        two_k_operator, second_response, -second_forcing,
    )
    if not np.isfinite(second_residual) or second_residual > residual_rtol:
        raise KerrBlochError(
            "2k, 2omega dressing residual "
            f"{second_residual:.3e} exceeds residual_rtol"
        )

    _, _, e4_transverse, e4_longitudinal = _energy_orders(
        model, m0, frame, k, base_modes,
    )
    e4_dc = e4_longitudinal.get(0, 0.0)
    e4_two_k = e4_longitudinal.get(2, 0.0) + e4_longitudinal.get(-2, 0.0)
    direct = 2.0 * (e4_transverse + e4_two_k) / action_norm
    dc = (
        2.0 * e4_dc + float(np.dot(dc_forcing, np.real(dc_response)))
    ) / action_norm
    second = 2.0 * float(np.real(np.vdot(second_forcing, second_response))) / action_norm
    total = direct + dc + second
    if not np.isfinite(total):
        raise KerrBlochError("non-finite Kerr coefficient")

    return KerrBlochResult(
        k_rad_per_m=k,
        angular_frequency_rad_s=omega0,
        kerr_coefficient_rad_s=total,
        direct_kerr_rad_s=direct,
        dc_kerr_rad_s=dc,
        second_harmonic_kerr_rad_s=second,
        mode=np.asarray(mode, dtype=np.complex128),
        action_normalization_j_s=action_norm,
        dc_forcing_j=np.asarray(dc_forcing, dtype=float),
        second_harmonic_forcing_j=np.asarray(second_forcing, dtype=np.complex128),
        dc_response=np.asarray(np.real(dc_response), dtype=float),
        second_harmonic_response=np.asarray(second_response, dtype=np.complex128),
        dc_relative_residual=dc_residual,
        second_harmonic_relative_residual=second_residual,
        equilibrium_relative_residual=equilibrium_residual,
        dc_rank_ratio=dc_rank_ratio,
        two_k_detuning_ratio=two_k_detuning,
        two_k_min_singular_value_j=float(two_k_singular_values[-1]),
    )
