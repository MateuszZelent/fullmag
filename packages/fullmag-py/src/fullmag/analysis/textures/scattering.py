"""Multi-plane directional spin-wave scattering, S-amplitudes, and flux-normalized power (Task 14).

Separates counter-propagating waveguide channels using **energy-flux / group-velocity
direction** rather than bare ``sgn(k)``, tracks conditioning and evanescent cutoff
regimes, computes relative phase shift and group delay against an empty-waveguide
reference, andwithholds power coefficients ``T_ba, R_ba`` whenever modal energy-flux
normalization is absent.
"""

from __future__ import annotations

from collections.abc import Sequence
from dataclasses import dataclass, field
import math
from typing import Any

import numpy as np
from numpy.typing import NDArray


@dataclass(frozen=True)
class WaveguideScatteringConfig:
    """Configuration for multi-plane waveguide scattering extraction (note 1083)."""

    upstream_probes_s_m: tuple[float, ...]
    downstream_probes_s_m: tuple[float, ...]
    max_vandermonde_cond: float = 25.0
    flux_normalized: bool = True

    def __post_init__(self) -> None:
        up = tuple(float(x) for x in self.upstream_probes_s_m)
        dn = tuple(float(x) for x in self.downstream_probes_s_m)
        if len(up) < 2 or any(up[k + 1] <= up[k] for k in range(len(up) - 1)):
            raise ValueError("upstream_probes_s_m must be strictly increasing with >= 2 planes")
        if len(dn) < 2 or any(dn[k + 1] <= dn[k] for k in range(len(dn) - 1)):
            raise ValueError("downstream_probes_s_m must be strictly increasing with >= 2 planes")
        if self.max_vandermonde_cond <= 1.0:
            raise ValueError("max_vandermonde_cond must be > 1.0")
        object.__setattr__(self, "upstream_probes_s_m", up)
        object.__setattr__(self, "downstream_probes_s_m", dn)


@dataclass(frozen=True)
class WaveguideBranchSpec:
    """Propagating or evanescent waveguide branch ordered by energy-flux direction.

    ``k_plus_flux_rad_m`` is the spatial wavenumber carrying energy flux toward ``+s``
    (even when ``k_plus_flux_rad_m < 0`` on a backward-volume branch!), and
    ``k_minus_flux_rad_m`` carries energy flux toward ``-s``.
    Under temporal phasor convention ``Re[Psi(s) * exp(+i * omega * t)]``:
    ``Psi(s) = A_+ exp((-i k_+ - kappa)(s - s_ref)) + B_- exp((-i k_- + kappa)(s - s_ref))``.
    """

    branch_id: str
    k_plus_flux_rad_m: float
    k_minus_flux_rad_m: float
    spatial_damping_per_m: float = 0.0
    modal_energy_flux_plus: float | None = None
    modal_energy_flux_minus: float | None = None
    is_evanescent: bool = False


def make_branch_from_dispersion(
    *,
    branch_id: str,
    k_roots_rad_m: tuple[float, float],
    group_velocities_m_s: tuple[float, float],
    spatial_damping_per_m: float = 0.0,
    modal_norm: float | None = None,
) -> WaveguideBranchSpec:
    """Assign +s and -s channels strictly by group-velocity / energy-flux direction."""
    k1, k2 = float(k_roots_rad_m[0]), float(k_roots_rad_m[1])
    vg1, vg2 = float(group_velocities_m_s[0]), float(group_velocities_m_s[1])

    if vg1 == 0.0 and vg2 == 0.0:
        return WaveguideBranchSpec(
            branch_id=branch_id,
            k_plus_flux_rad_m=0.0,
            k_minus_flux_rad_m=0.0,
            spatial_damping_per_m=abs(spatial_damping_per_m),
            modal_energy_flux_plus=0.0,
            modal_energy_flux_minus=0.0,
            is_evanescent=True,
        )

    if vg1 > 0.0 and vg2 < 0.0:
        k_plus, vg_plus = k1, vg1
        k_minus, vg_minus = k2, abs(vg2)
    elif vg2 > 0.0 and vg1 < 0.0:
        k_plus, vg_plus = k2, vg2
        k_minus, vg_minus = k1, abs(vg1)
    else:
        raise ValueError(
            "Counter-propagating branch roots must have opposite energy-flux / group-velocity signs"
        )

    flux_p = (vg_plus * float(modal_norm)) if modal_norm is not None else None
    flux_m = (vg_minus * float(modal_norm)) if modal_norm is not None else None
    return WaveguideBranchSpec(
        branch_id=branch_id,
        k_plus_flux_rad_m=k_plus,
        k_minus_flux_rad_m=k_minus,
        spatial_damping_per_m=float(spatial_damping_per_m),
        modal_energy_flux_plus=flux_p,
        modal_energy_flux_minus=flux_m,
        is_evanescent=False,
    )


@dataclass(frozen=True)
class DirectionalWaveDecomposition:
    """Multi-plane directional separation into +s and -s energy-flux wave amplitudes."""

    branch_id: str
    reference_position_m: float
    forward_flux_amp: complex
    backward_flux_amp: complex
    condition_number: float
    relative_residual: float
    is_evanescent: bool
    quality_code: str


def decompose_directional_waves(
    plane_positions_m: Sequence[float] | NDArray[np.floating],
    plane_phasors: Sequence[complex] | NDArray[np.complexfloating],
    branch: WaveguideBranchSpec,
    *,
    reference_position_m: float = 0.0,
    max_condition_number: float = 50.0,
    max_evanescent_residual_rel: float = 0.15,
) -> DirectionalWaveDecomposition:
    """Separate +s and -s wave amplitudes from >= 2 probe planes on one side of a scatterer."""
    pos = np.asarray(plane_positions_m, dtype=np.float64).ravel()
    y = np.asarray(plane_phasors, dtype=np.complex128).ravel()
    if pos.size < 2:
        raise ValueError(
            "Directional wave decomposition requires at least 2 distinct probe planes; "
            "a single probe plane cannot separate counter-propagating waves."
        )
    if pos.shape != y.shape:
        raise ValueError("plane_positions_m and plane_phasors must have matching length")

    dx = pos - float(reference_position_m)
    if branch.is_evanescent:
        kappa = max(abs(branch.spatial_damping_per_m), 1.0e-12)
        transfer = np.column_stack([np.exp(-kappa * dx), np.exp(+kappa * dx)])
        cond = float(np.linalg.cond(transfer))
        sol, _, _, _ = np.linalg.lstsq(transfer, y, rcond=None)
        fit = transfer @ sol
        ynorm = float(np.linalg.norm(y))
        rel_res = float(np.linalg.norm(y - fit)) / ynorm if ynorm > 1.0e-30 else 0.0
        return DirectionalWaveDecomposition(
            branch_id=branch.branch_id,
            reference_position_m=float(reference_position_m),
            forward_flux_amp=complex(sol[0]),
            backward_flux_amp=complex(sol[1]),
            condition_number=cond,
            relative_residual=rel_res,
            is_evanescent=True,
            quality_code="evanescent_cutoff",
        )

    kp = float(branch.k_plus_flux_rad_m)
    km = float(branch.k_minus_flux_rad_m)
    kap = float(branch.spatial_damping_per_m)
    transfer = np.column_stack(
        [
            np.exp((-1j * kp - kap) * dx),
            np.exp((-1j * km + kap) * dx),
        ]
    )
    cond = float(np.linalg.cond(transfer))
    sol, _, _, _ = np.linalg.lstsq(transfer, y, rcond=None)
    fit = transfer @ sol
    ynorm = float(np.linalg.norm(y))
    rel_res = float(np.linalg.norm(y - fit)) / ynorm if ynorm > 1.0e-30 else 0.0

    if not math.isfinite(cond) or cond > max_condition_number:
        q_code = "ill_conditioned_decomposition"
    elif pos.size >= 3 and rel_res > max_evanescent_residual_rel:
        q_code = "evanescent_contaminated"
    else:
        q_code = "ok"

    return DirectionalWaveDecomposition(
        branch_id=branch.branch_id,
        reference_position_m=float(reference_position_m),
        forward_flux_amp=complex(sol[0]),
        backward_flux_amp=complex(sol[1]),
        condition_number=cond,
        relative_residual=rel_res,
        is_evanescent=False,
        quality_code=q_code,
    )


@dataclass(frozen=True)
class WaveguideScatteringResult:
    """Complex transmission/reflection, reference phase/delay, and gated power balance."""

    schema_version: str
    frequencies_hz: NDArray[np.float64]
    branch_ids: tuple[str, ...]
    incident_branch: int
    left_reference_m: float
    right_reference_m: float
    incident_amplitudes: NDArray[np.complex128]
    t_amplitudes: NDArray[np.complex128]
    r_amplitudes: NDArray[np.complex128]
    relative_phase_shift_rad: NDArray[np.float64] | None
    group_delay_s: NDArray[np.float64] | None
    power_normalized: bool
    power_unavailable_reason: str | None
    transmission_power: NDArray[np.float64] | None
    reflection_power: NDArray[np.float64] | None
    mode_conversion_power: NDArray[np.float64] | None
    background_propagation_loss: NDArray[np.float64] | None
    balance_residual: NDArray[np.float64] | None
    absorption_identifiable: bool
    absorption_identifiable_by_frequency: NDArray[np.bool_]
    has_uncollected_channels: bool
    evanescent_branch_flags: tuple[bool, ...]
    condition_numbers_left: NDArray[np.float64]
    condition_numbers_right: NDArray[np.float64]
    quality_codes: tuple[str, ...]
    metadata: dict[str, Any] = field(default_factory=dict)


def _periodic_hann(nt: int) -> NDArray[np.float64]:
    if nt <= 1:
        return np.ones(nt, dtype=np.float64)
    w = 0.5 - 0.5 * np.cos(2.0 * math.pi * np.arange(nt, dtype=np.float64) / float(nt))
    return w / float(np.mean(w))


def _extract_phasor_spectrum_plus_iwt(
    signals_t: NDArray[np.float64],
    times_s: NDArray[np.float64],
    *,
    window: str = "hann",
) -> tuple[NDArray[np.float64], NDArray[np.complex128]]:
    """Extract complex phasor C(f) in u(t) = Re[C(f) * exp(+i 2*pi f t)] across all axes > 0."""
    diffs = np.diff(times_s)
    if np.any(diffs <= 0.0):
        raise ValueError("times_s must be strictly increasing")
    dt = float(np.median(diffs))
    if float(np.max(np.abs(diffs - dt))) > 1.0e-6 * dt:
        raise ValueError("times_s must be uniformly sampled for Fourier wave decomposition")

    nt = len(times_s)
    if window == "hann":
        w = _periodic_hann(nt)
    elif window == "rectangular":
        w = np.ones(nt, dtype=np.float64)
    else:
        raise ValueError(f"Unsupported window {window!r}; expected 'hann' or 'rectangular'")
    reshape_w = w.reshape((nt,) + (1,) * (signals_t.ndim - 1))
    freqs = np.fft.rfftfreq(nt, d=dt)
    raw = np.fft.rfft(signals_t * reshape_w, axis=0)
    scale = np.full(len(freqs), 2.0 / float(nt), dtype=np.float64)
    scale[0] = 1.0 / float(nt)
    if nt % 2 == 0 and len(freqs) > 1:
        scale[-1] = 1.0 / float(nt)
    t0_phase = np.exp(-1j * 2.0 * math.pi * freqs * float(times_s[0]))
    factor = (scale * t0_phase).reshape((len(freqs),) + (1,) * (signals_t.ndim - 1))
    return freqs, np.asarray(raw * factor, dtype=np.complex128)


def analyze_waveguide_scattering(
    *,
    left_planes_m: Sequence[float] | NDArray[np.floating],
    left_branch_signals: NDArray[np.floating],
    right_planes_m: Sequence[float] | NDArray[np.floating],
    right_branch_signals: NDArray[np.floating],
    times_s: Sequence[float] | NDArray[np.floating],
    branches: Sequence[WaveguideBranchSpec] | Sequence[Sequence[WaveguideBranchSpec]],
    left_reference_m: float = 0.0,
    right_reference_m: float = 0.0,
    empty_reference: WaveguideScatteringResult | None = None,
    target_frequencies_hz: Sequence[float] | NDArray[np.floating] | None = None,
    incident_branch: int = 0,
    min_incident_amplitude: float = 1.0e-8,
    max_condition_number: float = 50.0,
    flux_normalized: bool = True,
    coherent_band_min_amplitude_ratio: float = 0.05,
    window: str = "hann",
    is_steady_state: bool = True,
    all_propagating_channels_collected: bool = True,
) -> WaveguideScatteringResult:
    """Compute directional complex S-parameters, empty-guide phase/group delay, and power balance."""
    if not math.isfinite(min_incident_amplitude) or min_incident_amplitude <= 0:
        raise ValueError("min_incident_amplitude must be finite and positive")
    if not math.isfinite(max_condition_number) or max_condition_number <= 1:
        raise ValueError("max_condition_number must be finite and greater than one")
    t_arr = np.asarray(times_s, dtype=np.float64)
    l_pos = np.asarray(left_planes_m, dtype=np.float64).ravel()
    r_pos = np.asarray(right_planes_m, dtype=np.float64).ravel()
    l_sig = np.asarray(left_branch_signals, dtype=np.float64)
    r_sig = np.asarray(right_branch_signals, dtype=np.float64)

    if l_sig.ndim == 2:
        l_sig = l_sig[:, :, None]
    if r_sig.ndim == 2:
        r_sig = r_sig[:, :, None]
    if l_sig.shape[0] != len(t_arr) or l_sig.shape[1] != len(l_pos):
        raise ValueError("left_branch_signals must have shape (Nt, N_left_planes[, N_branches])")
    if r_sig.shape[0] != len(t_arr) or r_sig.shape[1] != len(r_pos):
        raise ValueError("right_branch_signals must have shape (Nt, N_right_planes[, N_branches])")
    if l_sig.shape[2] != r_sig.shape[2]:
        raise ValueError("Left and right signals must have the same number of transverse branches")

    nb = l_sig.shape[2]
    if not (0 <= incident_branch < nb):
        raise ValueError("incident_branch out of range")

    all_freqs, l_phasors_all = _extract_phasor_spectrum_plus_iwt(l_sig, t_arr, window=window)
    _, r_phasors_all = _extract_phasor_spectrum_plus_iwt(r_sig, t_arr, window=window)

    if target_frequencies_hz is not None:
        targets = np.asarray(target_frequencies_hz, dtype=np.float64)
        if (targets.ndim != 1 or targets.size == 0 or not np.all(np.isfinite(targets)) or
            np.any(np.diff(targets) <= 0) or targets[0] < all_freqs[0] or targets[-1] > all_freqs[-1]):
            raise ValueError("target_frequencies_hz must be nonempty, increasing and within the measured bandwidth")
        f_indices = np.array(
            [int(np.argmin(np.abs(all_freqs - f_t))) for f_t in targets],
            dtype=np.int64,
        )
    else:
        f_indices = np.arange(len(all_freqs), dtype=np.int64)

    if len(np.unique(f_indices)) != len(f_indices):
        raise ValueError("target frequencies resolve to duplicate Fourier bins")
    freqs = all_freqs[f_indices]
    nf = len(freqs)
    l_phasors = l_phasors_all[f_indices]  # (Nf, N_l, Nb)
    r_phasors = r_phasors_all[f_indices]  # (Nf, N_r, Nb)

    per_freq_branches: list[tuple[WaveguideBranchSpec, ...]] = []
    if len(branches) > 0 and isinstance(branches[0], WaveguideBranchSpec):
        shared = tuple(branches)  # type: ignore[arg-type]
        if len(shared) != nb:
            raise ValueError("branches count must match signal branch dimension")
        per_freq_branches = [shared] * nf
    else:
        if len(branches) != nf:
            raise ValueError("Per-frequency branches sequence must match evaluated frequencies count")
        for b_row in branches:
            row_t = tuple(b_row)  # type: ignore[arg-type]
            if len(row_t) != nb:
                raise ValueError("Each frequency branch tuple must match signal branch dimension")
            per_freq_branches.append(row_t)

    branch_ids = tuple(b.branch_id for b in per_freq_branches[0])
    ev_flags = tuple(
        any(per_freq_branches[kf][ib].is_evanescent for kf in range(nf)) for ib in range(nb)
    )

    # Calibration is a per-frequency property. Preserve valid frequencies even
    # when another branch lacks flux calibration.
    flux_by_frequency = np.full(nf, bool(flux_normalized), dtype=bool)
    for kf, row in enumerate(per_freq_branches):
        for br in row:
            if br.is_evanescent:
                continue
            if (br.modal_energy_flux_plus is None or br.modal_energy_flux_minus is None or
                not math.isfinite(br.modal_energy_flux_plus) or not math.isfinite(br.modal_energy_flux_minus) or
                br.modal_energy_flux_plus <= 0 or br.modal_energy_flux_minus <= 0):
                flux_by_frequency[kf] = False
                break
    flux_calibrated = bool(np.all(flux_by_frequency))
    any_flux = bool(np.any(flux_by_frequency))
    inc_amps = np.zeros(nf, dtype=np.complex128)
    t_amps = np.full((nf, nb), np.nan + 0.0j, dtype=np.complex128)
    r_amps = np.full((nf, nb), np.nan + 0.0j, dtype=np.complex128)
    t_pow = np.full((nf, nb), np.nan, dtype=np.float64) if any_flux else None
    r_pow = np.full((nf, nb), np.nan, dtype=np.float64) if any_flux else None
    conv_pow = np.full(nf, np.nan, dtype=np.float64) if any_flux else None
    bal_res = np.full(nf, np.nan, dtype=np.float64) if any_flux else None
    cond_l = np.zeros((nf, nb), dtype=np.float64)
    cond_r = np.zeros((nf, nb), dtype=np.float64)
    q_codes: list[str] = []

    for kf in range(nf):
        br_tuple = per_freq_branches[kf]
        l_decs = [
            decompose_directional_waves(
                l_pos,
                l_phasors[kf, :, ib],
                br_tuple[ib],
                reference_position_m=left_reference_m,
                max_condition_number=max_condition_number,
            )
            for ib in range(nb)
        ]
        r_decs = [
            decompose_directional_waves(
                r_pos,
                r_phasors[kf, :, ib],
                br_tuple[ib],
                reference_position_m=right_reference_m,
                max_condition_number=max_condition_number,
            )
            for ib in range(nb)
        ]
        for ib in range(nb):
            cond_l[kf, ib] = l_decs[ib].condition_number
            cond_r[kf, ib] = r_decs[ib].condition_number

        a_in = l_decs[incident_branch].forward_flux_amp
        inc_amps[kf] = a_in
        if abs(a_in) < min_incident_amplitude:
            q_codes.append("no_excitation")
            continue

        inc_br = br_tuple[incident_branch]
        if inc_br.is_evanescent:
            q_codes.append("incident_branch_evanescent")
            continue

        ill_cond = any(
            (not br_tuple[ib].is_evanescent)
            and (
                l_decs[ib].quality_code != "ok" or r_decs[ib].quality_code != "ok"
            )
            for ib in range(nb)
        )
        q_codes.append("ill_conditioned_decomposition" if ill_cond else "ok")

        for ib in range(nb):
            t_amps[kf, ib] = r_decs[ib].forward_flux_amp / a_in
            r_amps[kf, ib] = l_decs[ib].backward_flux_amp / a_in

        if flux_by_frequency[kf] and not ill_cond and t_pow is not None and r_pow is not None:
            f_in_plus = float(inc_br.modal_energy_flux_plus)  # type: ignore[arg-type]
            p_in = f_in_plus * (abs(a_in) ** 2)
            t_tot = 0.0
            r_tot = 0.0
            conv = 0.0
            for ib in range(nb):
                br_b = br_tuple[ib]
                if br_b.is_evanescent:
                    t_pow[kf, ib] = 0.0
                    r_pow[kf, ib] = 0.0
                    continue
                p_out_b = float(br_b.modal_energy_flux_plus) * (abs(r_decs[ib].forward_flux_amp) ** 2)  # type: ignore[arg-type]
                p_ref_b = float(br_b.modal_energy_flux_minus) * (abs(l_decs[ib].backward_flux_amp) ** 2)  # type: ignore[arg-type]
                tb = p_out_b / p_in
                rb = p_ref_b / p_in
                t_pow[kf, ib] = tb
                r_pow[kf, ib] = rb
                t_tot += tb
                r_tot += rb
                if ib != incident_branch:
                    conv += tb + rb
            if conv_pow is not None and bal_res is not None:
                conv_pow[kf] = conv
                bal_res[kf] = 1.0 - t_tot - r_tot

    rel_phase: NDArray[np.float64] | None = None
    group_delay: NDArray[np.float64] | None = None
    bg_loss: NDArray[np.float64] | None = None
    if empty_reference is not None:
        if empty_reference.frequencies_hz.shape != freqs.shape or not np.allclose(
            empty_reference.frequencies_hz, freqs
        ):
            raise ValueError("empty_reference must be evaluated on the exact same frequencies_hz")
        if empty_reference.branch_ids != branch_ids or empty_reference.incident_branch != incident_branch:
            raise ValueError("empty_reference must use the same branches and incident branch")
        t_ref_diag = empty_reference.t_amplitudes[:, incident_branch]
        t_cur_diag = t_amps[:, incident_branch]
        valid_ref = (
            np.isfinite(t_ref_diag)
            & np.isfinite(t_cur_diag)
            & (np.abs(t_ref_diag) > min_incident_amplitude)
        )
        ratio = np.divide(
            t_cur_diag,
            t_ref_diag,
            out=np.full(nf, np.nan + 0.0j, dtype=np.complex128),
            where=valid_ref,
        )
        rel_phase = np.full(nf, np.nan, dtype=np.float64)
        coherent = valid_ref & (np.abs(ratio) >= coherent_band_min_amplitude_ratio)
        if np.any(coherent):
            rel_phase[coherent] = np.unwrap(np.angle(ratio[coherent]))
        if nf >= 2 and int(np.sum(coherent)) >= 2:
            group_delay = np.full(nf, np.nan, dtype=np.float64)
            # tau_g = -(1 / 2*pi) * d(Delta phi) / df inside coherent passband
            coh_idx = np.flatnonzero(coherent)
            if coh_idx.size >= 2:
                dphi_df = np.gradient(rel_phase[coh_idx], freqs[coh_idx])
                group_delay[coh_idx] = -dphi_df / (2.0 * math.pi)
        if empty_reference.transmission_power is not None:
            bg_loss = (1.0 - np.sum(empty_reference.transmission_power, axis=1)
                       - np.sum(empty_reference.reflection_power, axis=1)
                       if empty_reference.reflection_power is not None else None)

    absorption_by_frequency = np.zeros(nf, dtype=bool)
    if (bal_res is not None and bg_loss is not None and empty_reference is not None
        and is_steady_state and all_propagating_channels_collected
        and not empty_reference.has_uncollected_channels
        and empty_reference.metadata.get("is_steady_state") is True):
        absorption_by_frequency = (
            flux_by_frequency & np.isfinite(bal_res) & np.isfinite(bg_loss)
            & np.asarray([code == "ok" for code in q_codes])
            & np.asarray([code == "ok" for code in empty_reference.quality_codes])
        )
    absorption_ok = bool(nf and np.all(absorption_by_frequency))

    return WaveguideScatteringResult(
        schema_version="texture_waveguide_scattering.v1",
        frequencies_hz=freqs,
        branch_ids=branch_ids,
        incident_branch=incident_branch,
        left_reference_m=float(left_reference_m),
        right_reference_m=float(right_reference_m),
        incident_amplitudes=inc_amps,
        t_amplitudes=t_amps,
        r_amplitudes=r_amps,
        relative_phase_shift_rad=rel_phase,
        group_delay_s=group_delay,
        power_normalized=flux_calibrated,
        power_unavailable_reason=(None if flux_calibrated else "missing_energy_flux_normalization"),
        transmission_power=t_pow,
        reflection_power=r_pow,
        mode_conversion_power=conv_pow,
        background_propagation_loss=bg_loss,
        balance_residual=bal_res,
        absorption_identifiable=absorption_ok,
        absorption_identifiable_by_frequency=absorption_by_frequency,
        has_uncollected_channels=not all_propagating_channels_collected,
        evanescent_branch_flags=ev_flags,
        condition_numbers_left=cond_l,
        condition_numbers_right=cond_r,
        quality_codes=tuple(q_codes),
        metadata={"is_steady_state": bool(is_steady_state),
                  "all_propagating_channels_collected": bool(all_propagating_channels_collected),
                  "flux_calibrated_by_frequency": flux_by_frequency.tolist()},
    )
