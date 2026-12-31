"""Frequency-driven susceptibility, magnetic circular dichroism, RF selection rules, Krein diagnostics, and branch tracking.

Implements Task 17 of the Magnetic Textures master plan, ``docs/physics/1080`` (§2.5, §7, §9),
``docs/physics/0700-frequency-domain-linearized-llg.md``, and ``docs/specs/frontend-v2/35`` (§2.6):

- Paired linear harmonic drives ``(h_x, h_y)`` or ``2x2`` / ``3x3`` susceptibility tensor
  decomposition into circular polarizations ``chi_+- = 0.5*(chi_xx + chi_yy +- i*(chi_xy - chi_yx))``,
  absorptive losses ``chi''_+- = -Im(chi_+-)`` in ``exp(+i*omega*t)``, and circular dichroism
  ``D_CD = (chi''_- - chi''_+) / (chi''_- + chi''_+)`` (without clipping singular denominators;
  explicitly refusing single linear drives or mismatched equilibria).
- Spatially weighted RF antenna overlap weights ``(eta_x, eta_y, eta_z, eta_plus, eta_minus, eta_antenna)``.
- Spatially resolved LLG Krein-space symplectic inner product ``Q(m_a, m_b) = <m_a | i * m_0(r) x m_b>``
  and Verba–Körber ellipticity ``E_nu``, effective damping ``alpha_eff``, modal quality factor
  ``Q_factor`` (kept strictly distinct from topological charge ``Q_top``), amplitude/energy lifetimes
  ``tau_nu_s``, and normalized effective mode volume ``veff_ratio = V_eff / V``.
- Permutation-invariant overlap-subspace eigenmode branch tracking and hyperbolic ``(Delta f)^2``
  avoided-crossing ``2g`` gap extraction across parameter sweeps.
"""

from __future__ import annotations

from collections.abc import Sequence
from dataclasses import dataclass
import math
from typing import Any, Literal

import numpy as np
from numpy.typing import NDArray

PhasorConventionLiteral = Literal["exp_plus_i_omega_t", "exp_minus_i_omega_t"]


def _require_scipy_linear_sum_assignment():
    try:
        from scipy.optimize import linear_sum_assignment
    except ModuleNotFoundError as exc:
        raise RuntimeError(
            "Eigenmode branch tracking requires SciPy; install optional group 'fullmag[textures]'."
        ) from exc
    return linear_sum_assignment


# ── 1. Driven RF Response & Magnetic Circular Dichroism (1080 §2.5) ──────────


@dataclass(frozen=True)
class LinearDriveResponseSlice:
    """Single linear harmonic frequency-response slice from ``add_frequency_response``."""

    frequencies_hz: Sequence[float] | NDArray[np.floating]
    excitation_field_a_per_m: tuple[float, float, float]
    mean_magnetization_complex: NDArray[np.complexfloating]  # (Nf, 2) or (Nf, 3)
    equilibrium_id: str | None = None
    equilibrium_sha256: str | None = None
    equilibrium_m0: NDArray[np.floating] | None = None
    phasor_convention: PhasorConventionLiteral = "exp_plus_i_omega_t"
    normalization: str = "dimensionless_unit_m"


@dataclass(frozen=True)
class CircularDichroismResult:
    """Circular susceptibility decomposition and magnetic circular dichroism spectrum."""

    frequencies_hz: NDArray[np.float64]
    phasor_convention: PhasorConventionLiteral
    chi_tensor_2x2: NDArray[np.complex128]  # canonical exp(+i*omega*t) 2x2 tensor (Nf, 2, 2)
    chi_plus: NDArray[np.complex128]
    chi_minus: NDArray[np.complex128]
    chi_plus_abs: NDArray[np.float64]
    chi_minus_abs: NDArray[np.float64]
    chi_plus_imag_loss: NDArray[np.float64]   # chi''_+ = -Im(chi_+) in exp(+i*omega*t)
    chi_minus_imag_loss: NDArray[np.float64]  # chi''_- = -Im(chi_-) in exp(+i*omega*t)
    d_cd: NDArray[np.float64]                 # (chi''_- - chi''_+) / (chi''_- + chi''_+); NaN where invalid
    valid_mask: NDArray[np.bool_]


def _validate_paired_drives_compatibility(
    d1: LinearDriveResponseSlice,
    d2: LinearDriveResponseSlice,
) -> NDArray[np.float64]:
    if d1.phasor_convention not in {"exp_plus_i_omega_t", "exp_minus_i_omega_t"} or (
        d2.phasor_convention not in {"exp_plus_i_omega_t", "exp_minus_i_omega_t"}
    ):
        raise ValueError("Unsupported phasor_convention on LinearDriveResponseSlice")
    if d1.phasor_convention != d2.phasor_convention:
        raise ValueError(
            f"Paired drives have mismatched phasor_convention ({d1.phasor_convention!r} vs {d2.phasor_convention!r})"
        )
    if d1.normalization != d2.normalization:
        raise ValueError(
            f"Paired drives have mismatched normalization ({d1.normalization!r} vs {d2.normalization!r})"
        )
    for name in ("equilibrium_id", "equilibrium_sha256", "equilibrium_m0"):
        if (getattr(d1, name) is None) != (getattr(d2, name) is None):
            raise ValueError(f"Paired drives have incomplete {name} provenance")
    if not any(getattr(d1, name) is not None and getattr(d2, name) is not None
               for name in ("equilibrium_id", "equilibrium_sha256", "equilibrium_m0")):
        raise ValueError("Paired drives require a common equilibrium identity or field")
    if (
        d1.equilibrium_id is not None
        and d2.equilibrium_id is not None
        and d1.equilibrium_id != d2.equilibrium_id
    ):
        raise ValueError(
            f"Paired drives do not share a common equilibrium state ({d1.equilibrium_id!r} != {d2.equilibrium_id!r})"
        )
    if (
        d1.equilibrium_sha256 is not None
        and d2.equilibrium_sha256 is not None
        and d1.equilibrium_sha256 != d2.equilibrium_sha256
    ):
        raise ValueError("Paired drives have mismatched equilibrium_sha256")
    if d1.equilibrium_m0 is not None and d2.equilibrium_m0 is not None:
        eq1 = np.asarray(d1.equilibrium_m0, dtype=np.float64)
        eq2 = np.asarray(d2.equilibrium_m0, dtype=np.float64)
        if (eq1.shape != eq2.shape or eq1.size == 0 or not np.all(np.isfinite(eq1))
            or not np.all(np.isfinite(eq2)) or float(np.max(np.abs(eq1 - eq2))) > 1e-6):
            raise ValueError("Paired drives have mismatched equilibrium_m0 fields")

    f1 = np.asarray(d1.frequencies_hz, dtype=np.float64)
    f2 = np.asarray(d2.frequencies_hz, dtype=np.float64)
    if f1.ndim != 1 or f1.size == 0 or f1.shape != f2.shape:
        raise ValueError("Paired drives must share identical non-empty 1D frequency grids")
    if not np.all(np.isfinite(f1)) or not np.allclose(f1, f2, rtol=1e-12, atol=1e-3):
        raise ValueError("Paired drives have mismatched frequency grids")
    return f1


def compute_circular_dichroism_spectrum(
    *,
    frequencies_hz: Sequence[float] | NDArray[np.floating] | None = None,
    susceptibility_tensor: NDArray[np.complexfloating] | None = None,
    drive_x: LinearDriveResponseSlice | None = None,
    drive_y: LinearDriveResponseSlice | None = None,
    phasor_convention: PhasorConventionLiteral = "exp_plus_i_omega_t",
    denominator_tol: float = 1.0e-15,
) -> CircularDichroismResult:
    """Compute circular susceptibilities ``chi_+-``, losses ``chi''_+-``, and ``D_CD(f)``."""
    if phasor_convention not in {"exp_plus_i_omega_t", "exp_minus_i_omega_t"}:
        raise ValueError(
            "phasor_convention must be 'exp_plus_i_omega_t' or 'exp_minus_i_omega_t'"
        )
    if not math.isfinite(denominator_tol) or denominator_tol < 0.0:
        raise ValueError("denominator_tol must be finite and non-negative")

    if susceptibility_tensor is not None:
        if drive_x is not None or drive_y is not None:
            raise ValueError(
                "Provide either susceptibility_tensor OR paired (drive_x, drive_y), not both"
            )
        if frequencies_hz is None:
            raise ValueError("frequencies_hz is required when susceptibility_tensor is provided")
        freqs = np.asarray(frequencies_hz, dtype=np.float64)
        if freqs.ndim != 1 or freqs.size == 0 or not np.all(np.isfinite(freqs)):
            raise ValueError("frequencies_hz must be a non-empty finite 1D array")
        raw_chi = np.asarray(susceptibility_tensor, dtype=np.complex128)
        if (
            raw_chi.ndim != 3
            or raw_chi.shape[0] != freqs.size
            or raw_chi.shape[1] != raw_chi.shape[2]
            or raw_chi.shape[1] not in (2, 3)
        ):
            raise ValueError(
                f"susceptibility_tensor must have shape (Nf={freqs.size}, 2, 2) or (Nf, 3, 3), got {raw_chi.shape}"
            )
        if not np.all(np.isfinite(raw_chi.real)) or not np.all(np.isfinite(raw_chi.imag)):
            raise ValueError("susceptibility_tensor contains NaN or Inf values")
        chi_2x2 = raw_chi[:, :2, :2].copy()
        effective_conv = phasor_convention
    else:
        if drive_x is None or drive_y is None:
            raise ValueError(
                "Circular dichroism requires paired independent in-plane drives (drive_x and drive_y) "
                "or a full 2x2 susceptibility_tensor; a single linear drive is insufficient."
            )
        freqs = _validate_paired_drives_compatibility(drive_x, drive_y)
        effective_conv = drive_x.phasor_convention

        h1 = np.asarray(drive_x.excitation_field_a_per_m, dtype=np.float64)
        h2 = np.asarray(drive_y.excitation_field_a_per_m, dtype=np.float64)
        if h1.shape != (3,) or h2.shape != (3,) or not (
            np.all(np.isfinite(h1)) and np.all(np.isfinite(h2))
        ):
            raise ValueError("excitation_field_a_per_m must be finite 3-vectors")
        if abs(float(h1[2])) > 1e-12 * np.linalg.norm(h1) or abs(
            float(h2[2])
        ) > 1e-12 * np.linalg.norm(h2):
            raise ValueError(
                "Paired in-plane drives for planar circular dichroism must lie in the (x, y) plane"
            )
        h_mat = np.array([[h1[0], h2[0]], [h1[1], h2[1]]], dtype=np.float64)
        det_h = float(np.linalg.det(h_mat))
        scale_h = float(np.linalg.norm(h1[:2]) * np.linalg.norm(h2[:2]))
        if scale_h <= 1e-30 or abs(det_h) <= 1e-6 * scale_h:
            raise ValueError(
                "Paired drives must be linearly independent in the (x, y) plane to reconstruct chi_xy and chi_yx"
            )

        m1 = np.asarray(drive_x.mean_magnetization_complex, dtype=np.complex128)
        m2 = np.asarray(drive_y.mean_magnetization_complex, dtype=np.complex128)
        if (
            m1.ndim != 2
            or m2.ndim != 2
            or m1.shape[0] != freqs.size
            or m2.shape[0] != freqs.size
            or m1.shape[1] < 2
            or m2.shape[1] < 2
        ):
            raise ValueError(
                "mean_magnetization_complex must have shape (Nf, 2) or (Nf, 3)"
            )
        # M = chi_2x2 @ H  =>  chi_2x2 = M @ H^{-1}
        h_inv = np.linalg.inv(h_mat)
        m_stack = np.stack([m1[:, :2], m2[:, :2]], axis=-1)  # (Nf, 2, 2)
        chi_2x2 = np.einsum("fij,jk->fik", m_stack, h_inv)

    # Convert to canonical exp(+i*omega*t) ONCE at boundary via complex conjugation
    # Physical response delta_m(t) = Re[chi_+ * h * e^{+i wt}] = Re[conj(chi_+) * h * e^{-i wt}]
    # => chi^{(+)} = conj(chi^{(-)}) when drive h is real-amplitude reference.
    if effective_conv == "exp_minus_i_omega_t":
        chi_canon = np.conj(chi_2x2)
    else:
        chi_canon = chi_2x2

    chi_xx = chi_canon[:, 0, 0]
    chi_xy = chi_canon[:, 0, 1]
    chi_yx = chi_canon[:, 1, 0]
    chi_yy = chi_canon[:, 1, 1]

    # Exact Eq. (eq-1080-circular-dichroism-susceptibility):
    # chi_+- = 0.5 * [chi_xx + chi_yy +- i * (chi_xy - chi_yx)]
    trace_half = 0.5 * (chi_xx + chi_yy)
    gyrotropic_half = 0.5j * (chi_xy - chi_yx)
    chi_plus = trace_half + gyrotropic_half
    chi_minus = trace_half - gyrotropic_half

    chi_plus_loss = -np.imag(chi_plus)
    chi_minus_loss = -np.imag(chi_minus)

    denom = chi_minus_loss + chi_plus_loss
    valid = np.abs(denom) > denominator_tol
    d_cd = np.full(freqs.size, np.nan, dtype=np.float64)
    # Do NOT artificially clip ratios outside [-1, 1]; preserve physical / diagnostic values
    d_cd[valid] = (chi_minus_loss[valid] - chi_plus_loss[valid]) / denom[valid]

    return CircularDichroismResult(
        frequencies_hz=freqs.copy(),
        phasor_convention=effective_conv,
        chi_tensor_2x2=chi_canon,
        chi_plus=chi_plus,
        chi_minus=chi_minus,
        chi_plus_abs=np.abs(chi_plus).astype(np.float64, copy=False),
        chi_minus_abs=np.abs(chi_minus).astype(np.float64, copy=False),
        chi_plus_imag_loss=chi_plus_loss.astype(np.float64, copy=False),
        chi_minus_imag_loss=chi_minus_loss.astype(np.float64, copy=False),
        d_cd=d_cd,
        valid_mask=valid,
    )


# ── 2. RF Overlap Weights, Krein Symplectic Product & Verba–Körber Metrics ───


@dataclass(frozen=True)
class RfCouplingWeights:
    """Normalized spatial RF selection-rule coupling weights in [0, 1]."""

    eta_x: float
    eta_y: float
    eta_z: float
    eta_plus: float
    eta_minus: float
    eta_antenna: float | None = None


@dataclass(frozen=True)
class ModalSpectroscopyDiagnostics:
    """Full2x2 Krein, Verba–Körber, and RF coupling diagnostics for one complex mode.

    ``Q_factor`` (modal resonance quality factor ``f / Delta f``) is kept strictly
    separate from ``Q_top`` (equilibrium topological skyrmion/vortex charge).
    """

    frequency_hz: float
    symplectic_norm_q: float
    ellipticity_factor: float
    alpha_eff: float | None
    Q_factor: float | None
    Q_top: float | None
    tau_nu_s: float | None
    energy_lifetime_s: float | None
    veff_ratio: float
    ipr: float
    modal_energy_j: float | None
    rf_coupling: RfCouplingWeights
    blocked_observables: tuple[str, ...]


def _prepare_spatial_mode_and_m0(
    mode_a: NDArray[Any],
    equilibrium_m0: NDArray[np.floating],
    weights: NDArray[np.floating] | float | None = None,
) -> tuple[NDArray[np.complex128], NDArray[np.float64], NDArray[np.float64]]:
    ma = np.asarray(mode_a)
    if not np.iscomplexobj(ma) and ma.shape[-1] == 6:
        ma = ma[..., 0::2] + 1j * ma[..., 1::2]
    ma_c = ma.astype(np.complex128, copy=False).reshape(-1, 3)
    n_pts = ma_c.shape[0]
    if n_pts == 0:
        raise ValueError("mode vector must be non-empty")

    m0_arr = np.asarray(equilibrium_m0, dtype=np.float64)
    if m0_arr.shape == (3,):
        m0_pts = np.broadcast_to(m0_arr[None, :], (n_pts, 3)).copy()
    else:
        m0_pts = m0_arr.reshape(-1, 3)
        if m0_pts.shape[0] != n_pts:
            raise ValueError(
                f"equilibrium_m0 point count ({m0_pts.shape[0]}) != mode point count ({n_pts})"
            )
    norms = np.linalg.norm(m0_pts, axis=-1)
    active = norms > 1e-12
    m0_unit = np.zeros_like(m0_pts)
    m0_unit[active] = m0_pts[active] / norms[active][:, None]

    if weights is None:
        w = np.where(active, 1.0, 0.0)
    else:
        w_arr = np.asarray(weights, dtype=np.float64)
        if w_arr.ndim == 0:
            val = float(w_arr)
            if not math.isfinite(val) or val <= 0.0:
                raise ValueError("scalar weight must be finite and positive")
            w = np.where(active, val, 0.0)
        else:
            w = w_arr.reshape(-1)
            if w.shape[0] != n_pts:
                raise ValueError(
                    f"weights length ({w.shape[0]}) != mode point count ({n_pts})"
                )
            if not np.all(np.isfinite(w)) or np.any(w < 0.0):
                raise ValueError("weights must be finite and non-negative")
            w = np.where(active, w, 0.0)
    return ma_c, m0_unit, w


def compute_krein_symplectic_inner_product(
    mode_a: NDArray[Any],
    mode_b: NDArray[Any],
    equilibrium_m0: NDArray[np.floating],
    *,
    weights: NDArray[np.floating] | float | None = None,
) -> complex:
    """Compute ``Q(m_a, m_b) = sum_p w_p * conj(m_a(p)) . (i * m_0(p) x m_b(p))``.

    Matches ``modeDiagnostics.ts::computeSymplecticInnerProduct`` and generalizes
    it to spatially varying equilibrium textures ``m_0(r_p)``.
    """
    ma_c, m0_u, w = _prepare_spatial_mode_and_m0(mode_a, equilibrium_m0, weights)
    mb = np.asarray(mode_b)
    if not np.iscomplexobj(mb) and mb.shape[-1] == 6:
        mb = mb[..., 0::2] + 1j * mb[..., 1::2]
    mb_c = mb.astype(np.complex128, copy=False).reshape(-1, 3)
    if mb_c.shape != ma_c.shape:
        raise ValueError(
            f"mode_a shape {ma_c.shape} != mode_b shape {mb_c.shape}"
        )

    cross_m0_mb = np.cross(m0_u, mb_c)
    integrand = np.sum(np.conj(ma_c) * (1j * cross_m0_mb), axis=-1)
    return complex(np.sum(w * integrand))


def compute_rf_selection_and_modal_diagnostics(
    mode_field: NDArray[Any],
    *,
    frequency_hz: float,
    equilibrium_m0: NDArray[np.floating],
    weights: NDArray[np.floating] | float | None = None,
    alpha: float | None = None,
    imaginary_frequency_hz: float | None = None,
    q_top: float | None = None,
    modal_energy_scale_j: float | None = None,
    antenna_profile: NDArray[Any] | None = None,
    phasor_convention: PhasorConventionLiteral = "exp_plus_i_omega_t",
) -> ModalSpectroscopyDiagnostics:
    """Compute RF overlap weights, Krein norm, Verba–Körber ``E_nu``, ``Q_factor``, and ``V_eff/V``."""
    if not math.isfinite(frequency_hz) or frequency_hz < 0.0:
        raise ValueError("frequency_hz must be finite and non-negative")
    if phasor_convention not in {"exp_plus_i_omega_t", "exp_minus_i_omega_t"}:
        raise ValueError(
            "phasor_convention must be 'exp_plus_i_omega_t' or 'exp_minus_i_omega_t'"
        )

    m_c, m0_u, w = _prepare_spatial_mode_and_m0(mode_field, equilibrium_m0, weights)
    if phasor_convention == "exp_minus_i_omega_t":
        m_c = np.conj(m_c)

    total_vol = float(np.sum(w))
    m_sq = np.sum(np.abs(m_c) ** 2, axis=-1).real
    sum_m2 = float(np.sum(w * m_sq))
    sum_m4 = float(np.sum(w * (m_sq ** 2)))

    if total_vol <= 1e-30 or sum_m2 <= 1e-30:
        raise ValueError("mode_field has zero weighted norm on active magnetic support")

    veff = (sum_m2 * sum_m2) / max(sum_m4, 1e-30)
    veff_ratio = float(np.clip(veff / total_vol, 0.0, 1.0))
    ipr = (1.0 / veff_ratio) if veff_ratio > 0.0 else 0.0

    q_symp = compute_krein_symplectic_inner_product(m_c, m_c, m0_u, weights=w)
    abs_q = abs(q_symp.real)
    # Match modeDiagnostics.ts::computeVerbaKorberEllipticity: preserve +inf if |Q| == 0
    ellipticity = (
        max(1.0, sum_m2 / abs_q) if abs_q > 1e-30 else float("inf")
    )

    blocked: list[str] = []
    has_explicit_im = imaginary_frequency_hz is not None and math.isfinite(
        float(imaginary_frequency_hz)
    )
    if has_explicit_im and frequency_hz > 0.0:
        alpha_eff: float | None = abs(float(imaginary_frequency_hz)) / frequency_hz
    elif (
        alpha is not None
        and math.isfinite(alpha)
        and alpha >= 0.0
        and math.isfinite(ellipticity)
    ):
        alpha_eff = float(alpha) * ellipticity
    else:
        alpha_eff = None
        blocked.extend(["alpha_eff", "Q_factor", "tau_nu_s", "energy_lifetime_s"])

    if alpha_eff is not None and frequency_hz > 0.0:
        gamma_rad_s = 2.0 * math.pi * frequency_hz * alpha_eff
        fwhm_hz = 2.0 * alpha_eff * frequency_hz
        q_factor: float | None = (
            (frequency_hz / fwhm_hz) if fwhm_hz > 0.0 else float("inf")
        )
        tau_s: float | None = (
            (1.0 / gamma_rad_s) if gamma_rad_s > 0.0 else float("inf")
        )
        tau_e_s: float | None = 0.5 * tau_s if math.isfinite(tau_s) else tau_s
    else:
        q_factor = None
        tau_s = None
        tau_e_s = None

    if modal_energy_scale_j is not None:
        if not math.isfinite(modal_energy_scale_j) or modal_energy_scale_j <= 0.0:
            raise ValueError("modal_energy_scale_j must be finite and positive")
        modal_energy_j: float | None = float(modal_energy_scale_j) * abs_q
    else:
        modal_energy_j = None
        blocked.append("modal_energy_j")

    # RF selection-rule overlaps: eta_u = |sum w_p u^dagger . m|^2 / ((sum w_p |u|^2) * (sum w_p |m|^2))
    # In canonical exp(+i*omega*t): e_+ = (x + i y)/sqrt(2) [CW], e_- = (x - i y)/sqrt(2) [CCW]
    int_mx = complex(np.sum(w * m_c[:, 0]))
    int_my = complex(np.sum(w * m_c[:, 1]))
    int_mz = complex(np.sum(w * m_c[:, 2]))

    denom_uniform = total_vol * sum_m2
    eta_x = float((abs(int_mx) ** 2) / denom_uniform)
    eta_y = float((abs(int_my) ** 2) / denom_uniform)
    eta_z = float((abs(int_mz) ** 2) / denom_uniform)
    # e_+^dagger . m = ((x - i y)/sqrt(2)) . m = (int_mx - i * int_my) / sqrt(2)
    # e_-^dagger . m = ((x + i y)/sqrt(2)) . m = (int_mx + i * int_my) / sqrt(2)
    int_plus = (int_mx - 1j * int_my) / math.sqrt(2.0)
    int_minus = (int_mx + 1j * int_my) / math.sqrt(2.0)
    eta_plus = float((abs(int_plus) ** 2) / denom_uniform)
    eta_minus = float((abs(int_minus) ** 2) / denom_uniform)

    eta_ant: float | None = None
    if antenna_profile is not None:
        ant = np.asarray(antenna_profile, dtype=np.complex128).reshape(-1, 3)
        if ant.shape != m_c.shape:
            raise ValueError(
                f"antenna_profile shape {ant.shape} != mode shape {m_c.shape}"
            )
        ant_norm2 = float(np.sum(w * np.sum(np.abs(ant) ** 2, axis=-1).real))
        if ant_norm2 <= 1e-30:
            raise ValueError("antenna_profile has zero norm on active magnetic support")
        ov_ant = complex(np.sum(w * np.sum(np.conj(ant) * m_c, axis=-1)))
        eta_ant = float((abs(ov_ant) ** 2) / (ant_norm2 * sum_m2))

    return ModalSpectroscopyDiagnostics(
        frequency_hz=float(frequency_hz),
        symplectic_norm_q=float(q_symp.real),
        ellipticity_factor=float(ellipticity),
        alpha_eff=alpha_eff,
        Q_factor=q_factor,
        Q_top=float(q_top) if q_top is not None else None,
        tau_nu_s=tau_s,
        energy_lifetime_s=tau_e_s,
        veff_ratio=veff_ratio,
        ipr=float(ipr),
        modal_energy_j=modal_energy_j,
        rf_coupling=RfCouplingWeights(
            eta_x=eta_x,
            eta_y=eta_y,
            eta_z=eta_z,
            eta_plus=eta_plus,
            eta_minus=eta_minus,
            eta_antenna=eta_ant,
        ),
        blocked_observables=tuple(blocked),
    )


# ── 3. Overlap-Subspace Branch & Avoided-Crossing 2g Tracking ────────────────


@dataclass(frozen=True)
class SweepTrackedMode:
    """One raw eigensolver mode at a single parameter sweep step."""

    raw_index: int
    frequency_hz: float
    mode_vector: NDArray[Any]


@dataclass(frozen=True)
class SweepSpectrumStep:
    """All eigensolver modes solved at one control-parameter value."""

    parameter_value: float
    modes: tuple[SweepTrackedMode, ...]
    equilibrium_m0: NDArray[np.floating] | None = None
    weights: NDArray[np.floating] | None = None
    mesh_id: str | None = None


@dataclass(frozen=True)
class TrackedEigenBranch:
    """Tracked mode branch across all sweep steps (invariant to raw-index permutation)."""

    branch_id: int
    parameter_values: NDArray[np.float64]
    frequencies_hz: NDArray[np.float64]
    matched_raw_indices: tuple[int, ...]
    step_overlaps: NDArray[np.float64]


@dataclass(frozen=True)
class AvoidedCrossingMeasurement:
    """Detected avoided crossing (anticrossing) between two hybridized tracked branches."""

    branch_low_id: int
    branch_high_id: int
    parameter_at_min_gap: float
    gap_2g_hz: float
    center_frequency_hz: float
    subspace_exchange_score: float
    step_index: int


@dataclass(frozen=True)
class BranchTrackingResult:
    """Permutation-invariant branch curves and avoided-crossing 2g measurements."""

    branches: tuple[TrackedEigenBranch, ...]
    anticrossings: tuple[AvoidedCrossingMeasurement, ...]


def _normalize_weighted_mode(
    vec: NDArray[Any],
    w: NDArray[np.float64],
) -> NDArray[np.complex128]:
    arr = np.asarray(vec)
    if not np.iscomplexobj(arr) and arr.shape[-1] == 6:
        arr = arr[..., 0::2] + 1j * arr[..., 1::2]
    c = arr.astype(np.complex128, copy=False).reshape(-1, 3)
    n2 = float(np.sum(w * np.sum(np.abs(c) ** 2, axis=-1).real))
    if n2 <= 1e-30:
        raise ValueError("Sweep mode vector has zero weighted L2 norm")
    return c / math.sqrt(n2)


def _weighted_hermitian_inner(
    va: NDArray[np.complex128],
    vb: NDArray[np.complex128],
    w: NDArray[np.float64],
) -> complex:
    return complex(np.sum(w * np.sum(np.conj(va) * vb, axis=-1)))


def track_mode_branches_and_anticrossings(
    steps: Sequence[SweepSpectrumStep],
    *,
    min_subspace_exchange: float = 0.45,
) -> BranchTrackingResult:
    """Track eigenmode branches by spatial overlap and extract hybridized avoided crossings ``2g``."""
    linear_sum_assignment = _require_scipy_linear_sum_assignment()
    if len(steps) < 2:
        raise ValueError("Branch tracking requires at least 2 SweepSpectrumStep entries")

    n_steps = len(steps)
    n_branches = len(steps[0].modes)
    if n_branches == 0:
        raise ValueError("SweepSpectrumStep must contain at least one mode")

    ref_mesh_id = steps[0].mesh_id
    first_vec = np.asarray(steps[0].modes[0].mode_vector)
    if not np.iscomplexobj(first_vec) and first_vec.shape[-1] == 6:
        n_pts = first_vec.reshape(-1, 6).shape[0]
    else:
        n_pts = first_vec.reshape(-1, 3).shape[0]

    params = np.array([float(st.parameter_value) for st in steps], dtype=np.float64)
    if not np.all(np.isfinite(params)):
        raise ValueError("SweepSpectrumStep parameter_value must be finite")

    # Validate space & mesh compatibility across all steps
    step_weights: list[NDArray[np.float64]] = []
    for st in steps:
        if len(st.modes) != n_branches:
            raise ValueError(
                "All SweepSpectrumStep entries must contain the same number of modes"
            )
        if ref_mesh_id is not None and st.mesh_id is not None and st.mesh_id != ref_mesh_id:
            raise ValueError(
                f"Mesh identity mismatch across sweep ({ref_mesh_id!r} vs {st.mesh_id!r})"
            )
        if st.weights is None:
            w = np.ones(n_pts, dtype=np.float64)
        else:
            w = np.asarray(st.weights, dtype=np.float64).reshape(-1)
            if w.shape[0] != n_pts:
                raise ValueError("Sweep weights length mismatch across steps")
        step_weights.append(w)

    # Canonicalize step 0 ordering deterministically by frequency (plus spatial tie-breaker)
    # so output branch IDs are 100% invariant to arbitrary raw-index permutation at step 0!
    w0 = step_weights[0]
    step0_prepared: list[tuple[float, float, int, NDArray[np.complex128]]] = []
    for m in steps[0].modes:
        vn = _normalize_weighted_mode(m.mode_vector, w0)
        # Phase-invariant spatial tie-breaker
        spatial_sig = float(
            np.sum(np.arange(1, n_pts + 1, dtype=np.float64) * np.sum(np.abs(vn) ** 2, axis=-1).real)
        )
        step0_prepared.append((float(m.frequency_hz), spatial_sig, int(m.raw_index), vn))
    step0_prepared.sort(key=lambda item: (round(item[0], 6), item[1]))

    branch_freqs = np.zeros((n_branches, n_steps), dtype=np.float64)
    branch_overlaps = np.ones((n_branches, n_steps), dtype=np.float64)
    branch_raw_ids: list[list[int]] = [[] for _ in range(n_branches)]
    # Retain gauge-aligned normalized vectors (n_branches, n_steps, n_pts, 3) for subspace analysis
    branch_vecs = np.zeros((n_branches, n_steps, n_pts, 3), dtype=np.complex128)

    for b_idx, (f0, _, raw0, v0) in enumerate(step0_prepared):
        branch_freqs[b_idx, 0] = f0
        branch_raw_ids[b_idx].append(raw0)
        branch_vecs[b_idx, 0] = v0

    for k in range(1, n_steps):
        st = steps[k]
        wk = step_weights[k]
        cand_vecs = [_normalize_weighted_mode(m.mode_vector, wk) for m in st.modes]
        cand_freqs = [float(m.frequency_hz) for m in st.modes]
        f_scale = max(1.0, max(abs(f) for f in cand_freqs))

        cost = np.zeros((n_branches, n_branches), dtype=np.float64)
        ov_complex = np.zeros((n_branches, n_branches), dtype=np.complex128)
        for b_idx in range(n_branches):
            prev_v = branch_vecs[b_idx, k - 1]
            prev_f = branch_freqs[b_idx, k - 1]
            for j_idx in range(n_branches):
                ip = _weighted_hermitian_inner(prev_v, cand_vecs[j_idx], wk)
                ov_complex[b_idx, j_idx] = ip
                # Primary score is spatial overlap |<v_prev|v_curr>|; tiny frequency penalty breaks exact degeneracies deterministically
                freq_tie = 1e-6 * abs(prev_f - cand_freqs[j_idx]) / f_scale
                cost[b_idx, j_idx] = -abs(ip) + freq_tie

        row_ind, col_ind = linear_sum_assignment(cost)
        for b_idx, j_idx in zip(row_ind, col_ind):
            ip = ov_complex[int(b_idx), int(j_idx)]
            mag = abs(ip)
            phase_align = (np.conj(ip) / mag) if mag > 1e-15 else (1.0 + 0.0j)
            branch_vecs[int(b_idx), k] = cand_vecs[int(j_idx)] * phase_align
            branch_freqs[int(b_idx), k] = cand_freqs[int(j_idx)]
            branch_overlaps[int(b_idx), k] = mag
            branch_raw_ids[int(b_idx)].append(int(st.modes[int(j_idx)].raw_index))

    branches_out = tuple(
        TrackedEigenBranch(
            branch_id=b_idx,
            parameter_values=params.copy(),
            frequencies_hz=branch_freqs[b_idx].copy(),
            matched_raw_indices=tuple(branch_raw_ids[b_idx]),
            step_overlaps=branch_overlaps[b_idx].copy(),
        )
        for b_idx in range(n_branches)
    )

    # Detect hybridized avoided crossings between every pair of adiabatic branches (b1, b2)
    anticrossings: list[AvoidedCrossingMeasurement] = []
    if n_steps >= 3:
        for b1 in range(n_branches):
            for b2 in range(b1 + 1, n_branches):
                gaps = np.abs(branch_freqs[b2] - branch_freqs[b1])
                for k in range(1, n_steps - 1):
                    if not (gaps[k] < gaps[k - 1] and gaps[k] <= gaps[k + 1]):
                        continue
                    # Bracket local gap minimum to surrounding flanks
                    k_left = k
                    while k_left > 0 and gaps[k_left - 1] >= gaps[k_left]:
                        k_left -= 1
                    k_right = k
                    while k_right < n_steps - 1 and gaps[k_right + 1] >= gaps[k_right]:
                        k_right += 1
                    if gaps[k] >= 0.90 * min(gaps[k_left], gaps[k_right]):
                        continue

                    # Verify genuine 2D diabatic character swap across [k_left, k_right]:
                    # Adiabatic lower branch at k_left rotates into upper branch at k_right and vice versa!
                    w_mid = step_weights[k]
                    cross_12 = abs(
                        _weighted_hermitian_inner(
                            branch_vecs[b1, k_left], branch_vecs[b2, k_right], w_mid
                        )
                    )
                    cross_21 = abs(
                        _weighted_hermitian_inner(
                            branch_vecs[b2, k_left], branch_vecs[b1, k_right], w_mid
                        )
                    )
                    exchange_score = 0.5 * (cross_12 ** 2 + cross_21 ** 2)
                    if exchange_score < min_subspace_exchange:
                        continue

                    # Exact 2-level hyperbolic fit: (Delta f(s))^2 = (2g)^2 + beta^2 * (s - s0)^2
                    s_triplet = params[k - 1 : k + 2]
                    y_sq = gaps[k - 1 : k + 2] ** 2
                    if len(np.unique(s_triplet)) == 3:
                        poly = np.polyfit(s_triplet, y_sq, deg=2)
                        c2, c1, c0 = float(poly[0]), float(poly[1]), float(poly[2])
                        if c2 > 1e-30:
                            s_min = float(
                                np.clip(-c1 / (2.0 * c2), min(s_triplet[0], s_triplet[2]), max(s_triplet[0], s_triplet[2]))
                            )
                            gap_sq_min = max(0.0, c2 * s_min * s_min + c1 * s_min + c0)
                            gap_2g = math.sqrt(gap_sq_min)
                        else:
                            s_min = float(params[k])
                            gap_2g = float(gaps[k])
                    else:
                        s_min = float(params[k])
                        gap_2g = float(gaps[k])

                    f_center = 0.5 * float(branch_freqs[b1, k] + branch_freqs[b2, k])
                    low_id, high_id = (
                        (b1, b2)
                        if branch_freqs[b1, k] <= branch_freqs[b2, k]
                        else (b2, b1)
                    )
                    anticrossings.append(
                        AvoidedCrossingMeasurement(
                            branch_low_id=low_id,
                            branch_high_id=high_id,
                            parameter_at_min_gap=s_min,
                            gap_2g_hz=gap_2g,
                            center_frequency_hz=f_center,
                            subspace_exchange_score=float(exchange_score),
                            step_index=k,
                        )
                    )

    return BranchTrackingResult(
        branches=branches_out,
        anticrossings=tuple(anticrossings),
    )


__all__ = [
    "AvoidedCrossingMeasurement",
    "BranchTrackingResult",
    "CircularDichroismResult",
    "LinearDriveResponseSlice",
    "ModalSpectroscopyDiagnostics",
    "RfCouplingWeights",
    "SweepSpectrumStep",
    "SweepTrackedMode",
    "TrackedEigenBranch",
    "compute_circular_dichroism_spectrum",
    "compute_krein_symplectic_inner_product",
    "compute_rf_selection_and_modal_diagnostics",
    "track_mode_branches_and_anticrossings",
]
