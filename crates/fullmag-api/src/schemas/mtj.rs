use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::schemas::authoring::SceneResource;
use fullmag_authoring::{
    SceneExchangeBiasInterface, SceneExternalCircuit, SceneInterfacialAnisotropy,
    SceneTunnelBarrier,
};

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TunnelBarrierListResource {
    pub scene_revision: u64,
    pub items: Vec<SceneTunnelBarrier>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TunnelBarrierMutationRequest {
    pub base_revision: u64,
    pub resource: SceneTunnelBarrier,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TunnelBarrierCommitResource {
    pub scene_revision: u64,
    pub resource: SceneTunnelBarrier,
    pub committed_scene: SceneResource,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ExchangeBiasListResource {
    pub scene_revision: u64,
    pub items: Vec<SceneExchangeBiasInterface>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ExchangeBiasMutationRequest {
    pub base_revision: u64,
    pub resource: SceneExchangeBiasInterface,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ExchangeBiasCommitResource {
    pub scene_revision: u64,
    pub resource: SceneExchangeBiasInterface,
    pub committed_scene: SceneResource,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct InterfacialAnisotropyListResource {
    pub scene_revision: u64,
    pub items: Vec<SceneInterfacialAnisotropy>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct InterfacialAnisotropyMutationRequest {
    pub base_revision: u64,
    pub resource: SceneInterfacialAnisotropy,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct InterfacialAnisotropyCommitResource {
    pub scene_revision: u64,
    pub resource: SceneInterfacialAnisotropy,
    pub committed_scene: SceneResource,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ExternalCircuitListResource {
    pub scene_revision: u64,
    pub items: Vec<SceneExternalCircuit>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ExternalCircuitMutationRequest {
    pub base_revision: u64,
    pub resource: SceneExternalCircuit,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ExternalCircuitCommitResource {
    pub scene_revision: u64,
    pub resource: SceneExternalCircuit,
    pub committed_scene: SceneResource,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MtjAuthoringDeleteRequest {
    pub base_revision: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MtjAuthoringOperation {
    Create,
    Replace,
    Delete,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MtjValidationCandidate {
    TunnelBarrier {
        operation: MtjAuthoringOperation,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path_id: Option<String>,
        resource: SceneTunnelBarrier,
    },
    ExchangeBias {
        operation: MtjAuthoringOperation,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path_id: Option<String>,
        resource: SceneExchangeBiasInterface,
    },
    InterfacialAnisotropy {
        operation: MtjAuthoringOperation,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path_id: Option<String>,
        resource: SceneInterfacialAnisotropy,
    },
    ExternalCircuit {
        operation: MtjAuthoringOperation,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path_id: Option<String>,
        resource: SceneExternalCircuit,
    },
    Scene,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MtjValidationRequest {
    pub validation_version: String,
    pub base_revision: u64,
    pub candidate: MtjValidationCandidate,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MtjValidationIssue {
    pub code: String,
    pub severity: String,
    pub path: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MtjValidationResponse {
    pub validation_version: String,
    pub scene_revision: u64,
    pub valid: bool,
    pub issues: Vec<MtjValidationIssue>,
    pub capability_status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_lane: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_lane: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MtjSweepExecutionProvenanceSchema {
    pub requested_backend: String,
    pub requested_device: String,
    pub requested_precision: String,
    pub resolved_backend: String,
    pub resolved_device: String,
    pub resolved_precision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MtjSweepManifestSchema {
    pub schema_version: String,
    pub study_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub circuit_id: Option<String>,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostic_code: Option<String>,
    pub point_count: usize,
    pub completed_points: usize,
    pub max_breakdown_ratio: f64,
    pub zarr_store: String,
    pub points_json: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_provenance: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MtjIvSweepPointSchema {
    pub point_index: usize,
    pub mode: String,
    pub source_value: f64,
    pub mtj_voltage_v: f64,
    pub mtj_current_a: f64,
    pub mtj_resistance_ohm: f64,
    pub mtj_conductance_s: f64,
    pub mtj_tmr: f64,
    pub mtj_joule_power_w: f64,
    pub max_barrier_voltage_v: f64,
    pub mtj_breakdown_ratio: f64,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostic_code: Option<String>,
    pub settle_steps: u64,
    pub converged: bool,
    pub m_avg: [f64; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_layer_m_avg: Option<BTreeMap<String, [f64; 3]>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_x_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_y_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_polarity: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_chirality: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_radius_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_local_energy_j: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_multi_core_detected: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MtjIvSweepResource {
    pub stage_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<MtjSweepManifestSchema>,
    pub points: Vec<MtjIvSweepPointSchema>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MtjBiasCurrentSweepPointSchema {
    pub point_index: usize,
    pub current_a: f64,
    pub v_mtj_mean_v: f64,
    pub v_rms_v: f64,
    pub mtj_resistance_ohm: f64,
    pub mtj_tmr: f64,
    pub mtj_joule_power_w: f64,
    pub mtj_breakdown_ratio: f64,
    pub f_peak_hz: f64,
    pub delta_f_fwhm_hz: f64,
    pub p_rf_w: f64,
    pub mean_orbit_radius_m: f64,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostic_code: Option<String>,
    pub m_avg: [f64; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_layer_m_avg: Option<BTreeMap<String, [f64; 3]>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_x_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_y_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_polarity: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_chirality: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_radius_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_local_energy_j: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_multi_core_detected: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MtjBiasCurrentSweepResource {
    pub stage_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<MtjSweepManifestSchema>,
    pub points: Vec<MtjBiasCurrentSweepPointSchema>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MtjSpinDiodeSweepPointSchema {
    pub point_index: usize,
    pub frequency_hz: f64,
    pub rf_power_dbm: f64,
    pub rf_power_w: f64,
    pub field_vector_t: [f64; 3],
    pub dc_bias_current_a: f64,
    pub spin_diode_rectified_voltage_v: f64,
    pub spin_diode_in_phase_v: f64,
    pub spin_diode_quadrature_v: f64,
    pub spin_diode_sensitivity_v_per_w: f64,
    pub rf_to_dc_efficiency: f64,
    pub mtj_resistance_ohm: f64,
    pub mtj_tmr: f64,
    pub mtj_breakdown_ratio: f64,
    pub lockin_window_start_s: f64,
    pub lockin_window_end_s: f64,
    pub lockin_weight_s: f64,
    pub steps_per_cycle: usize,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostic_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_zarr_group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_x_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_y_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_polarity: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_chirality: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_radius_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_local_energy_j: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_multi_core_detected: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MtjRfFrequencySweepResource {
    pub stage_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<MtjSweepManifestSchema>,
    pub points: Vec<MtjSpinDiodeSweepPointSchema>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MtjSpatialFftPointSummary {
    pub point_index: usize,
    pub frequency_hz: f64,
    pub rf_power_dbm: f64,
    pub snapshot_zarr_group: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MtjSpatialFftMetadataResource {
    pub stage_id: String,
    pub point_index: usize,
    pub frequency_hz: f64,
    pub window_function: String,
    pub source_component: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_object_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_index: Option<u32>,
    pub grid_xyz: [u32; 3],
    pub sample_count: u64,
    pub time_sample_count: usize,
    pub n_comp: u8,
    pub quantity_id: String,
    pub binary_url: String,
    pub available_points: Vec<MtjSpatialFftPointSummary>,
}
