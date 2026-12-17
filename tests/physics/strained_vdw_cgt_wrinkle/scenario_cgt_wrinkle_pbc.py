"""Reusable scenario builder and physics post-processing for strained 2D vdW CGT nanowrinkles.

Models the Cr2Ge2Te6 (CGT) strained nanowrinkle experiments of O'Neill et al.,
ACS Nano 17(1), 735-742 (2023), doi:10.1021/acsnano.2c10209, following:
- docs/physics/1070-strained-vdw-curvilinear-shells-thermodynamics-llb-and-mfm.md
- docs/superpowers/plans/2026-12-16-strained-vdw-curvilinear-wrinkle-implementation-plan.md (Task 8)
"""

from __future__ import annotations

from dataclasses import asdict, dataclass, field
import json
import math
import os
from pathlib import Path
import shutil
import subprocess
import sys
from typing import Any, Literal

import numpy as np
from numpy.typing import NDArray

from fullmag.analysis.mfm import (
    DEFAULT_MFM_LIFT_M,
    MU0,
    MfmScanResult,
    MfmTipSpec,
    compute_mfm_lift_scan,
    evaluate_dipolar_tip_field,
)

NM: float = 1.0e-9
KB: float = 1.380649e-23
MU_B: float = 9.2740100783e-24
GAMMA0: float = 2.211e5

# Calibrated Cr2Ge2Te6 (CGT) vdW crystal parameters (SI units)
CGT_BULK_TC_K: float = 61.0
CGT_SPIN_S: float = 1.5  # Cr3+ spin S = 3/2
CGT_MU_AT_J_PER_T: float = 2.0 * MU_B * CGT_SPIN_S  # g = 2, S = 3/2 -> 3 mu_B
CGT_MS0_APM: float = 1.8e5
CGT_A_PAR_JPM: float = 1.5e-12
CGT_A_PERP_JPM: float = 1.5e-13  # weak vdW interlayer exchange A_perp = 0.1 * A_par
CGT_KU1_JPM3: float = 6.0e4  # PMA (H_K_net(4K) ~ 377 kA/m, H_SW ~ 189 kA/m; H_K_net(293K) ~ 158 kA/m)
CGT_DIND_BASE_JPM2: float = 5.0e-5
CGT_DIND_PEAK_JPM2: float = 3.0e-4
CGT_LAMBDA_DAMP: float = 0.10


@dataclass(frozen=True, slots=True)
class TipBackActionSpec:
    """MFM tip stray-field source acting back on the CGT wrinkle (Fig. S17)."""

    position_m: tuple[float, float, float]
    moment_Am2: tuple[float, float, float] = (0.0, 0.0, -1.5e-16)
    monopole_Am: float = 0.0
    term_id: str = "mfm_tip_back_action"


@dataclass(frozen=True, slots=True)
class CgtWrinkleScenarioConfig:
    """Complete parameter set for a 1D-PBC strained CGT nanowrinkle scenario."""

    name: str
    # Normal-offset shell geometry (1D PBC along y)
    width_m: float = 600.0 * NM
    period_y_m: float = 80.0 * NM
    thickness_m: float = 25.0 * NM
    amplitude_m: float = 50.0 * NM
    ridge_sigma_m: float = 215.0 * NM
    membrane_strain: float = 0.0015
    c13_over_c33: float = 0.25
    # Material parameters at 0 K
    ms0_Apm: float = CGT_MS0_APM
    a_par_Jpm: float = CGT_A_PAR_JPM
    a_perp_Jpm: float = CGT_A_PERP_JPM
    ku1_Jpm3: float = CGT_KU1_JPM3
    dind_base_Jpm2: float = CGT_DIND_BASE_JPM2
    dind_peak_Jpm2: float = CGT_DIND_PEAK_JPM2
    dind_sigma_m: float = 120.0 * NM
    # Spatial Curie temperature profile Tc(x) = tc_bulk_K + tc_boost_K * exp(-x^2 / (2 * tc_sigma_m^2))
    tc_bulk_K: float = CGT_BULK_TC_K
    tc_boost_K: float = 65.0
    tc_sigma_m: float = 75.0 * NM
    # Thermodynamics & dynamics
    temperature_K: float = 75.0
    thermodynamics_mode: Literal["llb", "callen_callen"] = "llb"
    spin_s: float = CGT_SPIN_S
    lambda_damp: float = CGT_LAMBDA_DAMP
    mu_at_J_per_T: float = CGT_MU_AT_J_PER_T
    integrator: Literal["heun", "rk23"] = "rk23"
    dt_s: float = 5.0e-14
    until_s: float = 8.0e-11
    # Execution lane
    engine: Literal["fem", "fdm"] = "fem"
    device: Literal["gpu", "cpu"] = "gpu"
    precision: Literal["double"] = "double"
    mode: Literal["strict"] = "strict"
    # Discretization controls
    fem_hmax_m: float = 20.0 * NM
    fem_hmin_m: float = 10.0 * NM
    fem_airbox_hmax_m: float = 45.0 * NM
    fem_airbox_pad_x_m: float = 120.0 * NM
    fem_airbox_pad_z_m: float = 120.0 * NM
    fdm_cell_size_m: tuple[float, float, float] = (10.0 * NM, 20.0 * NM, 12.5 * NM)
    fdm_pbc_images_y: int = 6
    # Optional tip back-action (Fig. S17)
    tip_field: TipBackActionSpec | None = None
    # Dual-pass MFM lift-scan readout
    mfm_lift_m: float = DEFAULT_MFM_LIFT_M
    mfm_tip: MfmTipSpec = field(
        default_factory=lambda: MfmTipSpec(
            tip_moment_Am2=1.0e-16,
            tip_monopole_Am=0.0,
            cantilever_q_over_k=1.0e3,
        )
    )
    mfm_pbc_images: tuple[int, int] = (0, 4)

    def profile_expr(self) -> str:
        return f"{self.amplitude_m:.12e} * exp(-(x*x) / (2.0 * ({self.ridge_sigma_m:.12e})**2))"

    def tc_expr(self) -> str:
        return (
            f"{self.tc_bulk_K:.12g} + {self.tc_boost_K:.12g} "
            f"* exp(-(x*x) / (2.0 * ({self.tc_sigma_m:.12e})**2))"
        )

    def dind_expr(self) -> str:
        delta_d = self.dind_peak_Jpm2 - self.dind_base_Jpm2
        return (
            f"{self.dind_base_Jpm2:.12e} + {delta_d:.12e} "
            f"* exp(-(x*x) / (2.0 * ({self.dind_sigma_m:.12e})**2))"
        )

    def mid_surface_z(self, x: NDArray[np.float64] | float) -> NDArray[np.float64]:
        x_arr = np.asarray(x, dtype=np.float64)
        return self.amplitude_m * np.exp(-0.5 * (x_arr / self.ridge_sigma_m) ** 2)

    def surface_normal(self, x: NDArray[np.float64]) -> NDArray[np.float64]:
        x_arr = np.asarray(x, dtype=np.float64)
        z0 = self.mid_surface_z(x_arr)
        zx = -(x_arr / (self.ridge_sigma_m**2)) * z0
        inv_g = 1.0 / np.sqrt(1.0 + zx * zx)
        return np.stack([-zx * inv_g, np.zeros_like(x_arr), inv_g], axis=-1)

    def top_surface_z(self, x: NDArray[np.float64], _y: NDArray[np.float64] | None = None) -> NDArray[np.float64]:
        x_arr = np.asarray(x, dtype=np.float64)
        z0 = self.mid_surface_z(x_arr)
        zx = -(x_arr / (self.ridge_sigma_m**2)) * z0
        nz = 1.0 / np.sqrt(1.0 + zx * zx)
        return z0 + 0.5 * self.thickness_m * nz

    def peak_outer_strain(self) -> float:
        kappa_crest = self.amplitude_m / (self.ridge_sigma_m**2)
        return self.membrane_strain + 0.5 * self.thickness_m * kappa_crest

    def tc_profile(self, x: NDArray[np.float64]) -> NDArray[np.float64]:
        x_arr = np.asarray(x, dtype=np.float64)
        return self.tc_bulk_K + self.tc_boost_K * np.exp(-0.5 * (x_arr / self.tc_sigma_m) ** 2)

    @property
    def crest_top_z_m(self) -> float:
        return self.amplitude_m + 0.5 * self.thickness_m


def fig2g_cgt_wrinkle_config(
    *,
    temperature_K: float = 75.0,
    engine: Literal["fem", "fdm"] = "fem",
    device: Literal["gpu", "cpu"] = "gpu",
    thermodynamics_mode: Literal["llb", "callen_callen"] = "llb",
    name: str | None = None,
) -> CgtWrinkleScenarioConfig:
    """Preset matching O'Neill et al. Fig. 2g (peak strain ~ 1.5%, Tc_crest ~ 126 K)."""
    return CgtWrinkleScenarioConfig(
        name=name or f"cgt_fig2g_{engine}_{device}_{int(round(temperature_K))}K",
        width_m=600.0 * NM,
        period_y_m=80.0 * NM,
        thickness_m=25.0 * NM,
        amplitude_m=50.0 * NM,
        ridge_sigma_m=215.0 * NM,  # peak outer strain = 0.0015 + 12.5*50/215^2 = 1.50%
        membrane_strain=0.0015,
        tc_bulk_K=CGT_BULK_TC_K,
        tc_boost_K=65.0,  # Tc_crest = 126 K
        tc_sigma_m=75.0 * NM,
        temperature_K=float(temperature_K),
        thermodynamics_mode=thermodynamics_mode,
        engine=engine,
        device=device,
    )


def figs17_rt_cgt_wrinkle_config(
    *,
    temperature_K: float = 293.0,
    tip_polarity: Literal["up", "down", "none"] = "down",
    tip_lift_m: float = 30.0 * NM,
    tip_moment_mag_Am2: float = 4.0e-17,
    tip_monopole_mag_Am: float = 1.2e-8,
    engine: Literal["fem", "fdm"] = "fem",
    device: Literal["gpu", "cpu"] = "gpu",
    name: str | None = None,
) -> CgtWrinkleScenarioConfig:
    """Preset matching O'Neill et al. Fig. S17 (peak strain ~ 2.3%, Tc_crest ~ 331 K, 293 K tip switching).

    Models a CoCr-coated pyramidal PPP-MFMR probe as a unipolar apex magnetic monopole
    (``q_tip = +/- 1.2e-8 A*m``, eliminating artificial close-in return-flux cones across
    the 80 nm periodic ridge) plus an aligned apex dipole (``m_tip = -/+ 4e-17 A*m^2``).
    Since ``R'_z = z_sample - z_tip < 0`` beneath the probe, ``monopole_Am > 0`` and
    ``moment_z < 0`` act constructively downward (``H_z < 0``) across the entire 3D crest.
    """
    crest_top = 50.0 * NM + 0.5 * 25.0 * NM
    tip_spec: TipBackActionSpec | None = None
    if tip_polarity != "none":
        sign = +1.0 if tip_polarity == "up" else -1.0
        tip_spec = TipBackActionSpec(
            position_m=(0.0, 0.0, crest_top + float(tip_lift_m)),
            moment_Am2=(0.0, 0.0, sign * float(tip_moment_mag_Am2)),
            monopole_Am=-sign * float(tip_monopole_mag_Am),
            term_id=f"mfm_tip_{tip_polarity}",
        )
    return CgtWrinkleScenarioConfig(
        name=name or f"cgt_figs17_{engine}_{device}_{int(round(temperature_K))}K_{tip_polarity}",
        width_m=600.0 * NM,
        period_y_m=80.0 * NM,
        thickness_m=25.0 * NM,
        amplitude_m=50.0 * NM,
        ridge_sigma_m=175.0 * NM,  # peak outer strain = 0.0026 + 12.5*50/175^2 = 2.30%
        membrane_strain=0.0026,
        tc_bulk_K=CGT_BULK_TC_K,
        tc_boost_K=270.0,  # Tc_crest = 331 K > 293 K
        tc_sigma_m=95.0 * NM,
        temperature_K=float(temperature_K),
        thermodynamics_mode="llb",
        lambda_damp=0.15,
        integrator="rk23" if engine == "fem" else "heun",
        dt_s=5.0e-14 if engine == "fem" else 5.0e-15,
        until_s=4.0e-10,
        engine=engine,
        device=device,
        tip_field=tip_spec,
    )


def has_wrinkle_dsl_support() -> bool:
    """Return True once @ir-dsl's Task 1-6 Python DSL constructs are exported by fullmag."""
    import fullmag as fm

    return all(
        hasattr(fm, attr)
        for attr in ("WrinkleShell", "StrainThermodynamicLaw", "LLBDynamics", "DipolarTipField")
    )


def find_fullmag_bin() -> Path | None:
    """Locate the native cuda-fem-gpu `fullmag-bin` executable inside Docker dev or PATH."""
    env_bin = os.environ.get("FULLMAG_BIN")
    if env_bin:
        candidate = Path(env_bin)
        if candidate.is_file() and os.access(candidate, os.X_OK):
            return candidate
    docker_bin = Path("/opt/fullmag/package/bin/fullmag-bin")
    if docker_bin.is_file() and os.access(docker_bin, os.X_OK):
        return docker_bin
    found = shutil.which("fullmag-bin")
    return Path(found) if found else None


def has_native_runtime_core() -> bool:
    """Return True when the native `fullmag-bin` cuda-fem-gpu binary is available."""
    return find_fullmag_bin() is not None


def build_cgt_wrinkle_study(
    config: CgtWrinkleScenarioConfig,
    *,
    initial_m: Any | None = None,
    build_fem_mesh: bool = False,
) -> tuple[Any, Any, Any]:
    """Build a canonical Fullmag study for a strained 1D-PBC CGT nanowrinkle.

    Uses the locked Task 1-6 Python DSL:
    ``WrinkleShell``, ``A_perp``, spatial ``Dind``, ``Tc_field``,
    ``StrainThermodynamicLaw`` / ``study.llb``, and ``study.dipolar_tip_field``.
    """
    import fullmag as fm

    fm.reset()
    study = fm.study(config.name)
    study.engine(config.engine)
    study.device(config.device, precision=config.precision)
    study.mode(config.mode)

    shell = fm.WrinkleShell(
        width=config.width_m,
        period_y=config.period_y_m,
        thickness=config.thickness_m,
        profile=config.profile_expr(),
        membrane_strain=config.membrane_strain,
        c13_over_c33=config.c13_over_c33,
        name="cgt_wrinkle",
    )

    if config.engine == "fem":
        study.pbc(x=False, y=True, z=False, demag="periodic_airbox_k0")
        airbox_x = config.width_m + 2.0 * config.fem_airbox_pad_x_m
        airbox_z = config.amplitude_m + config.thickness_m + 2.0 * config.fem_airbox_pad_z_m
        airbox_center_z = 0.5 * config.amplitude_m
        study.universe(
            mode="auto",
            size=(airbox_x, config.period_y_m, airbox_z),
            center=(0.0, 0.0, airbox_center_z),
            padding=(0.0, 0.0, 0.0),
        )
        study.universe.mesh(maximum_element_size=config.fem_airbox_hmax_m)
        periodic_bc = fm.PeriodicBC(["y_faces"]).to_ir()
        study.objects.mesh.defaults(
            periodic_pair_ids=periodic_bc["pair_ids"],
            algorithm_2d=6,
            algorithm_3d=1,
            compute_quality=False,
            per_element_quality=False,
        )
    else:
        study.cell(*config.fdm_cell_size_m)
        study.pbc(
            x=False,
            y=True,
            z=False,
            demag="truncated_images",
            images=(0, config.fdm_pbc_images_y, 0),
        )
        study.boundary_correction("T0")

    body = study.geometry(shell, name="cgt")
    normal = fm.fields.surface_normal(polarity="outward")
    body.Ms = config.ms0_Apm
    body.Aex = config.a_par_Jpm
    body.A_perp = config.a_perp_Jpm
    body.Ku1 = config.ku1_Jpm3
    body.anisU = normal
    body.Dind = fm.fields.function(config.dind_expr())
    body.dmi_interface_normal = normal
    body.Tc_field = fm.fields.function(config.tc_expr())
    body.alpha = config.lambda_damp

    if initial_m is not None:
        body.m = initial_m
    else:
        body.m = fm.texture.uniform((0.05, 0.0, 0.998749217771909))

    study.exchange()
    if config.engine == "fem":
        body.mesh(
            maximum_element_size=config.fem_hmax_m,
            minimum_element_size=config.fem_hmin_m,
            order=1,
        )
        study.demag(model="airbox", variant="robin")
        if build_fem_mesh:
            study.build_domain_mesh()
    else:
        study.demag()

    if config.thermodynamics_mode == "llb":
        if config.integrator == "rk23" and config.engine == "fem":
            study.llb(
                temperature=config.temperature_K,
                spin_s=config.spin_s,
                lambda_damp=config.lambda_damp,
                mu_at=config.mu_at_J_per_T,
                integrator="rk23",
                adaptive_timestep=fm.AdaptiveTimestep(
                    atol=1.0e-5,
                    rtol=1.0e-3,
                    dt_initial=1.0e-15,
                    dt_min=1.0e-18,
                    dt_max=2.0e-13,
                ),
            )
        else:
            study.llb(
                temperature=config.temperature_K,
                spin_s=config.spin_s,
                lambda_damp=config.lambda_damp,
                mu_at=config.mu_at_J_per_T,
                integrator="heun",
                dt=config.dt_s,
            )
    else:
        study.thermodynamics.scaling = fm.StrainThermodynamicLaw(
            tc0_k=config.tc_bulk_K,
            temperature_k=config.temperature_K,
            allow_zero_ms=True,
        )
        study.thermodynamics.allow_zero_ms = True

    if config.tip_field is not None:
        study.dipolar_tip_field(
            position_m=config.tip_field.position_m,
            moment_Am2=config.tip_field.moment_Am2,
            monopole_Am=config.tip_field.monopole_Am,
            id=config.tip_field.term_id,
        )

    return study, body, shell


@dataclass(frozen=True, slots=True)
class CgtWrinkleMetrics:
    """Spatial magnetization & dual-pass MFM summary metrics for a CGT wrinkle state."""

    temperature_K: float
    mean_abs_m_crest: float
    mean_abs_m_flank: float
    mean_mz_crest: float
    mean_mz_flank: float
    min_mz_flank: float
    max_mz_flank: float
    mfm_result: MfmScanResult
    crest_phase_deg: float
    flank_phase_deg: float
    ridge_to_flank_contrast_deg: float
    peak_to_peak_phase_deg: float


def summarize_cgt_wrinkle_state(
    *,
    config: CgtWrinkleScenarioConfig,
    coords_m: NDArray[np.float64],
    m_values: NDArray[np.float64],
    mfm_state: Any,
    scan_x_m: NDArray[np.float64] | None = None,
    crest_half_width_m: float = 50.0 * NM,
    flank_min_abs_x_m: float = 220.0 * NM,
    mfm_edge_margin_m: float | None = None,
    mfm_flank_window_m: tuple[float, float] | None = None,
    top_surface: Any | None = None,
) -> CgtWrinkleMetrics:
    """Extract crest/flank magnetization statistics and dual-pass curved MFM contrast.

    To avoid artificial open-boundary stray-field spikes at the finite flake cut edges
    ``x = +/- width/2``, the default MFM scan line and flat-flank phase baseline stay
    interior to the flake by at least ``max(2 * lift_m, 80 nm)``.
    """
    pts = np.asarray(coords_m, dtype=np.float64)
    m_arr = np.asarray(m_values, dtype=np.float64)
    m_norm = np.linalg.norm(m_arr, axis=-1)

    crest_mask = np.abs(pts[:, 0]) <= crest_half_width_m
    flank_mask = np.abs(pts[:, 0]) >= flank_min_abs_x_m
    if not np.any(crest_mask) or not np.any(flank_mask):
        raise ValueError("coordinates do not cover both wrinkle crest and flat flank zones")

    half_w = 0.5 * config.width_m
    edge_margin = (
        min(max(2.0 * config.mfm_lift_m, 80.0 * NM), 0.3 * half_w)
        if mfm_edge_margin_m is None
        else float(mfm_edge_margin_m)
    )
    scan_half_span = max(crest_half_width_m + 20.0 * NM, half_w - edge_margin)

    xs = (
        np.linspace(-scan_half_span, scan_half_span, 45, dtype=np.float64)
        if scan_x_m is None
        else np.asarray(scan_x_m, dtype=np.float64)
    )
    scan_xy = np.stack([xs, np.zeros_like(xs)], axis=-1)
    resolved_top = config.top_surface_z if top_surface is None else top_surface

    mfm_res = compute_mfm_lift_scan(
        mfm_state,
        top_surface=resolved_top,
        lift_m=config.mfm_lift_m,
        scan_xy_m=scan_xy,
        tip=config.mfm_tip,
        pbc_periods=(None, config.period_y_m),
        images=config.mfm_pbc_images,
    )

    crest_idx = int(np.argmin(np.abs(xs)))
    if mfm_flank_window_m is not None:
        flk_lo, flk_hi = mfm_flank_window_m
    else:
        flk_hi = scan_half_span
        flk_lo = max(170.0 * NM, flk_hi - 50.0 * NM)
    flank_indices = np.flatnonzero((np.abs(xs) >= flk_lo) & (np.abs(xs) <= flk_hi + 1.0e-12))
    if flank_indices.size == 0:
        flank_indices = np.flatnonzero(np.abs(xs) >= 0.75 * float(np.max(np.abs(xs))))

    crest_phase = float(mfm_res.phase_deg[crest_idx])
    flank_phase = float(np.mean(mfm_res.phase_deg[flank_indices]))
    contrast = abs(crest_phase - flank_phase)

    return CgtWrinkleMetrics(
        temperature_K=config.temperature_K,
        mean_abs_m_crest=float(np.mean(m_norm[crest_mask])),
        mean_abs_m_flank=float(np.mean(m_norm[flank_mask])),
        mean_mz_crest=float(np.mean(m_arr[crest_mask, 2])),
        mean_mz_flank=float(np.mean(m_arr[flank_mask, 2])),
        min_mz_flank=float(np.min(m_arr[flank_mask, 2])),
        max_mz_flank=float(np.max(m_arr[flank_mask, 2])),
        mfm_result=mfm_res,
        crest_phase_deg=crest_phase,
        flank_phase_deg=flank_phase,
        ridge_to_flank_contrast_deg=contrast,
        peak_to_peak_phase_deg=mfm_res.phase_peak_to_peak_deg,
    )


# ---------------------------------------------------------------------------
# Pure-Python reduced 1D-curvilinear Brillouin-Landau LLB + MFM reference driver
# ---------------------------------------------------------------------------


def _brillouin_and_deriv(spin_s: float, y: NDArray[np.float64]) -> tuple[NDArray[np.float64], NDArray[np.float64]]:
    """Cancellation-free and overflow-safe evaluation of B_S(y) and dB_S/dy."""
    a = (2.0 * spin_s + 1.0) / (2.0 * spin_s)
    b = 1.0 / (2.0 * spin_s)
    ay = a * y
    by = b * y

    # Maclaurin series for a*y < 0.2 eliminates 1/y and 1/y^2 catastrophic cancellation
    small = np.abs(ay) < 0.2
    y_safe = np.where(small, 1.0, y)
    ay_s = a * y_safe
    by_s = b * y_safe
    coth_a = np.where(ay_s > 25.0, 1.0 + 2.0 * np.exp(-2.0 * ay_s), 1.0 / np.tanh(ay_s))
    coth_b = np.where(by_s > 25.0, 1.0 + 2.0 * np.exp(-2.0 * by_s), 1.0 / np.tanh(by_s))
    csch2_a = np.where(ay_s > 25.0, 4.0 * np.exp(-2.0 * ay_s), 1.0 / (np.sinh(ay_s) ** 2))
    csch2_b = np.where(by_s > 25.0, 4.0 * np.exp(-2.0 * by_s), 1.0 / (np.sinh(by_s) ** 2))
    B_direct = a * coth_a - b * coth_b
    dB_direct = -(a * a) * csch2_a + (b * b) * csch2_b

    # Exact Bernoulli expansion: x*coth(x) - 1 = sum_{k>=1} alpha_{2k-1} x^{2k}
    y2 = y * y
    coeffs = (
        (1.0 / 3.0, a**2 - b**2),
        (-1.0 / 45.0, a**4 - b**4),
        (2.0 / 945.0, a**6 - b**6),
        (-1.0 / 4725.0, a**8 - b**8),
        (2.0 / 93555.0, a**10 - b**10),
        (-1382.0 / 638512875.0, a**12 - b**12),
    )
    B_ser = np.zeros_like(y)
    dB_ser = np.zeros_like(y)
    ypow_even = np.ones_like(y)
    for k_idx, (alpha_k, diff_ab) in enumerate(coeffs):
        c_k = alpha_k * diff_ab
        order = 2 * k_idx + 1
        B_ser = B_ser + c_k * ypow_even * y
        dB_ser = dB_ser + (order * c_k) * ypow_even
        ypow_even = ypow_even * y2

    return np.where(small, B_ser, B_direct), np.where(small, dB_ser, dB_direct)


def _inv_brillouin_over_m(spin_s: float, m_norm: NDArray[np.float64]) -> NDArray[np.float64]:
    m_arr = np.asarray(m_norm, dtype=np.float64)
    m_cap = 1.0 - 1.0e-9
    m_c = np.clip(m_arr, 0.0, m_cap)
    a1 = (3.0 * spin_s) / (spin_s + 1.0)
    a3 = 9.0 * spin_s * (2.0 * spin_s * spin_s + 2.0 * spin_s + 1.0) / (10.0 * (spin_s + 1.0) ** 3)
    small = m_c < 1.0e-4
    q_small = a1 + a3 * (m_c**2)

    y = np.where(small, a1 * m_c, m_c * (a1 + a3 * (m_c**2)) / (1.0 - m_c**2 + 0.1))
    mask = ~small
    if np.any(mask):
        ym = np.maximum(y[mask], 1.0e-7)
        target = m_c[mask]
        for _ in range(14):
            B_val, dB_val = _brillouin_and_deriv(spin_s, ym)
            res = B_val - target
            if float(np.max(np.abs(res))) < 1.0e-14:
                break
            ym = np.maximum(ym - res / dB_val, 1.0e-7)
        y[mask] = ym
    return np.where(small, q_small, y / np.where(small, 1.0, m_c))


def simulate_cgt_wrinkle_reduced_llb(
    config: CgtWrinkleScenarioConfig,
    *,
    nx: int = 61,
    initial_m: NDArray[np.float64] | None = None,
    n_steps: int = 3000,
    dt_s: float = 5.0e-14,
) -> tuple[NDArray[np.float64], NDArray[np.float64], CgtWrinkleMetrics]:
    """Integrate the singularity-free Brillouin-Landau LLB equation along a curved CGT wrinkle strip.

    Includes curvilinear PMA along ``n_hat(x)``, tangential exchange ``A_par``, thin-shell
    local demagnetization ``-N_n (m . n_hat) n_hat``, optional MFM ``evaluate_dipolar_tip_field``,
    and exact periodic dual-pass MFM readout via ``compute_mfm_lift_scan``.
    """
    xs = np.linspace(-0.5 * config.width_m, 0.5 * config.width_m, nx, dtype=np.float64)
    dx = float(xs[1] - xs[0])
    z0 = config.mid_surface_z(xs)
    n_hat = config.surface_normal(xs)
    coords = np.stack([xs, np.zeros_like(xs), z0], axis=-1)
    Tc = config.tc_profile(xs)

    # Arc-length step ds = sqrt(1 + (dz0/dx)^2) * dx along the curved shell
    zx = -(xs / (config.ridge_sigma_m**2)) * z0
    ds = np.sqrt(1.0 + zx * zx) * dx
    v_cells = ds * config.period_y_m * config.thickness_m

    if initial_m is None:
        # Slight transverse tilt breaks exact saddle symmetry at m || -H_tip
        m = 0.05 * np.array([1.0, 0.0, 0.0])[None, :] + 0.85 * n_hat
        m = m / np.linalg.norm(m, axis=-1, keepdims=True) * 0.85
    else:
        m = np.asarray(initial_m, dtype=np.float64).copy()
        if m.shape != (nx, 3):
            raise ValueError(f"initial_m must have shape ({nx}, 3), got {m.shape}")

    H_tip = np.zeros((nx, 3), dtype=np.float64)
    if config.tip_field is not None:
        H_tip = evaluate_dipolar_tip_field(
            coords,
            config.tip_field.position_m,
            moment_Am2=config.tip_field.moment_Am2,
            monopole_Am=config.tip_field.monopole_Am,
        )

    ratio = config.temperature_K / Tc
    alpha_par = config.lambda_damp * (2.0 / 3.0) * ratio
    alpha_perp = np.where(ratio < 1.0, config.lambda_damp * (1.0 - ratio / 3.0), alpha_par)
    delta_alpha = alpha_par - alpha_perp
    m_reg2 = 1.0e-24

    ex_pref = (2.0 * config.a_par_Jpm) / (MU0 * config.ms0_Apm * (ds**2))
    ani_pref = (2.0 * config.ku1_Jpm3) / (MU0 * config.ms0_Apm)
    # Thin-film normal demag factor (softened slightly on curved ridge due to finite width)
    demag_n = 0.85 * config.ms0_Apm
    llb_pref = KB / (MU0 * config.mu_at_J_per_T)
    s_fac = (config.spin_s + 1.0) / (3.0 * config.spin_s)

    def rhs(state_m: NDArray[np.float64]) -> NDArray[np.float64]:
        # Curvilinear Neumann tangential Laplacian
        lap = np.zeros_like(state_m)
        lap[1:-1] = state_m[:-2] - 2.0 * state_m[1:-1] + state_m[2:]
        lap[0] = state_m[1] - state_m[0]
        lap[-1] = state_m[-2] - state_m[-1]
        H_ex = ex_pref[:, None] * lap

        m_dot_n = np.sum(state_m * n_hat, axis=-1)
        H_ani = (ani_pref * m_dot_n)[:, None] * n_hat
        H_demag = (-demag_n * m_dot_n)[:, None] * n_hat

        m_sq = np.sum(state_m * state_m, axis=-1)
        m_norm = np.sqrt(m_sq)
        inv_b = _inv_brillouin_over_m(config.spin_s, m_norm)
        eff_t_term = s_fac * config.temperature_K * inv_b
        # Saturation wall for m >= 1 - 1e-9 (deep cryogenic T << Tc where 1 - m_e < float64 eps)
        m_cap = 1.0 - 1.0e-9
        over_sat = m_norm >= m_cap
        if np.any(over_sat):
            sat_term = np.maximum(eff_t_term, Tc) + (Tc / 0.01) * np.maximum(0.0, m_norm - m_cap)
            eff_t_term = np.where(over_sat, sat_term, eff_t_term)
        H_par = (llb_pref * (Tc - eff_t_term))[:, None] * state_m

        H_eff = H_ex + H_ani + H_demag + H_tip + H_par

        m_cross_H = np.cross(state_m, H_eff)
        m_dot_H = np.sum(state_m * H_eff, axis=-1)
        inv_m2 = np.where(ratio < 1.0, 1.0 / (m_sq + m_reg2), 0.0)
        return (
            -GAMMA0 * m_cross_H
            + GAMMA0 * alpha_perp[:, None] * H_eff
            + GAMMA0 * (delta_alpha * m_dot_H * inv_m2)[:, None] * state_m
        )

    # Second-order Heun integration in unprojected R^3
    for _ in range(n_steps):
        k1 = rhs(m)
        m_pred = m + dt_s * k1
        k2 = rhs(m_pred)
        m = m + 0.5 * dt_s * (k1 + k2)

    if not np.all(np.isfinite(m)):
        raise RuntimeError(f"reduced LLB integration produced non-finite state at T={config.temperature_K} K")

    # Above Tc_bulk, zero out numerical tail < 1e-4 only? Never — pass raw LLB state directly to MFM!
    mfm_state = {
        "cell_centers_m": coords,
        "m": m,
        "Ms": np.full((nx,), config.ms0_Apm, dtype=np.float64),
        "volumes_m3": v_cells,
    }
    metrics = summarize_cgt_wrinkle_state(
        config=config,
        coords_m=coords,
        m_values=m,
        mfm_state=mfm_state,
        scan_x_m=xs,
    )
    return coords, m, metrics


@dataclass(frozen=True, slots=True)
class NativeCliRunResult:
    """Execution summary from a headless `fullmag-bin` native run."""

    status: str
    returncode: int
    output_dir: Path
    receipt_path: Path
    receipt: dict[str, Any]
    stdout: str
    stderr: str


def assert_execution_provenance(
    output_dir: Path,
    *,
    expected_engine: Literal["fem", "fdm"],
    expected_device: Literal["gpu", "cpu"],
    receipt: dict[str, Any] | None = None,
) -> dict[str, Any]:
    """Verify metadata.json and receipt provenance recorded the requested FP64 lane with zero silent GPU->CPU fallback."""
    if isinstance(receipt, dict):
        fallback = receipt.get("fallback")
        if fallback not in (None, "", False, "none"):
            raise AssertionError(f"unexpected fallback in headless receipt: {receipt}")
        resolved_id = str(receipt.get("resolved_engine_id") or "").lower()
        if resolved_id:
            if expected_engine not in resolved_id:
                raise AssertionError(
                    f"expected engine {expected_engine!r} in receipt resolved_engine_id={resolved_id!r}"
                )
            if expected_device == "gpu" and "cpu" in resolved_id and "gpu" not in resolved_id:
                raise AssertionError(
                    f"silent GPU->CPU fallback in receipt: requested gpu, got {resolved_id!r}"
                )

    meta_candidates = sorted(output_dir.rglob("metadata.json"))
    if not meta_candidates:
        return {}
    payload = json.loads(meta_candidates[-1].read_text(encoding="utf-8"))
    prov = payload.get("execution_provenance")
    if isinstance(prov, dict):
        if prov.get("lossy_fallback_used") is True:
            raise AssertionError(f"unexpected lossy fallback recorded in {meta_candidates[-1]}: {prov}")
        engine_token = str(prov.get("execution_engine", "")).lower()
        if engine_token:
            if expected_engine not in engine_token:
                raise AssertionError(
                    f"expected engine {expected_engine!r} in execution_engine={engine_token!r}"
                )
            if expected_device == "gpu" and "cpu" in engine_token and "gpu" not in engine_token:
                raise AssertionError(
                    f"silent GPU->CPU fallback detected: requested gpu, got execution_engine={engine_token!r}"
                )
    return payload


def _load_final_magnetization_from_output(output_dir: Path) -> NDArray[np.float64]:
    """Load final magnetization vectors written by `fullmag-bin --headless`."""
    import fullmag as fm

    json_candidates = sorted(output_dir.rglob("m_final.json"))
    if json_candidates:
        payload = json.loads(json_candidates[-1].read_text(encoding="utf-8"))
        values = payload.get("values")
        if not isinstance(values, list) or not values:
            raise RuntimeError(f"{json_candidates[-1]} contains no magnetization vectors")
        return np.asarray(values, dtype=np.float64)

    zarr_candidates = sorted(output_dir.rglob("m.zarr"))
    if zarr_candidates:
        sampled = fm.load_magnetization(zarr_candidates[-1], format="zarr", sample=-1)
        return np.asarray(sampled.values, dtype=np.float64)

    raise RuntimeError(
        f"no m_final.json or fields/m.zarr artifact found under {output_dir} "
        f"(entries: {[str(p.relative_to(output_dir)) for p in sorted(output_dir.rglob('*'))[:25]]})"
    )


def _load_fem_mesh_from_metadata(output_dir: Path, expected_node_count: int) -> Any:
    """Extract the native planner FEM mesh from `metadata.json` matching `m_final` node ordering."""
    from fullmag.meshing.persistence import mesh_data_from_ir

    for metadata_path in reversed(sorted(output_dir.rglob("metadata.json"))):
        try:
            payload = json.loads(metadata_path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            continue
        backend_plan = (payload.get("execution_plan") or {}).get("backend_plan") or {}
        planner_mesh = backend_plan.get("mesh")
        if not isinstance(planner_mesh, dict):
            continue
        nodes = planner_mesh.get("nodes")
        if not isinstance(nodes, list) or len(nodes) != expected_node_count:
            continue
        try:
            return mesh_data_from_ir(planner_mesh)
        except Exception:
            return planner_mesh
    return None


def _render_headless_cgt_script(
    config: CgtWrinkleScenarioConfig,
    *,
    initial_m_dir: tuple[float, float, float] | None,
) -> str:
    """Generate a self-contained Fullmag Python script for `fullmag-bin --headless`."""
    scenario_dir = str(Path(__file__).resolve().parent)
    cfg_dict = asdict(config)
    # Remove nested MfmTipSpec (not needed inside the headless physics solve script)
    cfg_dict.pop("mfm_tip", None)
    cfg_json = json.dumps(cfg_dict)
    init_json = json.dumps(list(initial_m_dir) if initial_m_dir is not None else None)
    return (
        "from __future__ import annotations\n"
        "import json\n"
        "import sys\n"
        f"sys.path.insert(0, {scenario_dir!r})\n"
        "import fullmag as fm\n"
        "from scenario_cgt_wrinkle_pbc import (\n"
        "    CgtWrinkleScenarioConfig,\n"
        "    TipBackActionSpec,\n"
        "    build_cgt_wrinkle_study,\n"
        ")\n"
        f"cfg_data = json.loads({cfg_json!r})\n"
        "if cfg_data.get('tip_field') is not None:\n"
        "    tf = cfg_data['tip_field']\n"
        "    cfg_data['tip_field'] = TipBackActionSpec(\n"
        "        position_m=tuple(tf['position_m']),\n"
        "        moment_Am2=tuple(tf['moment_Am2']),\n"
        "        monopole_Am=float(tf['monopole_Am']),\n"
        "        term_id=str(tf['term_id']),\n"
        "    )\n"
        "cfg_data['fdm_cell_size_m'] = tuple(cfg_data['fdm_cell_size_m'])\n"
        "cfg_data['mfm_pbc_images'] = tuple(cfg_data['mfm_pbc_images'])\n"
        "cfg = CgtWrinkleScenarioConfig(**cfg_data)\n"
        f"init_dir = json.loads({init_json!r})\n"
        "init_m = fm.texture.uniform(tuple(init_dir)) if init_dir is not None else None\n"
        "study, _body, _shell = build_cgt_wrinkle_study(\n"
        "    cfg,\n"
        "    initial_m=init_m,\n"
        "    build_fem_mesh=(cfg.engine == 'fem'),\n"
        ")\n"
        "study.save('m', every=cfg.until_s)\n"
        "study.stages.add_run(stage_id='equilibrate', until=cfg.until_s)\n"
    )


def run_cgt_wrinkle_native(
    config: CgtWrinkleScenarioConfig,
    *,
    output_dir: Path,
    initial_m_dir: tuple[float, float, float] | None = None,
    timeout_s: float = 300.0,
) -> tuple[NativeCliRunResult, CgtWrinkleMetrics]:
    """Execute the full 3D CGT wrinkle study via native `fullmag-bin --headless` and compute curved MFM readout."""
    fullmag_bin = find_fullmag_bin()
    if fullmag_bin is None:
        raise RuntimeError("native fullmag-bin binary not found")

    output_dir.mkdir(parents=True, exist_ok=True)
    script_path = output_dir / f"{config.name}_headless.py"
    run_out_dir = output_dir / "run_artifacts"
    receipt_path = output_dir / "receipt.json"
    script_path.write_text(
        _render_headless_cgt_script(config, initial_m_dir=initial_m_dir),
        encoding="utf-8",
    )

    env = os.environ.copy()
    # Isolate headless qualification runs from any active Control Room API session
    env.pop("FULLMAG_API_PORT", None)
    env.pop("FULLMAG_API_URL", None)
    env["FULLMAG_FORCE_LOCAL_FEM_GPU"] = "1"
    env["FULLMAG_FORCE_LOCAL_FEM_CPU"] = "1"
    # Ensure fullmag-py source tree is on PYTHONPATH for the headless script runner
    py_src = str(Path(__file__).resolve().parents[3] / "packages" / "fullmag-py" / "src")
    existing_pp = env.get("PYTHONPATH", "")
    env["PYTHONPATH"] = f"{py_src}:{existing_pp}" if existing_pp else py_src

    proc = subprocess.run(
        [
            str(fullmag_bin),
            "--headless",
            str(script_path),
            "--output-dir",
            str(run_out_dir),
            "--receipt",
            str(receipt_path),
        ],
        env=env,
        capture_output=True,
        text=True,
        timeout=timeout_s,
        check=False,
    )
    receipt: dict[str, Any] = {}
    if receipt_path.is_file():
        try:
            receipt = json.loads(receipt_path.read_text(encoding="utf-8"))
        except json.JSONDecodeError:
            receipt = {}

    if proc.returncode != 0:
        raise RuntimeError(
            f"fullmag-bin --headless failed (exit={proc.returncode}) for {config.name}:\n"
            f"STDOUT:\n{proc.stdout[-2000:]}\nSTDERR:\n{proc.stderr[-2000:]}"
        )

    assert_execution_provenance(
        run_out_dir,
        expected_engine=config.engine,
        expected_device=config.device,
        receipt=receipt,
    )

    m_final = _load_final_magnetization_from_output(run_out_dir)

    if config.engine == "fem":
        mesh_obj = _load_fem_mesh_from_metadata(run_out_dir, expected_node_count=m_final.shape[0])
        if mesh_obj is None:
            raise RuntimeError(
                f"could not locate native planner FEM mesh matching {m_final.shape[0]} nodes under {run_out_dir}"
            )
        if isinstance(mesh_obj, dict):
            nodes = np.asarray(mesh_obj["nodes"], dtype=np.float64)
            markers = np.asarray(mesh_obj["element_markers"], dtype=np.int64)
            elements = np.asarray(mesh_obj["elements"], dtype=np.int32)
            mag_nodes = np.unique(elements[markers > 0].reshape(-1))
        else:
            nodes = np.asarray(mesh_obj.nodes, dtype=np.float64)
            markers = np.asarray(mesh_obj.element_markers, dtype=np.int64)
            mag_cell_ids = np.flatnonzero(markers > 0)
            mag_node_list = [np.asarray(mesh_obj.cell_node_ids(int(cid)), dtype=np.int64) for cid in mag_cell_ids]
            mag_nodes = np.unique(np.concatenate(mag_node_list)) if mag_node_list else np.arange(nodes.shape[0])
        coords = nodes[mag_nodes]
        m_mag = m_final[mag_nodes]
        mfm_state = {"mesh": mesh_obj, "m": m_final, "Ms": config.ms0_Apm}
        top_surface: Any = config.top_surface_z
    else:
        dx, dy, dz = config.fdm_cell_size_m
        nx = max(1, int(round(config.width_m / dx)))
        ny = max(1, int(round(config.period_y_m / dy)))
        nz = max(1, int(m_final.shape[0] // (nx * ny)))
        m_zyx = m_final.reshape(nz, ny, nx, 3)
        x0 = -0.5 * nx * dx
        y0 = -0.5 * ny * dy
        z0 = -0.5 * config.thickness_m
        xs = x0 + (np.arange(nx) + 0.5) * dx
        ys = y0 + (np.arange(ny) + 0.5) * dy
        zs = z0 + (np.arange(nz) + 0.5) * dz
        Z, Y, X = np.meshgrid(zs, ys, xs, indexing="ij")
        coords = np.stack([X, Y, Z], axis=-1).reshape(-1, 3)
        m_mag = m_final
        mfm_state = {
            "m": m_zyx,
            "Ms": config.ms0_Apm,
            "cell_size_m": (dx, dy, dz),
            "origin_m": (x0, y0, z0),
            "axis_order": "zyx",
        }
        top_surface = "auto"

    metrics = summarize_cgt_wrinkle_state(
        config=config,
        coords_m=coords,
        m_values=m_mag,
        mfm_state=mfm_state,
        top_surface=top_surface,
    )
    cli_result = NativeCliRunResult(
        status=str(receipt.get("status", "completed")),
        returncode=proc.returncode,
        output_dir=run_out_dir,
        receipt_path=receipt_path,
        receipt=receipt,
        stdout=proc.stdout,
        stderr=proc.stderr,
    )
    return cli_result, metrics
