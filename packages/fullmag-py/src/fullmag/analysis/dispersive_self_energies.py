"""Matrix-level passive self-energies in the exp(+i omega t) convention."""

from __future__ import annotations

import cmath
from math import isfinite

import numpy as np
from numpy.typing import ArrayLike, NDArray

ComplexMatrix = NDArray[np.complex128]
_ROUNDOFF = 64.0 * np.finfo(np.float64).eps


def _hermitian(value: ArrayLike, name: str) -> ComplexMatrix:
    matrix = np.asarray(value, dtype=np.complex128)
    if matrix.ndim != 2 or matrix.shape[0] == 0 or matrix.shape[0] != matrix.shape[1]:
        raise ValueError(f"{name} must be a nonempty square matrix")
    if not np.isfinite(matrix).all():
        raise ValueError(f"{name} must be finite")
    scale = np.max(np.abs(matrix))
    if np.max(np.abs(matrix - matrix.conj().T)) > _ROUNDOFF * scale:
        raise ValueError(f"{name} must be Hermitian")
    return 0.5 * (matrix + matrix.conj().T)


def _require_passive(values: NDArray[np.float64], name: str) -> None:
    if np.min(values) < -_ROUNDOFF * np.max(np.abs(values)):
        raise ValueError(f"{name} must be positive semidefinite")


def _angular_frequency(value: complex) -> complex:
    omega = complex(value)
    if not cmath.isfinite(omega):
        raise ValueError("angular frequency must be finite")
    return omega


class EddyCurrentSelfEnergy:
    """Static-subtracted Maxwell diffusion in a gauge-fixed edge space.

    Inputs are the Hermitian curl stiffness in J/Wb², conductivity mass
    in J s/Wb², and edge-to-magnetization source matrix in J/Wb.
    Construct a separate instance for each signed spatial sector.
    """

    def __init__(
        self, curl_stiffness: ArrayLike, conductivity_mass: ArrayLike,
        magnetic_coupling: ArrayLike,
    ) -> None:
        stiffness = _hermitian(curl_stiffness, "curl stiffness")
        conductivity = _hermitian(conductivity_mass, "conductivity mass")
        coupling = np.asarray(magnetic_coupling, dtype=np.complex128)
        if conductivity.shape != stiffness.shape:
            raise ValueError("conductivity mass must use the curl stiffness layout")
        if (coupling.ndim != 2 or coupling.shape[0] != stiffness.shape[0]
                or coupling.shape[1] == 0 or not np.isfinite(coupling).all()):
            raise ValueError("magnetic coupling must use the curl-space rows and finite columns")
        try:
            lower = np.linalg.cholesky(stiffness)
        except np.linalg.LinAlgError as error:
            raise ValueError("curl stiffness must be positive definite after gauge removal") from error
        left_scaled = np.linalg.solve(lower, conductivity)
        scaled_conductivity = np.linalg.solve(lower, left_scaled.conj().T).conj().T
        scaled_conductivity = 0.5 * (scaled_conductivity + scaled_conductivity.conj().T)
        time_constants, vectors = np.linalg.eigh(scaled_conductivity)
        _require_passive(time_constants, "conductivity mass")
        self._time_constants = np.maximum(time_constants, 0.0)
        self._coupling = vectors.conj().T @ np.linalg.solve(lower, coupling)

    def evaluate(self, angular_frequency_rad_s: complex) -> ComplexMatrix:
        """Return the additive magnetic self-energy in joules."""
        omega = _angular_frequency(angular_frequency_rad_s)
        with np.errstate(over="ignore", invalid="ignore"):
            dynamic = 1j * omega * self._time_constants
        if not np.isfinite(dynamic).all():
            raise ValueError("frequency and diffusion time exceed the numerical range")
        denominators = 1 + dynamic
        if np.any(np.abs(denominators) <= _ROUNDOFF * np.maximum(1, np.abs(dynamic))):
            raise ValueError("frequency is too close to a diffusion pole")
        response = dynamic / denominators
        return self._coupling.conj().T @ (response[:, None] * self._coupling)


class RadiationPortSelfEnergy:
    """One outgoing waveguide mode on an explicitly selected side of cutoff.

    The port trace weight has units J m. The outward field varies as
    exp(-i q s). The reference real frequency selects the local analytic
    sheet for the full eigenvalue search window.
    """

    def __init__(
        self, weight_j_m: ArrayLike, *, cutoff_rad_s: float,
        wave_speed_m_s: float, reference_rad_s: float,
    ) -> None:
        values = (cutoff_rad_s, wave_speed_m_s, reference_rad_s)
        if (not all(map(isfinite, values)) or cutoff_rad_s < 0
                or wave_speed_m_s <= 0 or reference_rad_s <= 0
                or reference_rad_s == cutoff_rad_s):
            raise ValueError("speed and reference must be positive, with the reference away from cutoff")
        weight = _hermitian(weight_j_m, "port weight")
        _require_passive(np.linalg.eigvalsh(weight), "port weight")
        self._weight = weight
        self._cutoff = cutoff_rad_s
        self._speed = wave_speed_m_s
        self._propagating = reference_rad_s > cutoff_rad_s

    def propagation_constant(self, angular_frequency_rad_s: complex) -> complex:
        """Return the outgoing axial wave number in inverse metres."""
        omega = _angular_frequency(angular_frequency_rad_s)
        if (omega.real < 0 or omega.real == self._cutoff
                or (omega.real > self._cutoff) != self._propagating):
            raise ValueError("frequency lies outside the selected side of the port cutoff")
        if self._cutoff == 0:
            return omega / self._speed
        positive_factor = cmath.sqrt(omega + self._cutoff)
        if self._propagating:
            return (cmath.sqrt(omega - self._cutoff) / self._speed) * positive_factor
        return (-1j * cmath.sqrt(self._cutoff - omega) / self._speed) * positive_factor

    def evaluate(self, angular_frequency_rad_s: complex) -> ComplexMatrix:
        """Return the additive port self-energy in joules."""
        return 1j * self.propagation_constant(angular_frequency_rad_s) * self._weight
