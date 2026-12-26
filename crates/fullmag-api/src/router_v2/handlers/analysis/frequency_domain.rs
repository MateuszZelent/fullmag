//! Frequency-domain analysis family manifest and artifact resource endpoints.

use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::{Path as FsPath, PathBuf},
    sync::Arc,
};

use axum::extract::{Path, Query, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use utoipa::{IntoParams, PartialSchema, ToSchema};

use crate::artifacts::{
    read_json_artifact_value, require_current_live_artifact_dir, try_resolve_artifact_path,
};
use crate::error::ApiError;
use crate::types::{AppState, SessionStateResponse};

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainAvailabilitySummaryResource {
    pub status: String,
    pub study_kind: String,
    pub driven_response_available: bool,
    pub modal_solver_available: bool,
    pub static_periodic_response_available: bool,
    pub floquet_modal_available: bool,
    pub floquet_response_available: bool,
    pub dynamic_demag_k_available: bool,
    pub gpu_available: bool,
    pub reason: String,
    pub diagnostics_json: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainCapabilityEntryResource {
    pub status: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainModalCapabilitiesResource {
    pub reference_cpu: FrequencyDomainCapabilityEntryResource,
    pub production_cpu: FrequencyDomainCapabilityEntryResource,
    pub production_gpu: FrequencyDomainCapabilityEntryResource,
    pub k_path: FrequencyDomainCapabilityEntryResource,
    pub mode_tracking: FrequencyDomainCapabilityEntryResource,
    pub mode_field_payload: FrequencyDomainCapabilityEntryResource,
    pub linewidths: FrequencyDomainCapabilityEntryResource,
    pub absorption_from_modes: FrequencyDomainCapabilityEntryResource,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainBoundaryCapabilitiesResource {
    pub static_periodic: FrequencyDomainCapabilityEntryResource,
    pub floquet_modal: FrequencyDomainCapabilityEntryResource,
    pub floquet_response: FrequencyDomainCapabilityEntryResource,
    pub periodic_pair_diagnostics: FrequencyDomainCapabilityEntryResource,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainDemagCapabilitiesResource {
    pub static_periodic_pbc: FrequencyDomainCapabilityEntryResource,
    pub floquet_dynamic_k: FrequencyDomainCapabilityEntryResource,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainDispersionCapabilitiesResource {
    pub reference_cpu: FrequencyDomainCapabilityEntryResource,
    pub production_cpu: FrequencyDomainCapabilityEntryResource,
    pub production_cpu_gamma_k_path: FrequencyDomainCapabilityEntryResource,
    pub production_gpu: FrequencyDomainCapabilityEntryResource,
    pub k_path: FrequencyDomainCapabilityEntryResource,
    pub branch_tracking: FrequencyDomainCapabilityEntryResource,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainValidationCapabilitiesResource {
    pub fmr_k0: FrequencyDomainCapabilityEntryResource,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainResponseCapabilitiesResource {
    pub magnetic_cpu: FrequencyDomainCapabilityEntryResource,
    pub magnetic_gpu: FrequencyDomainCapabilityEntryResource,
    pub frequency_sweep: FrequencyDomainCapabilityEntryResource,
    pub mode_projected: FrequencyDomainCapabilityEntryResource,
    pub magnetoelastic_quasistatic: FrequencyDomainCapabilityEntryResource,
    pub magnetoelastic_elastodynamic: FrequencyDomainCapabilityEntryResource,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainVisualizationCapabilitiesResource {
    pub modal_spectrum_chart: FrequencyDomainCapabilityEntryResource,
    pub modal_dispersion_chart: FrequencyDomainCapabilityEntryResource,
    pub mode_table: FrequencyDomainCapabilityEntryResource,
    pub mode_3d_overlay: FrequencyDomainCapabilityEntryResource,
    pub response_sweep_chart: FrequencyDomainCapabilityEntryResource,
    pub response_field_3d_overlay: FrequencyDomainCapabilityEntryResource,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainCapabilitySnapshotResource {
    pub schema_version: String,
    pub modal: FrequencyDomainModalCapabilitiesResource,
    pub boundary: FrequencyDomainBoundaryCapabilitiesResource,
    pub demag: FrequencyDomainDemagCapabilitiesResource,
    pub dispersion: FrequencyDomainDispersionCapabilitiesResource,
    pub validation: FrequencyDomainValidationCapabilitiesResource,
    pub response: FrequencyDomainResponseCapabilitiesResource,
    pub visualization: FrequencyDomainVisualizationCapabilitiesResource,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainManifestResource {
    pub schema_version: String,
    pub existing_frequency_response_namespace_preserved: bool,
    pub family_namespace: String,
    pub eigen_namespace: String,
    pub response: FrequencyDomainAvailabilitySummaryResource,
    pub eigenmodes: FrequencyDomainAvailabilitySummaryResource,
    pub floquet_nonzero_k_response_supported: bool,
    pub floquet_nonzero_k_demag_supported: bool,
    pub capabilities: FrequencyDomainCapabilitySnapshotResource,
    pub response_progress: Option<FrequencyDomainSweepProgressResource>,
    pub response_cancel_requested: Option<FrequencyDomainSweepProgressResource>,
    pub result_manifest: Option<FrequencyDomainJsonArtifactResource>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FrequencyDomainArtifactGenerationStatus {
    /// Legacy artifact without a generation commit; content is not membership-verified.
    LegacyUnverified,
    /// Exact member bytes match the commit, but no declared owner is bound to this request.
    MemberVerifiedUnbound,
    /// Exact member bytes match the commit and the declared run and stage match this request.
    MemberVerifiedOwnerBound,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainJsonArtifactResource {
    pub schema_version: String,
    pub status: String,
    pub artifact_path: String,
    pub resource_key: String,
    pub payload: Option<FrequencyDomainJsonArtifactPayload>,
    /// Content-addressed revision of the immutable JSON artifact bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// Committed publication containing this member; only consumed member bytes are verified.
    /// Absent for legacy artifacts without a generation receipt, which remain unverified.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation_id: Option<String>,
    /// Verification state for a returned artifact member.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation_status: Option<FrequencyDomainArtifactGenerationStatus>,
    /// SHA-256 digest of the immutable JSON artifact bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_digest: Option<String>,
    /// Opaque identity of the canonical artifact directory shared by its files.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artifact_set_id: Option<String>,
    /// Actual session that owns the current immutable artifact directory.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Actual run that owns the current immutable artifact directory.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// Actual stage that published the artifact, when available in live state.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stage_id: Option<String>,
    /// Runtime mesh generation bound to the publishing stage.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh_generation_id: Option<String>,
    pub missing_reason: Option<String>,
}

/// Typed control-plane payloads published by the frequency-domain artifact
/// family.  The enum is intentionally untagged so the JSON body remains
/// backward compatible with the existing artifact files: the artifact's
/// `schema_version` remains the discriminator on the wire.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(untagged)]
pub enum FrequencyDomainJsonArtifactPayload {
    Manifest(FrequencyDomainManifestArtifactPayload),
    SpectrumV3(FrequencyDomainSpectrumV3ArtifactPayload),
    Spectrum(FrequencyDomainSpectrumArtifactPayload),
    FourierSpectrum(FrequencyDomainFourierSpectrumArtifactPayload),
    Branches(FrequencyDomainBranchesArtifactPayload),
    FieldSweep(FrequencyDomainFieldSweepArtifactPayload),
    Diagnostics(FrequencyDomainDiagnosticsArtifactPayload),
    Mode(FrequencyDomainModeArtifactPayload),
    ResponseSweep(FrequencyDomainResponseSweepArtifactPayload),
    ResponsePoint(FrequencyDomainResponsePointPayload),
    FmrPeaks(FrequencyDomainFmrPeaksArtifactPayload),
    ResonanceFits(FrequencyDomainResonanceFitsArtifactPayload),
    KittelFit(FrequencyDomainKittelFitArtifactPayload),
}

/// Forward-compatible JSON members preserved beside the documented payload
/// fields. Its schema deliberately permits arbitrary values.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FrequencyDomainArtifactExtras(pub BTreeMap<String, Value>);

impl PartialSchema for FrequencyDomainArtifactExtras {
    fn schema() -> utoipa::openapi::RefOr<utoipa::openapi::schema::Schema> {
        utoipa::openapi::ObjectBuilder::new()
            .additional_properties(Some(
                utoipa::openapi::schema::AdditionalProperties::FreeForm(true),
            ))
            .into()
    }
}

impl ToSchema for FrequencyDomainArtifactExtras {}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainManifestArtifactPayload {
    pub schema_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub analysis_family: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub study_product: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub solve_succeeded: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fields_available: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spectrum_completeness: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_complete: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub candidate_identity: Option<FrequencyDomainCandidateIdentityPayload>,
    #[serde(flatten)]
    pub extra: FrequencyDomainArtifactExtras,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainSpectrumArtifactPayload {
    pub schema_version: String,
    pub samples: Vec<FrequencyDomainSpectrumSamplePayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub solve_succeeded: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fields_available: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spectrum_completeness: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_complete: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub candidate_identity: Option<FrequencyDomainCandidateIdentityPayload>,
    #[serde(flatten)]
    pub extra: FrequencyDomainArtifactExtras,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainFourierSpectrumModePayload {
    pub mode_index: u64,
    pub frequency_hz: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frequency_imag_hz: Option<f64>,
    pub intensity_total: Vec<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intensity_by_component: Option<BTreeMap<String, Vec<f64>>>,
    #[serde(flatten)]
    pub extra: FrequencyDomainArtifactExtras,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainFourierSpectrumArtifactPayload {
    pub schema_version: String,
    pub weighting: String,
    pub components: Vec<String>,
    pub k_vectors_rad_per_m: Vec<[f64; 3]>,
    pub modes: Vec<FrequencyDomainFourierSpectrumModePayload>,
    #[serde(flatten)]
    pub extra: FrequencyDomainArtifactExtras,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainCandidateIdentityPayload {
    pub schema_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh_generation_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topology_fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub equilibrium_artifact_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    #[schema(value_type = Object)]
    pub source_identity: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainSpectrumSamplePayload {
    /// Stable sample identity; `sample_index` is presentation order only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_index: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modes: Option<Vec<FrequencyDomainSpectrumModePayload>>,
    #[serde(flatten)]
    pub extra: FrequencyDomainArtifactExtras,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainSpectrumModePayload {
    /// Stable mode identity within a spectrum sample.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_mode_index: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frequency_hz: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frequency_real_hz: Option<f64>,
    /// Dimensionless phonon participation / hybridization index chi_ph in [0, 1].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_hybridization_index: Option<f64>,
    #[serde(flatten)]
    pub extra: FrequencyDomainArtifactExtras,
}

/// Per-object modal-spectrum contract. Unlike `eigen_spectrum.v2`, this
/// version owns stable sample/mode identities and component participation.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainSpectrumV3ArtifactPayload {
    pub schema_version: String,
    pub samples: Vec<FrequencyDomainSpectrumV3SamplePayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub solve_succeeded: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fields_available: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spectrum_completeness: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_complete: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub candidate_identity: Option<FrequencyDomainCandidateIdentityPayload>,
    #[serde(flatten)]
    pub extra: FrequencyDomainArtifactExtras,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainSpectrumV3SamplePayload {
    pub sample_id: String,
    pub sample_index: u64,
    pub modes: Vec<FrequencyDomainSpectrumV3ModePayload>,
    #[serde(flatten)]
    pub extra: FrequencyDomainArtifactExtras,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainSpectrumV3ModePayload {
    pub mode_id: String,
    pub raw_mode_index: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch_id: Option<u64>,
    pub frequency_hz: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode_field_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode_field_resource_key: Option<String>,
    /// Explicit availability; absent values use legacy reference checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_field_available: Option<bool>,
    /// Missing solver evidence remains unavailable, never an inferred zero.
    pub residual_relative_l2: Option<f64>,
    pub component_participation: FrequencyDomainModalParticipationPayload,
    /// Dimensionless phonon participation / hybridization index chi_ph in [0, 1].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_hybridization_index: Option<f64>,
    #[serde(flatten)]
    pub extra: FrequencyDomainArtifactExtras,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainModalParticipationPayload {
    pub schema_version: String,
    pub definition_id: String,
    pub status: FrequencyDomainModalParticipationStatus,
    pub quantity_id: String,
    pub quantity_symbol: String,
    pub unit: String,
    pub component_basis: String,
    pub integration_method: String,
    pub qualification: String,
    pub provenance: FrequencyDomainModalParticipationProvenancePayload,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub global: Option<FrequencyDomainModalParticipationFractionsPayload>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<FrequencyDomainModalObjectParticipationPayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<FrequencyDomainModalParticipationUnavailablePayload>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FrequencyDomainModalParticipationStatus {
    Ready,
    Unavailable,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainModalParticipationProvenancePayload {
    pub solver_device: String,
    pub observable_lane: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_mesh_identity: Option<FrequencyDomainModeSourceMeshIdentityPayload>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainModalParticipationFractionsPayload {
    pub total: f64,
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainModalObjectParticipationPayload {
    pub object_id: String,
    pub total_fraction: f64,
    pub components: FrequencyDomainModalParticipationFractionsPayload,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainModalParticipationUnavailablePayload {
    pub reason_code: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainBranchesArtifactPayload {
    pub schema_version: String,
    pub branches: Vec<FrequencyDomainBranchPayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diagnostics: Option<FrequencyDomainTrackingDiagnosticsPayload>,
    #[serde(flatten)]
    pub extra: FrequencyDomainArtifactExtras,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainBranchPayload {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub points: Option<Vec<FrequencyDomainBranchPointPayload>>,
    #[serde(flatten)]
    pub extra: FrequencyDomainArtifactExtras,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainBranchPointPayload {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_index: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_mode_index: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frequency_hz: Option<f64>,
    /// Dimensionless phonon participation / hybridization index chi_ph in [0, 1].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_hybridization_index: Option<f64>,
    #[serde(flatten)]
    pub extra: FrequencyDomainArtifactExtras,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainTrackingDiagnosticsPayload {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tracking_score_source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modal_overlap_available: Option<bool>,
    #[serde(flatten)]
    pub extra: FrequencyDomainArtifactExtras,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainFieldSweepAxisPayload {
    pub kind: String,
    pub coordinate: String,
    pub unit: String,
    pub display_conversions: Vec<FrequencyDomainFieldSweepDisplayConversionPayload>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainFieldSweepDisplayConversionPayload {
    pub name: String,
    pub unit: String,
    pub scale: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainFieldSweepSourcePayload {
    pub kind: String,
    pub artifact: String,
    pub revision: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainFieldSweepUnitsPayload {
    pub frequency: String,
    pub angular_frequency: String,
    pub bias_field: String,
    pub bias_field_display: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_amplitude: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub linewidth: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub q_factor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub covariance: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainFieldSweepTopologyPayload {
    pub mesh_id: String,
    pub topology_revision: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topology_fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh_generation_id: Option<String>,
    pub indexing: String,
    pub sample_axis: String,
    pub mode_axis: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_count: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainFieldSweepExecutionPayload {
    pub backend: String,
    pub device: String,
    pub precision: String,
    pub execution_mode: String,
    pub engine: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub implementation_id: Option<String>,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_used: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainFieldSweepReferencePayload {
    pub relation: String,
    pub artifact: String,
    pub revision: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainFieldSweepModePayload {
    pub sample_id: String,
    pub mode_id: String,
    pub raw_mode_index: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch_id: Option<u64>,
    pub frequency_hz: f64,
    pub angular_frequency_rad_per_s: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode_artifact_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode_field_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode_field_resource_key: Option<String>,
    /// Explicit availability; absent values use legacy reference checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_field_available: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub residual_relative_l2: Option<f64>,
    pub source_revision: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field_status: Option<String>,
    pub status: String,
    #[serde(flatten)]
    pub extra: FrequencyDomainArtifactExtras,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainFieldSweepArtifactPayload {
    pub schema_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<FrequencyDomainFieldSweepSourcePayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artifact_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stage_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub complete: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interrupted: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_sample_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completed_sample_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scan_axis: Option<FrequencyDomainFieldSweepAxisPayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub units: Option<FrequencyDomainFieldSweepUnitsPayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topology: Option<FrequencyDomainFieldSweepTopologyPayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_execution: Option<FrequencyDomainFieldSweepExecutionPayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_execution: Option<FrequencyDomainFieldSweepExecutionPayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub samples: Option<Vec<FrequencyDomainFieldSweepSamplePayload>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cross_artifact_refs: Option<Vec<FrequencyDomainFieldSweepReferencePayload>>,
    #[serde(flatten)]
    pub extra: FrequencyDomainArtifactExtras,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainFieldSweepSamplePayload {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_index: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bias_field_a_per_m: Option<[f64; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bias_field_mu0_t: Option<[f64; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scan_axis: Option<FrequencyDomainFieldSweepAxisPayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub equilibrium_artifact_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub linearization_state_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operator_input_signature_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topology: Option<FrequencyDomainFieldSweepTopologyPayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch_ids: Option<Vec<u64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modes: Option<Vec<FrequencyDomainFieldSweepModePayload>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    #[serde(flatten)]
    pub extra: FrequencyDomainArtifactExtras,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainDiagnosticsArtifactPayload {
    pub schema_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub complete: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interrupted: Option<bool>,
    #[serde(flatten)]
    pub extra: FrequencyDomainArtifactExtras,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainModeSourceMeshIdentityPayload {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh_generation_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh_revision: Option<u64>,
    pub topology_fingerprint: String,
    pub indexing: String,
    pub node_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainModeArtifactPayload {
    pub schema_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_index: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_mode_index: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frequency_hz: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_id: Option<u64>,
    /// Dimensionless phonon participation / hybridization index chi_ph in [0, 1].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_hybridization_index: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub component_basis: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_mesh_identity: Option<FrequencyDomainModeSourceMeshIdentityPayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_spectrum_revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub solve_succeeded: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fields_available: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spectrum_completeness: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_complete: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub candidate_identity: Option<FrequencyDomainCandidateIdentityPayload>,
    #[serde(flatten)]
    pub extra: FrequencyDomainArtifactExtras,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainResponseSweepArtifactPayload {
    pub schema_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub complete: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interrupted: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub points: Option<Vec<FrequencyDomainResponsePointPayload>>,
    #[serde(flatten)]
    pub extra: FrequencyDomainArtifactExtras,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainResponsePointPayload {
    /// Stable response-point identity; `frequency_index` is presentation order only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub point_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frequency_index: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frequency_hz: Option<f64>,
    /// Dimensionless phonon participation / hybridization index chi_ph in [0, 1].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_hybridization_index: Option<f64>,
    #[serde(flatten)]
    pub extra: FrequencyDomainArtifactExtras,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainFmrPeaksArtifactPayload {
    pub schema_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub complete: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interrupted: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peaks: Option<Vec<FrequencyDomainFmrPeakPayload>>,
    #[serde(flatten)]
    pub extra: FrequencyDomainArtifactExtras,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainFmrPeakPayload {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peak_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frequency_hz: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(flatten)]
    pub extra: FrequencyDomainArtifactExtras,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainResonanceFitsArtifactPayload {
    pub schema_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub complete: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fits: Option<Vec<FrequencyDomainResonanceFitPayload>>,
    #[serde(flatten)]
    pub extra: FrequencyDomainArtifactExtras,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainResonanceFitPayload {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fit_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peak_frequency_hz: Option<f64>,
    #[serde(flatten)]
    pub extra: FrequencyDomainArtifactExtras,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainKittelFitArtifactPayload {
    pub schema_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub complete: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub validation_status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub points: Option<Vec<FrequencyDomainKittelFitPointPayload>>,
    #[serde(flatten)]
    pub extra: FrequencyDomainArtifactExtras,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainKittelFitPointPayload {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub solved_frequency_hz: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relative_frequency_error: Option<f64>,
    #[serde(flatten)]
    pub extra: FrequencyDomainArtifactExtras,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainTextArtifactResource {
    pub schema_version: String,
    pub status: String,
    pub artifact_path: String,
    pub resource_key: String,
    pub content_type: String,
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// Committed publication containing this member; only consumed member bytes are verified.
    /// Absent for legacy artifacts without a generation receipt, which remain unverified.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation_id: Option<String>,
    /// Verification state for a returned artifact member.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation_status: Option<FrequencyDomainArtifactGenerationStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_digest: Option<String>,
    /// Opaque identity of the canonical artifact directory shared by its files.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artifact_set_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stage_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh_generation_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path_metadata: Option<FrequencyDomainKPathMetadataResource>,
    pub missing_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainKPathMetadataResource {
    pub sampling: FrequencyDomainKPathSamplingResource,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainKPathSamplingResource {
    pub kind: String,
    pub points: Vec<FrequencyDomainKPathControlPointResource>,
    pub samples_per_segment: Vec<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub closed: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainKPathControlPointResource {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[schema(min_items = 3, max_items = 3)]
    pub k_vector: [f64; 3],
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainFieldResource {
    pub schema_version: String,
    pub status: String,
    pub field_id: String,
    pub artifact_path: String,
    pub resource_key: String,
    /// Content-addressed revision of the returned field metadata and immutable payload member.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// SHA-256 digest of the field metadata and exact payload member identity.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_digest: Option<String>,
    /// Committed publication containing this exact field member; absent for legacy artifacts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation_id: Option<String>,
    /// Membership verification state for the returned field member.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation_status: Option<FrequencyDomainArtifactGenerationStatus>,
    pub source_family: String,
    pub quantity: String,
    pub value_kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub component_basis: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub component_count: Option<u64>,
    pub components: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payload_encoding: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binary_layout: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub complex_pair_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payload_value_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub storage_format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zarr_store_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zarr_array_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zarr_chunk_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zarr_dtype: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zarr_shape: Option<Vec<u64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zarr_chunk_shape: Option<Vec<u64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zarr_compressor: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compatibility_binary_payload_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tangent_field_payload_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tangent_payload_encoding: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tangent_value_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tangent_component_basis: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tangent_component_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tangent_components: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tangent_complex_pair_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tangent_payload_value_count: Option<u64>,
    pub available_views: Vec<String>,
    pub default_view: String,
    pub default_phase_rad: Option<f64>,
    pub missing_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FrequencyDomainSweepProgressResource {
    pub schema_version: String,
    pub status: String,
    pub state: String,
    pub complete: bool,
    pub total_frequency_points: u64,
    pub completed_frequency_points: u64,
    pub written_frequency_point_artifacts: u64,
    pub current_frequency_hz: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frequency_min_hz: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frequency_max_hz: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub demag_mode: Option<String>,
    pub partial_artifacts_available: bool,
    pub latest_artifact_manifest_path: Option<String>,
    pub missing_reason: Option<String>,
    pub progress_json: Option<String>,
}

impl From<fullmag_runner::FrequencyDomainAvailabilitySummary>
    for FrequencyDomainAvailabilitySummaryResource
{
    fn from(value: fullmag_runner::FrequencyDomainAvailabilitySummary) -> Self {
        Self {
            status: value.status,
            study_kind: value.study_kind,
            driven_response_available: value.driven_response_available,
            modal_solver_available: value.modal_solver_available,
            static_periodic_response_available: value.static_periodic_response_available,
            floquet_modal_available: value.floquet_modal_available,
            floquet_response_available: value.floquet_response_available,
            dynamic_demag_k_available: value.dynamic_demag_k_available,
            gpu_available: value.gpu_available,
            reason: value.reason,
            diagnostics_json: value.diagnostics_json,
        }
    }
}

impl From<fullmag_runner::FrequencyDomainCapabilityEntry>
    for FrequencyDomainCapabilityEntryResource
{
    fn from(value: fullmag_runner::FrequencyDomainCapabilityEntry) -> Self {
        Self {
            status: value.status,
            reason: value.reason,
        }
    }
}

impl From<fullmag_runner::FrequencyDomainModalCapabilities>
    for FrequencyDomainModalCapabilitiesResource
{
    fn from(value: fullmag_runner::FrequencyDomainModalCapabilities) -> Self {
        Self {
            reference_cpu: value.reference_cpu.into(),
            production_cpu: value.production_cpu.into(),
            production_gpu: value.production_gpu.into(),
            k_path: value.k_path.into(),
            mode_tracking: value.mode_tracking.into(),
            mode_field_payload: value.mode_field_payload.into(),
            linewidths: value.linewidths.into(),
            absorption_from_modes: value.absorption_from_modes.into(),
        }
    }
}

impl From<fullmag_runner::FrequencyDomainBoundaryCapabilities>
    for FrequencyDomainBoundaryCapabilitiesResource
{
    fn from(value: fullmag_runner::FrequencyDomainBoundaryCapabilities) -> Self {
        Self {
            static_periodic: value.static_periodic.into(),
            floquet_modal: value.floquet_modal.into(),
            floquet_response: value.floquet_response.into(),
            periodic_pair_diagnostics: value.periodic_pair_diagnostics.into(),
        }
    }
}

impl From<fullmag_runner::FrequencyDomainDemagCapabilities>
    for FrequencyDomainDemagCapabilitiesResource
{
    fn from(value: fullmag_runner::FrequencyDomainDemagCapabilities) -> Self {
        Self {
            static_periodic_pbc: value.static_periodic_pbc.into(),
            floquet_dynamic_k: value.floquet_dynamic_k.into(),
        }
    }
}

impl From<fullmag_runner::FrequencyDomainDispersionCapabilities>
    for FrequencyDomainDispersionCapabilitiesResource
{
    fn from(value: fullmag_runner::FrequencyDomainDispersionCapabilities) -> Self {
        Self {
            reference_cpu: value.reference_cpu.into(),
            production_cpu: value.production_cpu.into(),
            production_cpu_gamma_k_path: value.production_cpu_gamma_k_path.into(),
            production_gpu: value.production_gpu.into(),
            k_path: value.k_path.into(),
            branch_tracking: value.branch_tracking.into(),
        }
    }
}

impl From<fullmag_runner::FrequencyDomainValidationCapabilities>
    for FrequencyDomainValidationCapabilitiesResource
{
    fn from(value: fullmag_runner::FrequencyDomainValidationCapabilities) -> Self {
        Self {
            fmr_k0: value.fmr_k0.into(),
        }
    }
}

impl From<fullmag_runner::FrequencyDomainResponseCapabilities>
    for FrequencyDomainResponseCapabilitiesResource
{
    fn from(value: fullmag_runner::FrequencyDomainResponseCapabilities) -> Self {
        Self {
            magnetic_cpu: value.magnetic_cpu.into(),
            magnetic_gpu: value.magnetic_gpu.into(),
            frequency_sweep: value.frequency_sweep.into(),
            mode_projected: value.mode_projected.into(),
            magnetoelastic_quasistatic: value.magnetoelastic_quasistatic.into(),
            magnetoelastic_elastodynamic: value.magnetoelastic_elastodynamic.into(),
        }
    }
}

impl From<fullmag_runner::FrequencyDomainVisualizationCapabilities>
    for FrequencyDomainVisualizationCapabilitiesResource
{
    fn from(value: fullmag_runner::FrequencyDomainVisualizationCapabilities) -> Self {
        Self {
            modal_spectrum_chart: value.modal_spectrum_chart.into(),
            modal_dispersion_chart: value.modal_dispersion_chart.into(),
            mode_table: value.mode_table.into(),
            mode_3d_overlay: value.mode_3d_overlay.into(),
            response_sweep_chart: value.response_sweep_chart.into(),
            response_field_3d_overlay: value.response_field_3d_overlay.into(),
        }
    }
}

impl From<fullmag_runner::FrequencyDomainCapabilitySnapshot>
    for FrequencyDomainCapabilitySnapshotResource
{
    fn from(value: fullmag_runner::FrequencyDomainCapabilitySnapshot) -> Self {
        Self {
            schema_version: value.schema_version,
            modal: value.modal.into(),
            boundary: value.boundary.into(),
            demag: value.demag.into(),
            dispersion: value.dispersion.into(),
            validation: value.validation.into(),
            response: value.response.into(),
            visualization: value.visualization.into(),
        }
    }
}

impl From<fullmag_runner::FrequencyDomainManifest> for FrequencyDomainManifestResource {
    fn from(value: fullmag_runner::FrequencyDomainManifest) -> Self {
        Self {
            schema_version: value.schema_version,
            existing_frequency_response_namespace_preserved: value
                .existing_frequency_response_namespace_preserved,
            family_namespace: value.family_namespace,
            eigen_namespace: value.eigen_namespace,
            response: value.response.into(),
            eigenmodes: value.eigenmodes.into(),
            floquet_nonzero_k_response_supported: value.floquet_nonzero_k_response_supported,
            floquet_nonzero_k_demag_supported: value.floquet_nonzero_k_demag_supported,
            capabilities: value.capabilities.into(),
            response_progress: None,
            response_cancel_requested: None,
            result_manifest: None,
        }
    }
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/frequency-domain/manifest.v1",
    responses(
        (status = 200, description = "Frequency-domain solver family manifest v1", body = FrequencyDomainManifestResource),
    ),
    tag = "analysis"
)]
pub async fn get_frequency_domain_manifest_v1(
    State(state): State<Arc<AppState>>,
) -> Result<Json<FrequencyDomainManifestResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let mut manifest: FrequencyDomainManifestResource =
        fullmag_runner::frequency_domain_manifest_v1().into();
    manifest.response_progress = response_progress_resource(&state).await.ok();
    manifest.response_cancel_requested = response_cancel_requested_resource(&state).await.ok();
    manifest.result_manifest = frequency_domain_result_manifest_resource(&state).await.ok();
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(manifest))
}

async fn frequency_domain_result_manifest_resource(
    state: &Arc<AppState>,
) -> Result<FrequencyDomainJsonArtifactResource, ApiError> {
    let Json(resource) = json_artifact_resource(
        state,
        "frequency_domain_manifest.v1",
        "frequency_domain/manifest.v1.json",
        "/v2/sessions/current/analysis/frequency-domain/manifest.v1",
    )
    .await?;
    if resource.status == "ready" {
        Ok(resource)
    } else {
        Err(ApiError::not_found(
            "frequency-domain result manifest is missing",
        ))
    }
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/frequency-domain/eigen/spectrum.v2",
    responses((status = 200, description = "Frequency-domain eigen spectrum v2 resource", body = FrequencyDomainJsonArtifactResource)),
    tag = "analysis"
)]
pub async fn get_frequency_domain_eigen_spectrum_v2(
    State(state): State<Arc<AppState>>,
) -> Result<Json<FrequencyDomainJsonArtifactResource>, ApiError> {
    json_artifact_resource(
        &state,
        "frequency_domain_eigen_spectrum.v1",
        "eigen/spectrum.v2.json",
        "/v2/sessions/current/analysis/frequency-domain/eigen/spectrum.v2",
    )
    .await
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/frequency-domain/eigen/spectrum.v3",
    responses((status = 200, description = "Frequency-domain eigen spectrum v3 resource with per-object component participation", body = FrequencyDomainJsonArtifactResource)),
    tag = "analysis"
)]
pub async fn get_frequency_domain_eigen_spectrum_v3(
    State(state): State<Arc<AppState>>,
) -> Result<Json<FrequencyDomainJsonArtifactResource>, ApiError> {
    json_artifact_resource(
        &state,
        "frequency_domain_eigen_spectrum.v3",
        "eigen/spectrum.v3.json",
        "/v2/sessions/current/analysis/frequency-domain/eigen/spectrum.v3",
    )
    .await
}

#[derive(Debug, Clone, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct EigenFourierKQueryParams {
    pub kx: f64,
    pub ky: f64,
    pub kz: f64,
    #[serde(default)]
    pub f_min_hz: Option<f64>,
    #[serde(default)]
    pub f_max_hz: Option<f64>,
    #[serde(default)]
    pub component: Option<String>,
    #[serde(default)]
    pub cluster_tol_hz: Option<f64>,
    #[serde(default)]
    pub generation_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct EigenFourierKQueryCandidate {
    pub mode_index: u64,
    pub mode_id: String,
    pub frequency_hz: f64,
    pub frequency_imag_hz: f64,
    pub weight: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub complex_amplitude_re: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub complex_amplitude_im: Option<f64>,
    pub phase_alignment_rad: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phase_component: Option<String>,
    pub cluster_id: usize,
    pub cluster_size: usize,
    pub cluster_subspace_weight: f64,
    pub field_available: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct EigenFourierKQueryCluster {
    pub cluster_id: usize,
    pub mode_indices: Vec<u64>,
    pub mode_ids: Vec<String>,
    pub center_frequency_hz: f64,
    pub subspace_weight: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subspace_weight_kind: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct EigenFourierKQueryResponse {
    pub schema_version: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation_id: Option<String>,
    pub source_artifact_path: String,
    pub source_schema_version: String,
    pub normalization: String,
    pub sampling_mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exact_evaluation_unavailable_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cluster_subspace_weight_kind: Option<String>,
    pub requested_k_rad_per_m: [f64; 3],
    pub resolved_k_rad_per_m: [f64; 3],
    pub resolved_k_index: usize,
    pub k_distance_rad_per_m: f64,
    pub component: String,
    pub candidates: Vec<EigenFourierKQueryCandidate>,
    pub clusters: Vec<EigenFourierKQueryCluster>,
}

/// Minimal read interface for a generation-pinned Fourier query. Keeping source
/// access separate from evaluation lets local captures and CAS-backed sources
/// share the same numerical path.
pub(crate) trait FourierKQueryArtifactSource {
    fn read_json(&self, artifact_path: &str) -> Result<Option<Value>, ApiError>;
    fn read_bytes(&self, artifact_path: &str) -> Result<Option<Vec<u8>>, ApiError>;
    fn contains_member(&self, artifact_path: &str) -> Result<bool, ApiError>;
    fn generation_id(&self) -> Option<&str>;
    fn ensure_current(&self) -> Result<(), ApiError>;
}

struct LocalFourierKQueryArtifactSource<'a> {
    artifact_dir: &'a FsPath,
    generation: Option<&'a fullmag_runner::artifact_generation::GenerationCapture>,
}

impl FourierKQueryArtifactSource for LocalFourierKQueryArtifactSource<'_> {
    fn read_json(&self, artifact_path: &str) -> Result<Option<Value>, ApiError> {
        Ok(super::results::read_result_artifact_snapshot_in_generation(
            self.artifact_dir,
            artifact_path,
            self.generation,
        )?
        .map(|(value, _)| value))
    }

    fn read_bytes(&self, artifact_path: &str) -> Result<Option<Vec<u8>>, ApiError> {
        Ok(super::results::read_frequency_domain_field_payload_in_generation(
            self.artifact_dir,
            artifact_path,
            self.generation,
        )?
        .map(|(bytes, _)| bytes))
    }

    fn contains_member(&self, artifact_path: &str) -> Result<bool, ApiError> {
        if let Some(generation) = self.generation {
            return Ok(generation
                .commit
                .content
                .members
                .contains_key(artifact_path));
        }
        Ok(try_resolve_artifact_path(self.artifact_dir, artifact_path)?.is_some())
    }

    fn generation_id(&self) -> Option<&str> {
        self.generation
            .map(|generation| generation.commit.generation_id.as_str())
    }

    fn ensure_current(&self) -> Result<(), ApiError> {
        super::results::ensure_generation_capture_current(self.artifact_dir, self.generation)
    }
}

impl FourierKQueryArtifactSource for crate::modal_artifact_source::ModalArtifactSource {
    fn read_json(&self, artifact_path: &str) -> Result<Option<Value>, ApiError> {
        Ok(self
            .read_member_json(artifact_path, super::results::MAX_RESULT_ARTIFACT_BYTES)?
            .map(|(value, _)| value))
    }

    fn read_bytes(&self, artifact_path: &str) -> Result<Option<Vec<u8>>, ApiError> {
        Ok(self
            .read_field_payload(artifact_path, None)?
            .map(|(bytes, _)| bytes))
    }

    fn contains_member(&self, artifact_path: &str) -> Result<bool, ApiError> {
        Ok(crate::modal_artifact_source::ModalArtifactSource::contains_member(
            self,
            artifact_path,
        ))
    }

    fn generation_id(&self) -> Option<&str> {
        crate::modal_artifact_source::ModalArtifactSource::generation_id(self)
    }

    fn ensure_current(&self) -> Result<(), ApiError> {
        crate::modal_artifact_source::ModalArtifactSource::ensure_current(self, None)
    }
}

#[derive(Debug, Clone)]
struct FourierKProjectionContext {
    node_positions_m: Vec<[f64; 3]>,
    magnetic_node_volumes_m3: Vec<f64>,
    projection_node_weights_m3: Vec<f64>,
    observable_scale_by_node: Vec<f64>,
    components: Vec<String>,
    phase_origin_m: Option<[f64; 3]>,
    normalization: String,
    normalization_scale: f64,
    topology_fingerprint: String,
    sample_index: u32,
}

#[derive(Debug, Clone)]
struct FourierKModeField {
    real: Vec<[f64; 3]>,
    imag: Vec<[f64; 3]>,
    topology_fingerprint: Option<String>,
    node_count: Option<usize>,
}

fn try_load_generation_mesh_volumes(
    source: &impl FourierKQueryArtifactSource,
    sample_index: u32,
) -> Result<Option<(fullmag_ir::MeshIR, String, Vec<f64>)>, ApiError> {
    let sample_mesh = format!(
        "eigen/metadata/sample_{sample_index:04}/nonshared_source/source_mesh.json"
    );
    let mesh_candidates = [
        sample_mesh.as_str(),
        "eigen/source_mesh.json",
        "fem_mesh.json",
        "mesh/fem_mesh.json",
        "mesh.json",
    ];
    let mut mesh_val = None;
    for rel in mesh_candidates {
        if let Some(val) = source.read_json(rel)? {
            mesh_val = Some(val);
            break;
        }
    }
    let Some(val) = mesh_val else {
        return Ok(None);
    };
    let mesh_obj = val.get("mesh").unwrap_or(&val);
    let mut domain_mesh_mode = val
        .get("domain_mesh_mode")
        .or_else(|| mesh_obj.get("domain_mesh_mode"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let mesh = match serde_json::from_value::<fullmag_ir::MeshIR>(mesh_obj.clone()) {
        Ok(mesh) => mesh,
        Err(_) => {
            let Ok(payload) = serde_json::from_value::<fullmag_runner::FemMeshPayload>(mesh_obj.clone()) else {
                return Ok(None);
            };
            domain_mesh_mode = domain_mesh_mode.or(payload.domain_mesh_mode.clone());
            fullmag_ir::MeshIR {
                quadratic_geometry: payload.quadratic_geometry,
                mesh_name: payload.mesh_name,
                nodes: payload.nodes,
                cells: payload.cells,
                element_markers: payload.element_markers,
                facets: payload.facets,
                boundary_markers: payload.boundary_markers,
                periodic_boundary_pairs: payload.periodic_boundary_pairs,
                periodic_node_pairs: payload.periodic_node_pairs,
                per_domain_quality: std::collections::HashMap::new(),
            }
        }
    };
    let Ok(topology_fingerprint) = mesh.mixed_topology_fingerprint_v3() else {
        return Ok(None);
    };
    if mesh.nodes.is_empty() || mesh.cells.is_empty() {
        return Ok(None);
    }
    let unmarked_magnetic_mesh = mesh.element_markers.is_empty()
        && domain_mesh_mode.as_deref() == Some("merged_magnetic_mesh");
    if mesh.element_markers.len() != mesh.cells.len() && !unmarked_magnetic_mesh {
        return Ok(None);
    }
    let Ok(volumes) = fullmag_runner::MeshTopology::magnetic_lumped_node_volumes(&mesh, |_| true)
    else {
        return Ok(None);
    };
    if volumes.iter().any(|&v| v > 0.0) {
        Ok(Some((mesh, topology_fingerprint, volumes)))
    } else {
        Ok(None)
    }
}

fn generation_mode_field_payload_path(
    source: &impl FourierKQueryArtifactSource,
    sample_index: u32,
    mode_index: u32,
)
    -> Result<Option<(String, Option<Value>)>, ApiError> {
    let mode_path = format!("eigen/modes/sample_{sample_index:04}/mode_{mode_index:04}.json");
    let metadata = source.read_json(&mode_path)?;
    if let Some(metadata) = metadata.as_ref() {
        for field in ["compatibility_binary_payload_path", "zarr_chunk_path"] {
            if let Some(path) = metadata.get(field).and_then(Value::as_str) {
                if source.contains_member(path)? {
                    return Ok(Some((path.to_string(), Some(metadata.clone()))));
                }
            }
        }
    }
    let fallback_path = format!(
        "eigen/mode_fields/sample_{sample_index:04}/mode_{mode_index:04}/vector.bin"
    );
    if source.contains_member(&fallback_path)? {
        return Ok(Some((fallback_path, metadata)));
    }
    Ok(None)
}

fn generation_mode_field_available(
    source: &impl FourierKQueryArtifactSource,
    sample_index: u32,
    mode_index: u32,
) -> Result<bool, ApiError> {
    Ok(generation_mode_field_payload_path(source, sample_index, mode_index)?.is_some())
}

fn mode_field_layout_supported(
    source: &impl FourierKQueryArtifactSource,
    payload_path: &str,
    metadata: Option<&Value>,
    node_count: usize,
) -> Result<bool, ApiError> {
    let Some(metadata) = metadata else {
        // The canonical compatibility vector path has a stable little-endian
        // interleaved XYZ complex layout in legacy modal artifacts.
        return Ok(payload_path.ends_with("/vector.bin"));
    };
    for (field, expected) in [
        ("value_kind", "complex_spatial_vector"),
        ("component_basis", "global_xyz"),
        ("payload_encoding", "f64_interleaved_real_imag_xyz"),
        ("binary_layout", "complex_f64_pairs_little_endian"),
    ] {
        if metadata
            .get(field)
            .and_then(Value::as_str)
            .is_some_and(|value| value != expected)
        {
            return Ok(false);
        }
    }
    if metadata
        .get("component_count")
        .and_then(Value::as_u64)
        .is_some_and(|count| count != 3)
    {
        return Ok(false);
    }
    let declared_zarr_chunk = metadata
        .get("zarr_chunk_path")
        .and_then(Value::as_str)
        == Some(payload_path);
    if !declared_zarr_chunk {
        return Ok(true);
    }
    if metadata
        .get("zarr_dtype")
        .is_some_and(|dtype| dtype.as_str() != Some("<f8"))
        || metadata
            .get("zarr_order")
            .is_some_and(|order| order.as_str() != Some("C"))
        || metadata
            .get("zarr_compressor")
            .is_some_and(|compressor| !compressor.is_null())
    {
        return Ok(false);
    }
    let expected_shape = [node_count as u64, 3, 2];
    for field in ["zarr_shape", "zarr_chunk_shape"] {
        if let Some(declared_shape) = metadata.get(field) {
            let Some(shape) = declared_shape.as_array() else {
                return Ok(false);
            };
            if shape.len() != expected_shape.len()
                || shape
                    .iter()
                    .zip(expected_shape)
                    .any(|(actual, expected)| actual.as_u64() != Some(expected))
            {
                return Ok(false);
            }
        }
    }
    let array_path = metadata
        .get("zarr_array_path")
        .and_then(Value::as_str)
        .or_else(|| payload_path.strip_suffix("/0.0.0"));
    let Some(array_path) = array_path else {
        return Ok(false);
    };
    let array_metadata_path = format!("{array_path}/.zarray");
    let Some(array_metadata) = source.read_json(&array_metadata_path)? else {
        return Ok(false);
    };
    let matches_field_shape = |value: &Value| {
        value.as_array().is_some_and(|shape| {
            shape.len() == expected_shape.len()
                && shape
                    .iter()
                    .zip(expected_shape)
                    .all(|(actual, expected)| actual.as_u64() == Some(expected))
        })
    };
    Ok(array_metadata.get("shape").is_some_and(matches_field_shape)
        && array_metadata.get("chunks").is_none_or(matches_field_shape)
        && array_metadata.get("filters").is_none_or(|filters| {
            filters.is_null() || filters.as_array().is_some_and(Vec::is_empty)
        })
        && array_metadata.get("dtype").and_then(Value::as_str) == Some("<f8")
        && array_metadata
            .get("compressor")
            .map_or(true, Value::is_null)
        && array_metadata.get("order").and_then(Value::as_str) == Some("C"))
}

fn try_load_generation_mode_field(
    source: &impl FourierKQueryArtifactSource,
    sample_index: u32,
    mode_index: u32,
    n_nodes: usize,
) -> Result<Option<FourierKModeField>, ApiError> {
    let Some((payload_path, metadata)) =
        generation_mode_field_payload_path(source, sample_index, mode_index)?
    else {
        return Ok(None);
    };
    if !mode_field_layout_supported(
        source,
        &payload_path,
        metadata.as_ref(),
        n_nodes,
    )? {
        return Ok(None);
    }
    let Some(bytes) = source.read_bytes(&payload_path)? else {
        return Err(ApiError::internal(format!(
            "Fourier mode field member '{payload_path}' disappeared from its captured source"
        )));
    };
    let Some(expected_bytes) = n_nodes.checked_mul(48) else {
        return Ok(None);
    };
    if bytes.len() != expected_bytes {
        return Ok(None);
    }
    let mut real = Vec::with_capacity(n_nodes);
    let mut imag = Vec::with_capacity(n_nodes);
    for chunk in bytes.chunks_exact(48) {
        let rx = f64::from_le_bytes(chunk[0..8].try_into().expect("fixed field chunk"));
        let ix = f64::from_le_bytes(chunk[8..16].try_into().expect("fixed field chunk"));
        let ry = f64::from_le_bytes(chunk[16..24].try_into().expect("fixed field chunk"));
        let iy = f64::from_le_bytes(chunk[24..32].try_into().expect("fixed field chunk"));
        let rz = f64::from_le_bytes(chunk[32..40].try_into().expect("fixed field chunk"));
        let iz = f64::from_le_bytes(chunk[40..48].try_into().expect("fixed field chunk"));
        if ![rx, ix, ry, iy, rz, iz]
            .iter()
            .all(|value| value.is_finite())
        {
            return Ok(None);
        }
        real.push([rx, ry, rz]);
        imag.push([ix, iy, iz]);
    }
    let identity = metadata
        .as_ref()
        .and_then(|value| value.get("source_mesh_identity"));
    let node_count = identity
        .and_then(|value| value.get("node_count"))
        .and_then(Value::as_u64)
        .and_then(|value| usize::try_from(value).ok());
    let sample_matches = metadata
        .as_ref()
        .and_then(|value| value.get("sample_index"))
        .and_then(Value::as_u64)
        .map_or(true, |value| value == u64::from(sample_index));
    if !sample_matches || node_count.is_some_and(|count| count != n_nodes) {
        return Ok(None);
    }
    let topology_fingerprint = identity
        .and_then(|value| value.get("topology_fingerprint"))
        .and_then(Value::as_str)
        .map(str::to_string);
    Ok(Some(FourierKModeField {
        real,
        imag,
        topology_fingerprint,
        node_count,
    }))
}

fn fourier_component_labels(value: &Value) -> Vec<String> {
    let mut labels = value
        .get("components")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect::<Vec<_>>();
    if labels.is_empty() {
        labels.extend(["x".to_string(), "y".to_string(), "z".to_string()]);
    }
    labels
}

fn fourier_component_axis(label: &str) -> Option<usize> {
    match label {
        "x" | "mx" => Some(0),
        "y" | "my" => Some(1),
        "z" | "mz" => Some(2),
        _ => None,
    }
}

fn fourier_axis_label(axis: usize) -> &'static str {
    match axis {
        0 => "x",
        1 => "y",
        _ => "z",
    }
}

fn phase_origin_from_value(value: &Value) -> Option<[f64; 3]> {
    let values = value.get("phase_origin_m")?.as_array()?;
    if values.len() != 3 {
        return None;
    }
    let origin = [
        values[0].as_f64()?,
        values[1].as_f64()?,
        values[2].as_f64()?,
    ];
    origin.iter().all(|coordinate| coordinate.is_finite()).then_some(origin)
}

fn load_exact_fourier_projection_context(
    source: &impl FourierKQueryArtifactSource,
    spectrum: &Value,
    source_schema_version: &str,
    sample_index: u32,
) -> Result<(Option<FourierKProjectionContext>, Option<String>), ApiError> {
    let components = fourier_component_labels(spectrum);

    if let Some(projection_nodes) = spectrum.get("projection_nodes") {
        let Some(schema) = projection_nodes.get("schema_version").and_then(Value::as_str) else {
            return Ok((None, Some("Fourier projection-node metadata has no schema_version".to_string())));
        };
        let Some(path) = projection_nodes.get("artifact_path").and_then(Value::as_str) else {
            return Ok((None, Some("Fourier projection-node metadata has no artifact_path".to_string())));
        };
        let Some(encoding) = projection_nodes.get("record_encoding").and_then(Value::as_str) else {
            return Ok((None, Some("Fourier projection-node metadata has no record_encoding".to_string())));
        };
        let node_count = projection_nodes
            .get("node_count")
            .and_then(Value::as_u64)
            .and_then(|value| usize::try_from(value).ok());
        let Some(node_count) = node_count else {
            return Ok((None, Some("Fourier projection-node metadata has invalid node_count".to_string())));
        };
        let Some(topology_fingerprint) = projection_nodes
            .get("topology_fingerprint")
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            return Ok((None, Some("Fourier projection-node metadata has no topology_fingerprint".to_string())));
        };
        if schema != fullmag_runner::FOURIER_PROJECTION_NODES_SCHEMA
            || source_schema_version != "eigen_fourier_spectrum.v2"
            || path != fullmag_runner::fourier_projection_nodes_path(sample_index)
            || encoding != fullmag_runner::FOURIER_PROJECTION_NODES_ENCODING
        {
            return Ok((None, Some("Fourier projection-node schema, path, or encoding is unsupported".to_string())));
        }
        let normalization = spectrum
            .get("normalization")
            .and_then(Value::as_str)
            .unwrap_or("v2_volume_weighted_mean");
        let observable = spectrum
            .get("observable")
            .and_then(Value::as_str)
            .unwrap_or("delta_m");
        let weighting = spectrum
            .get("weighting")
            .and_then(Value::as_str)
            .unwrap_or("fem_volume");
        let phase_convention = spectrum
            .get("phase_convention")
            .and_then(Value::as_str);
        if normalization != "v2_volume_weighted_mean"
            || weighting != "fem_volume"
            || !matches!(observable, "delta_m" | "delta_M")
            || phase_convention != Some("exp_minus_i_k_dot_r_minus_r0")
        {
            return Ok((None, Some("Fourier projection metadata declares unsupported weighting, observable, normalization, or phase convention".to_string())));
        }
        let Some(bytes) = source.read_bytes(path)? else {
            return Err(ApiError::internal(format!(
                "Fourier spectrum declares projection-node member '{path}', but it is absent from the captured generation"
            )));
        };
        let Some(expected_len) = node_count.checked_mul(fullmag_runner::FOURIER_PROJECTION_NODE_RECORD_BYTES) else {
            return Ok((None, Some("Fourier projection-node payload size overflows address space".to_string())));
        };
        if bytes.len() != expected_len {
            return Ok((None, Some(format!(
                "Fourier projection-node payload has {} bytes; expected {expected_len}", bytes.len()
            ))));
        }
        let mut node_positions_m = Vec::with_capacity(node_count);
        let mut magnetic_node_volumes_m3 = Vec::with_capacity(node_count);
        let mut projection_node_weights_m3 = Vec::with_capacity(node_count);
        let mut observable_scale_by_node = Vec::with_capacity(node_count);
        for (node_index, record) in bytes.chunks_exact(fullmag_runner::FOURIER_PROJECTION_NODE_RECORD_BYTES).enumerate() {
            let mut values = [0.0; 6];
            for (index, value) in values.iter_mut().enumerate() {
                let offset = index * std::mem::size_of::<f64>();
                *value = f64::from_le_bytes(record[offset..offset + 8].try_into().expect("fixed projection record"));
            }
            if values.iter().any(|value| !value.is_finite())
                || values[3] < 0.0
                || values[4] < 0.0
                || values[5] <= 0.0
            {
                return Ok((None, Some(format!("Fourier projection-node record {node_index} is invalid"))));
            }
            node_positions_m.push([values[0], values[1], values[2]]);
            magnetic_node_volumes_m3.push(values[3]);
            projection_node_weights_m3.push(values[4]);
            observable_scale_by_node.push(values[5]);
        }
        let total_weight = projection_node_weights_m3.iter().sum::<f64>();
        let recorded_weight = spectrum.get("total_weight_m3").and_then(Value::as_f64);
        if !total_weight.is_finite()
            || total_weight <= 0.0
            || recorded_weight.map_or(true, |recorded| {
                !recorded.is_finite()
                    || (recorded - total_weight).abs() > 1.0e-10 * recorded.abs().max(total_weight.abs()).max(1.0e-300)
            })
        {
            return Ok((None, Some("Fourier projection-node weights do not match the published total_weight_m3".to_string())));
        }
        if !components.iter().any(|component| matches!(component.as_str(), "x" | "mx" | "y" | "my" | "z" | "mz")) {
            return Ok((None, Some("Fourier spectrum has no supported configured components".to_string())));
        }
        let Some(phase_origin_m) = phase_origin_from_value(spectrum) else {
            return Ok((
                None,
                Some("v2 Fourier projection metadata has missing or invalid phase_origin_m".to_string()),
            ));
        };
        return Ok((Some(FourierKProjectionContext {
            node_positions_m,
            magnetic_node_volumes_m3,
            projection_node_weights_m3,
            observable_scale_by_node,
            components,
            phase_origin_m: Some(phase_origin_m),
            normalization: normalization.to_string(),
            normalization_scale: 1.0,
            topology_fingerprint,
            sample_index,
        }), None));
    }

    let legacy_window = spectrum.get("window").and_then(Value::as_str).unwrap_or("uniform");
    let legacy_observable = spectrum.get("observable").and_then(Value::as_str).unwrap_or("delta_m");
    let legacy_region = spectrum.get("region_id").and_then(Value::as_str).filter(|value| !value.trim().is_empty());
    let weighting = spectrum.get("weighting").and_then(Value::as_str).unwrap_or("fem_volume");
    if legacy_window != "uniform"
        || legacy_observable != "delta_m"
        || legacy_region.is_some()
        || weighting != "fem_volume"
    {
        return Ok((None, Some("this generation has no projection-node sidecar and its window, region, observable, or weighting cannot be reconstructed".to_string())));
    }
    let Some((mesh, topology_fingerprint, magnetic_node_volumes_m3)) =
        try_load_generation_mesh_volumes(source, sample_index)?
    else {
        return Ok((None, Some("this generation has no verifiable magnetic mesh".to_string())));
    };
    let total_volume = magnetic_node_volumes_m3.iter().sum::<f64>();
    if !total_volume.is_finite() || total_volume <= 0.0 {
        return Ok((None, Some("legacy magnetic mesh has non-positive total volume".to_string())));
    }
    let v1_normalization = source_schema_version == "eigen_fourier_spectrum.v1";
    let phase_origin_m = if v1_normalization {
        Some([0.0, 0.0, 0.0])
    } else {
        phase_origin_from_value(spectrum)
    };
    if !v1_normalization && phase_origin_m.is_none() {
        return Ok((None, Some("legacy v2 Fourier spectrum has no stored phase_origin_m".to_string())));
    }
    Ok((Some(FourierKProjectionContext {
        node_positions_m: mesh.nodes,
        projection_node_weights_m3: magnetic_node_volumes_m3.clone(),
        observable_scale_by_node: vec![1.0; magnetic_node_volumes_m3.len()],
        magnetic_node_volumes_m3,
        components,
        phase_origin_m,
        normalization: if v1_normalization {
            "v1_fem_volume".to_string()
        } else {
            "v2_volume_weighted_mean".to_string()
        },
        normalization_scale: if v1_normalization { total_volume } else { 1.0 },
        topology_fingerprint,
        sample_index,
    }), None))
}

pub(crate) fn evaluate_fourier_k_query_from_source(
    source: &impl FourierKQueryArtifactSource,
    run_id: Option<String>,
    params: &EigenFourierKQueryParams,
) -> Result<EigenFourierKQueryResponse, ApiError> {
    let requested_k = [params.kx, params.ky, params.kz];
    if !requested_k.iter().all(|v| v.is_finite()) {
        return Err(ApiError::bad_request(
            "kx, ky, kz query parameters must all be finite numbers (rad/m)",
        ));
    }
    if let Some(f_min) = params.f_min_hz {
        if !f_min.is_finite() {
            return Err(ApiError::bad_request("f_min_hz must be finite"));
        }
    }
    if let Some(f_max) = params.f_max_hz {
        if !f_max.is_finite() {
            return Err(ApiError::bad_request("f_max_hz must be finite"));
        }
    }
    if let (Some(f_min), Some(f_max)) = (params.f_min_hz, params.f_max_hz) {
        if f_min > f_max {
            return Err(ApiError::bad_request("f_min_hz must be <= f_max_hz"));
        }
    }
    let resolved_gen_id = source.generation_id().map(str::to_string);
    if let Some(expected_gen) = params
        .generation_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if resolved_gen_id.as_deref() != Some(expected_gen) {
            return Err(ApiError::conflict_with_code(
                "generation_mismatch",
                format!(
                    "requested generation_id '{expected_gen}' does not match active generation '{:?}'",
                    resolved_gen_id
                ),
            ));
        }
    }

    let (source_path, value) = if let Some(v2) = source.read_json("eigen/fourier_spectrum.v2.json")? {
        ("eigen/fourier_spectrum.v2.json".to_string(), v2)
    } else if let Some(v1) = source.read_json("eigen/fourier_spectrum.v1.json")? {
        ("eigen/fourier_spectrum.v1.json".to_string(), v1)
    } else {
        return Err(ApiError::not_found(
            "no eigen/fourier_spectrum.v2.json or v1.json artifact available",
        ));
    };

    let source_schema_version = value
        .get("schema_version")
        .and_then(Value::as_str)
        .unwrap_or("eigen_fourier_spectrum.v1")
        .to_string();
    let normalization = value
        .get("normalization")
        .and_then(Value::as_str)
        .unwrap_or(if source_schema_version == "eigen_fourier_spectrum.v2" {
            "v2_volume_weighted_mean"
        } else {
            "v1_fem_volume"
        })
        .to_string();
    let grid = value
        .get("k_vectors_rad_per_m")
        .ok_or_else(|| ApiError::internal("fourier spectrum missing k_vectors_rad_per_m"))?;
    let k_vectors = Vec::<[f64; 3]>::deserialize(grid).map_err(|error| {
        ApiError::internal(format!("invalid Fourier k_vectors_rad_per_m: {error}"))
    })?;
    if k_vectors.is_empty() {
        return Err(ApiError::internal("fourier spectrum has empty k_vectors_rad_per_m"));
    }

    // Locate nearest k-grid vector
    let mut best_k_idx = 0_usize;
    let mut best_dist_sq = f64::INFINITY;
    for (idx, k) in k_vectors.iter().enumerate() {
        let dx = k[0] - requested_k[0];
        let dy = k[1] - requested_k[1];
        let dz = k[2] - requested_k[2];
        let d2 = dx * dx + dy * dy + dz * dz;
        if d2 < best_dist_sq {
            best_dist_sq = d2;
            best_k_idx = idx;
        }
    }
    let resolved_k = k_vectors[best_k_idx];
    let k_dist = best_dist_sq.sqrt();
    let vector_norm = |k: [f64; 3]| k[0].hypot(k[1]).hypot(k[2]);
    let k_scale = vector_norm(requested_k).max(vector_norm(resolved_k)).max(1.0);
    let exact_grid_tolerance = 16.0 * f64::EPSILON * k_scale;
    let sampling_mode = if k_dist <= exact_grid_tolerance {
        "exact_grid_sample".to_string()
    } else {
        "nearest_grid_sample".to_string()
    };

    let component = params
        .component
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("total")
        .to_lowercase();
    if !matches!(component.as_str(), "total" | "x" | "y" | "z") {
        return Err(ApiError::bad_request(format!(
            "unsupported component '{component}'; expected 'total', 'x', 'y', or 'z'"
        )));
    }
    let cluster_tol_hz = params.cluster_tol_hz.unwrap_or(1.0e6).max(0.0);

    // Resolve the Fourier field sample from the spectrum metadata. The generation
    // member paths below are checked against this sample, not assumed to be sample 0.
    let sample_index = match value.get("sample_index").and_then(Value::as_u64) {
        Some(index) => u32::try_from(index)
            .map_err(|_| ApiError::internal("Fourier spectrum sample_index exceeds u32 range"))?,
        None => 0,
    };

    let modes_arr = value
        .get("modes")
        .and_then(Value::as_array)
        .ok_or_else(|| ApiError::internal("fourier spectrum missing modes array"))?;
    let configured_components = fourier_component_labels(&value);

    struct RawModeEntry {
        mode_index: u64,
        mode_id: String,
        frequency_hz: f64,
        frequency_imag_hz: f64,
        weight: f64,
        amp_re: Option<f64>,
        amp_im: Option<f64>,
        phase_alignment_rad: f64,
        phase_component: Option<String>,
        field_available: bool,
    }

    let mut raw_modes = Vec::new();
    for entry in modes_arr {
        let Some(mode_index) = entry.get("mode_index").and_then(Value::as_u64) else {
            continue;
        };
        let Some(frequency_hz) = entry.get("frequency_hz").and_then(Value::as_f64) else {
            continue;
        };
        if let Some(f_min) = params.f_min_hz {
            if frequency_hz < f_min {
                continue;
            }
        }
        if let Some(f_max) = params.f_max_hz {
            if frequency_hz > f_max {
                continue;
            }
        }
        let frequency_imag_hz = entry
            .get("frequency_imag_hz")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let mode_id = entry
            .get("mode_id")
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("mode-{:04}", mode_index));
        let weight = if component == "total" {
            entry
                .get("intensity_total")
                .and_then(Value::as_array)
                .and_then(|arr| arr.get(best_k_idx))
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
        } else {
            let requested_axis = fourier_component_axis(&component);
            configured_components
                .iter()
                .filter(|label| fourier_component_axis(label) == requested_axis)
                .filter_map(|label| {
                    entry
                        .get("intensity_by_component")
                        .and_then(|map| map.get(label))
                        .and_then(Value::as_array)
                        .and_then(|arr| arr.get(best_k_idx))
                        .and_then(Value::as_f64)
                })
                .sum()
        };
        // Audit M3: For component=="total", select the dominant component (max |F_p|^2)
        // instead of silently assuming "z"; leave phase_component None if amplitude is zero.
        let (amp_re, amp_im, chosen_comp) = if component == "total" {
            let mut best: Option<(f64, f64, f64, &str)> = None;
            for cand_comp in &configured_components {
                let r = entry
                    .get("amplitudes_real_by_component")
                    .and_then(|map| map.get(cand_comp))
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.get(best_k_idx))
                    .and_then(Value::as_f64);
                let i = entry
                    .get("amplitudes_imag_by_component")
                    .and_then(|map| map.get(cand_comp))
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.get(best_k_idx))
                    .and_then(Value::as_f64);
                if let (Some(re), Some(im)) = (r, i) {
                    let pwr = re * re + im * im;
                    if best.map_or(true, |(b_pwr, _, _, _)| pwr > b_pwr) {
                        let label = fourier_component_axis(cand_comp)
                            .map(fourier_axis_label)
                            .unwrap_or(cand_comp);
                        best = Some((pwr, re, im, label));
                    }
                }
            }
            match best {
                Some((_, re, im, c)) => (Some(re), Some(im), Some(c.to_string())),
                None => (None, None, None),
            }
        } else {
            let configured_label = configured_components
                .iter()
                .find(|label| fourier_component_axis(label) == fourier_component_axis(&component));
            let r = configured_label
                .and_then(|label| entry.get("amplitudes_real_by_component").and_then(|map| map.get(label)))
                .and_then(Value::as_array)
                .and_then(|arr| arr.get(best_k_idx))
                .and_then(Value::as_f64);
            let i = configured_label
                .and_then(|label| entry.get("amplitudes_imag_by_component").and_then(|map| map.get(label)))
                .and_then(Value::as_array)
                .and_then(|arr| arr.get(best_k_idx))
                .and_then(Value::as_f64);
            (r, i, Some(component.clone()))
        };
        let (phase_alignment_rad, phase_component) = match (amp_re, amp_im) {
            (Some(re), Some(im))
                if re.is_finite() && im.is_finite() && (re != 0.0 || im != 0.0) =>
            {
                (-im.atan2(re), chosen_comp)
            }
            _ => (0.0, None),
        };
        // Audit H6: Strict generation-pinned check (never leak stale unpinned files on disk)
        let field_available = u32::try_from(mode_index)
            .ok()
            .map(|mode_index| generation_mode_field_available(source, sample_index, mode_index))
            .transpose()?
            .unwrap_or(false);
        raw_modes.push(RawModeEntry {
            mode_index,
            mode_id,
            frequency_hz,
            frequency_imag_hz,
            weight: if weight.is_finite() && weight >= 0.0 {
                weight
            } else {
                0.0
            },
            amp_re,
            amp_im,
            phase_alignment_rad,
            phase_component,
            field_available,
        });
    }

    let (projection_context, mut exact_unavailable_reason) =
        load_exact_fourier_projection_context(
            source,
            &value,
            &source_schema_version,
            sample_index,
        )?;
    let mut mode_inputs = Vec::new();
    if let Some(projection) = projection_context.as_ref() {
        for mode in raw_modes.iter().filter(|mode| mode.field_available) {
            let Some(mode_index) = u32::try_from(mode.mode_index).ok() else {
                exact_unavailable_reason = Some(format!(
                    "mode index {} exceeds the persisted field path range",
                    mode.mode_index
                ));
                continue;
            };
            let Some(field) = try_load_generation_mode_field(
                source,
                projection.sample_index,
                mode_index,
                projection.node_positions_m.len(),
            )? else {
                exact_unavailable_reason = Some(format!(
                    "mode {} has no readable full spatial field matching the projection node count",
                    mode.mode_index
                ));
                continue;
            };
            if field.node_count != Some(projection.node_positions_m.len())
                || field.topology_fingerprint.as_deref()
                    != Some(projection.topology_fingerprint.as_str())
            {
                exact_unavailable_reason = Some(format!(
                    "mode {} field topology does not match the published Fourier projection geometry",
                    mode.mode_index
                ));
                continue;
            }
            mode_inputs.push(fullmag_runner::FourierKQueryModeInput {
                mode_index: mode_index as usize,
                mode_id: mode.mode_id.clone(),
                frequency_hz: mode.frequency_hz,
                frequency_imag_hz: mode.frequency_imag_hz,
                real: field.real,
                imag: field.imag,
            });
        }
    }
    if raw_modes.is_empty() {
        exact_unavailable_reason = Some("no modes remain after frequency filtering".to_string());
    } else if projection_context.is_none() && exact_unavailable_reason.is_none() {
        exact_unavailable_reason = Some("the generation has no exact Fourier projection geometry".to_string());
    }

    let all_fields_available = !raw_modes.is_empty() && mode_inputs.len() == raw_modes.len();
    if all_fields_available {
        if let Some(projection) = projection_context.as_ref() {
            let configured_projection = fullmag_runner::FourierKQueryProjection {
                node_weights_m3: &projection.projection_node_weights_m3,
                observable_scale_by_node: &projection.observable_scale_by_node,
                components: &projection.components,
            };
            match fullmag_runner::evaluate_exact_fourier_k_query_with_projection(
                &projection.node_positions_m,
                &projection.magnetic_node_volumes_m3,
                &configured_projection,
                &mode_inputs,
                requested_k,
                &component,
                cluster_tol_hz,
                projection.phase_origin_m,
            ) {
                Ok(exact) => {
                    let scale = projection.normalization_scale;
                    let candidates = exact
                        .candidates
                        .into_iter()
                        .map(|candidate| EigenFourierKQueryCandidate {
                            mode_index: candidate.mode_index as u64,
                            mode_id: candidate.mode_id,
                            frequency_hz: candidate.frequency_hz,
                            frequency_imag_hz: candidate.frequency_imag_hz,
                            weight: candidate.weight * scale * scale,
                            complex_amplitude_re: Some(candidate.complex_amplitude.re * scale),
                            complex_amplitude_im: Some(candidate.complex_amplitude.im * scale),
                            phase_alignment_rad: candidate.phase_alignment_rad,
                            phase_component: candidate.phase_component,
                            cluster_id: candidate.cluster_id,
                            cluster_size: candidate.cluster_size,
                            cluster_subspace_weight: candidate.cluster_subspace_weight * scale * scale,
                            field_available: true,
                        })
                        .collect();
                    let clusters = exact
                        .clusters
                        .into_iter()
                        .map(|cluster| EigenFourierKQueryCluster {
                            cluster_id: cluster.cluster_id,
                            mode_indices: cluster
                                .mode_indices
                                .into_iter()
                                .map(|index| index as u64)
                                .collect(),
                            mode_ids: cluster.mode_ids,
                            center_frequency_hz: cluster.center_frequency_hz,
                            subspace_weight: cluster.subspace_weight * scale * scale,
                            subspace_weight_kind: Some("gram_mass_metric".to_string()),
                        })
                        .collect();
                    source.ensure_current()?;
                    return Ok(EigenFourierKQueryResponse {
                        schema_version: "frequency_domain_eigen_fourier_query.v1".to_string(),
                        status: "ready".to_string(),
                        run_id,
                        generation_id: resolved_gen_id,
                        source_artifact_path: source_path,
                        source_schema_version,
                        normalization: projection.normalization.clone(),
                        sampling_mode: "exact_from_mode_fields".to_string(),
                        exact_evaluation_unavailable_reason: None,
                        cluster_subspace_weight_kind: Some("gram_mass_metric".to_string()),
                        requested_k_rad_per_m: requested_k,
                        resolved_k_rad_per_m: requested_k,
                        resolved_k_index: best_k_idx,
                        k_distance_rad_per_m: 0.0,
                        component,
                        candidates,
                        clusters,
                    });
                }
                Err(error) => {
                    exact_unavailable_reason = Some(error.message);
                }
            }
        }
    } else if exact_unavailable_reason.is_none() {
        exact_unavailable_reason = Some("not every filtered mode has a matching saved spatial field".to_string());
    }

    let mut fields_by_mode = mode_inputs
        .into_iter()
        .map(|mode| (mode.mode_index as u64, mode))
        .collect::<BTreeMap<_, _>>();

    // Group near-degenerate modes by frequency within cluster_tol_hz
    let mut freq_order: Vec<usize> = (0..raw_modes.len()).collect();
    freq_order.sort_by(|&a, &b| {
        raw_modes[a]
            .frequency_hz
            .total_cmp(&raw_modes[b].frequency_hz)
            .then_with(|| raw_modes[a].mode_index.cmp(&raw_modes[b].mode_index))
    });
    let mut cluster_groups: Vec<Vec<usize>> = Vec::new();
    for idx in freq_order {
        if let Some(last) = cluster_groups.last_mut() {
            let anchor_f = raw_modes[last[0]].frequency_hz;
            if (raw_modes[idx].frequency_hz - anchor_f).abs() <= cluster_tol_hz {
                last.push(idx);
                continue;
            }
        }
        cluster_groups.push(vec![idx]);
    }
    let mut mode_cluster = vec![(0_usize, 1_usize, 0.0_f64); raw_modes.len()];
    let mut clusters = Vec::with_capacity(cluster_groups.len());
    let mut any_gram_cluster = false;
    let mut any_fallback_cluster = false;
    for (cluster_id, group) in cluster_groups.iter().enumerate() {
        let r = group.len();
        let center_frequency_hz =
            group.iter().map(|&idx| raw_modes[idx].frequency_hz).sum::<f64>() / (r as f64);
        // Compute exact mass-metric Gram subspace weight only when this generation
        // carries a verified projection geometry and every field in the cluster
        // matches its topology identity.
        let mut gram_weight: Option<f64> = None;
        if r > 1 {
            if let Some(projection) = projection_context.as_ref() {
                let cluster_inputs: Vec<_> = group
                    .iter()
                    .filter_map(|&idx| fields_by_mode.remove(&raw_modes[idx].mode_index))
                    .collect();
                if cluster_inputs.len() == r {
                    let configured_projection = fullmag_runner::FourierKQueryProjection {
                        node_weights_m3: &projection.projection_node_weights_m3,
                        observable_scale_by_node: &projection.observable_scale_by_node,
                        components: &projection.components,
                    };
                    if let Ok(cluster_result) =
                        fullmag_runner::evaluate_exact_fourier_k_query_with_projection(
                            &projection.node_positions_m,
                            &projection.magnetic_node_volumes_m3,
                            &configured_projection,
                            &cluster_inputs,
                            resolved_k,
                            &component,
                            f64::INFINITY,
                            projection.phase_origin_m,
                        )
                    {
                        if let Some(cluster) = cluster_result.clusters.first() {
                            gram_weight = Some(
                                cluster.subspace_weight
                                    * projection.normalization_scale
                                    * projection.normalization_scale,
                            );
                        }
                    }
                }
            }
        }
        let (subspace_weight, weight_kind) = if let Some(gw) = gram_weight {
            any_gram_cluster = true;
            (gw, "gram_mass_metric".to_string())
        } else {
            if r > 1 {
                any_fallback_cluster = true;
            }
            (
                group.iter().map(|&idx| raw_modes[idx].weight).sum(),
                if r == 1 {
                    "single_mode_intensity".to_string()
                } else {
                    "intensity_sum_assuming_orthonormal_basis".to_string()
                },
            )
        };
        for &idx in group {
            mode_cluster[idx] = (cluster_id, r, subspace_weight);
        }
        clusters.push(EigenFourierKQueryCluster {
            cluster_id,
            mode_indices: group.iter().map(|&idx| raw_modes[idx].mode_index).collect(),
            mode_ids: group.iter().map(|&idx| raw_modes[idx].mode_id.clone()).collect(),
            center_frequency_hz,
            subspace_weight,
            subspace_weight_kind: Some(weight_kind),
        });
    }
    let overall_cluster_weight_kind = if any_gram_cluster && !any_fallback_cluster {
        "gram_mass_metric"
    } else if any_gram_cluster && any_fallback_cluster {
        "mixed_gram_and_intensity_sum"
    } else if any_fallback_cluster {
        "intensity_sum_assuming_orthonormal_basis"
    } else {
        "single_mode_intensity"
    };

    let mut candidates: Vec<EigenFourierKQueryCandidate> = raw_modes
        .into_iter()
        .enumerate()
        .map(|(idx, m)| {
            let (cluster_id, cluster_size, cluster_subspace_weight) = mode_cluster[idx];
            EigenFourierKQueryCandidate {
                mode_index: m.mode_index,
                mode_id: m.mode_id,
                frequency_hz: m.frequency_hz,
                frequency_imag_hz: m.frequency_imag_hz,
                weight: m.weight,
                complex_amplitude_re: m.amp_re,
                complex_amplitude_im: m.amp_im,
                phase_alignment_rad: m.phase_alignment_rad,
                phase_component: m.phase_component,
                cluster_id,
                cluster_size,
                cluster_subspace_weight,
                field_available: m.field_available,
            }
        })
        .collect();
    candidates.sort_by(|a, b| {
        b.weight
            .total_cmp(&a.weight)
            .then_with(|| a.frequency_hz.total_cmp(&b.frequency_hz))
            .then_with(|| a.mode_index.cmp(&b.mode_index))
    });

    source.ensure_current()?;
    Ok(EigenFourierKQueryResponse {
        schema_version: "frequency_domain_eigen_fourier_query.v1".to_string(),
        status: "ready".to_string(),
        run_id,
        generation_id: resolved_gen_id,
        source_artifact_path: source_path,
        source_schema_version,
        normalization,
        sampling_mode,
        exact_evaluation_unavailable_reason: exact_unavailable_reason,
        cluster_subspace_weight_kind: Some(overall_cluster_weight_kind.to_string()),
        requested_k_rad_per_m: requested_k,
        resolved_k_rad_per_m: resolved_k,
        resolved_k_index: best_k_idx,
        k_distance_rad_per_m: k_dist,
        component,
        candidates,
        clusters,
    })
}

pub(crate) fn evaluate_fourier_k_query_from_artifact(
    artifact_dir: &FsPath,
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
    run_id: Option<String>,
    params: &EigenFourierKQueryParams,
) -> Result<EigenFourierKQueryResponse, ApiError> {
    let source = LocalFourierKQueryArtifactSource {
        artifact_dir,
        generation,
    };
    evaluate_fourier_k_query_from_source(&source, run_id, params)
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/frequency-domain/eigen/fourier-spectrum.v1",
    responses((status = 200, description = "Frequency-domain finite-sample FEM-volume-weighted Fourier dispersion spectrum I(k, f)", body = FrequencyDomainJsonArtifactResource)),
    tag = "analysis"
)]
pub async fn get_frequency_domain_eigen_fourier_spectrum_v1(
    State(state): State<Arc<AppState>>,
) -> Result<Json<FrequencyDomainJsonArtifactResource>, ApiError> {
    json_artifact_resource(
        &state,
        "frequency_domain_eigen_fourier_spectrum.v1",
        "eigen/fourier_spectrum.v1.json",
        "/v2/sessions/current/analysis/frequency-domain/eigen/fourier-spectrum.v1",
    )
    .await
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/frequency-domain/eigen/fourier-spectrum.v2",
    responses((status = 200, description = "Frequency-domain finite-sample normalized Fourier dispersion spectrum v2 I(k, f)", body = FrequencyDomainJsonArtifactResource)),
    tag = "analysis"
)]
pub async fn get_frequency_domain_eigen_fourier_spectrum_v2(
    State(state): State<Arc<AppState>>,
) -> Result<Json<FrequencyDomainJsonArtifactResource>, ApiError> {
    json_artifact_resource(
        &state,
        "frequency_domain_eigen_fourier_spectrum.v2",
        "eigen/fourier_spectrum.v2.json",
        "/v2/sessions/current/analysis/frequency-domain/eigen/fourier-spectrum.v2",
    )
    .await
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/frequency-domain/eigen/fourier-query",
    params(EigenFourierKQueryParams),
    responses(
        (status = 200, description = "Generation-pinned wavevector k mode candidate and cluster ranking", body = EigenFourierKQueryResponse),
        (status = 409, description = "Requested generation_id does not match active generation"),
    ),
    tag = "analysis"
)]
pub async fn query_frequency_domain_eigen_fourier_k(
    State(state): State<Arc<AppState>>,
    Query(params): Query<EigenFourierKQueryParams>,
) -> Result<Json<EigenFourierKQueryResponse>, ApiError> {
    let captured = capture_frequency_domain_artifact_set(
        &state,
        &[
            "eigen/fourier_spectrum.v2.json",
            "eigen/fourier_spectrum.v1.json",
        ],
    )
    .await?;
    let (captured, response) = tokio::task::spawn_blocking(move || {
        let response = evaluate_fourier_k_query_from_source(
            &captured.source,
            captured.identity.run_id.clone(),
            &params,
        )?;
        Ok::<_, ApiError>((captured, response))
    })
    .await
    .map_err(|error| ApiError::internal(format!("Fourier mode query failed: {error}")))??;
    validate_current_frequency_domain_artifact_set(&state, &captured).await?;
    Ok(Json(response))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/frequency-domain/eigen/branches.v2",
    responses((status = 200, description = "Frequency-domain eigen branches v2 resource", body = FrequencyDomainJsonArtifactResource)),
    tag = "analysis"
)]
pub async fn get_frequency_domain_eigen_branches_v2(
    State(state): State<Arc<AppState>>,
) -> Result<Json<FrequencyDomainJsonArtifactResource>, ApiError> {
    json_artifact_resource(
        &state,
        "frequency_domain_eigen_branches.v1",
        "eigen/branches.v2.json",
        "/v2/sessions/current/analysis/frequency-domain/eigen/branches.v2",
    )
    .await
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/frequency-domain/eigen/field-sweep",
    responses((status = 200, description = "Frequency-domain eigen field sweep resource", body = FrequencyDomainJsonArtifactResource)),
    tag = "analysis"
)]
pub async fn get_frequency_domain_eigen_field_sweep(
    State(state): State<Arc<AppState>>,
) -> Result<Json<FrequencyDomainJsonArtifactResource>, ApiError> {
    json_artifact_resource(
        &state,
        "frequency_domain_eigen_field_sweep_resource.v1",
        "eigen/field_sweep.v1.json",
        "/v2/sessions/current/analysis/frequency-domain/eigen/field-sweep",
    )
    .await
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/frequency-domain/eigen/dispersion",
    responses((status = 200, description = "Frequency-domain eigen dispersion CSV resource", body = FrequencyDomainTextArtifactResource)),
    tag = "analysis"
)]
pub async fn get_frequency_domain_eigen_dispersion(
    State(state): State<Arc<AppState>>,
) -> Result<Json<FrequencyDomainTextArtifactResource>, ApiError> {
    let mut captured =
        capture_frequency_domain_artifact_set(&state, &["eigen/dispersion.csv"]).await?;
    captured.bind_artifact_path("eigen/dispersion.csv")?;
    let csv_snapshot = captured
        .source
        .read_member_bytes(
            "eigen/dispersion.csv",
            super::results::MAX_RESULT_ARTIFACT_BYTES,
        )?
        .map(|(bytes, digest)| {
            String::from_utf8(bytes)
                .map(|text| (text, digest))
                .map_err(|error| ApiError::internal(format!("failed to read text artifact: {error}")))
        })
        .transpose()?;
    captured.bind_artifact_path("eigen/dispersion/path.json")?;
    let path_metadata = read_dispersion_path_metadata_resource_from_source(
        &captured.source,
        "eigen/dispersion/path.json",
    )?;
    captured.bind_artifact_path("eigen/dispersion.csv")?;
    if let (Some((text, _)), Some(path_metadata)) = (csv_snapshot.as_ref(), path_metadata.as_ref())
    {
        validate_dispersion_path_metadata_against_csv(path_metadata, text).map_err(|error| {
            ApiError::internal(format!(
                "invalid eigen/dispersion/path.json against eigen/dispersion.csv: {error}"
            ))
        })?;
    }
    let (text, content_digest) = csv_snapshot
        .map(|(text, digest)| (Some(text), Some(digest)))
        .unwrap_or((None, None));
    let ready = text.is_some();
    let resource = FrequencyDomainTextArtifactResource {
        schema_version: "frequency_domain_eigen_dispersion.v1".to_string(),
        status: if ready { "ready" } else { "missing" }.to_string(),
        artifact_path: "eigen/dispersion.csv".to_string(),
        resource_key: "/v2/sessions/current/analysis/frequency-domain/eigen/dispersion".to_string(),
        content_type: "text/csv; charset=utf-8".to_string(),
        text,
        revision: content_digest.clone(),
        generation_id: ready.then(|| captured.generation_id()).flatten(),
        generation_status: ready.then(|| captured.generation_status()).flatten(),
        artifact_set_id: ready.then(|| captured.artifact_set_id.clone()).flatten(),
        session_id: ready
            .then(|| captured.identity.session_id.clone())
            .flatten(),
        run_id: ready.then(|| captured.identity.run_id.clone()).flatten(),
        stage_id: ready.then(|| captured.identity.stage_id.clone()).flatten(),
        mesh_generation_id: ready
            .then(|| captured.identity.mesh_generation_id.clone())
            .flatten(),
        content_digest,
        path_metadata,
        missing_reason: (!ready)
            .then(|| "artifact is not present in the active workspace".to_string()),
    };
    validate_current_frequency_domain_artifact_set(&state, &captured).await?;
    Ok(Json(resource))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/frequency-domain/eigen/diagnostics.v2",
    responses((status = 200, description = "Frequency-domain eigen diagnostics v2 resource", body = FrequencyDomainJsonArtifactResource)),
    tag = "analysis"
)]
pub async fn get_frequency_domain_eigen_diagnostics_v2(
    State(state): State<Arc<AppState>>,
) -> Result<Json<FrequencyDomainJsonArtifactResource>, ApiError> {
    json_artifact_resource(
        &state,
        "frequency_domain_eigen_diagnostics.v1",
        "eigen/diagnostics.v2.json",
        "/v2/sessions/current/analysis/frequency-domain/eigen/diagnostics.v2",
    )
    .await
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/frequency-domain/eigen/diagnostics/solver.v1",
    responses((status = 200, description = "Frequency-domain eigen solver diagnostics v1 resource", body = FrequencyDomainJsonArtifactResource)),
    tag = "analysis"
)]
pub async fn get_frequency_domain_eigen_solver_diagnostics_v1(
    State(state): State<Arc<AppState>>,
) -> Result<Json<FrequencyDomainJsonArtifactResource>, ApiError> {
    json_artifact_resource(
        &state,
        "frequency_domain_eigen_solver_diagnostics.v1",
        "eigen/diagnostics/solver.v1.json",
        "/v2/sessions/current/analysis/frequency-domain/eigen/diagnostics/solver.v1",
    )
    .await
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/frequency-domain/eigen/modes/{sample_index}/{mode_index}",
    params(
        ("sample_index" = u32, Path, description = "K-path sample index"),
        ("mode_index" = u32, Path, description = "Raw mode index within the sample"),
    ),
    responses((status = 200, description = "Revisioned frequency-domain eigen mode resource", body = FrequencyDomainJsonArtifactResource)),
    tag = "analysis"
)]
pub async fn get_frequency_domain_eigen_mode(
    State(state): State<Arc<AppState>>,
    Path((sample_index, mode_index)): Path<(u32, u32)>,
) -> Result<Json<FrequencyDomainJsonArtifactResource>, ApiError> {
    let artifact_path = eigen_mode_artifact_path(sample_index, mode_index);
    let resource_key = format!(
        "/v2/sessions/current/analysis/frequency-domain/eigen/modes/{sample_index}/{mode_index}"
    );
    json_artifact_resource(
        &state,
        "frequency_domain_eigen_mode_resource.v1",
        &artifact_path,
        &resource_key,
    )
    .await
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/frequency-domain/eigen/mode-field/{sample_index}/{mode_index}/meta",
    params(
        ("sample_index" = u32, Path, description = "K-path sample index"),
        ("mode_index" = u32, Path, description = "Raw mode index"),
    ),
    responses((status = 200, description = "Frequency-domain mode field resource metadata", body = FrequencyDomainFieldResource)),
    tag = "analysis"
)]
pub async fn get_frequency_domain_eigen_mode_field_meta(
    State(state): State<Arc<AppState>>,
    Path((sample_index, mode_index)): Path<(u32, u32)>,
) -> Result<Json<FrequencyDomainFieldResource>, ApiError> {
    let mut captured = capture_frequency_domain_artifact_set(&state, &[]).await?;
    let artifact_path = eigen_mode_field_preferred_payload_path_in_source(
        &captured.source,
        sample_index,
        mode_index,
    )?;
    let field_id = format!(
        "analysis:eigen:sample-{:04}:mode-{:04}",
        sample_index, mode_index
    );
    let metadata = eigen_mode_field_metadata_in_source(
        &captured.source,
        sample_index,
        mode_index,
        &artifact_path,
    )?;
    field_resource(
        &state,
        &mut captured,
        "frequency_domain_mode_field.v1",
        &field_id,
        &artifact_path,
        &analysis_field_vector_resource_key(&field_id, "phase_rotated_real", Some(0.0)),
        "analysis/eigen",
        "delta_m",
        metadata,
    )
    .await
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/frequency-domain/fmr/peaks",
    responses((status = 200, description = "Frequency-domain FMR peaks resource", body = FrequencyDomainJsonArtifactResource)),
    tag = "analysis"
)]
pub async fn get_frequency_domain_fmr_peaks(
    State(state): State<Arc<AppState>>,
) -> Result<Json<FrequencyDomainJsonArtifactResource>, ApiError> {
    json_artifact_resource(
        &state,
        "frequency_domain_fmr_peaks_resource.v1",
        "fmr/peaks.v1.json",
        "/v2/sessions/current/analysis/frequency-domain/fmr/peaks",
    )
    .await
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/frequency-domain/fmr/resonance-fits",
    responses((status = 200, description = "Frequency-domain FMR resonance fits resource", body = FrequencyDomainJsonArtifactResource)),
    tag = "analysis"
)]
pub async fn get_frequency_domain_fmr_resonance_fits(
    State(state): State<Arc<AppState>>,
) -> Result<Json<FrequencyDomainJsonArtifactResource>, ApiError> {
    json_artifact_resource(
        &state,
        "frequency_domain_fmr_resonance_fits_resource.v1",
        "fmr/resonance_fits.v1.json",
        "/v2/sessions/current/analysis/frequency-domain/fmr/resonance-fits",
    )
    .await
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/frequency-domain/fmr/kittel-fit",
    responses((status = 200, description = "Frequency-domain FMR Kittel fit resource", body = FrequencyDomainJsonArtifactResource)),
    tag = "analysis"
)]
pub async fn get_frequency_domain_fmr_kittel_fit(
    State(state): State<Arc<AppState>>,
) -> Result<Json<FrequencyDomainJsonArtifactResource>, ApiError> {
    json_artifact_resource(
        &state,
        "frequency_domain_fmr_kittel_fit_resource.v1",
        "fmr/kittel_fit.v1.json",
        "/v2/sessions/current/analysis/frequency-domain/fmr/kittel-fit",
    )
    .await
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/frequency-domain/response/magnetic-sweep",
    responses((status = 200, description = "Frequency-domain driven response sweep resource", body = FrequencyDomainJsonArtifactResource)),
    tag = "analysis"
)]
pub async fn get_frequency_domain_response_magnetic_sweep(
    State(state): State<Arc<AppState>>,
) -> Result<Json<FrequencyDomainJsonArtifactResource>, ApiError> {
    json_artifact_resource_first_existing(
        &state,
        "frequency_domain_response_sweep_resource.v1",
        &[
            "response/magnetic_response_sweep.v3.json",
            "response/magnetic_response_sweep.v2.json",
            "response/magnetic_response_sweep.v1.json",
        ],
        "/v2/sessions/current/analysis/frequency-domain/response/magnetic-sweep",
    )
    .await
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/frequency-domain/response/progress.v1",
    responses((status = 200, description = "Frequency-domain driven response sweep progress resource", body = FrequencyDomainSweepProgressResource)),
    tag = "analysis"
)]
pub async fn get_frequency_domain_response_progress_v1(
    State(state): State<Arc<AppState>>,
) -> Result<Json<FrequencyDomainSweepProgressResource>, ApiError> {
    response_progress_resource(&state).await.map(Json)
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/frequency-domain/response/cancel-requested.v1",
    responses((status = 200, description = "Frequency-domain driven response sweep cancel-requested progress resource", body = FrequencyDomainSweepProgressResource)),
    tag = "analysis"
)]
pub async fn get_frequency_domain_response_cancel_requested_v1(
    State(state): State<Arc<AppState>>,
) -> Result<Json<FrequencyDomainSweepProgressResource>, ApiError> {
    response_cancel_requested_resource(&state).await.map(Json)
}

async fn response_cancel_requested_resource(
    state: &Arc<AppState>,
) -> Result<FrequencyDomainSweepProgressResource, ApiError> {
    let request_context = crate::capture_current_live_request_context(state).await?;
    let artifact_dir = require_current_live_artifact_dir(&state).await?;
    if try_resolve_artifact_path(&artifact_dir, "response/cancel_requested.v1.json")?.is_none() {
        return Err(ApiError::not_found(
            "frequency-domain response cancel-requested progress artifact is missing",
        ));
    }
    let progress = serde_json::from_value::<FrequencyDomainSweepProgressResource>(
        read_json_artifact_value(&artifact_dir, "response/cancel_requested.v1.json")?,
    )
    .map_err(|error| {
        ApiError::internal(format!(
            "invalid response cancel-requested progress artifact: {error}"
        ))
    })?;
    crate::validate_current_live_request_context(state, &request_context).await?;
    Ok(progress)
}

async fn response_progress_resource(
    state: &Arc<AppState>,
) -> Result<FrequencyDomainSweepProgressResource, ApiError> {
    if let Some(progress) = crate::live_accepted_projection::read_current_accepted_frequency_progress(state).await? {
        let progress_json = serde_json::to_string(&serde_json::json!({
            "schema_version": "fullmag.accepted_frequency_response_progress.v1",
            "status": progress.status,
            "total_frequency_count": progress.total_frequency_count,
            "completed_frequency_count": progress.completed_frequency_count,
            "frequency_index": progress.frequency_index,
            "frequency_hz": progress.current_frequency_hz,
            "iteration": progress.iteration,
            "relative_residual_l2_norm": progress.relative_residual_l2_norm,
        })).map_err(|error| ApiError::internal(format!("encode accepted frequency response progress: {error}")))?;
        return Ok(FrequencyDomainSweepProgressResource {
            schema_version: "frequency_response_progress.v1".into(),
            status: progress.status.clone(), state: progress.status, complete: false,
            total_frequency_points: progress.total_frequency_count,
            completed_frequency_points: progress.completed_frequency_count,
            written_frequency_point_artifacts: 0,
            current_frequency_hz: progress.current_frequency_hz,
            frequency_min_hz: None, frequency_max_hz: None, demag_mode: None,
            partial_artifacts_available: false, latest_artifact_manifest_path: None,
            missing_reason: None, progress_json: Some(progress_json),
        });
    }
    let request_context = crate::capture_current_live_request_context(state).await?;
    let artifact_dir = require_current_live_artifact_dir(&state).await?;
    if try_resolve_artifact_path(&artifact_dir, "response/progress.v1.json")?.is_some() {
        let progress = serde_json::from_value::<FrequencyDomainSweepProgressResource>(
            read_json_artifact_value(&artifact_dir, "response/progress.v1.json")?,
        )
        .map_err(|error| {
            ApiError::internal(format!("invalid response progress artifact: {error}"))
        })?;
        crate::validate_current_live_request_context(state, &request_context).await?;
        return Ok(progress);
    }

    let captured = capture_frequency_domain_artifact_set(
        state,
        &["response/magnetic_response_sweep.v3.json", "response/magnetic_response_sweep.v2.json"],
    )
    .await?;
    let (artifact_dir, generation) = {
        let (dir, gen_ref) = captured.local_dir_and_generation()?;
        (dir.to_path_buf(), gen_ref.cloned())
    };
    let generation = generation.as_ref();
    // Progress is intentionally mutable, but recheck after capturing the
    // result generation so a newly written live progress file still wins.
    if try_resolve_artifact_path(&artifact_dir, "response/progress.v1.json")?.is_some() {
        let progress = serde_json::from_value::<FrequencyDomainSweepProgressResource>(
            read_json_artifact_value(&artifact_dir, "response/progress.v1.json")?,
        )
        .map_err(|error| {
            ApiError::internal(format!("invalid response progress artifact: {error}"))
        })?;
        validate_current_frequency_domain_artifact_set(state, &captured).await?;
        return Ok(progress);
    }

    let artifacts = response_progress_artifact_snapshot(&artifact_dir, generation)?;
    let sweep_path = artifacts.sweep_path.as_deref();
    let sweep_payload = artifacts.sweep_payload.as_ref();
    let frequency_range_hz = sweep_payload
        .and_then(response_sweep_frequency_range_hz);
    let total_frequency_points = sweep_payload
        .map(response_sweep_total_frequency_points)
        .unwrap_or(0);
    let completed_frequency_points = artifacts.frequency_points.len() as u64;
    let current_frequency_hz = artifacts.current_frequency_hz;
    let manifest_payload = artifacts.manifest_payload.as_ref();
    let manifest_path = artifacts.manifest_path.clone();
    let total_frequency_points = manifest_payload
        .and_then(|payload| {
            payload
                .get("requested_frequency_point_count")
                .and_then(Value::as_u64)
                .or_else(|| {
                    frequency_domain_manifest_diagnostics_u64(payload, "requested_frequency_count")
                })
                .or_else(|| {
                    payload
                        .get("requested_execution")
                        .and_then(|requested| requested.get("frequency_point_count"))
                        .and_then(Value::as_u64)
                })
                .or_else(|| payload.get("point_count").and_then(Value::as_u64))
        })
        .unwrap_or(total_frequency_points);
    let completed_frequency_points = manifest_payload
        .and_then(frequency_domain_manifest_completed_frequency_points)
        .unwrap_or(completed_frequency_points);
    let written_frequency_point_artifacts = manifest_payload
        .and_then(|payload| {
            frequency_domain_manifest_diagnostics_u64(payload, "written_frequency_point_artifacts")
        })
        .unwrap_or(completed_frequency_points);
    let manifest_status = manifest_payload
        .and_then(|payload| payload.get("status"))
        .and_then(Value::as_str);
    let interrupted = manifest_payload
        .and_then(|payload| payload.get("interrupted"))
        .and_then(Value::as_bool)
        .or_else(|| manifest_status.map(|status| status == "interrupted"))
        .unwrap_or(false);
    let unavailable = manifest_status == Some("unavailable");
    let complete = manifest_payload
        .and_then(|payload| payload.get("complete"))
        .and_then(Value::as_bool)
        .unwrap_or_else(|| {
            !interrupted
                && !unavailable
                && total_frequency_points > 0
                && completed_frequency_points == total_frequency_points
        });
    let partial_artifacts_available = written_frequency_point_artifacts > 0 || sweep_path.is_some();
    let progress_state = if interrupted {
        "interrupted"
    } else if unavailable {
        "unavailable"
    } else if complete {
        "completed"
    } else if partial_artifacts_available {
        "running"
    } else {
        "not_started"
    };

    let status = if interrupted {
        "interrupted"
    } else if unavailable {
        "unavailable"
    } else if partial_artifacts_available {
        "ready"
    } else {
        "missing"
    }
    .to_string();
    let progress_json = serde_json::json!({
        "schema_version": "frequency_domain_sweep_progress.v1",
        "status": status.clone(),
        "complete": complete,
        "state": progress_state,
        "total_frequency_points": total_frequency_points,
        "completed_frequency_points": completed_frequency_points,
        "written_frequency_point_artifacts": written_frequency_point_artifacts,
        "current_frequency_hz": current_frequency_hz,
        "frequency_min_hz": frequency_range_hz.map(|range| range.0),
        "frequency_max_hz": frequency_range_hz.map(|range| range.1),
        "partial_artifacts_available": partial_artifacts_available,
        "latest_artifact_manifest_path": manifest_path.clone(),
    })
    .to_string();

    let progress = FrequencyDomainSweepProgressResource {
        schema_version: "frequency_domain_sweep_progress.v1".to_string(),
        status,
        state: progress_state.to_string(),
        complete,
        total_frequency_points,
        completed_frequency_points,
        written_frequency_point_artifacts,
        current_frequency_hz,
        frequency_min_hz: frequency_range_hz.map(|range| range.0),
        frequency_max_hz: frequency_range_hz.map(|range| range.1),
        demag_mode: None,
        partial_artifacts_available,
        latest_artifact_manifest_path: manifest_path,
        missing_reason: if unavailable {
            Some("frequency-domain response is unavailable".to_string())
        } else {
            (!partial_artifacts_available)
                .then(|| "response sweep progress artifacts are not present".to_string())
        },
        progress_json: Some(progress_json),
    };
    validate_current_frequency_domain_artifact_set(state, &captured).await?;
    Ok(progress)
}

#[derive(Debug, Default)]
struct ResponseProgressArtifactSnapshot {
    sweep_path: Option<String>,
    sweep_payload: Option<Value>,
    frequency_points: Vec<String>,
    current_frequency_hz: Option<f64>,
    manifest_path: Option<String>,
    manifest_payload: Option<Value>,
}

fn response_progress_artifact_snapshot(
    artifact_dir: &FsPath,
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
) -> Result<ResponseProgressArtifactSnapshot, ApiError> {
    let mut snapshot = ResponseProgressArtifactSnapshot::default();
    for artifact_path in [
        "response/magnetic_response_sweep.v3.json",
        "response/magnetic_response_sweep.v2.json",
        "response/magnetic_response_sweep.v1.json",
    ] {
        if let Some((payload, _)) = super::results::read_result_artifact_snapshot_in_generation(
            artifact_dir,
            artifact_path,
            generation,
        )? {
            snapshot.sweep_path = Some(artifact_path.to_string());
            snapshot.sweep_payload = Some(payload);
            break;
        }
    }
    snapshot.frequency_points = response_frequency_point_artifacts(artifact_dir, generation)?;
    if let Some(artifact_path) = snapshot.frequency_points.last() {
        snapshot.current_frequency_hz = super::results::read_result_artifact_snapshot_in_generation(
            artifact_dir,
            artifact_path,
            generation,
        )?
        .and_then(|(payload, _)| response_frequency_point_hz(&payload));
    }

    for artifact_path in [
        "frequency_domain/manifest.v1.json",
        "response/artifact_manifest.json",
    ] {
        if let Some((payload, _)) = super::results::read_result_artifact_snapshot_in_generation(
            artifact_dir,
            artifact_path,
            generation,
        )? {
            snapshot.manifest_path = Some(artifact_path.to_string());
            snapshot.manifest_payload = Some(payload);
            break;
        }
    }
    super::results::ensure_generation_capture_current(artifact_dir, generation)?;
    Ok(snapshot)
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/frequency-domain/response/diagnostics/solver.v1",
    responses((status = 200, description = "Frequency-domain response diagnostics resource", body = FrequencyDomainJsonArtifactResource)),
    tag = "analysis"
)]
pub async fn get_frequency_domain_response_solver_diagnostics_v1(
    State(state): State<Arc<AppState>>,
) -> Result<Json<FrequencyDomainJsonArtifactResource>, ApiError> {
    json_artifact_resource(
        &state,
        "frequency_domain_response_diagnostics.v1",
        "response/diagnostics/solver.v1.json",
        "/v2/sessions/current/analysis/frequency-domain/response/diagnostics/solver.v1",
    )
    .await
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/frequency-domain/response/diagnostics.v1",
    responses((status = 200, description = "Frequency-domain response diagnostics compatibility resource", body = FrequencyDomainJsonArtifactResource)),
    tag = "analysis"
)]
pub async fn get_frequency_domain_response_diagnostics_v1(
    State(state): State<Arc<AppState>>,
) -> Result<Json<FrequencyDomainJsonArtifactResource>, ApiError> {
    json_artifact_resource(
        &state,
        "frequency_domain_response_diagnostics.v1",
        "response/diagnostics/solver.v1.json",
        "/v2/sessions/current/analysis/frequency-domain/response/diagnostics.v1",
    )
    .await
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/frequency-domain/response/frequency-points/{frequency_index}",
    params(("frequency_index" = u32, Path, description = "Frequency point index")),
    responses((status = 200, description = "Frequency-domain response frequency point resource", body = FrequencyDomainJsonArtifactResource)),
    tag = "analysis"
)]
pub async fn get_frequency_domain_response_frequency_point(
    State(state): State<Arc<AppState>>,
    Path(frequency_index): Path<u32>,
) -> Result<Json<FrequencyDomainJsonArtifactResource>, ApiError> {
    let mut captured = capture_frequency_domain_artifact_set(
        &state,
        &["response/magnetic_response_sweep.v3.json", "response/magnetic_response_sweep.v2.json"],
    )
    .await?;
    let artifact_path = {
        let (artifact_dir, generation) = captured.local_dir_and_generation()?;
        response_frequency_point_artifact_path_from_sweep(
            artifact_dir,
            frequency_index,
            generation,
        )?
    }
    .unwrap_or_else(|| {
        format!(
            "response/frequency_points/frequency_{:04}.json",
            frequency_index
        )
    });
    captured.bind_artifact_path(&artifact_path)?;
    json_artifact_resource_first_existing_with_context(
        &state,
        captured,
        "frequency_domain_response_frequency_point.v1",
        &[artifact_path.as_str()],
        &format!(
            "/v2/sessions/current/analysis/frequency-domain/response/frequency-points/{}",
            frequency_index
        ),
    )
    .await
}

fn response_frequency_point_artifact_path_from_sweep(
    artifact_dir: &std::path::Path,
    frequency_index: u32,
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
) -> Result<Option<String>, ApiError> {
    let Some((sweep, _)) = read_preferred_response_sweep(artifact_dir, generation)?
    else {
        return Ok(None);
    };
    Ok(response_sweep_linked_path_from_value(
        &sweep,
        frequency_index,
        "frequency_point_artifact_path",
        "frequency_point_artifact_paths",
    ))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/frequency-domain/response/field/{frequency_index}/meta",
    params(("frequency_index" = u32, Path, description = "Frequency point index")),
    responses((status = 200, description = "Frequency-domain response field resource metadata", body = FrequencyDomainFieldResource)),
    tag = "analysis"
)]
pub async fn get_frequency_domain_response_field_meta(
    State(state): State<Arc<AppState>>,
    Path(frequency_index): Path<u32>,
) -> Result<Json<FrequencyDomainFieldResource>, ApiError> {
    let mut captured =
        capture_frequency_domain_artifact_set_with_cas_preference(&state, &[], false).await?;
    let (artifact_dir, generation) = {
        let (dir, gen_ref) = captured.local_dir_and_generation()?;
        (dir.to_path_buf(), gen_ref.cloned())
    };
    let generation = generation.as_ref();
    let frequency_point_artifact_path = response_frequency_point_artifact_path_from_sweep(
        &artifact_dir,
        frequency_index,
        generation,
    )?
    .unwrap_or_else(|| {
        format!(
            "response/frequency_points/frequency_{:04}.json",
            frequency_index
        )
    });
    let point_metadata = response_field_payload_metadata(
        &artifact_dir,
        &frequency_point_artifact_path,
        generation,
    )?;
    let artifact_path = if let Some(path) =
        response_field_payload_path_from_manifest(&artifact_dir, frequency_index, generation)?
    {
        path
    } else if let Some(path) =
        response_field_payload_path_from_sweep(&artifact_dir, frequency_index, generation)?
    {
        path
    } else if let Some(path) = response_field_payload_path_from_point_artifact(
        &artifact_dir,
        &frequency_point_artifact_path,
        generation,
    )? {
        path
    } else {
        format!(
            "response/field_payloads.zarr/frequency_{:04}/vector_xyz_complex/0.0.0",
            frequency_index
        )
    };
    let field_id = format!(
        "analysis:frequency-response:frequency-{:04}",
        frequency_index
    );
    let resource_key = analysis_field_vector_resource_key(
        &field_id,
        &point_metadata.default_view,
        point_metadata.default_phase_rad,
    );
    field_resource(
        &state,
        &mut captured,
        "frequency_domain_response_field.v1",
        &field_id,
        &artifact_path,
        &resource_key,
        "analysis/frequency-response",
        "delta_m",
        Some(point_metadata),
    )
    .await
}

fn analysis_field_vector_resource_key(
    field_id: &str,
    default_view: &str,
    default_phase_rad: Option<f64>,
) -> String {
    format!(
        "/v2/sessions/current/data/fields/{}/samples/vector?view={}&phase_rad={}",
        field_id,
        default_view,
        default_phase_rad.unwrap_or(0.0)
    )
}

fn response_field_payload_path_from_manifest(
    artifact_dir: &std::path::Path,
    frequency_index: u32,
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
) -> Result<Option<String>, ApiError> {
    let Some((manifest, _)) = super::results::read_result_artifact_snapshot_in_generation(
        artifact_dir,
        "frequency_domain/manifest.v1.json",
        generation,
    )?
    else {
        return Ok(None);
    };
    Ok(manifest
        .get("resources")
        .and_then(|resources| resources.get("response_field_resources"))
        .and_then(Value::as_array)
        .and_then(|resources| {
            resources.iter().find_map(|resource| {
                let resource = resource.as_object()?;
                let index = resource.get("frequency_index")?.as_u64()?;
                if index == u64::from(frequency_index) {
                    resource
                        .get("payload_path")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                } else {
                    None
                }
            })
        }))
}

fn response_field_payload_path_from_sweep(
    artifact_dir: &std::path::Path,
    frequency_index: u32,
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
) -> Result<Option<String>, ApiError> {
    response_sweep_linked_path(
        artifact_dir,
        frequency_index,
        "response_field_payload_path",
        "response_field_payload_paths",
        generation,
    )
}

fn response_field_payload_path_from_point_artifact(
    artifact_dir: &std::path::Path,
    frequency_point_artifact_path: &str,
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
) -> Result<Option<String>, ApiError> {
    let Some((payload, _)) = super::results::read_result_artifact_snapshot_in_generation(
        artifact_dir,
        frequency_point_artifact_path,
        generation,
    )?
    else {
        return Ok(None);
    };
    payload
        .get("field_payload_path")
        .and_then(Value::as_str)
        .map(str::to_string)
        .map(Some)
        .ok_or_else(|| {
            ApiError::internal(format!(
                "missing required frequency response field_payload_path in '{}'",
                frequency_point_artifact_path
            ))
        })
}

pub(crate) fn read_preferred_response_sweep(
    artifact_dir: &std::path::Path,
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
) -> Result<Option<(Value, String)>, ApiError> {
    for path in ["response/magnetic_response_sweep.v3.json", "response/magnetic_response_sweep.v2.json", "response/magnetic_response_sweep.v1.json"] {
        if let Some(snapshot) = super::results::read_result_artifact_snapshot_in_generation(artifact_dir, path, generation)? {
            return Ok(Some(snapshot));
        }
    }
    Ok(None)
}

fn response_sweep_linked_path(
    artifact_dir: &std::path::Path,
    frequency_index: u32,
    point_field: &str,
    list_field: &str,
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
) -> Result<Option<String>, ApiError> {
    let Some((sweep, _)) = read_preferred_response_sweep(artifact_dir, generation)?
    else {
        return Ok(None);
    };
    Ok(response_sweep_linked_path_from_value(
        &sweep,
        frequency_index,
        point_field,
        list_field,
    ))
}

fn response_sweep_linked_path_from_value(
    sweep: &Value,
    frequency_index: u32,
    point_field: &str,
    list_field: &str,
) -> Option<String> {
    if let Some(path) = sweep
        .get("points")
        .and_then(Value::as_array)
        .and_then(|points| {
            points.iter().find_map(|point| {
                let point = point.as_object()?;
                let index = point.get("frequency_index")?.as_u64()?;
                if index == u64::from(frequency_index) {
                    point
                        .get(point_field)
                        .and_then(Value::as_str)
                        .map(str::to_string)
                } else {
                    None
                }
            })
        })
    {
        return Some(path);
    }
    sweep
        .get(list_field)
        .and_then(Value::as_array)
        .and_then(|paths| paths.get(frequency_index as usize))
        .and_then(Value::as_str)
        .map(str::to_string)
}

async fn json_artifact_resource(
    state: &Arc<AppState>,
    schema_version: &str,
    artifact_path: &str,
    resource_key: &str,
) -> Result<Json<FrequencyDomainJsonArtifactResource>, ApiError> {
    json_artifact_resource_first_existing(state, schema_version, &[artifact_path], resource_key)
        .await
}

async fn json_artifact_resource_first_existing(
    state: &Arc<AppState>,
    schema_version: &str,
    artifact_paths: &[&str],
    resource_key: &str,
) -> Result<Json<FrequencyDomainJsonArtifactResource>, ApiError> {
    let captured = capture_frequency_domain_artifact_set(state, artifact_paths).await?;
    json_artifact_resource_first_existing_with_context(
        state,
        captured,
        schema_version,
        artifact_paths,
        resource_key,
    )
    .await
}

async fn json_artifact_resource_first_existing_with_context(
    state: &Arc<AppState>,
    mut captured: FrequencyDomainArtifactSetCapture,
    schema_version: &str,
    artifact_paths: &[&str],
    resource_key: &str,
) -> Result<Json<FrequencyDomainJsonArtifactResource>, ApiError> {
    for artifact_path in artifact_paths {
        captured.bind_artifact_path(artifact_path)?;
        if let Some((payload_value, content_digest)) = captured
            .source
            .read_member_json(artifact_path, super::results::MAX_RESULT_ARTIFACT_BYTES)?
        {
            let payload = decode_frequency_domain_artifact_payload(artifact_path, payload_value)?;
            let response = Json(FrequencyDomainJsonArtifactResource {
                schema_version: schema_version.to_string(),
                status: "ready".to_string(),
                artifact_path: (*artifact_path).to_string(),
                resource_key: resource_key.to_string(),
                payload: Some(payload),
                revision: Some(content_digest.clone()),
                generation_id: captured.generation_id(),
                generation_status: captured.generation_status(),
                content_digest: Some(content_digest),
                artifact_set_id: captured.artifact_set_id.clone(),
                session_id: captured.identity.session_id.clone(),
                run_id: captured.identity.run_id.clone(),
                stage_id: captured.identity.stage_id.clone(),
                mesh_generation_id: captured.identity.mesh_generation_id.clone(),
                missing_reason: None,
            });
            validate_current_frequency_domain_artifact_set(state, &captured).await?;
            return Ok(response);
        }
    }
    let missing_path = artifact_paths.first().copied().unwrap_or_default();
    captured.bind_artifact_path(missing_path)?;
    let response = Json(FrequencyDomainJsonArtifactResource {
        schema_version: schema_version.to_string(),
        status: "missing".to_string(),
        artifact_path: missing_path.to_string(),
        resource_key: resource_key.to_string(),
        payload: None,
        revision: None,
        generation_id: None,
        generation_status: None,
        content_digest: None,
        artifact_set_id: None,
        session_id: None,
        run_id: None,
        stage_id: None,
        mesh_generation_id: None,
        missing_reason: Some("artifact is not present in the active workspace".to_string()),
    });
    validate_current_frequency_domain_artifact_set(state, &captured).await?;
    Ok(response)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct FrequencyDomainLiveArtifactIdentity {
    session_id: Option<String>,
    run_id: Option<String>,
    stage_id: Option<String>,
    mesh_generation_id: Option<String>,
}

#[derive(Debug, Clone)]
struct FrequencyDomainCapturedStageIdentity {
    stage_id: Option<String>,
    kind: Option<String>,
    mesh_generation_id: Option<String>,
    artifact_refs: Vec<String>,
}

#[derive(Debug, Clone)]
struct FrequencyDomainCapturedLiveIdentity {
    session_id: String,
    run_id: Option<String>,
    stages: Vec<FrequencyDomainCapturedStageIdentity>,
    active_stage_index: Option<usize>,
    latest_mesh_generation_id: Option<String>,
    mesh_generation_id: Option<String>,
}

impl FrequencyDomainCapturedLiveIdentity {
    fn from_snapshot(snapshot: &SessionStateResponse) -> Self {
        let (stages, active_stage_index) = snapshot
            .stage_execution
            .as_ref()
            .map(|execution| {
                (
                    execution
                        .stages
                        .iter()
                        .map(|stage| FrequencyDomainCapturedStageIdentity {
                            stage_id: stage.stage_id.clone(),
                            kind: stage.kind.clone(),
                            mesh_generation_id: stage.mesh_generation_id.clone(),
                            artifact_refs: stage.artifact_refs.clone(),
                        })
                        .collect(),
                    execution.active_stage_index,
                )
            })
            .unwrap_or_default();
        Self {
            session_id: snapshot.session.session_id.clone(),
            run_id: snapshot
                .run
                .as_ref()
                .map(|run| run.run_id.clone())
                .or_else(|| Some(snapshot.session.run_id.clone())),
            stages,
            active_stage_index,
            latest_mesh_generation_id: snapshot
                .live_state
                .as_ref()
                .and_then(|live| live.latest_step.fem_mesh_generation_id.clone()),
            mesh_generation_id: snapshot
                .fem_mesh
                .as_ref()
                .and_then(|mesh| mesh.generation_id.clone()),
        }
    }

    fn artifact_identity(&self, artifact_path: &str) -> FrequencyDomainLiveArtifactIdentity {
        let expected_kind_fragment = if artifact_path.starts_with("eigen/") {
            Some("eigen")
        } else if artifact_path.starts_with("response/") {
            Some("frequency")
        } else {
            None
        };
        let stage = self
            .stages
            .iter()
            .rev()
            .find(|stage| {
                stage.artifact_refs.iter().any(|reference| {
                    reference == artifact_path || reference.ends_with(artifact_path)
                })
            })
            .or_else(|| {
                expected_kind_fragment.and_then(|fragment| {
                    self.stages.iter().rev().find(|stage| {
                        stage
                            .kind
                            .as_deref()
                            .is_some_and(|kind| kind.contains(fragment))
                    })
                })
            })
            .or_else(|| {
                self.active_stage_index
                    .and_then(|index| self.stages.get(index))
            });
        FrequencyDomainLiveArtifactIdentity {
            session_id: Some(self.session_id.clone()),
            run_id: self.run_id.clone(),
            stage_id: stage.and_then(|stage| stage.stage_id.clone()),
            mesh_generation_id: stage
                .and_then(|stage| stage.mesh_generation_id.clone())
                .or_else(|| self.latest_mesh_generation_id.clone())
                .or_else(|| self.mesh_generation_id.clone()),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct FrequencyDomainArtifactSetCapture {
    request_context: crate::types::CurrentLiveRequestContext,
    source: crate::modal_artifact_source::ModalArtifactSource,
    artifact_set_id: Option<String>,
    live_identity: FrequencyDomainCapturedLiveIdentity,
    artifact_path: String,
    identity: FrequencyDomainLiveArtifactIdentity,
}

impl FrequencyDomainArtifactSetCapture {
    fn local_dir_and_generation(
        &self,
    ) -> Result<
        (
            &std::path::Path,
            Option<&fullmag_runner::artifact_generation::GenerationCapture>,
        ),
        ApiError,
    > {
        match &self.source {
            crate::modal_artifact_source::ModalArtifactSource::LocalDirectory {
                root,
                generation,
            } => Ok((root.as_path(), generation.as_ref())),
            crate::modal_artifact_source::ModalArtifactSource::CasManifest { .. } => {
                Err(ApiError::not_found(
                    "artifact is not available in CAS modal generation",
                ))
            }
        }
    }

    fn generation_id(&self) -> Option<String> {
        self.source.generation_id().map(ToOwned::to_owned)
    }

    fn bind_artifact_path(&mut self, artifact_path: &str) -> Result<(), ApiError> {
        self.artifact_path = artifact_path.to_string();
        self.identity = self.live_identity.artifact_identity(artifact_path);
        match &self.source {
            crate::modal_artifact_source::ModalArtifactSource::LocalDirectory {
                generation, ..
            } => super::results::validate_generation_producer(
                generation.as_ref(),
                self.identity.run_id.as_deref(),
                self.identity.stage_id.as_deref(),
            ),
            crate::modal_artifact_source::ModalArtifactSource::CasManifest {
                manifest, ..
            } => {
                if let Some(expected_run) = self.identity.run_id.as_deref() {
                    if manifest.owner.run_id != expected_run {
                        return Err(ApiError::conflict(
                            "CAS modal generation belongs to a different run",
                        ));
                    }
                }
                if let Some(expected_stage) = self.identity.stage_id.as_deref() {
                    if manifest.owner.step_id != expected_stage {
                        return Err(ApiError::conflict(
                            "CAS modal generation belongs to a different stage",
                        ));
                    }
                }
                Ok(())
            }
        }
    }

    fn generation_status(&self) -> Option<FrequencyDomainArtifactGenerationStatus> {
        match &self.source {
            crate::modal_artifact_source::ModalArtifactSource::LocalDirectory {
                generation, ..
            } => {
                let Some(generation) = generation.as_ref() else {
                    return Some(FrequencyDomainArtifactGenerationStatus::LegacyUnverified);
                };
                if !generation
                    .commit
                    .content
                    .members
                    .contains_key(&self.artifact_path)
                {
                    return None;
                }
                let owner_bound = generation
                    .commit
                    .content
                    .producer
                    .as_ref()
                    .is_some_and(|producer| {
                        self.identity.run_id.as_deref() == Some(producer.run_id.as_str())
                            && self.identity.stage_id.as_deref() == Some(producer.stage_id.as_str())
                    });
                Some(if owner_bound {
                    FrequencyDomainArtifactGenerationStatus::MemberVerifiedOwnerBound
                } else {
                    FrequencyDomainArtifactGenerationStatus::MemberVerifiedUnbound
                })
            }
            crate::modal_artifact_source::ModalArtifactSource::CasManifest {
                manifest, ..
            } => {
                if !manifest.members.contains_key(&self.artifact_path) {
                    return None;
                }
                let owner_bound = self.identity.run_id.as_deref()
                    == Some(manifest.owner.run_id.as_str())
                    && self.identity.stage_id.as_deref() == Some(manifest.owner.step_id.as_str());
                Some(if owner_bound {
                    FrequencyDomainArtifactGenerationStatus::MemberVerifiedOwnerBound
                } else {
                    FrequencyDomainArtifactGenerationStatus::MemberVerifiedUnbound
                })
            }
        }
    }
}

pub(crate) fn validate_frequency_domain_field_artifact_owner(
    snapshot: &SessionStateResponse,
    artifact_path: &str,
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
) -> Result<(), ApiError> {
    let identity = FrequencyDomainCapturedLiveIdentity::from_snapshot(snapshot)
        .artifact_identity(artifact_path);
    super::results::validate_generation_producer(
        generation,
        identity.run_id.as_deref(),
        identity.stage_id.as_deref(),
    )
}

fn canonical_frequency_domain_artifact_root(
    artifact_root: &FsPath,
) -> Result<(PathBuf, Option<String>), ApiError> {
    let canonical = match std::fs::canonicalize(artifact_root) {
        Ok(canonical) => canonical,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok((artifact_root.to_path_buf(), None));
        }
        Err(error) => {
            return Err(ApiError::internal(format!(
                "failed to resolve active frequency-domain artifact directory: {error}"
            )));
        }
    };
    let canonical_path = canonical.to_string_lossy();
    let artifact_set_id = format!("sha256:{:x}", Sha256::digest(canonical_path.as_bytes()));
    Ok((canonical, Some(artifact_set_id)))
}

fn artifact_paths_target_driven_response(artifact_paths: &[&str]) -> bool {
    artifact_paths
        .iter()
        .any(|path| path.starts_with("response/") || path.starts_with("fmr/"))
}

async fn capture_frequency_domain_artifact_set(
    state: &Arc<AppState>,
    artifact_paths: &[&str],
) -> Result<FrequencyDomainArtifactSetCapture, ApiError> {
    let prefer_modal_cas = !artifact_paths_target_driven_response(artifact_paths);
    capture_frequency_domain_artifact_set_with_cas_preference(
        state,
        artifact_paths,
        prefer_modal_cas,
    )
    .await
}

async fn capture_frequency_domain_artifact_set_with_cas_preference(
    state: &Arc<AppState>,
    artifact_paths: &[&str],
    prefer_modal_cas: bool,
) -> Result<FrequencyDomainArtifactSetCapture, ApiError> {
    let (mut source, request_context) = if prefer_modal_cas {
        crate::modal_artifact_source::resolve_current_modal_artifact_source(state).await?
    } else {
        crate::modal_artifact_source::resolve_current_local_frequency_domain_source(state).await?
    };
    let live_identity = {
        let session_epoch = state
            .current_live_session_epoch
            .load(std::sync::atomic::Ordering::Acquire);
        let current = state.current_live_state.read().await;
        let snapshot = current
            .as_ref()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        crate::ensure_current_live_request_context(snapshot, &request_context, session_epoch)?;
        FrequencyDomainCapturedLiveIdentity::from_snapshot(snapshot)
    };
    let artifact_set_id = match &mut source {
        crate::modal_artifact_source::ModalArtifactSource::LocalDirectory {
            root,
            generation: _,
        } => {
            let (canonical_root, set_id) = canonical_frequency_domain_artifact_root(root)?;
            *root = canonical_root;
            set_id
        }
        crate::modal_artifact_source::ModalArtifactSource::CasManifest { manifest, .. } => {
            Some(manifest.generation_id.clone())
        }
    };
    let artifact_path = artifact_paths.first().copied().unwrap_or_default();
    let mut captured = FrequencyDomainArtifactSetCapture {
        request_context,
        source,
        artifact_set_id,
        live_identity,
        artifact_path: artifact_path.to_string(),
        identity: FrequencyDomainLiveArtifactIdentity::default(),
    };
    captured.identity = captured.live_identity.artifact_identity(artifact_path);
    if !artifact_path.is_empty() {
        captured.bind_artifact_path(artifact_path)?;
    }
    Ok(captured)
}

async fn validate_current_frequency_domain_artifact_set(
    state: &Arc<AppState>,
    captured: &FrequencyDomainArtifactSetCapture,
) -> Result<(), ApiError> {
    let session_epoch = state
        .current_live_session_epoch
        .load(std::sync::atomic::Ordering::Acquire);
    let live_identity = {
        let current = state.current_live_state.read().await;
        let snapshot = current
            .as_ref()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        crate::ensure_current_live_request_context(
            snapshot,
            &captured.request_context,
            session_epoch,
        )?;
        FrequencyDomainCapturedLiveIdentity::from_snapshot(snapshot)
    };
    if live_identity.artifact_identity(&captured.artifact_path) != captured.identity {
        return Err(ApiError::conflict("frequency_domain_artifact_set_stale"));
    }
    match &captured.source {
        crate::modal_artifact_source::ModalArtifactSource::LocalDirectory {
            root,
            generation,
        } => {
            let artifact_root = {
                let current = state.current_live_state.read().await;
                let snapshot = current
                    .as_ref()
                    .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
                crate::session::current_artifact_dir(snapshot).ok_or_else(|| {
                    ApiError::not_found("no artifact directory for the active workspace")
                })?
            };
            let (artifact_dir, artifact_set_id) =
                canonical_frequency_domain_artifact_root(&artifact_root)?;
            if artifact_dir != *root || artifact_set_id != captured.artifact_set_id {
                return Err(ApiError::conflict("frequency_domain_artifact_set_stale"));
            }
            super::results::ensure_generation_capture_current(root, generation.as_ref())?;
        }
        crate::modal_artifact_source::ModalArtifactSource::CasManifest { manifest, .. } => {
            let (current_source, _) =
                crate::modal_artifact_source::resolve_current_modal_artifact_source(state).await?;
            if current_source.generation_id() != Some(manifest.generation_id.as_str()) {
                return Err(ApiError::conflict("frequency_domain_artifact_set_stale"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) async fn capture_frequency_domain_artifact_set_for_test(
    state: &Arc<AppState>,
    artifact_paths: &[&str],
) -> Result<FrequencyDomainArtifactSetCapture, ApiError> {
    capture_frequency_domain_artifact_set(state, artifact_paths).await
}

#[cfg(test)]
pub(crate) async fn validate_frequency_domain_artifact_set_for_test(
    state: &Arc<AppState>,
    captured: &FrequencyDomainArtifactSetCapture,
) -> Result<(), ApiError> {
    validate_current_frequency_domain_artifact_set(state, captured).await
}

pub(crate) fn decode_frequency_domain_artifact_payload(
    artifact_path: &str,
    value: Value,
) -> Result<FrequencyDomainJsonArtifactPayload, ApiError> {
    let object = value.as_object().ok_or_else(|| {
        ApiError::internal(format!(
            "frequency-domain artifact '{}' must contain a JSON object payload",
            artifact_path
        ))
    })?;
    let schema_version = object
        .get("schema_version")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            ApiError::internal(format!(
                "frequency-domain artifact '{}' is missing string schema_version",
                artifact_path
            ))
        })?
        .to_string();
    let (allowed_schemas, payload) = if artifact_path == "frequency_domain/manifest.v1.json" {
        (
            &["frequency_domain_manifest.v1" as &str][..],
            serde_json::from_value::<FrequencyDomainManifestArtifactPayload>(value)
                .map(FrequencyDomainJsonArtifactPayload::Manifest),
        )
    } else if artifact_path == "eigen/spectrum.v2.json" {
        (
            &["eigen_spectrum.v2" as &str][..],
            serde_json::from_value::<FrequencyDomainSpectrumArtifactPayload>(value)
                .map(FrequencyDomainJsonArtifactPayload::Spectrum),
        )
    } else if artifact_path == "eigen/spectrum.v3.json" {
        (
            &["eigen_spectrum.v3" as &str][..],
            serde_json::from_value::<FrequencyDomainSpectrumV3ArtifactPayload>(value)
                .map(FrequencyDomainJsonArtifactPayload::SpectrumV3),
        )
    } else if artifact_path == "eigen/fourier_spectrum.v1.json" {
        (
            &["eigen_fourier_spectrum.v1" as &str][..],
            serde_json::from_value::<FrequencyDomainFourierSpectrumArtifactPayload>(value)
                .map(FrequencyDomainJsonArtifactPayload::FourierSpectrum),
        )
    } else if artifact_path == "eigen/fourier_spectrum.v2.json" {
        (
            &["eigen_fourier_spectrum.v2" as &str][..],
            serde_json::from_value::<FrequencyDomainFourierSpectrumArtifactPayload>(value)
                .map(FrequencyDomainJsonArtifactPayload::FourierSpectrum),
        )
    } else if artifact_path == "eigen/branches.v2.json" {
        (
            &["eigen_branches.v2" as &str][..],
            serde_json::from_value::<FrequencyDomainBranchesArtifactPayload>(value)
                .map(FrequencyDomainJsonArtifactPayload::Branches),
        )
    } else if artifact_path == "eigen/field_sweep.v1.json" {
        (
            &["eigen/field_sweep.v1" as &str][..],
            serde_json::from_value::<FrequencyDomainFieldSweepArtifactPayload>(value)
                .map(FrequencyDomainJsonArtifactPayload::FieldSweep),
        )
    } else if artifact_path == "eigen/diagnostics.v2.json" {
        (
            &[
                "frequency_domain_modal_solver_diagnostics.v1",
                "frequency_domain_modal_solver_diagnostics.v2",
            ][..],
            serde_json::from_value::<FrequencyDomainDiagnosticsArtifactPayload>(value)
                .map(FrequencyDomainJsonArtifactPayload::Diagnostics),
        )
    } else if artifact_path == "eigen/diagnostics/solver.v1.json" {
        (
            &[
                "frequency_domain_modal_solver_diagnostics.v1",
                "frequency_domain_modal_solver_diagnostics.v2",
                "eigen_solver_diagnostics.v1",
            ][..],
            serde_json::from_value::<FrequencyDomainDiagnosticsArtifactPayload>(value)
                .map(FrequencyDomainJsonArtifactPayload::Diagnostics),
        )
    } else if artifact_path.starts_with("eigen/modes/") {
        (
            &["eigen_mode.v2" as &str][..],
            serde_json::from_value::<FrequencyDomainModeArtifactPayload>(value)
                .map(FrequencyDomainJsonArtifactPayload::Mode),
        )
    } else if artifact_path == "response/magnetic_response_sweep.v1.json"
        || artifact_path == "response/magnetic_response_sweep.v2.json"
        || artifact_path == "response/magnetic_response_sweep.v3.json"
    {
        (
            &["magnetic_response_sweep.v1", "magnetic_response_sweep.v2", "magnetic_response_sweep.v3"][..],
            serde_json::from_value::<FrequencyDomainResponseSweepArtifactPayload>(value)
                .map(FrequencyDomainJsonArtifactPayload::ResponseSweep),
        )
    } else if artifact_path.starts_with("response/frequency_points/") {
        (
            &["frequency_response_point.v1", "fullmag.fem.driven_response_point.v1"][..],
            serde_json::from_value::<FrequencyDomainResponsePointPayload>(value)
                .map(FrequencyDomainJsonArtifactPayload::ResponsePoint),
        )
    } else if artifact_path == "response/diagnostics/solver.v1.json"
        || artifact_path == "response/diagnostics.v1.json"
    {
        (
            &[
                "frequency_domain_response_diagnostics.v1",
                "frequency_domain_response_diagnostics.v2",
            ][..],
            serde_json::from_value::<FrequencyDomainDiagnosticsArtifactPayload>(value)
                .map(FrequencyDomainJsonArtifactPayload::Diagnostics),
        )
    } else if artifact_path == "fmr/peaks.v1.json" {
        (
            &["fmr/peaks.v1" as &str][..],
            serde_json::from_value::<FrequencyDomainFmrPeaksArtifactPayload>(value)
                .map(FrequencyDomainJsonArtifactPayload::FmrPeaks),
        )
    } else if artifact_path == "fmr/resonance_fits.v1.json" {
        (
            &["fmr/resonance_fits.v1" as &str][..],
            serde_json::from_value::<FrequencyDomainResonanceFitsArtifactPayload>(value)
                .map(FrequencyDomainJsonArtifactPayload::ResonanceFits),
        )
    } else if artifact_path == "fmr/kittel_fit.v1.json" {
        (
            &["fmr/kittel_fit.v1" as &str][..],
            serde_json::from_value::<FrequencyDomainKittelFitArtifactPayload>(value)
                .map(FrequencyDomainJsonArtifactPayload::KittelFit),
        )
    } else {
        return Err(ApiError::internal(format!(
            "unsupported frequency-domain JSON artifact path '{}', refusing untyped payload",
            artifact_path
        )));
    };

    if !allowed_schemas.contains(&schema_version.as_str()) {
        return Err(ApiError::internal(format!(
            "frequency-domain artifact '{}' has unsupported schema_version '{}', expected one of {}",
            artifact_path,
            schema_version,
            allowed_schemas.join(", ")
        )));
    }

    let payload = payload.map_err(|error| {
        ApiError::internal(format!(
            "invalid typed frequency-domain artifact '{}': {error}",
            artifact_path
        ))
    })?;
    if let FrequencyDomainJsonArtifactPayload::SpectrumV3(spectrum) = &payload {
        validate_frequency_domain_spectrum_v3(spectrum)?;
    }
    if let FrequencyDomainJsonArtifactPayload::FieldSweep(field_sweep) = &payload {
        validate_frequency_domain_field_sweep(field_sweep)?;
    }
    Ok(payload)
}

// Persisted field identity does not require an HTTP route. Legacy readers may
// still carry a transport key, but a key without an identity remains invalid.
fn modal_field_has_reference(
    field_id: Option<&str>,
    transport_key: Option<&str>,
) -> Result<bool, ApiError> {
    match (field_id, transport_key) {
        (Some(field_id), None) if !field_id.trim().is_empty() => Ok(true),
        (Some(field_id), Some(key)) if !field_id.trim().is_empty() && !key.trim().is_empty() => {
            Ok(true)
        }
        (None, None) => Ok(false),
        _ => Err(ApiError::internal(
            "eigen field sweep mode has an invalid field identity or orphan transport key",
        )),
    }
}

#[cfg(test)]
mod durable_field_reference_tests {
    use super::modal_field_has_reference;

    #[test]
    fn durable_field_identity_keeps_payload_available_without_transport() {
        assert!(
            modal_field_has_reference(
                Some("analysis:eigen:sample-0000:mode-0000"),
                None
            )
            .unwrap()
        );
        assert!(
            modal_field_has_reference(
                Some("field:legacy"),
                Some("/v2/sessions/current/data/fields/legacy")
            )
            .unwrap()
        );
        assert!(!modal_field_has_reference(None, None).unwrap());
        assert!(modal_field_has_reference(None, Some("/route")).is_err());
        assert!(modal_field_has_reference(Some(""), None).is_err());
        assert!(modal_field_has_reference(Some("field:owned"), Some(" ")).is_err());
    }
}

fn validate_frequency_domain_field_sweep(
    field_sweep: &FrequencyDomainFieldSweepArtifactPayload,
) -> Result<(), ApiError> {
    let has_typed_contract = field_sweep.source.is_some()
        || field_sweep.source_revision.is_some()
        || field_sweep.revision.is_some()
        || field_sweep.scan_axis.is_some()
        || field_sweep.units.is_some()
        || field_sweep.topology.is_some()
        || field_sweep.requested_execution.is_some()
        || field_sweep.resolved_execution.is_some()
        || field_sweep.cross_artifact_refs.is_some();
    if !has_typed_contract {
        return Ok(());
    }

    let Some(source) = field_sweep.source.as_ref() else {
        return Err(ApiError::internal(
            "eigen field sweep is missing typed source provenance",
        ));
    };
    let Some(source_revision) = field_sweep.source_revision.as_ref() else {
        return Err(ApiError::internal(
            "eigen field sweep is missing source_revision",
        ));
    };
    let Some(revision) = field_sweep.revision.as_ref() else {
        return Err(ApiError::internal(
            "eigen field sweep is missing dataset revision",
        ));
    };
    let Some(requested_sample_count) = field_sweep.requested_sample_count else {
        return Err(ApiError::internal(
            "eigen field sweep is missing requested_sample_count",
        ));
    };
    let Some(completed_sample_count) = field_sweep.completed_sample_count else {
        return Err(ApiError::internal(
            "eigen field sweep is missing completed_sample_count",
        ));
    };
    let Some(scan_axis) = field_sweep.scan_axis.as_ref() else {
        return Err(ApiError::internal(
            "eigen field sweep is missing typed scan_axis",
        ));
    };
    let Some(units) = field_sweep.units.as_ref() else {
        return Err(ApiError::internal(
            "eigen field sweep is missing typed units",
        ));
    };
    let Some(topology) = field_sweep.topology.as_ref() else {
        return Err(ApiError::internal(
            "eigen field sweep is missing typed topology",
        ));
    };
    let Some(requested_execution) = field_sweep.requested_execution.as_ref() else {
        return Err(ApiError::internal(
            "eigen field sweep is missing requested_execution provenance",
        ));
    };
    let Some(resolved_execution) = field_sweep.resolved_execution.as_ref() else {
        return Err(ApiError::internal(
            "eigen field sweep is missing resolved_execution provenance",
        ));
    };
    let Some(samples) = field_sweep.samples.as_ref() else {
        return Err(ApiError::internal(
            "eigen field sweep is missing typed samples",
        ));
    };
    let Some(cross_artifact_refs) = field_sweep.cross_artifact_refs.as_ref() else {
        return Err(ApiError::internal(
            "eigen field sweep is missing cross_artifact_refs",
        ));
    };

    if source.kind.trim().is_empty()
        || source.artifact.trim().is_empty()
        || source.revision.trim().is_empty()
        || source_revision.trim().is_empty()
        || revision.trim().is_empty()
    {
        return Err(ApiError::internal(
            "eigen field sweep has incomplete source or revision provenance",
        ));
    }
    if source.revision != *source_revision {
        return Err(ApiError::internal(
            "eigen field sweep source revision does not match source provenance",
        ));
    }
    if completed_sample_count > requested_sample_count {
        return Err(ApiError::internal(
            "eigen field sweep completed_sample_count exceeds requested_sample_count",
        ));
    }
    if field_sweep.complete == Some(true)
        && (completed_sample_count != requested_sample_count
            || samples.len() as u64 != completed_sample_count)
    {
        return Err(ApiError::internal(
            "complete eigen field sweep has inconsistent sample counts",
        ));
    }

    validate_field_sweep_axis(scan_axis, "eigen field sweep scan_axis")?;
    if units.frequency.trim().is_empty()
        || units.angular_frequency.trim().is_empty()
        || units.bias_field.trim().is_empty()
        || units.bias_field_display.trim().is_empty()
    {
        return Err(ApiError::internal(
            "eigen field sweep has incomplete units metadata",
        ));
    }
    validate_field_sweep_topology(topology, "eigen field sweep topology")?;
    validate_field_sweep_execution(requested_execution, "requested_execution")?;
    validate_field_sweep_execution(resolved_execution, "resolved_execution")?;

    let mut sample_ids = BTreeSet::new();
    let mut mode_ids = BTreeSet::new();
    for sample in samples {
        let Some(sample_id) = sample.sample_id.as_ref() else {
            return Err(ApiError::internal(
                "eigen field sweep contains a sample without sample_id",
            ));
        };
        if sample_id.trim().is_empty() || !sample_ids.insert(sample_id) {
            return Err(ApiError::internal(
                "eigen field sweep contains missing or duplicate sample_id",
            ));
        }
        if let Some(axis) = sample.scan_axis.as_ref() {
            validate_field_sweep_axis(axis, "eigen field sweep sample scan_axis")?;
        }
        if let Some(field) = sample.bias_field_a_per_m {
            if field.iter().any(|value| !value.is_finite()) {
                return Err(ApiError::internal(
                    "eigen field sweep contains non-finite bias_field_a_per_m",
                ));
            }
        }
        if let Some(field) = sample.bias_field_mu0_t {
            if field.iter().any(|value| !value.is_finite()) {
                return Err(ApiError::internal(
                    "eigen field sweep contains non-finite bias_field_mu0_t",
                ));
            }
        }
        if let Some(sample_topology) = sample.topology.as_ref() {
            validate_field_sweep_topology(sample_topology, "eigen field sweep sample topology")?;
        }
        if let Some(modes) = sample.modes.as_ref() {
            for mode in modes {
                if mode.sample_id != *sample_id || mode.mode_id.trim().is_empty() {
                    return Err(ApiError::internal(
                        "eigen field sweep mode has invalid sample or mode identity",
                    ));
                }
                if !mode_ids.insert((sample_id, &mode.mode_id)) {
                    return Err(ApiError::internal(
                        "eigen field sweep contains duplicate mode_id",
                    ));
                }
                if !mode.frequency_hz.is_finite()
                    || !mode.angular_frequency_rad_per_s.is_finite()
                    || mode.source_revision.trim().is_empty()
                    || mode.status.trim().is_empty()
                {
                    return Err(ApiError::internal(
                        "eigen field sweep contains invalid mode metadata",
                    ));
                }
                if mode.source_revision != *source_revision {
                    return Err(ApiError::internal(
                        "eigen field sweep mode source revision does not match dataset source_revision",
                    ));
                }
                if let Some(residual) = mode.residual_relative_l2 {
                    if !residual.is_finite() || residual < 0.0 {
                        return Err(ApiError::internal(
                            "eigen field sweep contains invalid residual_relative_l2",
                        ));
                    }
                }
                let has_field_reference = modal_field_has_reference(
                    mode.mode_field_id.as_deref(), mode.mode_field_resource_key.as_deref(),
                )?;
                let has_mode_artifact = match &mode.mode_artifact_path {
                    Some(path) if !path.trim().is_empty() => true,
                    None => false,
                    Some(_) => {
                        return Err(ApiError::internal(
                            "eigen field sweep mode mode_artifact_path must not be empty",
                        ));
                    }
                };
                if has_field_reference != has_mode_artifact {
                    return Err(ApiError::internal(
                        "eigen field sweep mode artifact path and field reference must be published together",
                    ));
                }
                if let Some(field_status) = mode.field_status.as_ref() {
                    if field_status.trim().is_empty() {
                        return Err(ApiError::internal(
                            "eigen field sweep mode field_status must not be empty",
                        ));
                    }
                    let normalized_status = field_status.trim().to_ascii_lowercase();
                    if (normalized_status == "spectrum-only" && has_field_reference)
                        || (normalized_status == "ready" && !has_field_reference)
                    {
                        return Err(ApiError::internal(
                            "eigen field sweep mode field_status contradicts field availability",
                        ));
                    }
                }
            }
        }
    }

    for reference in cross_artifact_refs {
        if reference.relation.trim().is_empty()
            || reference.artifact.trim().is_empty()
            || reference.revision.trim().is_empty()
        {
            return Err(ApiError::internal(
                "eigen field sweep contains incomplete cross-artifact reference",
            ));
        }
        if reference.relation == "source_spectrum" && reference.revision != *source_revision {
            return Err(ApiError::internal(
                "eigen field sweep source_spectrum revision does not match source_revision",
            ));
        }
    }
    Ok(())
}

fn validate_field_sweep_axis(
    axis: &FrequencyDomainFieldSweepAxisPayload,
    label: &str,
) -> Result<(), ApiError> {
    if axis.kind.trim().is_empty()
        || axis.coordinate.trim().is_empty()
        || axis.unit.trim().is_empty()
    {
        return Err(ApiError::internal(format!(
            "{label} has incomplete identity"
        )));
    }
    for conversion in &axis.display_conversions {
        if conversion.name.trim().is_empty()
            || conversion.unit.trim().is_empty()
            || !conversion.scale.is_finite()
            || conversion.scale == 0.0
        {
            return Err(ApiError::internal(format!(
                "{label} contains invalid display conversion"
            )));
        }
    }
    Ok(())
}

fn validate_field_sweep_topology(
    topology: &FrequencyDomainFieldSweepTopologyPayload,
    label: &str,
) -> Result<(), ApiError> {
    if topology.mesh_id.trim().is_empty()
        || topology.topology_revision.trim().is_empty()
        || topology.indexing.trim().is_empty()
        || topology.sample_axis.trim().is_empty()
        || topology.mode_axis.trim().is_empty()
    {
        return Err(ApiError::internal(format!(
            "{label} has incomplete identity"
        )));
    }
    Ok(())
}

fn validate_field_sweep_execution(
    execution: &FrequencyDomainFieldSweepExecutionPayload,
    label: &str,
) -> Result<(), ApiError> {
    if execution.backend.trim().is_empty()
        || execution.device.trim().is_empty()
        || execution.precision.trim().is_empty()
        || execution.execution_mode.trim().is_empty()
        || execution.engine.trim().is_empty()
        || execution.status.trim().is_empty()
        || execution
            .implementation_id
            .as_ref()
            .is_some_and(|value| value.trim().is_empty())
        || execution
            .fallback_reason
            .as_ref()
            .is_some_and(|value| value.trim().is_empty())
    {
        return Err(ApiError::internal(format!(
            "eigen field sweep {label} has incomplete execution provenance"
        )));
    }
    Ok(())
}

fn validate_frequency_domain_spectrum_v3(
    spectrum: &FrequencyDomainSpectrumV3ArtifactPayload,
) -> Result<(), ApiError> {
    let mut sample_ids = BTreeSet::new();
    let mut mode_ids = BTreeSet::new();
    for sample in &spectrum.samples {
        if sample.sample_id.trim().is_empty() || !sample_ids.insert(&sample.sample_id) {
            return Err(ApiError::internal(
                "eigen spectrum v3 contains missing or duplicate sample_id",
            ));
        }
        for mode in &sample.modes {
            if mode.mode_id.trim().is_empty() || !mode_ids.insert(&mode.mode_id) {
                return Err(ApiError::internal(
                    "eigen spectrum v3 contains missing or duplicate mode_id",
                ));
            }
            if !mode.frequency_hz.is_finite() {
                return Err(ApiError::internal(
                    "eigen spectrum v3 contains non-finite frequency_hz",
                ));
            }
            if mode
                .residual_relative_l2
                .is_some_and(|residual| !residual.is_finite() || residual < 0.0)
            {
                return Err(ApiError::internal(
                    "eigen spectrum v3 contains invalid residual_relative_l2",
                ));
            }
            modal_field_has_reference(
                mode.mode_field_id.as_deref(),
                mode.mode_field_resource_key.as_deref(),
            )?;
            validate_modal_participation(&mode.component_participation)?;
        }
    }
    Ok(())
}

fn validate_modal_participation(
    participation: &FrequencyDomainModalParticipationPayload,
) -> Result<(), ApiError> {
    if participation.schema_version != "modal_component_participation.v1"
        || participation.definition_id != "volume_weighted_complex_l2_fraction.v1"
        || participation.quantity_id.trim().is_empty()
        || participation.quantity_symbol.trim().is_empty()
        || participation.unit.trim().is_empty()
        || participation.component_basis != "global_cartesian_xyz"
        || participation.integration_method.trim().is_empty()
        || participation.qualification.trim().is_empty()
        || participation.provenance.solver_device.trim().is_empty()
        || participation.provenance.observable_lane.trim().is_empty()
    {
        return Err(ApiError::internal(
            "eigen spectrum v3 has invalid modal component participation metadata",
        ));
    }

    match participation.status {
        FrequencyDomainModalParticipationStatus::Ready => {
            let Some(global) = participation.global.as_ref() else {
                return Err(ApiError::internal(
                    "ready modal component participation is missing global fractions",
                ));
            };
            if participation.objects.is_empty() || participation.unavailable.is_some() {
                return Err(ApiError::internal(
                    "ready modal component participation has inconsistent availability fields",
                ));
            }
            if participation
                .provenance
                .source_mesh_identity
                .as_ref()
                .is_none()
            {
                return Err(ApiError::internal(
                    "ready modal component participation is missing source mesh identity",
                ));
            }
            let tolerance = modal_participation_sum_tolerance(participation.objects.len());
            validate_modal_participation_fractions(global, tolerance)?;
            if (global.total - 1.0).abs() > tolerance {
                return Err(ApiError::internal(
                    "ready modal component participation global total must equal one",
                ));
            }
            let mut object_ids = BTreeSet::new();
            let mut object_total = 0.0;
            let mut object_components = [0.0; 3];
            for object in &participation.objects {
                if object.object_id.trim().is_empty()
                    || !object_ids.insert(&object.object_id)
                    || !object.total_fraction.is_finite()
                    || object.total_fraction < 0.0
                {
                    return Err(ApiError::internal(
                        "ready modal component participation has invalid object coverage",
                    ));
                }
                validate_modal_participation_fractions(&object.components, tolerance)?;
                if (object.components.total - object.total_fraction).abs() > tolerance {
                    return Err(ApiError::internal(
                        "ready modal component participation object total does not match total_fraction",
                    ));
                }
                object_total += object.total_fraction;
                object_components[0] += object.components.x;
                object_components[1] += object.components.y;
                object_components[2] += object.components.z;
            }
            if (object_total - global.total).abs() > tolerance {
                return Err(ApiError::internal(
                    "ready modal component participation object totals do not match global total",
                ));
            }
            if (object_components[0] - global.x).abs() > tolerance
                || (object_components[1] - global.y).abs() > tolerance
                || (object_components[2] - global.z).abs() > tolerance
            {
                return Err(ApiError::internal(
                    "ready modal component participation object components do not match global components",
                ));
            }
        }
        FrequencyDomainModalParticipationStatus::Unavailable => {
            let Some(unavailable) = participation.unavailable.as_ref() else {
                return Err(ApiError::internal(
                    "unavailable modal component participation is missing its reason",
                ));
            };
            if participation.global.is_some()
                || !participation.objects.is_empty()
                || unavailable.reason_code != "component_participation_unavailable"
                || unavailable.detail.trim().is_empty()
            {
                return Err(ApiError::internal(
                    "unavailable modal component participation has inconsistent fields",
                ));
            }
        }
    }
    Ok(())
}

fn validate_modal_participation_fractions(
    fractions: &FrequencyDomainModalParticipationFractionsPayload,
    tolerance: f64,
) -> Result<(), ApiError> {
    if [fractions.total, fractions.x, fractions.y, fractions.z]
        .into_iter()
        .any(|value| !value.is_finite() || value < 0.0)
    {
        return Err(ApiError::internal(
            "modal component participation fractions must be finite and non-negative",
        ));
    }
    if (fractions.x + fractions.y + fractions.z - fractions.total).abs() > tolerance {
        return Err(ApiError::internal(
            "modal component participation component fractions must sum to total",
        ));
    }
    Ok(())
}

fn modal_participation_sum_tolerance(object_count: usize) -> f64 {
    128.0 * f64::EPSILON * (3_usize.saturating_mul(object_count)).max(1) as f64
}

fn response_sweep_total_frequency_points(payload: &Value) -> u64 {
    payload
        .get("points")
        .or_else(|| payload.get("frequencies"))
        .or_else(|| payload.get("frequency_points"))
        .and_then(Value::as_array)
        .map(|points| points.len() as u64)
        .or_else(|| {
            payload
                .get("frequencies_hz")
                .and_then(Value::as_array)
                .map(|frequencies| frequencies.len() as u64)
        })
        .unwrap_or(0)
}

fn response_sweep_frequency_range_hz(payload: &Value) -> Option<(f64, f64)> {
    let mut frequencies = Vec::new();
    if let Some(points) = payload
        .get("points")
        .or_else(|| payload.get("frequency_points"))
        .and_then(Value::as_array)
    {
        frequencies.extend(
            points
                .iter()
                .filter_map(response_frequency_point_hz)
                .filter(|value| value.is_finite() && *value > 0.0),
        );
    }
    if let Some(values) = payload
        .get("frequencies")
        .or_else(|| payload.get("frequencies_hz"))
        .and_then(Value::as_array)
    {
        frequencies.extend(
            values
                .iter()
                .filter_map(Value::as_f64)
                .filter(|value| value.is_finite() && *value > 0.0),
        );
    }
    let mut iter = frequencies.into_iter();
    let first = iter.next()?;
    Some(iter.fold((first, first), |(min_hz, max_hz), value| {
        (min_hz.min(value), max_hz.max(value))
    }))
}

fn frequency_domain_manifest_diagnostics_u64(payload: &Value, field_name: &str) -> Option<u64> {
    payload
        .get("diagnostics")
        .and_then(|diagnostics| diagnostics.get(field_name))
        .and_then(Value::as_u64)
}

fn frequency_domain_manifest_completed_frequency_points(payload: &Value) -> Option<u64> {
    frequency_domain_manifest_diagnostics_u64(payload, "completed_frequency_point_count")
        .or_else(|| frequency_domain_manifest_diagnostics_u64(payload, "completed_frequency_count"))
}

fn response_frequency_point_hz(payload: &Value) -> Option<f64> {
    payload
        .get("frequency_hz")
        .or_else(|| payload.get("frequencyHz"))
        .or_else(|| {
            payload.get("point").and_then(|point| {
                point
                    .get("frequency_hz")
                    .or_else(|| point.get("frequencyHz"))
            })
        })
        .and_then(Value::as_f64)
}

fn response_frequency_point_artifacts(
    artifact_dir: &std::path::Path,
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
) -> Result<Vec<String>, ApiError> {
    if let Some(generation) = generation {
        if let Some((sweep, _)) = read_preferred_response_sweep(artifact_dir, Some(generation))? {
            let compact_paths = if sweep.get("schema_version").and_then(Value::as_str) == Some("magnetic_response_sweep.v3") {
                Some(Value::Array(sweep.get("points").and_then(Value::as_array).ok_or_else(|| ApiError::conflict("frequency_domain_response_sweep_points_missing"))?
                    .iter().map(|point| point.get("frequency_point_artifact_path").or_else(|| point.get("point_path")).cloned()
                        .ok_or_else(|| ApiError::conflict("frequency_domain_response_sweep_point_link_missing")))
                    .collect::<Result<Vec<_>,ApiError>>()?))
            } else { None };
            if let Some(raw_paths) = compact_paths.as_ref().or_else(|| sweep.get("frequency_point_artifact_paths")) {
                let raw_paths = raw_paths.as_array().ok_or_else(|| {
                    ApiError::conflict(
                        "frequency_domain_response_sweep_point_links_malformed",
                    )
                })?;
                let mut seen = BTreeSet::new();
                let mut linked_paths = Vec::with_capacity(raw_paths.len());
                for raw_path in raw_paths {
                    let path = raw_path.as_str().ok_or_else(|| {
                        ApiError::conflict(
                            "frequency_domain_response_sweep_point_link_malformed",
                        )
                    })?;
                    crate::artifacts::sanitize_artifact_relative_path(path).map_err(|_| {
                        ApiError::conflict(
                            "frequency_domain_response_sweep_point_link_unsafe",
                        )
                    })?;
                    if !generation.commit.content.members.contains_key(path) {
                        return Err(ApiError::conflict(
                            "frequency_domain_response_sweep_point_link_not_in_generation",
                        ));
                    }
                    if !seen.insert(path) {
                        return Err(ApiError::conflict(
                            "frequency_domain_response_sweep_point_link_duplicate",
                        ));
                    }
                    linked_paths.push(path.to_string());
                }
                verify_response_frequency_point_members(
                    artifact_dir,
                    generation,
                    &linked_paths,
                )?;
                return Ok(linked_paths);
            }
        }

        const PREFIX: &str = "response/frequency_points/";
        let mut paths = generation
            .commit
            .content
            .members
            .keys()
            .filter_map(|path| {
                let remainder = path.strip_prefix(PREFIX)?;
                (!remainder.is_empty()
                    && !remainder.contains('/')
                    && remainder.ends_with(".json"))
                .then(|| path.clone())
            })
            .collect::<Vec<_>>();
        paths.sort();
        verify_response_frequency_point_members(artifact_dir, generation, &paths)?;
        return Ok(paths);
    }

    if let Some((sweep,_)) = read_preferred_response_sweep(artifact_dir, None)? {
        let compact = sweep.get("schema_version").and_then(Value::as_str) == Some("magnetic_response_sweep.v3");
        let mut linked_paths = if compact {
            sweep.get("points").and_then(Value::as_array)
                .ok_or_else(|| ApiError::conflict("frequency_domain_response_sweep_points_missing"))?
                .iter().map(|point| point.get("frequency_point_artifact_path").or_else(|| point.get("point_path"))
                    .and_then(Value::as_str).map(str::to_string)
                    .ok_or_else(|| ApiError::conflict("frequency_domain_response_sweep_point_link_missing")))
                .collect::<Result<Vec<_>,ApiError>>()?
        } else {
            sweep.get("frequency_point_artifact_paths").and_then(Value::as_array)
                .map(|paths| paths.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default()
        };
        if compact {
            for path in &linked_paths {
                if try_resolve_artifact_path(artifact_dir, path)?.is_none() {
                    return Err(ApiError::conflict("frequency_domain_response_sweep_point_link_missing"));
                }
            }
            return Ok(linked_paths);
        }
        linked_paths.retain(|path| try_resolve_artifact_path(artifact_dir, path).ok().flatten().is_some());
        if !linked_paths.is_empty() { return Ok(linked_paths); }
    }

    let frequency_points_dir = artifact_dir.join("response").join("frequency_points");
    if !frequency_points_dir.exists() {
        return Ok(Vec::new());
    }
    if !frequency_points_dir.is_dir() {
        return Err(ApiError::internal(
            "response/frequency_points exists but is not a directory",
        ));
    }
    let mut paths = Vec::new();
    for entry in std::fs::read_dir(&frequency_points_dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let relative = path
            .strip_prefix(artifact_dir)
            .unwrap_or(&path)
            .display()
            .to_string();
        paths.push(relative);
    }
    paths.sort();
    Ok(paths)
}

fn verify_response_frequency_point_members(
    artifact_dir: &std::path::Path,
    generation: &fullmag_runner::artifact_generation::GenerationCapture,
    paths: &[String],
) -> Result<(), ApiError> {
    for path in paths {
        generation.verify_member(artifact_dir, path).map_err(|error| {
            if generation.ensure_current(artifact_dir).is_err() {
                ApiError::conflict("frequency_domain_artifact_generation_stale")
            } else {
                ApiError::conflict(format!(
                    "frequency_domain_artifact_generation_member_mismatch: {path}: {error}"
                ))
            }
        })?;
    }
    super::results::ensure_generation_capture_current(artifact_dir, Some(generation))
}

fn read_dispersion_path_metadata_resource_from_source(
    source: &crate::modal_artifact_source::ModalArtifactSource,
    artifact_path: &str,
) -> Result<Option<FrequencyDomainKPathMetadataResource>, ApiError> {
    let Some((value, _)) =
        source.read_member_json(artifact_path, super::results::MAX_RESULT_ARTIFACT_BYTES)?
    else {
        return Ok(None);
    };
    let normalized = if value.get("sampling").is_some() {
        value
    } else {
        serde_json::json!({ "sampling": value })
    };
    let mut resource = serde_json::from_value::<FrequencyDomainKPathMetadataResource>(normalized)
        .map_err(|error| ApiError::internal(format!("invalid {artifact_path}: {error}")))?;
    normalize_and_validate_dispersion_path_metadata(&mut resource)
        .map_err(|error| ApiError::internal(format!("invalid {artifact_path}: {error}")))?;
    Ok(Some(resource))
}

fn normalize_and_validate_dispersion_path_metadata(
    resource: &mut FrequencyDomainKPathMetadataResource,
) -> Result<(), String> {
    let sampling = &mut resource.sampling;
    if sampling.kind != "path" {
        return Err(format!(
            "sampling.kind must be `path`, got `{}`",
            sampling.kind
        ));
    }
    if sampling.points.len() < 2 {
        return Err("sampling.points must include at least two control points".to_string());
    }
    for (point_index, point) in sampling.points.iter_mut().enumerate() {
        if !point.k_vector.iter().all(|value| value.is_finite()) {
            return Err(format!(
                "sampling.points[{point_index}].k_vector must contain finite values"
            ));
        }
        if let Some(label) = point.label.as_mut() {
            let trimmed = label.trim();
            if trimmed.is_empty() {
                point.label = None;
            } else if trimmed.len() != label.len() {
                *label = trimmed.to_string();
            }
        }
    }
    if sampling
        .samples_per_segment
        .iter()
        .any(|sample_count| *sample_count == 0)
    {
        return Err("sampling.samples_per_segment entries must be positive".to_string());
    }
    let expected_segment_count = if sampling.closed.unwrap_or(false) {
        sampling.points.len()
    } else {
        sampling.points.len() - 1
    };
    if sampling.samples_per_segment.len() != expected_segment_count {
        return Err(format!(
            "sampling expected {expected_segment_count} samples_per_segment entries, got {}",
            sampling.samples_per_segment.len()
        ));
    }
    Ok(())
}

#[derive(Debug, Clone)]
struct DispersionCsvPathSample {
    k_vector: [f64; 3],
    label: Option<String>,
}

fn validate_dispersion_path_metadata_against_csv(
    resource: &FrequencyDomainKPathMetadataResource,
    csv_content: &str,
) -> Result<(), String> {
    let csv_samples = parse_dispersion_csv_path_samples(csv_content)?;
    if csv_samples.is_empty() {
        return Ok(());
    }
    let expected_samples = expand_dispersion_path_metadata_samples(resource)?;
    for (sample_index, csv_sample) in csv_samples {
        let expected = expected_samples.get(sample_index as usize).ok_or_else(|| {
            format!(
                "dispersion.csv sample_index {sample_index} is outside path_metadata sample range"
            )
        })?;
        for (component_index, (actual, expected)) in csv_sample
            .k_vector
            .iter()
            .zip(expected.k_vector.iter())
            .enumerate()
        {
            if (actual - expected).abs() > 1.0e-6 {
                return Err(format!(
                    "dispersion.csv sample_index {sample_index} k_vector[{component_index}] \
                     = {actual} does not match path_metadata {expected}"
                ));
            }
        }
        if let (Some(actual_label), Some(expected_label)) =
            (csv_sample.label.as_deref(), expected.label.as_deref())
        {
            if actual_label != expected_label {
                return Err(format!(
                    "dispersion.csv sample_index {sample_index} label `{actual_label}` \
                     does not match path_metadata `{expected_label}`"
                ));
            }
        }
    }
    Ok(())
}

fn expand_dispersion_path_metadata_samples(
    resource: &FrequencyDomainKPathMetadataResource,
) -> Result<Vec<DispersionCsvPathSample>, String> {
    let sampling = &resource.sampling;
    let mut samples = Vec::new();
    let Some(first_point) = sampling.points.first() else {
        return Ok(samples);
    };
    samples.push(DispersionCsvPathSample {
        k_vector: first_point.k_vector,
        label: first_point.label.clone(),
    });
    for (segment_index, sample_count) in sampling.samples_per_segment.iter().enumerate() {
        let start = &sampling.points[segment_index % sampling.points.len()];
        let end = &sampling.points[(segment_index + 1) % sampling.points.len()];
        for offset in 1..=*sample_count {
            let t = offset as f64 / *sample_count as f64;
            let k_vector = [
                start.k_vector[0] + (end.k_vector[0] - start.k_vector[0]) * t,
                start.k_vector[1] + (end.k_vector[1] - start.k_vector[1]) * t,
                start.k_vector[2] + (end.k_vector[2] - start.k_vector[2]) * t,
            ];
            let label = (offset == *sample_count)
                .then(|| end.label.clone())
                .flatten();
            samples.push(DispersionCsvPathSample { k_vector, label });
        }
    }
    Ok(samples)
}

fn parse_dispersion_csv_path_samples(
    csv_content: &str,
) -> Result<BTreeMap<u64, DispersionCsvPathSample>, String> {
    let Some((header_line_number, header_line)) = csv_content
        .lines()
        .enumerate()
        .find(|(_, line)| !line.trim().is_empty())
    else {
        return Ok(BTreeMap::new());
    };
    let headers = header_line.split(',').map(str::trim).collect::<Vec<_>>();
    let find_column = |labels: &[&str]| {
        labels
            .iter()
            .find_map(|label| headers.iter().position(|header| header == label))
            .ok_or_else(|| format!("dispersion.csv missing {}", labels.join(" or ")))
    };
    let sample_index_col = find_column(&["sample_index"])?;
    let kx_col = find_column(&["kx_rad_per_m", "kx"])?;
    let ky_col = find_column(&["ky_rad_per_m", "ky"])?;
    let kz_col = find_column(&["kz_rad_per_m", "kz"])?;
    let label_col = headers.iter().position(|header| *header == "label");
    let mut samples: BTreeMap<u64, DispersionCsvPathSample> = BTreeMap::new();
    for (line_number, line) in csv_content.lines().enumerate() {
        if line_number <= header_line_number {
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let columns = trimmed.split(',').map(str::trim).collect::<Vec<_>>();
        let column = |name: &str, index: usize| {
            columns.get(index).copied().ok_or_else(|| {
                format!(
                    "dispersion.csv row {} missing {name} column value",
                    line_number + 1
                )
            })
        };
        let sample_index = column("sample_index", sample_index_col)?
            .parse::<u64>()
            .map_err(|error| {
                format!(
                    "invalid sample_index value in dispersion.csv row {}: {error}",
                    line_number + 1
                )
            })?;
        let parse_f64 = |name: &str, index: usize| {
            let raw = column(name, index)?;
            let value = raw.parse::<f64>().map_err(|error| {
                format!(
                    "invalid {name} value in dispersion.csv row {}: {error}",
                    line_number + 1
                )
            })?;
            if value.is_finite() {
                Ok(value)
            } else {
                Err(format!(
                    "dispersion.csv row {} {name} must be finite",
                    line_number + 1
                ))
            }
        };
        let label = label_col
            .and_then(|index| columns.get(index).copied())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let sample = DispersionCsvPathSample {
            k_vector: [
                parse_f64("kx", kx_col)?,
                parse_f64("ky", ky_col)?,
                parse_f64("kz", kz_col)?,
            ],
            label,
        };
        if let Some(existing) = samples.get(&sample_index) {
            for (component_index, (left, right)) in existing
                .k_vector
                .iter()
                .zip(sample.k_vector.iter())
                .enumerate()
            {
                if (left - right).abs() > 1.0e-12 {
                    return Err(format!(
                        "dispersion.csv sample_index {sample_index} has inconsistent \
                         k_vector[{component_index}] values"
                    ));
                }
            }
            if existing
                .label
                .as_deref()
                .filter(|value| !value.is_empty())
                .is_some()
                && sample
                    .label
                    .as_deref()
                    .filter(|value| !value.is_empty())
                    .is_some()
                && existing.label != sample.label
            {
                return Err(format!(
                    "dispersion.csv sample_index {sample_index} has inconsistent labels"
                ));
            }
            continue;
        }
        samples.insert(sample_index, sample);
    }
    Ok(samples)
}

async fn field_resource(
    state: &Arc<AppState>,
    captured: &mut FrequencyDomainArtifactSetCapture,
    schema_version: &str,
    field_id: &str,
    artifact_path: &str,
    resource_key: &str,
    source_family: &str,
    quantity: &str,
    metadata: Option<FrequencyDomainFieldMetadata>,
) -> Result<Json<FrequencyDomainFieldResource>, ApiError> {
    captured.bind_artifact_path(artifact_path)?;
    let metadata = metadata.unwrap_or_default();
    let content_digest = frequency_domain_field_content_digest_in_source(
        &captured.source,
        artifact_path,
        &metadata,
    )?;
    let present = content_digest.is_some();
    let generation_id = present.then(|| captured.generation_id()).flatten();
    let resource_key = generation_id.as_deref().map_or_else(
        || resource_key.to_string(),
        |generation_id| {
            format!("{resource_key}&expected_artifact_generation_id={generation_id}")
        },
    );
    let response = Json(FrequencyDomainFieldResource {
        schema_version: schema_version.to_string(),
        status: if present { "ready" } else { "missing" }.to_string(),
        field_id: field_id.to_string(),
        artifact_path: artifact_path.to_string(),
        resource_key,
        revision: content_digest.clone(),
        content_digest,
        generation_id,
        generation_status: present.then(|| captured.generation_status()).flatten(),
        source_family: source_family.to_string(),
        quantity: quantity.to_string(),
        value_kind: metadata.value_kind,
        component_basis: metadata.component_basis,
        component_count: metadata.component_count,
        components: metadata.components,
        payload_encoding: metadata.payload_encoding,
        binary_layout: metadata.binary_layout,
        complex_pair_count: metadata.complex_pair_count,
        payload_value_count: metadata.payload_value_count,
        storage_format: metadata.storage_format,
        zarr_store_path: metadata.zarr_store_path,
        zarr_array_path: metadata.zarr_array_path,
        zarr_chunk_path: metadata.zarr_chunk_path,
        zarr_dtype: metadata.zarr_dtype,
        zarr_shape: metadata.zarr_shape,
        zarr_chunk_shape: metadata.zarr_chunk_shape,
        zarr_compressor: metadata.zarr_compressor,
        compatibility_binary_payload_path: metadata.compatibility_binary_payload_path,
        tangent_field_payload_path: metadata.tangent_field_payload_path,
        tangent_payload_encoding: metadata.tangent_payload_encoding,
        tangent_value_kind: metadata.tangent_value_kind,
        tangent_component_basis: metadata.tangent_component_basis,
        tangent_component_count: metadata.tangent_component_count,
        tangent_components: metadata.tangent_components,
        tangent_complex_pair_count: metadata.tangent_complex_pair_count,
        tangent_payload_value_count: metadata.tangent_payload_value_count,
        available_views: metadata.available_views,
        default_view: metadata.default_view,
        default_phase_rad: metadata.default_phase_rad,
        missing_reason: (!present).then(|| {
            if captured.generation_id().is_some() {
                "field payload is not present in the active artifact generation".to_string()
            } else {
                "field payload is not present in the active workspace".to_string()
            }
        }),
    });
    validate_current_frequency_domain_artifact_set(state, captured).await?;
    Ok(response)
}

#[derive(Debug, Clone, Serialize)]
struct FrequencyDomainFieldMetadata {
    value_kind: String,
    component_basis: Option<String>,
    component_count: Option<u64>,
    components: Vec<String>,
    payload_encoding: Option<String>,
    binary_layout: Option<String>,
    complex_pair_count: Option<u64>,
    payload_value_count: Option<u64>,
    storage_format: Option<String>,
    zarr_store_path: Option<String>,
    zarr_array_path: Option<String>,
    zarr_chunk_path: Option<String>,
    zarr_dtype: Option<String>,
    zarr_shape: Option<Vec<u64>>,
    zarr_chunk_shape: Option<Vec<u64>>,
    zarr_compressor: Option<Value>,
    compatibility_binary_payload_path: Option<String>,
    tangent_field_payload_path: Option<String>,
    tangent_payload_encoding: Option<String>,
    tangent_value_kind: Option<String>,
    tangent_component_basis: Option<String>,
    tangent_component_count: Option<u64>,
    tangent_components: Option<Vec<String>>,
    tangent_complex_pair_count: Option<u64>,
    tangent_payload_value_count: Option<u64>,
    available_views: Vec<String>,
    default_view: String,
    default_phase_rad: Option<f64>,
}

fn frequency_domain_field_content_digest_in_source(
    source: &crate::modal_artifact_source::ModalArtifactSource,
    artifact_path: &str,
    metadata: &FrequencyDomainFieldMetadata,
) -> Result<Option<String>, ApiError> {
    match source {
        crate::modal_artifact_source::ModalArtifactSource::LocalDirectory {
            root,
            generation,
        } => frequency_domain_field_content_digest(root, artifact_path, metadata, generation.as_ref()),
        crate::modal_artifact_source::ModalArtifactSource::CasManifest { manifest, .. } => {
            let Some(member) = manifest.members.get(artifact_path) else {
                return Ok(None);
            };
            let metadata = serde_json::to_vec(metadata).map_err(|error| {
                ApiError::internal(format!(
                    "failed to serialize frequency-domain field metadata '{artifact_path}': {error}"
                ))
            })?;
            let mut digest = Sha256::new();
            digest.update(b"fullmag.frequency-domain-field-resource.committed.v1\0");
            digest.update((metadata.len() as u64).to_le_bytes());
            digest.update(metadata);
            digest.update(member.byte_length.to_le_bytes());
            digest.update(member.object_ref.as_bytes());
            Ok(Some(format!("sha256:{:x}", digest.finalize())))
        }
    }
}

fn frequency_domain_field_content_digest(
    artifact_dir: &std::path::Path,
    artifact_path: &str,
    metadata: &FrequencyDomainFieldMetadata,
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
) -> Result<Option<String>, ApiError> {
    let metadata = serde_json::to_vec(metadata).map_err(|error| {
        ApiError::internal(format!(
            "failed to serialize frequency-domain field metadata '{}': {error}",
            artifact_path
        ))
    })?;
    let mut digest = Sha256::new();
    if let Some(generation) = generation {
        let Some(member) = generation.commit.content.members.get(artifact_path) else {
            return Ok(None);
        };
        generation.verify_member(artifact_dir, artifact_path).map_err(|error| {
            if generation.ensure_current(artifact_dir).is_err() {
                ApiError::conflict("frequency_domain_artifact_generation_stale")
            } else {
                ApiError::conflict(format!(
                    "frequency_domain_artifact_generation_member_mismatch: {artifact_path}: {error}"
                ))
            }
        })?;
        digest.update(b"fullmag.frequency-domain-field-resource.committed.v1\0");
        if generation.commit.content.members.contains_key("response/magnetic_response_sweep.v3.json") {
            digest.update(b"fullmag.frequency-domain-field-source-map.v1\0");
            for path in ["input/descriptor.v1.json", "input/magnetic_node_indices.u64le"] {
                let source = generation.commit.content.members.get(path)
                    .ok_or_else(|| ApiError::conflict("response_field_source_map_member_missing"))?;
                generation.verify_member(artifact_dir, path).map_err(|error| ApiError::conflict(format!(
                    "response_field_source_map_member_mismatch: {path}: {error}")))?;
                digest.update(source.byte_length.to_le_bytes());
                digest.update(source.sha256.as_bytes());
            }
        }

        digest.update((metadata.len() as u64).to_le_bytes());
        digest.update(metadata);
        digest.update(member.byte_length.to_le_bytes());
        digest.update(member.sha256.as_bytes());
        return Ok(Some(format!("sha256:{:x}", digest.finalize())));
    }

    let Some(resolved) = try_resolve_artifact_path(artifact_dir, artifact_path)? else {
        return Ok(None);
    };
    let file = std::fs::File::open(&resolved).map_err(|error| {
        ApiError::internal(format!(
            "failed to read frequency-domain field payload '{}': {error}",
            artifact_path
        ))
    })?;
    let file_metadata = file.metadata().map_err(|error| {
        ApiError::internal(format!(
            "failed to inspect frequency-domain field payload '{}': {error}",
            artifact_path
        ))
    })?;
    if !file_metadata.is_file() {
        return Err(ApiError::internal(format!(
            "frequency-domain field payload '{artifact_path}' is not a regular file"
        )));
    }
    let byte_length = file_metadata.len();
    let read_limit = byte_length.checked_add(1).ok_or_else(|| {
        ApiError::internal(format!(
            "frequency-domain field payload '{artifact_path}' length cannot be bounded"
        ))
    })?;
    digest.update((metadata.len() as u64).to_le_bytes());
    digest.update(metadata);
    digest.update(byte_length.to_le_bytes());
    let mut reader = file.take(read_limit);
    let mut buffer = [0u8; 65536];
    let mut measured_length = 0u64;
    loop {
        let count = reader.read(&mut buffer).map_err(|error| {
            ApiError::internal(format!(
                "failed to hash frequency-domain field payload '{artifact_path}': {error}"
            ))
        })?;
        if count == 0 {
            break;
        }
        measured_length = measured_length.checked_add(count as u64).ok_or_else(|| {
            ApiError::internal(format!(
                "frequency-domain field payload '{artifact_path}' length overflow"
            ))
        })?;
        if measured_length > byte_length {
            return Err(ApiError::internal(format!(
                "frequency-domain field payload '{artifact_path}' changed while being hashed"
            )));
        }
        digest.update(&buffer[..count]);
    }
    if measured_length != byte_length {
        return Err(ApiError::internal(format!(
            "frequency-domain field payload '{artifact_path}' changed while being hashed"
        )));
    }
    Ok(Some(format!("sha256:{:x}", digest.finalize())))
}

pub(crate) fn response_field_content_digest_from_bytes(
    artifact_dir: &std::path::Path,
    frequency_point_artifact_path: &str,
    payload_artifact_path: &str,
    payload: &[u8],
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
) -> Result<String, ApiError> {
    let metadata = response_field_payload_metadata(
        artifact_dir,
        frequency_point_artifact_path,
        generation,
    )?;
    if let Some(generation) = generation {
        let member = generation.commit.content.members.get(payload_artifact_path)
            .ok_or_else(|| ApiError::conflict("frequency_domain_artifact_generation_member_missing"))?;
        if member.byte_length != payload.len() as u64
            || member.sha256 != fullmag_session::frequency_domain_artifact_generation::digest(payload)
        {
            return Err(ApiError::conflict(
                "frequency_domain_artifact_generation_member_mismatch",
            ));
        }
        // Reuse the canonical committed digest and its current-generation fence.
        return frequency_domain_field_content_digest(
            artifact_dir,
            payload_artifact_path,
            &metadata,
            Some(generation),
        )?.ok_or_else(|| ApiError::conflict("frequency_domain_artifact_generation_member_missing"));
    }
    frequency_domain_field_content_digest_from_bytes(payload_artifact_path, &metadata, payload)
}

fn frequency_domain_field_content_digest_from_bytes(
    artifact_path: &str,
    metadata: &FrequencyDomainFieldMetadata,
    payload: &[u8],
) -> Result<String, ApiError> {
    let metadata = serde_json::to_vec(metadata).map_err(|error| {
        ApiError::internal(format!(
            "failed to serialize frequency-domain field metadata '{}': {error}",
            artifact_path
        ))
    })?;
    let mut digest = Sha256::new();
    digest.update((metadata.len() as u64).to_le_bytes());
    digest.update(metadata);
    digest.update((payload.len() as u64).to_le_bytes());
    digest.update(payload);
    Ok(format!("sha256:{:x}", digest.finalize()))
}

#[cfg(test)]
mod field_content_digest_tests {
    use super::{frequency_domain_field_content_digest_from_bytes, FrequencyDomainFieldMetadata};

    #[test]
    fn same_length_payload_and_metadata_mutations_change_source_identity() {
        let mut metadata = FrequencyDomainFieldMetadata::default();
        let first = [0u8; 16];
        let mut second = first;
        second[..8].copy_from_slice(&1.0f64.to_le_bytes());
        let digest = |metadata: &FrequencyDomainFieldMetadata, payload: &[u8]| {
            frequency_domain_field_content_digest_from_bytes("field", metadata, payload).unwrap()
        };
        let initial = digest(&metadata, &first);
        assert_eq!(initial, digest(&metadata, &first));
        assert_ne!(initial, digest(&metadata, &second));
        metadata.default_phase_rad = Some(0.5);
        assert_ne!(initial, digest(&metadata, &first));
    }
}

impl Default for FrequencyDomainFieldMetadata {
    fn default() -> Self {
        Self {
            value_kind: "complex_vector".to_string(),
            component_basis: None,
            component_count: Some(3),
            components: vec!["x".to_string(), "y".to_string(), "z".to_string()],
            payload_encoding: None,
            binary_layout: None,
            complex_pair_count: None,
            payload_value_count: None,
            storage_format: None,
            zarr_store_path: None,
            zarr_array_path: None,
            zarr_chunk_path: None,
            zarr_dtype: None,
            zarr_shape: None,
            zarr_chunk_shape: None,
            zarr_compressor: None,
            compatibility_binary_payload_path: None,
            tangent_field_payload_path: None,
            tangent_payload_encoding: None,
            tangent_value_kind: None,
            tangent_component_basis: None,
            tangent_component_count: None,
            tangent_components: None,
            tangent_complex_pair_count: None,
            tangent_payload_value_count: None,
            available_views: default_complex_field_views(),
            default_view: "phase_rotated_real".to_string(),
            default_phase_rad: Some(0.0),
        }
    }
}

fn default_complex_field_views() -> Vec<String> {
    vec![
        "complex".to_string(),
        "real".to_string(),
        "imag".to_string(),
        "abs".to_string(),
        "amplitude".to_string(),
        "phase".to_string(),
        "phase_rotated_real".to_string(),
    ]
}

fn optional_u64_array_field(
    payload: &Value,
    field: &str,
    artifact_path: &str,
    label: &str,
) -> Result<Option<Vec<u64>>, ApiError> {
    let Some(value) = payload.get(field) else {
        return Ok(None);
    };
    let Some(array) = value.as_array() else {
        return Err(ApiError::internal(format!(
            "invalid {label} {field} in '{artifact_path}'"
        )));
    };
    let mut out = Vec::with_capacity(array.len());
    for item in array {
        let Some(value) = item.as_u64() else {
            return Err(ApiError::internal(format!(
                "invalid {label} {field} in '{artifact_path}'"
            )));
        };
        out.push(value);
    }
    Ok((!out.is_empty()).then_some(out))
}

fn copy_storage_metadata(
    payload: &Value,
    metadata: &mut FrequencyDomainFieldMetadata,
    artifact_path: &str,
    label: &str,
) -> Result<(), ApiError> {
    metadata.storage_format = payload
        .get("storage_format")
        .and_then(Value::as_str)
        .map(str::to_string);
    metadata.zarr_store_path = payload
        .get("zarr_store_path")
        .and_then(Value::as_str)
        .map(str::to_string);
    metadata.zarr_array_path = payload
        .get("zarr_array_path")
        .and_then(Value::as_str)
        .map(str::to_string);
    metadata.zarr_chunk_path = payload
        .get("zarr_chunk_path")
        .and_then(Value::as_str)
        .map(str::to_string);
    metadata.zarr_dtype = payload
        .get("zarr_dtype")
        .and_then(Value::as_str)
        .map(str::to_string);
    metadata.zarr_shape = optional_u64_array_field(payload, "zarr_shape", artifact_path, label)?;
    metadata.zarr_chunk_shape =
        optional_u64_array_field(payload, "zarr_chunk_shape", artifact_path, label)?;
    metadata.zarr_compressor = payload.get("zarr_compressor").cloned();
    metadata.compatibility_binary_payload_path = payload
        .get("compatibility_binary_payload_path")
        .and_then(Value::as_str)
        .map(str::to_string);
    Ok(())
}

fn response_field_payload_metadata(
    artifact_dir: &std::path::Path,
    frequency_point_artifact_path: &str,
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
) -> Result<FrequencyDomainFieldMetadata, ApiError> {
    let Some((mut payload, _)) = super::results::read_result_artifact_snapshot_in_generation(
        artifact_dir,
        frequency_point_artifact_path,
        generation,
    )?
    else {
        if generation.is_some() {
            return Err(ApiError::conflict(
                "frequency_domain_artifact_generation_field_metadata_missing",
            ));
        }
        return Ok(FrequencyDomainFieldMetadata::default());
    };
    if payload.get("schema_version").and_then(Value::as_str) == Some("fullmag.fem.driven_response_point.v1") {
        if let Some(field) = payload.get("field").and_then(Value::as_object).cloned() {
            let point = payload.as_object_mut().ok_or_else(|| ApiError::conflict("response_field_point_metadata_invalid"))?;
            for (key,value) in field {
                let public_key = match key.as_str() { "dtype" => "zarr_dtype", "shape" => "zarr_shape", _ => key.as_str() };
                point.entry(public_key.to_string()).or_insert(value);
            }
        }
    }
    let mut metadata = FrequencyDomainFieldMetadata::default();
    metadata.value_kind = payload
        .get("value_kind")
        .and_then(Value::as_str)
        .unwrap_or(&metadata.value_kind)
        .to_string();
    metadata.component_basis = payload
        .get("component_basis")
        .and_then(Value::as_str)
        .map(str::to_string);
    metadata.component_count = payload.get("component_count").and_then(Value::as_u64);
    if let Some(components) = payload
        .get("components")
        .and_then(Value::as_array)
        .map(|components| {
            components
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .filter(|components| !components.is_empty())
    {
        metadata.components = components;
    }
    metadata.payload_encoding = payload
        .get("payload_encoding")
        .and_then(Value::as_str)
        .map(str::to_string);
    metadata.binary_layout = payload
        .get("binary_layout")
        .and_then(Value::as_str)
        .map(str::to_string);
    metadata.complex_pair_count = payload.get("complex_pair_count").and_then(Value::as_u64);
    metadata.payload_value_count = payload.get("payload_value_count").and_then(Value::as_u64);
    copy_storage_metadata(
        &payload,
        &mut metadata,
        frequency_point_artifact_path,
        "frequency response field",
    )?;
    metadata.tangent_field_payload_path = payload
        .get("tangent_field_payload_path")
        .and_then(Value::as_str)
        .map(str::to_string);
    metadata.tangent_payload_encoding = payload
        .get("tangent_payload_encoding")
        .and_then(Value::as_str)
        .map(str::to_string);
    metadata.tangent_value_kind = payload
        .get("tangent_value_kind")
        .and_then(Value::as_str)
        .map(str::to_string);
    metadata.tangent_component_basis = payload
        .get("tangent_component_basis")
        .and_then(Value::as_str)
        .map(str::to_string);
    metadata.tangent_component_count = payload
        .get("tangent_component_count")
        .and_then(Value::as_u64);
    metadata.tangent_components = payload
        .get("tangent_components")
        .and_then(Value::as_array)
        .map(|components| {
            components
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .filter(|components| !components.is_empty());
    metadata.tangent_complex_pair_count = payload
        .get("tangent_complex_pair_count")
        .and_then(Value::as_u64);
    metadata.tangent_payload_value_count = payload
        .get("tangent_payload_value_count")
        .and_then(Value::as_u64);
    if let Some(available_views) = payload.get("available_views") {
        metadata.available_views = parse_available_views(
            frequency_point_artifact_path,
            "frequency response field",
            available_views,
        )?;
    }
    metadata.default_view = payload
        .get("default_view")
        .and_then(Value::as_str)
        .unwrap_or(&metadata.default_view)
        .to_string();
    metadata.default_phase_rad = payload
        .get("default_phase_rad")
        .and_then(Value::as_f64)
        .or(metadata.default_phase_rad);
    validate_component_count(
        frequency_point_artifact_path,
        "frequency response field",
        metadata.component_count,
        true,
    )?;
    validate_complex_payload_counts(
        frequency_point_artifact_path,
        "frequency response field",
        metadata.complex_pair_count,
        metadata.payload_value_count,
        true,
    )?;
    validate_available_views(
        frequency_point_artifact_path,
        "frequency response field",
        &metadata.available_views,
    )?;
    validate_default_view(
        frequency_point_artifact_path,
        "frequency response field",
        &metadata.available_views,
        &metadata.default_view,
    )?;
    validate_default_phase_rad(
        frequency_point_artifact_path,
        "frequency response field",
        metadata.default_phase_rad,
    )?;
    let tangent_metadata_present = metadata.tangent_field_payload_path.is_some()
        || metadata.tangent_component_count.is_some()
        || metadata.tangent_complex_pair_count.is_some()
        || metadata.tangent_payload_value_count.is_some();
    validate_component_count(
        frequency_point_artifact_path,
        "frequency response tangent field",
        metadata.tangent_component_count,
        tangent_metadata_present,
    )?;
    validate_complex_payload_counts(
        frequency_point_artifact_path,
        "frequency response tangent field",
        metadata.tangent_complex_pair_count,
        metadata.tangent_payload_value_count,
        tangent_metadata_present,
    )?;
    Ok(metadata)
}

fn eigen_mode_field_metadata_in_source(
    source: &crate::modal_artifact_source::ModalArtifactSource,
    sample_index: u32,
    mode_index: u32,
    artifact_path: &str,
) -> Result<Option<FrequencyDomainFieldMetadata>, ApiError> {
    let mode_artifact_path = format!(
        "eigen/modes/sample_{:04}/mode_{:04}.json",
        sample_index, mode_index
    );
    let mode_metadata =
        eigen_mode_field_metadata_from_mode_artifact_in_source(source, &mode_artifact_path)?;
    let payload_metadata = eigen_mode_field_payload_metadata_in_source(source, artifact_path)?;
    if source.generation_id().is_some() && mode_metadata.is_none() && payload_metadata.is_some() {
        return Err(ApiError::conflict(
            "frequency_domain_artifact_generation_field_metadata_missing",
        ));
    }
    if mode_metadata.is_none() && payload_metadata.is_some() {
        return Err(ApiError::internal(format!(
            "eigen mode field payload '{}' is present but metadata '{}' is missing",
            artifact_path, mode_artifact_path
        )));
    }
    let mut metadata = mode_metadata.unwrap_or_default();
    if let Some(payload_metadata) = payload_metadata {
        if let Some(payload_value_count) = payload_metadata.payload_value_count {
            let expected = metadata.payload_value_count.unwrap_or(payload_value_count);
            if expected != payload_value_count {
                return Err(ApiError::internal(format!(
                    "eigen mode field payload_value_count mismatch between '{}' and '{}'",
                    mode_artifact_path, artifact_path
                )));
            }
            metadata.payload_value_count = Some(payload_value_count);
        }
        if let Some(complex_pair_count) = payload_metadata.complex_pair_count {
            let expected = metadata.complex_pair_count.unwrap_or(complex_pair_count);
            if expected != complex_pair_count {
                return Err(ApiError::internal(format!(
                    "eigen mode field complex_pair_count mismatch between '{}' and '{}'",
                    mode_artifact_path, artifact_path
                )));
            }
            metadata.complex_pair_count = Some(complex_pair_count);
        }
    }
    validate_component_count(
        &mode_artifact_path,
        "eigen mode field",
        metadata.component_count,
        true,
    )?;
    validate_complex_payload_counts(
        &mode_artifact_path,
        "eigen mode field",
        metadata.complex_pair_count,
        metadata.payload_value_count,
        source.contains_member(artifact_path),
    )?;
    validate_available_views(
        &mode_artifact_path,
        "eigen mode field",
        &metadata.available_views,
    )?;
    validate_default_view(
        &mode_artifact_path,
        "eigen mode field",
        &metadata.available_views,
        &metadata.default_view,
    )?;
    validate_default_phase_rad(
        &mode_artifact_path,
        "eigen mode field",
        metadata.default_phase_rad,
    )?;
    Ok(Some(metadata))
}

fn eigen_mode_artifact_path(sample_index: u32, mode_index: u32) -> String {
    format!("eigen/modes/sample_{sample_index:04}/mode_{mode_index:04}.json")
}

fn legacy_eigen_mode_field_payload_path(sample_index: u32, mode_index: u32) -> String {
    format!("eigen/mode_fields/sample_{sample_index:04}/mode_{mode_index:04}/vector.bin")
}

fn eigen_mode_field_preferred_payload_path_in_source(
    source: &crate::modal_artifact_source::ModalArtifactSource,
    sample_index: u32,
    mode_index: u32,
) -> Result<String, ApiError> {
    let mode_artifact_path = eigen_mode_artifact_path(sample_index, mode_index);
    if let Some((mode, _)) =
        source.read_member_json(&mode_artifact_path, super::results::MAX_RESULT_ARTIFACT_BYTES)?
    {
        for field in ["zarr_chunk_path", "compatibility_binary_payload_path"] {
            if let Some(path) = mode.get(field).and_then(Value::as_str) {
                if source.contains_member(path) {
                    return Ok(path.to_string());
                }
            }
        }
    }
    Ok(legacy_eigen_mode_field_payload_path(
        sample_index,
        mode_index,
    ))
}

fn eigen_mode_field_metadata_from_mode_artifact_in_source(
    source: &crate::modal_artifact_source::ModalArtifactSource,
    mode_artifact_path: &str,
) -> Result<Option<FrequencyDomainFieldMetadata>, ApiError> {
    let Some((payload, _)) =
        source.read_member_json(mode_artifact_path, super::results::MAX_RESULT_ARTIFACT_BYTES)?
    else {
        return Ok(None);
    };
    let mut metadata = FrequencyDomainFieldMetadata::default();
    metadata.value_kind = payload
        .get("value_kind")
        .and_then(Value::as_str)
        .unwrap_or(&metadata.value_kind)
        .to_string();
    metadata.component_basis = payload
        .get("component_basis")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or(metadata.component_basis);
    metadata.component_count = payload.get("component_count").and_then(Value::as_u64);
    if let Some(components) = payload.get("components") {
        metadata.components = parse_available_views(
            mode_artifact_path,
            "eigen mode field components",
            components,
        )?;
    }
    metadata.payload_encoding = payload
        .get("payload_encoding")
        .and_then(Value::as_str)
        .map(str::to_string);
    metadata.binary_layout = payload
        .get("binary_layout")
        .and_then(Value::as_str)
        .map(str::to_string);
    metadata.complex_pair_count = payload.get("complex_pair_count").and_then(Value::as_u64);
    metadata.payload_value_count = payload.get("payload_value_count").and_then(Value::as_u64);
    copy_storage_metadata(
        &payload,
        &mut metadata,
        mode_artifact_path,
        "eigen mode field",
    )?;
    if let Some(available_views) = payload.get("available_views") {
        metadata.available_views =
            parse_available_views(mode_artifact_path, "eigen mode field", available_views)?;
    }
    metadata.default_view = payload
        .get("default_view")
        .and_then(Value::as_str)
        .unwrap_or(&metadata.default_view)
        .to_string();
    metadata.default_phase_rad = payload
        .get("default_phase_rad")
        .and_then(Value::as_f64)
        .or(metadata.default_phase_rad);
    Ok(Some(metadata))
}

fn eigen_mode_field_payload_metadata_in_source(
    source: &crate::modal_artifact_source::ModalArtifactSource,
    artifact_path: &str,
) -> Result<Option<FrequencyDomainFieldMetadata>, ApiError> {
    let Some(byte_count) = source.member_byte_length(artifact_path) else {
        return Ok(None);
    };
    if byte_count % 8 != 0 {
        return Err(ApiError::internal(format!(
            "invalid eigen mode field payload byte count in '{}'",
            artifact_path
        )));
    }
    let payload_value_count = byte_count / 8;
    if payload_value_count == 0 || payload_value_count % 6 != 0 {
        return Err(ApiError::internal(format!(
            "eigen mode field payload '{}' must contain complex xyz vector values",
            artifact_path
        )));
    }
    let mut metadata = FrequencyDomainFieldMetadata::default();
    metadata.value_kind = "complex_spatial_vector".to_string();
    metadata.component_basis = Some("global_xyz".to_string());
    metadata.payload_encoding = Some("f64_interleaved_real_imag_xyz".to_string());
    metadata.binary_layout = Some("complex_f64_pairs_little_endian".to_string());
    metadata.complex_pair_count = Some(payload_value_count / 2);
    metadata.payload_value_count = Some(payload_value_count);
    Ok(Some(metadata))
}

fn validate_component_count(
    artifact_path: &str,
    label: &str,
    component_count: Option<u64>,
    required: bool,
) -> Result<(), ApiError> {
    let Some(component_count) = component_count else {
        if required {
            return Err(ApiError::internal(format!(
                "missing required {label} component_count in '{artifact_path}'"
            )));
        }
        return Ok(());
    };
    if component_count == 0 || component_count > 64 {
        return Err(ApiError::internal(format!(
            "invalid {label} component_count in '{artifact_path}'"
        )));
    }
    Ok(())
}

fn validate_available_views(
    artifact_path: &str,
    label: &str,
    available_views: &[String],
) -> Result<(), ApiError> {
    for required_view in ["complex", "real", "imag", "phase", "phase_rotated_real"] {
        if !available_views.iter().any(|view| view == required_view) {
            return Err(ApiError::internal(format!(
                "missing required {label} available view '{required_view}' in '{artifact_path}'"
            )));
        }
    }
    if !available_views
        .iter()
        .any(|view| view == "abs" || view == "amplitude")
    {
        return Err(ApiError::internal(format!(
            "missing required {label} available view 'abs' or 'amplitude' in '{artifact_path}'"
        )));
    }
    Ok(())
}

fn parse_available_views(
    artifact_path: &str,
    label: &str,
    value: &Value,
) -> Result<Vec<String>, ApiError> {
    let Some(views) = value.as_array() else {
        return Err(ApiError::internal(format!(
            "invalid {label} available_views in '{artifact_path}'"
        )));
    };
    if views.is_empty() {
        return Err(ApiError::internal(format!(
            "invalid {label} available_views in '{artifact_path}'"
        )));
    }
    views
        .iter()
        .map(|view| {
            view.as_str().map(str::to_string).ok_or_else(|| {
                ApiError::internal(format!(
                    "invalid {label} available_views in '{artifact_path}'"
                ))
            })
        })
        .collect()
}

fn validate_default_view(
    artifact_path: &str,
    label: &str,
    available_views: &[String],
    default_view: &str,
) -> Result<(), ApiError> {
    if !available_views.iter().any(|view| view == default_view) {
        return Err(ApiError::internal(format!(
            "invalid {label} default_view '{default_view}' is not listed in available_views in '{artifact_path}'"
        )));
    }
    Ok(())
}

fn validate_default_phase_rad(
    artifact_path: &str,
    label: &str,
    default_phase_rad: Option<f64>,
) -> Result<(), ApiError> {
    let Some(default_phase_rad) = default_phase_rad else {
        return Ok(());
    };
    if !default_phase_rad.is_finite() {
        return Err(ApiError::internal(format!(
            "invalid {label} default_phase_rad in '{artifact_path}'"
        )));
    }
    Ok(())
}

fn validate_complex_payload_counts(
    artifact_path: &str,
    label: &str,
    complex_pair_count: Option<u64>,
    payload_value_count: Option<u64>,
    required: bool,
) -> Result<(), ApiError> {
    let Some(complex_pair_count) = complex_pair_count else {
        if required {
            return Err(ApiError::internal(format!(
                "missing required {label} complex_pair_count in '{artifact_path}'"
            )));
        }
        return Ok(());
    };
    let Some(payload_value_count) = payload_value_count else {
        if required {
            return Err(ApiError::internal(format!(
                "missing required {label} payload_value_count in '{artifact_path}'"
            )));
        }
        return Ok(());
    };
    let Some(expected_payload_value_count) = complex_pair_count.checked_mul(2) else {
        return Err(ApiError::internal(format!(
            "{label} complex_pair_count overflows payload_value_count in '{artifact_path}'"
        )));
    };
    if payload_value_count != expected_payload_value_count {
        return Err(ApiError::internal(format!(
            "invalid {label} payload_value_count in '{artifact_path}'"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod spectrum_residual_tests {
    use super::*;

    #[test]
    fn artifact_generation_status_uses_explicit_wire_values() {
        for (status, expected) in [
            (
                FrequencyDomainArtifactGenerationStatus::LegacyUnverified,
                "legacy_unverified",
            ),
            (
                FrequencyDomainArtifactGenerationStatus::MemberVerifiedUnbound,
                "member_verified_unbound",
            ),
            (
                FrequencyDomainArtifactGenerationStatus::MemberVerifiedOwnerBound,
                "member_verified_owner_bound",
            ),
        ] {
            let encoded = serde_json::to_string(&status).unwrap();
            assert_eq!(encoded, format!("\"{expected}\""));
            assert_eq!(
                serde_json::from_str::<FrequencyDomainArtifactGenerationStatus>(&encoded).unwrap(),
                status
            );
        }
    }

    fn spectrum() -> serde_json::Value {
        serde_json::json!({
            "schema_version": "eigen_spectrum.v3",
            "samples": [{
                "sample_id": "sample:0", "sample_index": 0,
                "modes": [{
                    "mode_id": "mode:0", "raw_mode_index": 0,
                    "frequency_hz": 9.3e9,
                    "component_participation": {
                        "schema_version": "modal_component_participation.v1",
                        "definition_id": "volume_weighted_complex_l2_fraction.v1",
                        "status": "unavailable", "quantity_id": "magnetization",
                        "quantity_symbol": "m", "unit": "1",
                        "component_basis": "global_cartesian_xyz",
                        "integration_method": "unavailable",
                        "qualification": "NOT VERIFIED",
                        "provenance": {"solver_device": "cpu", "observable_lane": "fem"},
                        "unavailable": {
                            "reason_code": "component_participation_unavailable",
                            "detail": "No exported mode field"
                        }
                    }
                }]
            }]
        })
    }

    #[test]
    fn spectrum_v3_rejects_non_boolean_mode_field_availability() {
        let mut input = spectrum();
        input["samples"][0]["modes"][0]["mode_field_available"] = serde_json::json!("false");
        assert!(decode_frequency_domain_artifact_payload("eigen/spectrum.v3.json", input).is_err());
    }

    #[test]
    fn missing_and_null_residual_remain_unavailable() {
        for explicit_null in [false, true] {
            let mut input = spectrum();
            if explicit_null {
                input["samples"][0]["modes"][0]["residual_relative_l2"] = Value::Null;
            }
            let parsed: FrequencyDomainSpectrumV3ArtifactPayload =
                serde_json::from_value(input).unwrap();
            assert_eq!(parsed.samples[0].modes[0].residual_relative_l2, None);
            assert!(validate_frequency_domain_spectrum_v3(&parsed).is_ok());
            let output = serde_json::to_value(&parsed).unwrap();
            assert!(output["samples"][0]["modes"][0]["residual_relative_l2"].is_null());
        }
    }

    #[test]
    fn measured_residual_is_preserved_and_invalid_values_are_rejected() {
        let mut input = spectrum();
        input["samples"][0]["modes"][0]["residual_relative_l2"] = serde_json::json!(2e-9);
        let mut parsed: FrequencyDomainSpectrumV3ArtifactPayload =
            serde_json::from_value(input).unwrap();
        assert_eq!(parsed.samples[0].modes[0].residual_relative_l2, Some(2e-9));
        assert!(validate_frequency_domain_spectrum_v3(&parsed).is_ok());
        for invalid in [-1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            parsed.samples[0].modes[0].residual_relative_l2 = Some(invalid);
            assert!(validate_frequency_domain_spectrum_v3(&parsed).is_err());
        }
    }
}

#[cfg(test)]
mod response_progress_generation_tests {
    use super::*;
    use std::path::PathBuf;

    struct TempArtifactRoot(PathBuf);

    impl TempArtifactRoot {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "response-progress-generation-{}",
                uuid::Uuid::new_v4()
            ));
            std::fs::create_dir_all(&root).unwrap();
            Self(root)
        }
    }

    impl Drop for TempArtifactRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn json_bytes(value: Value) -> Vec<u8> {
        serde_json::to_vec(&value).unwrap()
    }

    fn generation_with_two_frequency_points(
        root: &TempArtifactRoot,
        sweep: Value,
    ) -> fullmag_runner::artifact_generation::GenerationCapture {
        super::super::results::write_immutable_result_generation_for_test(
            &root.0,
            [
                (
                    "response/magnetic_response_sweep.v2.json".to_string(),
                    json_bytes(sweep),
                ),
                (
                    "response/frequency_points/frequency_0000.json".to_string(),
                    json_bytes(serde_json::json!({"frequency_hz": 10.0})),
                ),
                (
                    "response/frequency_points/frequency_0001.json".to_string(),
                    json_bytes(serde_json::json!({"frequency_hz": 20.0})),
                ),
            ],
            None,
        )
    }

    fn assert_progress_snapshot_conflict(
        result: Result<ResponseProgressArtifactSnapshot, ApiError>,
    ) {
        let error = match result {
            Ok(_) => panic!("invalid generation-backed point set must fail closed"),
            Err(error) => error,
        };
        assert_eq!(error.status, axum::http::StatusCode::CONFLICT);
    }

    #[test]
    fn progress_fallback_reads_v2_snapshot_and_ignores_stale_root_aliases() {
        let root = TempArtifactRoot::new();
        let linked_point = "response/frequency_points/frequency_0001.json";
        let generation = super::super::results::write_immutable_result_generation_for_test(
            &root.0,
            [
                (
                    "response/magnetic_response_sweep.v2.json".to_string(),
                    json_bytes(serde_json::json!({
                        "points": [{"frequency_hz": 10.0}, {"frequency_hz": 20.0}],
                        "frequency_point_artifact_paths": [linked_point]
                    })),
                ),
                (
                    linked_point.to_string(),
                    json_bytes(serde_json::json!({"frequency_hz": 20.0})),
                ),
                (
                    "frequency_domain/manifest.v1.json".to_string(),
                    json_bytes(serde_json::json!({
                        "schema_version": "frequency_domain_manifest.v1",
                        "requested_frequency_point_count": 3,
                        "diagnostics": {
                            "completed_frequency_point_count": 1,
                            "written_frequency_point_artifacts": 1
                        }
                    })),
                ),
            ],
            None,
        );

        let committed = response_progress_artifact_snapshot(&root.0, Some(&generation)).unwrap();
        assert_eq!(
            committed.sweep_path.as_deref(),
            Some("response/magnetic_response_sweep.v2.json")
        );
        assert_eq!(
            response_sweep_frequency_range_hz(committed.sweep_payload.as_ref().unwrap()),
            Some((10.0, 20.0))
        );
        assert_eq!(committed.frequency_points, vec![linked_point]);
        assert_eq!(committed.current_frequency_hz, Some(20.0));
        assert_eq!(
            committed.manifest_path.as_deref(),
            Some("frequency_domain/manifest.v1.json")
        );

        for (path, value) in [
            (
                "response/magnetic_response_sweep.v2.json",
                serde_json::json!({
                    "points": [{"frequency_hz": 999.0}],
                    "frequency_point_artifact_paths": [linked_point]
                }),
            ),
            (linked_point, serde_json::json!({"frequency_hz": 999.0})),
            (
                "frequency_domain/manifest.v1.json",
                serde_json::json!({"schema_version":"stale", "complete":true}),
            ),
            (
                "response/frequency_points/frequency_9999.json",
                serde_json::json!({"frequency_hz": 9999.0}),
            ),
        ] {
            let path = root.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, json_bytes(value)).unwrap();
        }

        let still_committed =
            response_progress_artifact_snapshot(&root.0, Some(&generation)).unwrap();
        assert_eq!(still_committed.sweep_payload, committed.sweep_payload);
        assert_eq!(still_committed.frequency_points, vec![linked_point]);
        assert_eq!(still_committed.current_frequency_hz, Some(20.0));
        assert_eq!(still_committed.manifest_payload, committed.manifest_payload);
    }

    #[test]
    fn progress_fallback_enumerates_only_v2_members_and_keeps_v1_membership() {
        let root = TempArtifactRoot::new();
        let indexed_point = "response/frequency_points/frequency_0000.json";
        let generation = super::super::results::write_immutable_result_generation_for_test(
            &root.0,
            [
                (
                    "response/magnetic_response_sweep.v2.json".to_string(),
                    json_bytes(serde_json::json!({"points":[{"frequency_hz": 1.0}]})),
                ),
                (
                    indexed_point.to_string(),
                    json_bytes(serde_json::json!({"frequency_hz": 1.0})),
                ),
            ],
            None,
        );
        let uncommitted_point = root.0.join("response/frequency_points/frequency_0001.json");
        std::fs::create_dir_all(uncommitted_point.parent().unwrap()).unwrap();
        std::fs::write(
            &uncommitted_point,
            json_bytes(serde_json::json!({"frequency_hz": 2.0})),
        )
        .unwrap();

        let v2 = response_progress_artifact_snapshot(&root.0, Some(&generation)).unwrap();
        assert_eq!(v2.frequency_points, vec![indexed_point]);
        assert_eq!(v2.current_frequency_hz, Some(1.0));

        let v1_root = TempArtifactRoot::new();
        let v1_point = "response/frequency_points/frequency_0000.json";
        let point_bytes = json_bytes(serde_json::json!({"frequency_hz": 3.0}));
        super::super::results::write_result_generation_for_test(
            &v1_root.0,
            v1_point,
            &point_bytes,
            None,
        );
        let v1_generation = fullmag_runner::artifact_generation::capture(&v1_root.0)
            .unwrap()
            .expect("v1 fixture should capture");
        let stale_extra = v1_root.0.join("response/frequency_points/frequency_0001.json");
        std::fs::write(
            &stale_extra,
            json_bytes(serde_json::json!({"frequency_hz": 4.0})),
        )
        .unwrap();

        let v1 = response_progress_artifact_snapshot(&v1_root.0, Some(&v1_generation)).unwrap();
        assert_eq!(v1.frequency_points, vec![v1_point]);
        assert_eq!(v1.current_frequency_hz, Some(3.0));
    }

    #[test]
    fn progress_fallback_rejects_malformed_duplicate_and_unlisted_point_links() {
        let valid_point = "response/frequency_points/frequency_0000.json";
        let invalid_links = [
            serde_json::json!("not-an-array"),
            serde_json::json!([valid_point, 20]),
            serde_json::json!(["../outside.json"]),
            serde_json::json!(["response/frequency_points/not-published.json"]),
            serde_json::json!([valid_point, valid_point]),
        ];

        for links in invalid_links {
            let root = TempArtifactRoot::new();
            let generation = generation_with_two_frequency_points(
                &root,
                serde_json::json!({
                    "points": [{"frequency_hz": 10.0}, {"frequency_hz": 20.0}],
                    "frequency_point_artifact_paths": links
                }),
            );
            assert_progress_snapshot_conflict(response_progress_artifact_snapshot(
                &root.0,
                Some(&generation),
            ));
        }
    }

    #[test]
    fn progress_fallback_verifies_every_enumerated_point_before_counting() {
        for remove_member in [false, true] {
            let root = TempArtifactRoot::new();
            let generation = generation_with_two_frequency_points(
                &root,
                serde_json::json!({
                    "points": [{"frequency_hz": 10.0}, {"frequency_hz": 20.0}]
                }),
            );
            let first_point = root
                .0
                .join("frequency_domain/generations")
                .join(generation.commit.generation_id.strip_prefix("sha256:").unwrap())
                .join("response/frequency_points/frequency_0000.json");
            if remove_member {
                std::fs::remove_file(first_point).unwrap();
            } else {
                let mut corrupted = std::fs::read(&first_point).unwrap();
                corrupted[0] ^= 1;
                std::fs::write(first_point, corrupted).unwrap();
            }

            assert_progress_snapshot_conflict(response_progress_artifact_snapshot(
                &root.0,
                Some(&generation),
            ));
        }
    }
}

#[cfg(test)]
mod accepted_response_reader_tests {
    use super::*;

    #[test]
    fn accepted_compact_response_versions_remain_truthful_in_public_payloads() {
        let sweep = decode_frequency_domain_artifact_payload("response/magnetic_response_sweep.v3.json",
            serde_json::json!({"schema_version":"magnetic_response_sweep.v3", "complete":true,
                "points":[{"frequency_index":0,"frequency_hz":1e9,"response_amplitude":0.5}]})).unwrap();
        let FrequencyDomainJsonArtifactPayload::ResponseSweep(sweep) = sweep else { panic!("response sweep expected"); };
        assert_eq!(sweep.schema_version, "magnetic_response_sweep.v3");
        assert_eq!(sweep.points.unwrap()[0].frequency_hz, Some(1e9));
        let point = decode_frequency_domain_artifact_payload("response/frequency_points/frequency_0000.json",
            serde_json::json!({"schema_version":"fullmag.fem.driven_response_point.v1", "frequency_index":0,"frequency_hz":1e9})).unwrap();
        assert!(matches!(point, FrequencyDomainJsonArtifactPayload::ResponsePoint(_)));
    }

    #[test]
    fn accepted_compact_sweep_does_not_read_redundant_dense_v2() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("response")).unwrap();
        std::fs::write(root.path().join("response/magnetic_response_sweep.v3.json"),
            br#"{"schema_version":"magnetic_response_sweep.v3","points":[]}"#).unwrap();
        std::fs::write(root.path().join("response/magnetic_response_sweep.v2.json"), b"invalid redundant dense JSON").unwrap();
        let (sweep,_) = read_preferred_response_sweep(root.path(), None).unwrap().unwrap();
        assert_eq!(sweep["schema_version"], "magnetic_response_sweep.v3");
    }
}

#[cfg(test)]
mod fourier_k_query_generation_tests {
    use super::*;

    fn tetra_mesh(marker: u32) -> fullmag_ir::MeshIR {
        let mut mesh = fullmag_ir::MeshIR::default();
        mesh.mesh_name = "fourier-query-tetra".to_string();
        mesh.nodes = vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ];
        mesh.cells = fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]);
        mesh.element_markers = vec![marker];
        mesh
    }

    fn complex_vector_bytes(values: &[[f64; 3]]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(values.len() * 48);
        for value in values {
            for component in value {
                bytes.extend_from_slice(&component.to_le_bytes());
                bytes.extend_from_slice(&0.0_f64.to_le_bytes());
            }
        }
        bytes
    }

    fn projection_node_bytes(
        nodes: &[[f64; 3]],
        mass: &[f64],
        weights: &[f64],
        scales: &[f64],
    ) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(nodes.len() * 48);
        for index in 0..nodes.len() {
            for value in [
                nodes[index][0],
                nodes[index][1],
                nodes[index][2],
                mass[index],
                weights[index],
                scales[index],
            ] {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
        }
        bytes
    }

    fn mode_field_members(
        sample_index: u32,
        mode_index: u32,
        topology_fingerprint: &str,
        field: &[[f64; 3]],
    ) -> Vec<(String, Vec<u8>)> {
        let payload_path = format!(
            "eigen/mode_fields/sample_{sample_index:04}/mode_{mode_index:04}/vector.bin"
        );
        let metadata_path = format!(
            "eigen/modes/sample_{sample_index:04}/mode_{mode_index:04}.json"
        );
        let metadata = serde_json::json!({
            "schema_version": "eigen_mode.v2",
            "sample_index": sample_index,
            "raw_mode_index": mode_index,
            "compatibility_binary_payload_path": payload_path,
            "source_mesh_identity": {
                "topology_fingerprint": topology_fingerprint,
                "indexing": "full_domain_node_order",
                "node_count": field.len(),
            },
        });
        vec![
            (metadata_path, serde_json::to_vec(&metadata).unwrap()),
            (payload_path, complex_vector_bytes(field)),
        ]
    }

    #[test]
    fn malformed_fourier_grid_cannot_shift_intensity_indices() {
        let root = tempfile::tempdir().unwrap();
        let spectrum = serde_json::json!({
            "schema_version": "eigen_fourier_spectrum.v2",
            "k_vectors_rad_per_m": [[0, 0, 0], [1, 0], [2, 0, 0]],
            "modes": [{"intensity_total": [1.0, 999.0, 3.0]}],
        });
        let generation = super::super::results::write_immutable_result_generation_for_test(
            root.path(),
            vec![("eigen/fourier_spectrum.v2.json".into(), serde_json::to_vec(&spectrum).unwrap())],
            None,
        );
        let error = evaluate_fourier_k_query_from_artifact(
            root.path(), Some(&generation), None, &query_params(2.0, None),
        ).unwrap_err();
        assert!(format!("{error:?}").contains("invalid Fourier k_vectors_rad_per_m"));
    }

    fn query_params(kx: f64, generation_id: Option<String>) -> EigenFourierKQueryParams {
        EigenFourierKQueryParams {
            kx,
            ky: 0.0,
            kz: 0.0,
            f_min_hz: None,
            f_max_hz: None,
            component: Some("total".to_string()),
            cluster_tol_hz: None,
            generation_id,
        }
    }

    #[test]
    fn zarr_mode_field_rejects_invalid_optional_layout_declarations() {
        let array_path = "eigen/modes.zarr/sample_0000/mode_0000/vector";
        let chunk_path = format!("{array_path}/0.0.0");
        let metadata_path = "eigen/modes/sample_0000/mode_0000.json";
        let metadata = serde_json::json!({
            "schema_version": "eigen_mode.v2",
            "value_kind": "complex_spatial_vector",
            "component_basis": "global_xyz",
            "payload_encoding": "f64_interleaved_real_imag_xyz",
            "binary_layout": "complex_f64_pairs_little_endian",
            "component_count": 3,
            "zarr_array_path": array_path,
            "zarr_chunk_path": chunk_path,
            "zarr_dtype": "<f8",
            "zarr_shape": [4, 3, 2],
            "zarr_chunk_shape": [4, 3, 2],
            "zarr_compressor": null,
        });
        let zarray = serde_json::json!({
            "shape": [4, 3, 2],
            "chunks": [4, 3, 2],
            "dtype": "<f8",
            "compressor": null,
            "order": "C",
        });
        let root = tempfile::tempdir().unwrap();
        let generation = super::super::results::write_immutable_result_generation_for_test(
            root.path(),
            [
                (metadata_path.to_string(), serde_json::to_vec(&metadata).unwrap()),
                (
                    format!("{array_path}/.zarray"),
                    serde_json::to_vec(&zarray).unwrap(),
                ),
            ],
            None,
        );
        let source = LocalFourierKQueryArtifactSource {
            artifact_dir: root.path(),
            generation: Some(&generation),
        };
        assert!(mode_field_layout_supported(
            &source,
            &chunk_path,
            Some(&metadata),
            4,
        )
        .unwrap());
        for (field, invalid_value) in [
            ("zarr_dtype", serde_json::json!(17)),
            ("zarr_shape", serde_json::json!("4x3x2")),
            ("zarr_chunk_shape", serde_json::json!([4, 3, 1])),
            ("zarr_order", serde_json::json!("F")),
        ] {
            let mut invalid_metadata = metadata.clone();
            invalid_metadata[field] = invalid_value;
            assert!(
                !mode_field_layout_supported(
                    &source,
                    &chunk_path,
                    Some(&invalid_metadata),
                    4,
                )
                .unwrap(),
                "invalid {field} declaration must disable exact Fourier reads"
            );
        }
        for (field, invalid_value) in [
            ("chunks", serde_json::json!([2, 3, 2])),
            ("filters", serde_json::json!([{"id": "delta", "dtype": "<f8"}])),
        ] {
            let mut array = zarray.clone();
            array[field] = invalid_value;
            let root = tempfile::tempdir().unwrap();
            let generation = super::super::results::write_immutable_result_generation_for_test(
                root.path(),
                [(format!("{array_path}/.zarray"), serde_json::to_vec(&array).unwrap())],
                None,
            );
            let source = LocalFourierKQueryArtifactSource {
                artifact_dir: root.path(),
                generation: Some(&generation),
            };
            assert!(
                !mode_field_layout_supported(&source, &chunk_path, Some(&metadata), 4).unwrap(),
                "invalid array {field} must disable exact Fourier reads"
            );
        }
    }

    #[test]
    fn v2_exact_query_reads_sample_scoped_projection_and_field_from_generation() {
        let mesh = tetra_mesh(17);
        let topology = mesh.mixed_topology_fingerprint_v3().unwrap();
        let sample_index = 2_u32;
        let nodes = mesh.nodes.clone();
        let projection_weights = [1.0, 3.0, 0.0, 0.0];
        let observable_scale = [2.0, 1.0, 1.0, 1.0];
        let magnetic_mass = [1.0 / 24.0; 4];
        let mode = [[0.0, 0.0, 2.0], [0.0, 0.0, 4.0], [0.0; 3], [0.0; 3]];
        let projection_path = fullmag_runner::fourier_projection_nodes_path(sample_index);
        let spectrum = serde_json::json!({
            "schema_version": "eigen_fourier_spectrum.v2",
            "sample_index": sample_index,
            "components": ["z"],
            "weighting": "fem_volume",
            "observable": "delta_M",
            "normalization": "v2_volume_weighted_mean",
            "phase_convention": "exp_minus_i_k_dot_r_minus_r0",
            "window": "hann",
            "region_id": "selected-magnetic-region",
            "phase_origin_m": [0.0, 0.0, 0.0],
            "total_weight_m3": 4.0,
            "k_vectors_rad_per_m": [[0.0, 0.0, 0.0]],
            "projection_nodes": {
                "schema_version": fullmag_runner::FOURIER_PROJECTION_NODES_SCHEMA,
                "artifact_path": projection_path,
                "record_encoding": fullmag_runner::FOURIER_PROJECTION_NODES_ENCODING,
                "node_count": nodes.len(),
                "topology_fingerprint": topology,
            },
            "modes": [{
                "mode_index": 6,
                "mode_id": "mode-0006",
                "frequency_hz": 3.0e9,
                "frequency_imag_hz": -1.0e6,
                "field_available": true,
                "intensity_total": [0.125],
                "intensity_by_component": {"z": [0.125]},
                "amplitudes_real_by_component": {"z": [0.25]},
                "amplitudes_imag_by_component": {"z": [0.0]}
            }]
        });
        let mut members = vec![
            (
                "eigen/fourier_spectrum.v2.json".to_string(),
                serde_json::to_vec(&spectrum).unwrap(),
            ),
            (
                projection_path,
                projection_node_bytes(&nodes, &magnetic_mass, &projection_weights, &observable_scale),
            ),
        ];
        members.extend(mode_field_members(sample_index, 6, &topology, &mode));
        let root = tempfile::tempdir().unwrap();
        let generation = super::super::results::write_immutable_result_generation_for_test(
            root.path(),
            members.clone(),
            None,
        );
        let response = evaluate_fourier_k_query_from_artifact(
            root.path(),
            Some(&generation),
            Some("run-fourier-v2".to_string()),
            &query_params(std::f64::consts::PI, Some(generation.commit.generation_id.clone())),
        )
        .unwrap();
        assert_eq!(response.sampling_mode, "exact_from_mode_fields");
        assert_eq!(response.generation_id.as_deref(), Some(generation.commit.generation_id.as_str()));
        assert_eq!(response.normalization, "v2_volume_weighted_mean");
        assert_eq!(response.exact_evaluation_unavailable_reason, None);
        assert_eq!(response.candidates.len(), 1);
        assert_eq!(response.candidates[0].mode_index, 6);
        assert!(response.candidates[0].field_available);
        assert!((response.candidates[0].complex_amplitude_re.unwrap() + 2.0).abs() < 1.0e-12);
        assert!((response.candidates[0].weight - 4.0).abs() < 1.0e-12);
        assert_eq!(response.candidates[0].phase_component.as_deref(), Some("z"));

        for invalid_origin in [None, Some(serde_json::json!([0.0, 0.0]))] {
            let mut invalid_spectrum = spectrum.clone();
            if let Some(origin) = invalid_origin {
                invalid_spectrum["phase_origin_m"] = origin;
            } else {
                invalid_spectrum
                    .as_object_mut()
                    .unwrap()
                    .remove("phase_origin_m");
            }
            let mut invalid_members = members.clone();
            invalid_members[0].1 = serde_json::to_vec(&invalid_spectrum).unwrap();
            let invalid_root = tempfile::tempdir().unwrap();
            let invalid_generation =
                super::super::results::write_immutable_result_generation_for_test(
                    invalid_root.path(),
                    invalid_members,
                    None,
                );
            let invalid_response = evaluate_fourier_k_query_from_artifact(
                invalid_root.path(),
                Some(&invalid_generation),
                None,
                &query_params(
                    std::f64::consts::PI,
                    Some(invalid_generation.commit.generation_id.clone()),
                ),
            )
            .unwrap();
            assert_eq!(invalid_response.sampling_mode, "nearest_grid_sample");
            assert!(invalid_response
                .exact_evaluation_unavailable_reason
                .as_deref()
                .unwrap()
                .contains("phase_origin_m"));
        }
    }

    #[test]
    fn legacy_exact_query_uses_nonzero_magnetic_markers_and_refuses_topology_mismatch() {
        for mismatch in [false, true] {
            let mesh = tetra_mesh(23);
            let topology = mesh.mixed_topology_fingerprint_v3().unwrap();
            let field_topology = if mismatch { "sha256:wrong" } else { &topology };
            let spectrum = serde_json::json!({
                "schema_version": "eigen_fourier_spectrum.v2",
                "sample_index": 0,
                "components": ["z"],
                "weighting": "fem_volume",
                "observable": "delta_m",
                "normalization": "v2_volume_weighted_mean",
                "window": "uniform",
                "phase_origin_m": [0.0, 0.0, 0.0],
                "k_vectors_rad_per_m": [[0.0, 0.0, 0.0]],
                "modes": [{
                    "mode_index": 0,
                    "mode_id": "mode-0000",
                    "frequency_hz": 2.0e9,
                    "frequency_imag_hz": 0.0,
                    "field_available": true,
                    "intensity_total": [1.0],
                    "intensity_by_component": {"z": [1.0]},
                    "amplitudes_real_by_component": {"z": [1.0]},
                    "amplitudes_imag_by_component": {"z": [0.0]}
                }]
            });
            let mut members = vec![
                (
                    "eigen/fourier_spectrum.v2.json".to_string(),
                    serde_json::to_vec(&spectrum).unwrap(),
                ),
                (
                    "eigen/source_mesh.json".to_string(),
                    serde_json::to_vec(&mesh).unwrap(),
                ),
            ];
            members.extend(mode_field_members(
                0,
                0,
                field_topology,
                &[[0.0, 0.0, 1.0]; 4],
            ));
            let root = tempfile::tempdir().unwrap();
            let generation = super::super::results::write_immutable_result_generation_for_test(
                root.path(),
                members,
                None,
            );
            let response = evaluate_fourier_k_query_from_artifact(
                root.path(),
                Some(&generation),
                None,
                &query_params(std::f64::consts::PI, None),
            )
            .unwrap();
            if mismatch {
                assert_eq!(response.sampling_mode, "nearest_grid_sample");
                assert!(response.exact_evaluation_unavailable_reason.as_deref().unwrap().contains("topology"));
            } else {
                assert_eq!(response.sampling_mode, "exact_from_mode_fields");
                assert_eq!(response.exact_evaluation_unavailable_reason, None);
                assert!(response.candidates[0].field_available);
            }
        }
    }

    #[test]
    fn legacy_query_uses_the_magnetic_part_of_a_mixed_mesh() {
        let mesh = fullmag_ir::MeshIR {
            mesh_name: "prism-and-air".into(),
            nodes: vec![
                [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0], [1.0, 0.0, 1.0], [0.0, 1.0, 1.0],
                [2.0, 0.0, 0.0], [3.0, 0.0, 0.0], [2.0, 1.0, 0.0], [2.0, 0.0, 1.0],
            ],
            cells: fullmag_ir::FemConnectivityIR {
                types: vec![fullmag_ir::FemCellTypeIR::Prism6, fullmag_ir::FemCellTypeIR::Tet4],
                offsets: vec![0, 6, 10],
                nodes: (0..10).collect(),
                global_ordinals: vec![0, 1],
                mesh_parts: vec![],
            },
            element_markers: vec![1, 0],
            ..Default::default()
        };
        let root = tempfile::tempdir().unwrap();
        let generation = super::super::results::write_immutable_result_generation_for_test(
            root.path(),
            [("eigen/source_mesh.json".to_string(), serde_json::to_vec(&mesh).unwrap())],
            None,
        );
        let source = LocalFourierKQueryArtifactSource {
            artifact_dir: root.path(),
            generation: Some(&generation),
        };
        let (_, fingerprint, weights) = try_load_generation_mesh_volumes(&source, 0)
            .unwrap()
            .expect("legacy generation contains a magnetic prism");
        assert_eq!(fingerprint, mesh.mixed_topology_fingerprint_v3().unwrap());
        assert_eq!(weights.len(), 10);
        for weight in &weights[..6] {
            assert!((*weight - 1.0 / 12.0).abs() < 1.0e-12);
        }
        assert!(weights[6..].iter().all(|weight| *weight == 0.0));
    }

    #[test]
    fn legacy_exact_query_treats_uniform_zero_markers_as_unpartitioned_magnetic_mesh() {
        let mesh = tetra_mesh(0);
        let topology = mesh.mixed_topology_fingerprint_v3().unwrap();
        let spectrum = serde_json::json!({
            "schema_version": "eigen_fourier_spectrum.v2",
            "sample_index": 0,
            "components": ["z"],
            "weighting": "fem_volume",
            "observable": "delta_m",
            "normalization": "v2_volume_weighted_mean",
            "window": "uniform",
            "phase_origin_m": [0.0, 0.0, 0.0],
            "k_vectors_rad_per_m": [[0.0, 0.0, 0.0]],
            "modes": [{
                "mode_index": 0,
                "mode_id": "mode-0000",
                "frequency_hz": 2.0e9,
                "frequency_imag_hz": 0.0,
                "field_available": true,
                "intensity_total": [1.0],
                "intensity_by_component": {"z": [1.0]},
                "amplitudes_real_by_component": {"z": [1.0]},
                "amplitudes_imag_by_component": {"z": [0.0]}
            }]
        });
        let mut members = vec![
            (
                "eigen/fourier_spectrum.v2.json".to_string(),
                serde_json::to_vec(&spectrum).unwrap(),
            ),
            (
                "eigen/source_mesh.json".to_string(),
                serde_json::to_vec(&mesh).unwrap(),
            ),
        ];
        members.extend(mode_field_members(
            0,
            0,
            &topology,
            &[[0.0, 0.0, 1.0]; 4],
        ));
        let root = tempfile::tempdir().unwrap();
        let generation = super::super::results::write_immutable_result_generation_for_test(
            root.path(),
            members,
            None,
        );
        let response = evaluate_fourier_k_query_from_artifact(
            root.path(),
            Some(&generation),
            None,
            &query_params(0.0, None),
        )
        .unwrap();
        assert_eq!(response.sampling_mode, "exact_from_mode_fields");
        assert_eq!(response.exact_evaluation_unavailable_reason, None);
        assert!((response.candidates[0].complex_amplitude_re.unwrap() - 1.0).abs() < 1.0e-12);
    }

    #[test]
    fn legacy_v1_exact_query_preserves_unnormalized_fem_volume_amplitude() {
        let mesh = tetra_mesh(9);
        let topology = mesh.mixed_topology_fingerprint_v3().unwrap();
        let spectrum = serde_json::json!({
            "schema_version": "eigen_fourier_spectrum.v1",
            "weighting": "fem_volume",
            "components": ["z"],
            "k_vectors_rad_per_m": [[0.0, 0.0, 0.0]],
            "modes": [{
                "mode_index": 0,
                "mode_id": "mode-0000",
                "frequency_hz": 1.0e9,
                "frequency_imag_hz": 0.0,
                "intensity_total": [1.0],
                "intensity_by_component": {"z": [1.0]},
                "amplitudes_real_by_component": {"z": [1.0]},
                "amplitudes_imag_by_component": {"z": [0.0]}
            }]
        });
        let mut members = vec![
            (
                "eigen/fourier_spectrum.v1.json".to_string(),
                serde_json::to_vec(&spectrum).unwrap(),
            ),
            (
                "eigen/source_mesh.json".to_string(),
                serde_json::to_vec(&mesh).unwrap(),
            ),
        ];
        members.extend(mode_field_members(
            0,
            0,
            &topology,
            &[[0.0, 0.0, 1.0]; 4],
        ));
        let root = tempfile::tempdir().unwrap();
        let generation = super::super::results::write_immutable_result_generation_for_test(
            root.path(),
            members,
            None,
        );
        let response = evaluate_fourier_k_query_from_artifact(
            root.path(),
            Some(&generation),
            None,
            &query_params(std::f64::consts::PI, None),
        )
        .unwrap();
        assert_eq!(response.sampling_mode, "exact_from_mode_fields");
        assert_eq!(response.normalization, "v1_fem_volume");
        assert!((response.candidates[0].complex_amplitude_re.unwrap() - 1.0 / 12.0).abs() < 1.0e-12);
        assert!((response.candidates[0].weight - 1.0 / 144.0).abs() < 1.0e-12);
    }

    #[test]
    fn grid_sampling_requires_machine_precision_match_for_exact_grid_label() {
        let spectrum = serde_json::json!({
            "schema_version": "eigen_fourier_spectrum.v2",
            "components": ["z"],
            "k_vectors_rad_per_m": [[20_000_000.0, 0.0, 0.0]],
            "modes": [{
                "mode_index": 0,
                "mode_id": "grid-mode",
                "frequency_hz": 1.0e9,
                "frequency_imag_hz": 0.0,
                "intensity_total": [1.0],
                "intensity_by_component": {"z": [1.0]},
                "amplitudes_real_by_component": {"z": [1.0]},
                "amplitudes_imag_by_component": {"z": [0.0]}
            }]
        });
        let root = tempfile::tempdir().unwrap();
        let generation = super::super::results::write_immutable_result_generation_for_test(
            root.path(),
            [(
                "eigen/fourier_spectrum.v2.json".to_string(),
                serde_json::to_vec(&spectrum).unwrap(),
            )],
            None,
        );
        let response = evaluate_fourier_k_query_from_artifact(
            root.path(),
            Some(&generation),
            None,
            &query_params(20_000_010.0, None),
        )
        .unwrap();
        assert_eq!(response.k_distance_rad_per_m, 10.0);
        assert_eq!(response.sampling_mode, "nearest_grid_sample");
    }

    #[test]
    fn grid_phase_keeps_small_amplitudes_and_ties_on_first_configured_component() {
        let spectrum = serde_json::json!({
            "schema_version": "eigen_fourier_spectrum.v2",
            "components": ["x", "y"],
            "k_vectors_rad_per_m": [[0.0, 0.0, 0.0]],
            "modes": [{
                "mode_index": 0,
                "mode_id": "small-circular-mode",
                "frequency_hz": 1.0e9,
                "frequency_imag_hz": 0.0,
                "intensity_total": [2.0e-40],
                "intensity_by_component": {"x": [1.0e-40], "y": [1.0e-40]},
                "amplitudes_real_by_component": {"x": [1.0e-20], "y": [0.0]},
                "amplitudes_imag_by_component": {"x": [0.0], "y": [1.0e-20]}
            }]
        });
        let root = tempfile::tempdir().unwrap();
        let generation = super::super::results::write_immutable_result_generation_for_test(
            root.path(),
            [(
                "eigen/fourier_spectrum.v2.json".to_string(),
                serde_json::to_vec(&spectrum).unwrap(),
            )],
            None,
        );
        let response = evaluate_fourier_k_query_from_artifact(
            root.path(),
            Some(&generation),
            None,
            &query_params(0.0, None),
        )
        .unwrap();
        assert_eq!(response.sampling_mode, "exact_grid_sample");
        assert_eq!(response.candidates[0].phase_component.as_deref(), Some("x"));
        assert_eq!(response.candidates[0].phase_alignment_rad, 0.0);
        assert_eq!(response.candidates[0].complex_amplitude_re, Some(1.0e-20));
    }
}
