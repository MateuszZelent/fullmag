"""Post-processing and analysis utilities for Fullmag simulation outputs.

Provides tools for:
- FFT / PSD spectral analysis of magnetization time traces
- Vortex core position tracking
- Linewidth extraction (half-max estimator and Lorentzian fit)
- Oscillation diagnostics
"""

from fullmag.analysis.fitting import (
    LinewidthFitResult,
    fit_lorentzian_linewidth,
    linewidth_halfmax,
)
from fullmag.analysis.fem_cartesian_restriction import (
    CartesianRestriction,
    build_prism6_cartesian_restriction,
    build_tet4_cartesian_restriction,
    restrict_fem_magnetization,
    sample_fem_tet4_cartesian_centers,
)
from fullmag.analysis.magnetization_comparison import (
    CartesianGrid,
    FEMMagnetizationState,
    MagnetizationComparison,
    MagnetizationComparisonError,
    StructuredMagnetization,
    compare_magnetization_textures,
    compare_relaxed_states,
    load_fullmag_fem_magnetization,
    load_mumax_magnetization,
)
from fullmag.analysis.mfm import (
    DEFAULT_MFM_LIFT_M,
    DEFAULT_MIN_CLEARANCE_M,
    MfmAirboxCrossCheck,
    MfmAnalysisError,
    MfmCollisionError,
    MfmScanResult,
    MfmTipSpec,
    compute_mfm_lift_scan,
    evaluate_dipolar_tip_field,
)
from fullmag.analysis.parametric_stability import (
    FloquetStabilityCrossing,
    FloquetStabilitySample,
    floquet_stability_crossings,
    lighthill_sideband_growth,
    suhl_pair_threshold,
)
from fullmag.analysis.skyrmion import (
    SkyrmionFrame,
    SkyrmionReport,
    SkyrmionSample,
    track_skyrmion,
)
from fullmag.analysis.spatial_fft import (
    CoreLocalEnergyResult,
    DEFAULT_CORE_ENERGY_APERTURE_RADIUS_M,
    SpatialFftModeMapResult,
    compute_core_local_energy,
    compute_spatial_fft_mode_map,
)
from fullmag.analysis.spectrum import (
    fft_from_trace,
    linewidth_lorentzian,
    peak_frequency,
    psd_from_trace,
)
from fullmag.analysis.stno_report import (
    StnoArtifactReport,
    StnoOrbitSummary,
    StnoSpectrumMetrics,
    StnoSteadyStateMetrics,
    analyze_stno_artifacts,
    load_scalar_artifacts,
    write_stno_report,
)
from fullmag.analysis.vortex import (
    VortexCoreStateResult,
    core_orbit_radius,
    core_phase,
    extract_vortex_core_state,
    track_vortex_core,
)
from fullmag.analysis.vortex_fit import (
    CoreTrackResult,
    OrbitMetrics,
    compute_orbit_metrics,
    track_vortex_core_subpixel,
)

__all__ = [
    "CartesianGrid",
    "CartesianRestriction",
    "CoreLocalEnergyResult",
    "CoreTrackResult",
    "DEFAULT_CORE_ENERGY_APERTURE_RADIUS_M",
    "DEFAULT_MFM_LIFT_M",
    "DEFAULT_MIN_CLEARANCE_M",
    "FEMMagnetizationState",
    "FloquetStabilityCrossing",
    "FloquetStabilitySample",
    "LinewidthFitResult",
    "MagnetizationComparison",
    "MagnetizationComparisonError",
    "MfmAirboxCrossCheck",
    "MfmAnalysisError",
    "MfmCollisionError",
    "MfmScanResult",
    "MfmTipSpec",
    "OrbitMetrics",
    "SkyrmionFrame",
    "SkyrmionReport",
    "SkyrmionSample",
    "SpatialFftModeMapResult",
    "StructuredMagnetization",
    "VortexCoreStateResult",
    "build_prism6_cartesian_restriction",
    "build_tet4_cartesian_restriction",
    "compare_magnetization_textures",
    "compare_relaxed_states",
    "compute_core_local_energy",
    "compute_mfm_lift_scan",
    "compute_orbit_metrics",
    "compute_spatial_fft_mode_map",
    "core_orbit_radius",
    "core_phase",
    "evaluate_dipolar_tip_field",
    "extract_vortex_core_state",
    "fft_from_trace",
    "fit_lorentzian_linewidth",
    "floquet_stability_crossings",
    "linewidth_halfmax",
    "linewidth_lorentzian",
    "peak_frequency",
    "psd_from_trace",
    "StnoArtifactReport",
    "StnoOrbitSummary",
    "StnoSpectrumMetrics",
    "StnoSteadyStateMetrics",
    "analyze_stno_artifacts",
    "load_scalar_artifacts",
    "load_fullmag_fem_magnetization",
    "load_mumax_magnetization",
    "restrict_fem_magnetization",
    "sample_fem_tet4_cartesian_centers",
    "lighthill_sideband_growth",
    "suhl_pair_threshold",
    "track_skyrmion",
    "track_vortex_core",
    "track_vortex_core_subpixel",
    "write_stno_report",
]
