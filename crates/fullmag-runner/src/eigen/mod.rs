pub mod artifacts;
pub mod assembly_scalar;
pub(crate) mod coupled_modes;
pub mod diagnostics;
pub(crate) mod diagnostic_artifact;
pub(crate) mod k_process_pool;
pub mod orchestrator;
pub(crate) mod output_selection;
pub mod parametric_tracking;
pub mod path;
pub mod response_block_real;
pub mod tracking;
pub(crate) mod tracking_mass;
pub mod types;

pub use artifacts::{
    build_fmr_peaks_artifact, build_fmr_peaks_artifact_with_progress,
    build_frequency_domain_field_sweep_artifact, build_kittel_fit_artifact,
    build_resonance_fits_artifact, solve_and_write_field_driven_response_sweep_bundle,
    solve_and_write_field_driven_response_sweep_bundle_with_identity,
    solve_and_write_field_driven_response_sweep_bundle_with_interrupt,
    solve_and_write_field_driven_response_sweep_bundle_with_interrupt_and_identity,
    write_branch_bundle, write_fmr_analysis_artifacts,
    write_fmr_analysis_artifacts_from_native_sweep_json, write_frequency_domain_eigen_manifest,
    write_frequency_domain_eigen_manifest_with_outputs,
    write_frequency_domain_field_sweep_artifact, write_kittel_fit_artifact, write_mode_bundle,
    write_path_bundle, write_path_bundle_with_sample_namespace, write_response_sweep_artifact,
    write_response_sweep_bundle, write_response_sweep_bundle_with_identity,
    write_response_sweep_bundle_with_progress,
    write_response_sweep_bundle_with_progress_and_identity,
};
pub use artifacts::{
    FieldSweepAxisArtifact, FieldSweepDisplayConversion, FmrPeakArtifact, FmrPeakSource,
    FmrPeakSourceKind, FmrPeakUncertainty, FmrPeaksArtifact, FrequencyDomainArtifactIdentity,
    FrequencyDomainFieldSweepArtifact, FrequencyDomainFieldSweepModeArtifact,
    FrequencyDomainFieldSweepSampleArtifact, KittelFitArtifact, KittelFitParameterArtifact,
    KittelFitPointArtifact, ResonanceFitArtifact, ResonanceFitsArtifact, ServerArtifactExecution,
    ServerArtifactReference, ServerArtifactSource, ServerArtifactStatus, ServerArtifactTopology,
    ServerArtifactUnits,
};
pub use orchestrator::{run_path_or_single, SingleKSolver};
pub use parametric_tracking::{
    check_switching_boundary, minimal_rotation_so3, solve_rectangular_hungarian_assignment,
    squared_mass_weighted_overlap, track_parametric_branches_1d, track_parametric_sheets_2d,
    transport_mode_vector, ParametricModeSample, ParametricStepSpectrum, ParametricTrackingError,
    PLAQUETTE_HOLONOMY_NONTRIVIAL_KIND, PLAQUETTE_INCOMPLETE_KIND,
};
pub use path::expand_k_sampling;
pub use response_block_real::{
    build_field_driven_response_sweep_artifact, solve_block_real_harmonic_response,
    solve_field_driven_block_real_sweep, solve_field_driven_block_real_sweep_with_interrupt,
    BlockRealHarmonicSolution, BlockRealHarmonicSystem, BlockRealHarmonicTemplate,
    BlockRealSweepReuseProvenance, BlockRealWarmStartProvenance, FieldDrivenBlockRealResponsePoint,
    FieldDrivenBlockRealSweepOutcome, FieldDrivenResponseSweepArtifact,
    FieldDrivenResponseSweepPointArtifact, ResponseExcitationProvenanceArtifact,
    TangentLeakageDiagnosticArtifact,
};
pub use tracking::track_branches;
pub use types::{
    EigenSolverModel, K0KittelPeriodicAirboxDemagMetrics, KSampleDescriptor,
    ModalObjectParticipation, ModalParticipationAvailability, ModalParticipationFractions,
    ModalParticipationMeshContext, ModalParticipationObjectMarkerMembership,
    ModalParticipationObservable, ModalParticipationProvenance,
    ModalParticipationSourceMeshIdentity, ModalParticipationUnavailable,
    ModalParticipationUnavailableDetail, PathSolveResult, SingleKModeResult, SingleKSolveResult,
    TrackedBranch, TrackedBranchPoint, MODAL_PARTICIPATION_DEFINITION_ID,
};
