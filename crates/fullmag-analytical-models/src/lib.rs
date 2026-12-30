//! Pure-Rust analytical micromagnetic model library (ADR 0096).
//!
//! Intentionally decoupled from FDM/FEM solvers, CUDA, HTTP, and SQLite so it
//! powers both Fullmag API v2 (`crates/fullmag-api`) and the lightweight PyO3
//! wheel (`crates/fullmag-analytical-py` -> `pip install "fullmag[analytical]"`).

pub mod compatibility;
pub mod fitting;
pub mod manifest;
pub mod models;
pub mod quantities;
pub mod registry;

pub use compatibility::{
    ApplicabilityStatus, ImplementationValidationStatus, SimulationApplicabilityReport,
    SimulationContextMetadata,
};
pub use fitting::{
    FitParameterSpec, FitRequest, FitResult, ValidateRequest, ValidateResult,
};
pub use manifest::{
    AnalyticalModelCategory, AnalyticalModelError, AnalyticalModelManifest, EquationDoc,
    ForbiddenCompositionRule, ModelCapabilities, ModelDocumentation, ModelExtensionDescriptor,
    ModelFormulationDescriptor, ParameterDescriptor, PresetReferencePoint, PublicationCitation,
    PublicationPreset, ScientificModelProvenance,
};
pub use quantities::{
    build_axis_sample_ids, build_sample_ids, AnalyticalQuantityDescriptor, AnalyticalQuantityKind,
    AxisSamplingSpec, EvaluateRequest, EvaluateResult, EvaluatedBranch, EvaluatedGrid2D,
    EvaluatedQuantityPayload, SamplingSpec,
};
pub use registry::{AnalyticalModel, AnalyticalModelRegistry};

/// Implementation version recorded in immutable scientific provenance.
pub const IMPLEMENTATION_VERSION: &str =
    concat!("fullmag-analytical-models/", env!("CARGO_PKG_VERSION"));
