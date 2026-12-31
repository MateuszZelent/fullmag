//! Separation of implementation validation status vs simulation applicability.

use serde::{Deserialize, Serialize};

/// Independent verification status of the model's mathematical implementation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ImplementationValidationStatus {
    VerifiedPublicationReproduction,
    AnalyticalLimitTested,
    Unverified,
}

/// Physical compatibility of an analytical model against a specific simulation's
/// geometry, material parameters, boundary conditions, and active interactions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ApplicabilityStatus {
    Compatible,
    Approximation,
    OutsideValidityRange,
    Incompatible,
    Unknown,
}

/// Optional metadata extracted from a simulation dataset / ProblemIR used to assess
/// whether an analytical model's physical assumptions match the simulation.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SimulationContextMetadata {
    /// e.g. `"thin_film"`, `"nanodisk"`, `"nanowire"`, `"multilayer"`, `"bulk"`, `"arbitrary_3d"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thickness_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lateral_size_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ms_a_per_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aex_j_per_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dmi_ind_j_per_m2: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dmi_bulk_j_per_m2: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ku_j_per_m3: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alpha: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_field_t: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_polar_angle_deg: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spatially_uniform_ground_state: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub demag_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exchange_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub periodic_in_plane: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_k_rad_per_m: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SimulationApplicabilityReport {
    pub status: ApplicabilityStatus,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checked_assumptions: Vec<String>,
}

impl SimulationApplicabilityReport {
    pub fn unknown(reason: impl Into<String>) -> Self {
        Self {
            status: ApplicabilityStatus::Unknown,
            reasons: vec![reason.into()],
            checked_assumptions: Vec::new(),
        }
    }
}
