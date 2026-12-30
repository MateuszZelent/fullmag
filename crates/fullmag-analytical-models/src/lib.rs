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
pub mod restoration;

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
pub use restoration::{
    assess_saved_model_record, SavedModelCompatibilityReport, SavedModelCompatibilityStatus,
    SavedModelRecordInput,
};

/// Canonical contract version disambiguating physical definitions, parameter schemas,
/// and restoration compatibility across Fullmag analytical models.
pub const ANALYTICAL_CONTRACT_VERSION: &str = "fullmag.analytical_model_contract.v2";

/// Legacy pre-disambiguation contract marker for records saved before v2 contract versioning.
pub const LEGACY_ANALYTICAL_CONTRACT_VERSION_V1: &str = "fullmag.analytical_model_contract.v1";

/// Implementation version recorded in immutable scientific provenance.
pub const IMPLEMENTATION_VERSION: &str = "fullmag-analytical-models/0.2.0";
