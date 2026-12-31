//! Closed OpenAPI v2 schemas for Magnetic Textures live observation, batch/spectroscopy jobs,
//! binary result blocks, and OOXML `.pptx` presentation reports.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

pub const LIVE_TEXTURES_SCHEMA_V1: &str = "fullmag.live_textures.v1";
pub const TEXTURE_FRAME_SCHEMA_V1: &str = "fullmag.texture_frame.v1";
pub const TEXTURE_JOB_SCHEMA_V1: &str = "fullmag.texture_job.v1";
pub const TEXTURE_RESULT_SCHEMA_V1: &str = "fullmag.magnetic_textures.v1";
pub const TOPOLOGICAL_MODES_SCHEMA_V1: &str = "topological_modes.v1";
pub const THIELE_FIT_SCHEMA_V1: &str = "thiele_fit.v1";
pub const BICOHERENCE_3MS_SCHEMA_V1: &str = "bicoherence_3ms.v1";
pub const TOPOLOGICAL_REPORT_PPTX_SCHEMA_V1: &str = "fullmag.topological_report_pptx.v1";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TextureSupportPlaneV2 {
    #[default]
    Auto,
    Xy,
    Xz,
    Yz,
}

impl TextureSupportPlaneV2 {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Xy => "xy",
            Self::Xz => "xz",
            Self::Yz => "yz",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TextureSliceModeV2 {
    Auto,
    #[default]
    Midplane,
    Coordinate,
    LayerIndex,
    SlabAverage,
    DepthProfile,
}

impl TextureSliceModeV2 {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Midplane => "midplane",
            Self::Coordinate => "coordinate",
            Self::LayerIndex => "layer_index",
            Self::SlabAverage => "slab_average",
            Self::DepthProfile => "depth_profile",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TextureStoragePolicyV2 {
    Preview,
    Tracks,
    #[default]
    Replayable,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TextureFamilyV2 {
    #[default]
    Auto,
    Vortex,
    Skyrmion,
    Lattice,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TextureAnalysisDeviceV2 {
    #[default]
    Cpu,
    Gpu,
    Auto,
}

impl TextureAnalysisDeviceV2 {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Gpu => "gpu",
            Self::Auto => "auto",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub enum PhasorConventionV2 {
    #[default]
    #[serde(rename = "exp_plus_i_omega_t")]
    ExpPlusIOmegaT,
    #[serde(rename = "exp_minus_i_omega_t")]
    ExpMinusIOmegaT,
}

impl PhasorConventionV2 {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ExpPlusIOmegaT => "exp_plus_i_omega_t",
            Self::ExpMinusIOmegaT => "exp_minus_i_omega_t",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct TextureRoiBoundsV2 {
    pub u_min_m: f64,
    pub u_max_m: f64,
    pub v_min_m: f64,
    pub v_max_m: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct TextureSupportRequestV2 {
    #[serde(default)]
    pub plane: TextureSupportPlaneV2,
    #[serde(default)]
    pub slice_mode: TextureSliceModeV2,
    #[serde(default)]
    pub slice_coordinate_m: Option<f64>,
    #[serde(default)]
    pub layer_index: Option<u32>,
    #[serde(default)]
    pub slab_thickness_m: Option<f64>,
    #[serde(default)]
    pub region_id: Option<String>,
    #[serde(default)]
    pub mask_id: Option<String>,
    #[serde(default)]
    pub roi_bounds_m: Option<TextureRoiBoundsV2>,
    #[serde(default)]
    pub flip_normal: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct TextureSupportSummaryV2 {
    pub object_id: String,
    pub plane: TextureSupportPlaneV2,
    pub slice_mode: TextureSliceModeV2,
    pub slice_coordinate_m: Option<f64>,
    pub layer_index: Option<u32>,
    pub u_axis: [f64; 3],
    pub v_axis: [f64; 3],
    pub normal: [f64; 3],
    pub discretization: String,
    pub method_id: String,
    #[serde(default)]
    pub periodic_axes: [bool; 3],
    #[serde(default)]
    pub origin_m: Option<[f64; 3]>,
    #[serde(default)]
    pub cell_size_m: Option<[f64; 2]>,
    #[serde(default)]
    pub periodic_bounds_uv_m: Option<[f64; 4]>,
    #[serde(default)]
    pub roi_bounds_m: Option<TextureRoiBoundsV2>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TextureExecutionLaneProvenanceV2 {
    pub backend: String,
    pub device: String,
    pub precision: String,
    pub mode: String,
    #[serde(default)]
    pub lossy_fallback_used: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TextureExecutionProvenanceV2 {
    pub requested_execution: TextureExecutionLaneProvenanceV2,
    pub resolved_execution: TextureExecutionLaneProvenanceV2,
    pub requested_analysis_device: TextureAnalysisDeviceV2,
    pub resolved_analysis_device: TextureAnalysisDeviceV2,
    pub discretization: String,
    #[serde(default)]
    pub field_revision: Option<String>,
    #[serde(default)]
    pub mesh_revision: Option<String>,
    #[serde(default)]
    pub domain_generation_id: Option<String>,
    #[serde(default)]
    pub python_script: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct LiveTextureCapabilitiesV2 {
    pub live_tracking_supported: bool,
    pub fdm_plaquette_supported: bool,
    pub fem_p1_plane_cut_supported: bool,
    pub gpu_analysis_supported: bool,
    pub supported_analysis_devices: Vec<TextureAnalysisDeviceV2>,
    pub pptx_export_supported: bool,
    #[serde(default)]
    pub unavailable_reasons: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveTextureMonitorStatusV2 {
    Idle,
    Active,
    Paused,
    Lagging,
    Faulted,
    Completed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct LiveTextureMonitorSummaryV2 {
    pub monitor_id: String,
    pub name: String,
    #[serde(default)]
    pub stage_id: Option<String>,
    #[serde(default)]
    pub object_id: Option<String>,
    pub support: TextureSupportRequestV2,
    pub every_s: f64,
    pub storage_policy: TextureStoragePolicyV2,
    pub texture_family: TextureFamilyV2,
    pub requested_analysis_device: TextureAnalysisDeviceV2,
    pub resolved_analysis_device: TextureAnalysisDeviceV2,
    pub status: LiveTextureMonitorStatusV2,
    #[serde(default)]
    pub latest_frame_id: Option<String>,
    #[serde(default)]
    pub latest_sequence: Option<u64>,
    #[serde(default)]
    pub latest_source_step: Option<u64>,
    #[serde(default)]
    pub latest_source_time_s: Option<f64>,
    pub lag_frames: u64,
    pub lag_s: f64,
    pub dropped_frame_count: u64,
    pub gap_count: u64,
    pub active_track_count: u32,
    pub segment_id: u64,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct CreateTextureSubscriptionRequestV2 {
    #[serde(default)]
    pub monitor_id: Option<String>,
    #[serde(default)]
    pub stage_id: Option<String>,
    #[serde(default)]
    pub storage_policy: Option<TextureStoragePolicyV2>,
    pub object_id: String,
    #[serde(default)]
    pub support: TextureSupportRequestV2,
    #[serde(default)]
    pub texture_family: TextureFamilyV2,
    #[serde(default)]
    pub analysis_device: TextureAnalysisDeviceV2,
    #[serde(default)]
    pub expected_scene_revision: Option<u64>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default)]
    pub config: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct LiveTextureSubscriptionResourceV2 {
    pub subscription_id: String,
    pub monitor_id: String,
    #[serde(default)]
    pub stage_id: Option<String>,
    pub session_id: String,
    pub session_epoch: u64,
    #[serde(default)]
    pub storage_policy: Option<TextureStoragePolicyV2>,
    pub object_id: String,
    pub support: TextureSupportRequestV2,
    pub texture_family: TextureFamilyV2,
    pub requested_analysis_device: TextureAnalysisDeviceV2,
    pub resolved_analysis_device: TextureAnalysisDeviceV2,
    #[serde(default)]
    pub start_source_step: Option<u64>,
    #[serde(default)]
    pub start_source_time_s: Option<f64>,
    pub every_s: f64,
    pub created_at_unix_ms: u64,
    pub resource_revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct DeleteTextureSubscriptionResponseV2 {
    pub subscription_id: String,
    pub released: bool,
    pub resource_revision: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct LiveTexturesAnalysisResourceV2 {
    #[schema(example = "fullmag.live_textures.v1")]
    pub schema_version: String,
    pub session_id: String,
    pub session_epoch: u64,
    pub resource_revision: u64,
    pub scene_revision: u64,
    #[serde(default)]
    pub field_revision: Option<u64>,
    #[serde(default)]
    pub mesh_revision: Option<u64>,
    pub domain_generation_id: String,
    pub monitors: Vec<LiveTextureMonitorSummaryV2>,
    pub subscriptions: Vec<LiveTextureSubscriptionResourceV2>,
    pub capabilities: LiveTextureCapabilitiesV2,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct TextureDetectionSummaryV2 {
    pub detection_id: String,
    pub object_id: String,
    pub texture_class: String,
    pub center_m: [f64; 2],
    pub center_method: String,
    #[serde(default)]
    pub q_local: Option<f64>,
    #[serde(default)]
    pub winding: Option<i32>,
    #[serde(default)]
    pub polarity: Option<i8>,
    #[serde(default)]
    pub circulation: Option<i8>,
    #[serde(default)]
    pub helicity_rad: Option<f64>,
    #[serde(default)]
    pub radius_m: Option<f64>,
    #[serde(default)]
    pub axes_m: Option<[f64; 2]>,
    #[serde(default)]
    pub orientation_rad: Option<f64>,
    pub quality_code: String,
    #[serde(default)]
    pub position_uncertainty_m: Option<[f64; 2]>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct TextureTrackSampleSummaryV2 {
    pub analysis_id: String,
    pub track_id: String,
    pub segment_id: String,
    pub frame_id: String,
    pub sequence: u64,
    pub source_time_s: f64,
    pub detection_id: String,
    pub wrapped_m: [f64; 2],
    pub unwrapped_m: [f64; 2],
    #[serde(default)]
    pub image_shift: [i32; 2],
    #[serde(default)]
    pub velocity_m_s: Option<[f64; 2]>,
    #[serde(default)]
    pub q_local: Option<f64>,
    #[serde(default)]
    pub radius_m: Option<f64>,
    #[serde(default)]
    pub polarity: Option<i8>,
    #[serde(default)]
    pub association_cost: Option<f64>,
    #[serde(default)]
    pub ambiguity_margin: Option<f64>,
    pub quality_code: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct TextureTrackSummaryV2 {
    pub track_id: String,
    pub object_id: String,
    pub dominant_class: String,
    pub sample_count: u64,
    pub segment_count: u32,
    pub t_begin_s: f64,
    pub t_end_s: f64,
    #[serde(default)]
    pub mean_velocity_m_s: Option<[f64; 2]>,
    #[serde(default)]
    pub mean_q_local: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct TextureEventSummaryV2 {
    pub event_id: String,
    pub kind: String,
    pub status: String,
    pub t_begin_s: f64,
    pub t_end_s: f64,
    #[serde(default)]
    pub before_ids: Vec<String>,
    #[serde(default)]
    pub after_ids: Vec<String>,
    #[serde(default)]
    pub reason_codes: Vec<String>,
    #[serde(default)]
    pub confidence: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct LiveTextureFrameResourceV2 {
    #[schema(example = "fullmag.texture_frame.v1")]
    pub schema_version: String,
    pub monitor_id: String,
    pub frame_id: String,
    pub sequence: u64,
    pub segment_id: u64,
    pub segment_break: bool,
    pub source_step: u64,
    pub source_time_s: f64,
    pub time_kind: String,
    /// Host wall clock at the accepted field handoff. Absent for legacy and unspooled samples.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_unix_ms: Option<u64>,
    /// Host wall clock when inserting the measured frame into the subscription.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_at_unix_ms: Option<u64>,
    pub session_id: String,
    pub session_epoch: u64,
    #[serde(default)]
    pub field_revision: Option<u64>,
    #[serde(default)]
    pub mesh_revision: Option<u64>,
    pub domain_generation_id: String,
    pub support: TextureSupportSummaryV2,
    #[serde(default)]
    pub q_total: Option<f64>,
    #[serde(default)]
    pub q_unassigned_residual: Option<f64>,
    pub detections: Vec<TextureDetectionSummaryV2>,
    pub track_samples: Vec<TextureTrackSampleSummaryV2>,
    pub events: Vec<TextureEventSummaryV2>,
    #[serde(default)]
    pub overlay_block_id: Option<String>,
    pub field_available: bool,
    pub provenance: TextureExecutionProvenanceV2,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TextureJobOperationV2 {
    Detect,
    Track,
    Lattice,
    Collective,
    Waveguide,
    ClassifyModes,
    ThieleFit,
    #[serde(rename = "bicoherence_3ms", alias = "bicoherence3ms")]
    Bicoherence3ms,
}

impl TextureJobOperationV2 {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Detect => "detect",
            Self::Track => "track",
            Self::Lattice => "lattice",
            Self::Collective => "collective",
            Self::Waveguide => "waveguide",
            Self::ClassifyModes => "classify_modes",
            Self::ThieleFit => "thiele_fit",
            Self::Bicoherence3ms => "bicoherence_3ms",
        }
    }
}

/// Immutable identity of a published Study result, including its producing attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TextureStudyResultIdentityV2 {
    pub project_id: String,
    pub run_id: String,
    pub task_id: String,
    pub step_id: String,
    pub case_id: String,
    pub attempt_id: String,
    pub ownership_epoch: u64,
    pub artifact_id: String,
    pub artifact_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TextureJobSourceSpecV2 {
    StudyResult {
        identity: TextureStudyResultIdentityV2,
    },
    ActiveSession {
        #[serde(default)]
        stage_id: Option<String>,
        #[serde(default)]
        monitor_id: Option<String>,
        #[serde(default)]
        expected_scene_revision: Option<u64>,
        #[serde(default)]
        expected_field_revision: Option<u64>,
    },
    SavedRun {
        run_id: String,
        #[serde(default)]
        stage_id: Option<String>,
        #[serde(default)]
        dataset_id: Option<String>,
        #[serde(default)]
        expected_dataset_revision: Option<String>,
    },
    ArtifactPath {
        path: String,
        #[serde(default)]
        stage_id: Option<String>,
        #[serde(default)]
        dataset_id: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct CreateTextureAnalysisJobRequestV2 {
    pub operation: TextureJobOperationV2,
    pub source: TextureJobSourceSpecV2,
    #[serde(default)]
    pub reference_source: Option<TextureJobSourceSpecV2>,
    #[serde(default)]
    pub object_id: Option<String>,
    #[serde(default)]
    pub support: Option<TextureSupportRequestV2>,
    #[serde(default)]
    pub analysis_device: TextureAnalysisDeviceV2,
    #[serde(default)]
    pub phasor_convention: Option<PhasorConventionV2>,
    #[serde(default)]
    pub parameters: Option<serde_json::Value>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TextureJobStatusV2 {
    Queued,
    Running,
    Completed,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct TextureAnalysisJobResourceV2 {
    #[schema(example = "fullmag.texture_job.v1")]
    pub schema_version: String,
    pub job_id: String,
    pub operation: TextureJobOperationV2,
    pub status: TextureJobStatusV2,
    pub cache_key: String,
    pub cache_hit: bool,
    pub progress_fraction: f64,
    #[serde(default)]
    pub progress_message: Option<String>,
    #[serde(default)]
    pub result_id: Option<String>,
    pub requested_analysis_device: TextureAnalysisDeviceV2,
    pub resolved_analysis_device: TextureAnalysisDeviceV2,
    pub created_at_unix_ms: u64,
    pub updated_at_unix_ms: u64,
    #[serde(default)]
    pub finished_at_unix_ms: Option<u64>,
    #[serde(default)]
    pub error_code: Option<String>,
    #[serde(default)]
    pub error_message: Option<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TextureSourceSummaryV2 {
    pub source_id: String,
    pub source_kind: String,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub stage_id: Option<String>,
    #[serde(default)]
    pub dataset_id: Option<String>,
    #[serde(default)]
    pub dataset_revision: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub session_epoch: Option<u64>,
    pub content_sha256: String,
    /// Hash of the physical source excluding live session ownership and revision counters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portable_content_sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct TextureGapRecordV2 {
    pub first_missing_sequence: u64,
    pub last_missing_sequence: u64,
    pub t_begin_s: Option<f64>,
    pub t_end_s: Option<f64>,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct TextureResultCompletenessV2 {
    pub is_complete: bool,
    pub planned_sample_count: Option<u64>,
    pub recorded_sample_count: u64,
    pub gap_count: u64,
    #[serde(default)]
    pub gaps: Vec<TextureGapRecordV2>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TextureBinaryBlockDescriptorV2 {
    pub block_id: String,
    pub kind: String,
    pub codec: String,
    pub dtype: String,
    pub shape: Vec<u64>,
    pub units: String,
    pub byte_length: u64,
    pub sha256: String,
}

// ── Spec 35 Mode Classification, Thiele Fit, and 3MS Bicoherence Resources ──

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct TopologicalEquilibriumInvariantsV2 {
    pub q: Option<f64>,
    pub trust: String,
    pub polarity: Option<i8>,
    pub circulation: Option<i8>,
    pub winding: Option<i32>,
    pub helicity_rad: Option<f64>,
    pub texture_class: String,
    pub center_xy_m: [f64; 2],
    pub core_radius_m: Option<f64>,
    pub core_local_energy_j: Option<f64>,
    pub multi_core_detected: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct AzimuthalHarmonicWeightV2 {
    pub m: i16,
    pub weight: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct TopologicalModeEntryV2 {
    pub mode_id: String,
    /// Unavailable in older results. A response map does not imply an eigenmode.
    #[serde(default)]
    pub source_kind: Option<String>,
    pub frequency_hz: f64,
    pub n_r: u16,
    pub m: i16,
    pub m_lab_plus: i16,
    pub m_lab_minus: i16,
    #[serde(default)]
    pub n_z: Option<u16>,
    pub rotary_sense: String,
    pub purity: f64,
    pub rotary_asymmetry: f64,
    pub classification_confidence: f64,
    pub classification_status: String,
    pub core_localization_eta: f64,
    #[serde(default)]
    pub top_harmonics: Vec<AzimuthalHarmonicWeightV2>,
    #[serde(default)]
    pub radial_nodes_m: Vec<f64>,
    #[serde(default)]
    pub alpha_eff: Option<f64>,
    #[serde(default)]
    pub quality_factor: Option<f64>,
    #[serde(default)]
    pub veff_ratio: Option<f64>,
    #[serde(default)]
    pub radial_profile_block_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct GyroscopicDoubletEntryV2 {
    pub n_r: u16,
    pub abs_m: u16,
    pub mode_plus_id: String,
    pub mode_minus_id: String,
    pub splitting_hz: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct CircularDichroismSummaryV2 {
    pub frequencies_block_id: Option<String>,
    pub peak_d_cd: Option<f64>,
    pub peak_frequency_hz: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct TopologicalModeClassificationResourceV2 {
    #[schema(example = "topological_modes.v1")]
    pub schema_version: String,
    pub cache_key: String,
    pub phasor_convention: PhasorConventionV2,
    pub texture_invariants: TopologicalEquilibriumInvariantsV2,
    pub modes: Vec<TopologicalModeEntryV2>,
    pub doublets: Vec<GyroscopicDoubletEntryV2>,
    #[serde(default)]
    pub circular_dichroism: Option<CircularDichroismSummaryV2>,
    pub provenance: TextureExecutionProvenanceV2,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ThieleTrajectoryFitResourceV2 {
    #[schema(example = "thiele_fit.v1")]
    pub schema_version: String,
    #[serde(default)]
    pub gyromagnetic_z: Option<f64>,
    #[serde(default)]
    pub mass_kg: Option<f64>,
    #[serde(default)]
    pub dissipation_tensor_2x2: Option<[[f64; 2]; 2]>,
    #[serde(default)]
    pub spring_tensor_2x2: Option<[[f64; 2]; 2]>,
    #[serde(default)]
    pub skyrmion_hall_angle_rad: Option<f64>,
    #[serde(default)]
    pub hall_angle_qualified: bool,
    #[serde(default)]
    pub identifiable_ratios: BTreeMap<String, f64>,
    #[serde(default)]
    pub std_errors: BTreeMap<String, f64>,
    #[serde(default)]
    pub r_squared: Option<f64>,
    #[serde(default)]
    pub residual_rms_n: Option<f64>,
    pub fit_regime: String,
    pub provenance: TextureExecutionProvenanceV2,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ThreeMagnonChannelCandidateV2 {
    pub f_pump_hz: f64,
    pub f_1_hz: f64,
    pub f_2_hz: f64,
    pub b2_peak: f64,
    #[serde(default)]
    pub m_pump: Option<i16>,
    #[serde(default)]
    pub m_1: Option<i16>,
    #[serde(default)]
    pub m_2: Option<i16>,
    pub selection_rule_residual_hz: f64,
    pub angular_momentum_conserved: Option<bool>,
    pub channel_kind: String,
    pub confirmed_3ms: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ThreeMagnonBicoherenceResourceV2 {
    #[schema(example = "bicoherence_3ms.v1")]
    pub schema_version: String,
    pub frequency_count: u32,
    pub f_min_hz: f64,
    pub f_max_hz: f64,
    pub f_axis_block_id: String,
    pub bicoherence_sq_block_id: String,
    pub segment_count: u32,
    pub significance_threshold_95: f64,
    pub detected_channels: Vec<ThreeMagnonChannelCandidateV2>,
    pub provenance: TextureExecutionProvenanceV2,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct TextureAnalysisResultManifestV2 {
    #[schema(example = "fullmag.magnetic_textures.v1")]
    pub schema_version: String,
    pub result_id: String,
    pub cache_key: String,
    pub operation: TextureJobOperationV2,
    pub algorithm_version: String,
    pub source: TextureSourceSummaryV2,
    #[serde(default)]
    pub support: Option<TextureSupportSummaryV2>,
    pub provenance: TextureExecutionProvenanceV2,
    pub completeness: TextureResultCompletenessV2,
    pub track_count: u64,
    pub detection_count: u64,
    pub event_count: u64,
    #[serde(default)]
    pub summary: serde_json::Value,
    #[serde(default)]
    pub mode_classification: Option<TopologicalModeClassificationResourceV2>,
    #[serde(default)]
    pub thiele_fit: Option<ThieleTrajectoryFitResourceV2>,
    #[serde(default)]
    pub bicoherence_3ms: Option<ThreeMagnonBicoherenceResourceV2>,
    pub blocks: Vec<TextureBinaryBlockDescriptorV2>,
    pub created_at_unix_ms: u64,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, IntoParams, ToSchema)]
#[into_params(parameter_in = Query)]
pub struct TextureTracksQueryV2 {
    #[serde(default)]
    pub track_id: Option<String>,
    #[serde(default)]
    pub t_min_s: Option<f64>,
    #[serde(default)]
    pub t_max_s: Option<f64>,
    #[serde(default)]
    pub offset: Option<usize>,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct TextureTracksPageResourceV2 {
    pub result_id: String,
    pub total_tracks: u64,
    pub total_samples: u64,
    pub offset: usize,
    pub limit: usize,
    pub tracks: Vec<TextureTrackSummaryV2>,
    pub samples: Vec<TextureTrackSampleSummaryV2>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, IntoParams, ToSchema)]
#[into_params(parameter_in = Query)]
pub struct TextureEventsQueryV2 {
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub track_id: Option<String>,
    #[serde(default)]
    pub t_min_s: Option<f64>,
    #[serde(default)]
    pub t_max_s: Option<f64>,
    #[serde(default)]
    pub offset: Option<usize>,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct TextureEventsPageResourceV2 {
    pub result_id: String,
    pub total_events: u64,
    pub offset: usize,
    pub limit: usize,
    pub events: Vec<TextureEventSummaryV2>,
}

// ── PPTX Report Export Schemas ───────────────────────────────────────────────

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PptxReportThemeV2 {
    #[default]
    PublicationLight,
    PresentationDark,
}

impl PptxReportThemeV2 {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PublicationLight => "publication_light",
            Self::PresentationDark => "presentation_dark",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PptxUiCaptureAttachmentV2 {
    pub slot_id: String,
    pub png_base64: String,
    pub sha256: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct TopologicalPptxExportRequestV2 {
    #[serde(default)]
    pub result_id: Option<String>,
    #[serde(default)]
    pub source: Option<TextureJobSourceSpecV2>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_result_cache_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_dataset_revision: Option<String>,
    pub output_filename: String,
    #[serde(default)]
    pub output_dir: Option<String>,
    #[serde(default)]
    pub theme: PptxReportThemeV2,
    #[serde(default)]
    pub overwrite: bool,
    #[serde(default)]
    pub include_sections: Vec<String>,
    #[serde(default)]
    pub selected_mode_ids: Vec<String>,
    #[serde(default)]
    pub comparison_result_ids: Vec<String>,
    #[serde(default)]
    pub ui_capture_attachments: Vec<PptxUiCaptureAttachmentV2>,
    #[serde(default)]
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TopologicalPptxProvenanceBindingV2 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_cache_key: Option<String>,
    pub source_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dataset_revision: Option<String>,
    pub requested_execution: TextureExecutionLaneProvenanceV2,
    pub resolved_execution: TextureExecutionLaneProvenanceV2,
    pub requested_analysis_device: TextureAnalysisDeviceV2,
    pub resolved_analysis_device: TextureAnalysisDeviceV2,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PlotProvenanceSummaryV2 {
    pub data_render_count: u32,
    pub ui_capture_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TopologicalPptxExportReceiptV2 {
    #[schema(example = "fullmag.topological_report_pptx.v1")]
    pub schema_version: String,
    pub report_id: String,
    pub download_path: String,
    pub output_path: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub slide_count: u32,
    pub notes_count: u32,
    pub embedded_image_count: u32,
    pub verified_zip_integrity: bool,
    pub theme: PptxReportThemeV2,
    pub plot_provenance_summary: PlotProvenanceSummaryV2,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance_binding: Option<TopologicalPptxProvenanceBindingV2>,
    #[serde(default)]
    pub warnings: Vec<String>,
}
