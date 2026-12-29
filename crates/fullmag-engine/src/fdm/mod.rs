//! Finite-difference micromagnetics engine.
//!
//! This module owns the Rust FDM reference implementation. Shared physics
//! contracts live under `fdm/shared`; CPU execution lives under `fdm/cpu`.

pub mod cpu;
pub(crate) mod demo;
pub mod oracle;
pub mod shared;

pub use demo::{run_reference_exchange_demo, ReferenceDemoReport};
pub use oracle::constant_z_field_llg_from_positive_x;

pub use cpu::elastodynamics::{
    step_dp45_hermite_coupled, step_rk23_hermite_coupled, CoupledMechanicsTarget,
    CoupledMultirateStepConfig, CoupledMultirateStepOutcome, FdmCpuElastodynamicsEngine,
    FdmV22Telemetry, MechanicalEnergySummary, MultilayerMagneticMapping, ReconstructedCellMechanics,
    SingleGridMagneticMapping, StaggeredMechanicalState,
};
pub use cpu::fft::{
    compute_newell_kernel_spectra, compute_newell_kernel_spectra_thin_film_2d,
    compute_periodic_newell_kernel_spectra, try_compute_newell_kernel_spectra,
    try_compute_periodic_newell_kernel_spectra, DemagKernelSpectra, FftWorkspace,
    FftWorkspaceTelemetry, FDM_FFT_WORKSPACE_TELEMETRY_SCHEMA_VERSION,
};

pub use shared::exchange_operator::{
    build_exchange_operator, first_decoupled_connection, harmonic_exchange, ExchangeFaces,
    ExchangeOperator, ExchangeOperatorInputs, ExchangePairMode, ExchangePairRule,
};
pub use shared::problem::{DmiCutCellGeometry, ExchangeLlgProblem};

/// Maximum RK23 RHS evaluations for the canonical adaptive CPU oracle workload.
///
/// The gate allows five percent over the measured 2,364-evaluation baseline.
pub const FDM_CPU_ADAPTIVE_RK23_MAX_RHS_EVALS_TO_ORACLE: u32 = 2_483;
/// Maximum RK45 RHS evaluations for the canonical adaptive CPU oracle workload.
///
/// The gate allows five percent over the measured 128-evaluation baseline.
pub const FDM_CPU_ADAPTIVE_RK45_MAX_RHS_EVALS_TO_ORACLE: u32 = 135;

pub use cpu::state::{
    Abm3CheckpointHistoryV1, AbmHistory, AbmHistorySoA, AdaptiveAttemptDecision,
    AdaptiveAttemptReason, AdaptiveAttemptRecord, ExchangeLlgState, ExchangeLlgStateSoA,
    FdmCpuSolverCheckpointV1, FdmCpuStateCopyTelemetry, IntegratorBuffers, SolverSession,
    FDM_CPU_SOLVER_CHECKPOINT_SCHEMA_VERSION, MAX_ADAPTIVE_ATTEMPT_RECORDS,
};
pub use shared::observables::{
    Abm3StepTelemetry, EffectiveFieldObservables, RhsEvaluation, StepReport,
    FDM_ABM3_STEP_TELEMETRY_SCHEMA_VERSION,
};

pub use shared::VectorFieldSoA;

pub use shared::terms::{
    CubicAnisotropyConfig, DriveTimeFunction, EffectiveFieldTerms, FieldTime, MagnetoelasticTermConfig,
    OerstedCylinderConfig, RegionalFieldDriveTerm, SlonczewskiFormula, SlonczewskiSttConfig, SotConfig, SotFormula,
    UniaxialAnisotropyConfig, ZhangLiFormula, ZhangLiSttConfig,
};
pub use cpu::llb::{
    brillouin_function, inv_brillouin_over_m, llb_damping_params, llb_longitudinal_field,
    llb_rhs_at, BOLTZMANN_J_PER_K,
};
pub use shared::types::{
    neighbor_index, AdaptiveStepConfig, AdaptiveStepController, AdaptiveStepDecision, AxisBoundary,
    CellSize, CoupledImexArk2Stage, CoupledImexArk2Tableau, EngineError, EngineErrorCode,
    EvaluationRequest, ExternalStageTerms, FdmBoundaryPolicy, FdmDemagBoundary, GridShape,
    LlbConfig, LlgConfig, MaterialParameters, ProjectionPolicy, ResolvedFdmPeriodicWorkspace,
    Result, TimeIntegrator, TransportStageErrorBudget, VdwExchangeConfig, VdwExchangeMonotonicity,
    BOHR_MAGNETON_J_PER_T, FDM_ADAPTIVE_CONTROLLER_MAX_REJECTED_ATTEMPTS,
    FDM_ADAPTIVE_CONTROLLER_POLICY_VERSION, FDM_RK_PROJECTION_REALIZATION_VERSION,
    FDM_RK_PROJECTION_UNPROJECTED_REALIZATION_VERSION,
};
