//! Thin v2 `ParametricCube` HTTP endpoints, `FMPC01` binary tensor codec, and
//! on-demand `FMVP` 3D mode-field streaming (`docs/specs/parametric-study-loops-v1.md`
//! §4 and §5.2–§5.3).

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::header::{ACCEPT_RANGES, CACHE_CONTROL, ETAG};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use fullmag_application::{
    should_retain_mode_field, CaseSlotStatus, CubeCompleteness, CubeWriteError,
    NominalMeshIdentity, ParametricCubeManifest, ParametricCubeSnapshot, ParametricCubeWriter,
};
use fullmag_ir::{
    ModalFieldRetentionKind, ModalFieldRetentionPolicy, PlaquetteHolonomyWarningIR,
    SwitchingBoundaryMarkerIR,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::{IntoParams, ToSchema};

use crate::error::ApiError;
use crate::field_store::serialize_field_vector_binary_v2_f32;
use crate::router_v2::handlers::analysis::sessionless_data::resolve_run_or_folder_artifact_dir;
use crate::router_v2::handlers::data::field_resolution::is_fdm_snapshot;
use crate::router_v2::handlers::fs::snapshot_session_dir;
use crate::router_v2::handlers::sessions::status::{fdm_grid_fingerprint, fdm_grid_shape};
use crate::router_v2::handlers::shared::{
    conditional_binary_response, conditional_json_response, if_none_match_matches,
    insert_mesh_topology_hash_header, stable_strong_etag,
};
use crate::schemas::analysis_sessionless::RunScopedFolderQuery;
use crate::session::current_artifact_dir;
use crate::types::{AppState, CurrentLiveRequestContext};

// ============================================================================
// FMPC01 binary protocol constants & types (spec §4.1–§4.5)
// ============================================================================

pub const FMPC01_MAGIC: &[u8; 6] = b"FMPC01";
pub const FMPC01_VERSION: u16 = 1;
pub const FMPC01_HEADER_BYTES: usize = 64;
pub const FMPC01_COLUMN_DESCRIPTOR_BYTES: usize = 32;

pub const FMPC01_FLAG_HAS_K_AXIS: u16 = 1 << 0;
pub const FMPC01_FLAG_HAS_TRACKING: u16 = 1 << 1;
pub const FMPC01_FLAG_HAS_SWITCHING_BOUNDARIES: u16 = 1 << 2;
pub const FMPC01_FLAG_HAS_PLAQUETTE_HOLONOMY: u16 = 1 << 3;
pub const FMPC01_FLAG_IS_PARTIAL: u16 = 1 << 4;
pub const FMPC01_KNOWN_FLAGS_MASK: u16 = FMPC01_FLAG_HAS_K_AXIS
    | FMPC01_FLAG_HAS_TRACKING
    | FMPC01_FLAG_HAS_SWITCHING_BOUNDARIES
    | FMPC01_FLAG_HAS_PLAQUETTE_HOLONOMY
    | FMPC01_FLAG_IS_PARTIAL;

pub const FMPC01_SEMANTIC_AXIS_VALUES: u16 = 1;
pub const FMPC01_SEMANTIC_K_VEC: u16 = 2;
pub const FMPC01_SEMANTIC_K_PATH_S: u16 = 3;
pub const FMPC01_SEMANTIC_M_AVG: u16 = 10;
pub const FMPC01_SEMANTIC_E_TOTAL_J: u16 = 11;
pub const FMPC01_SEMANTIC_MAX_TORQUE_A_PER_M: u16 = 12;
pub const FMPC01_SEMANTIC_FREQ_HZ: u16 = 20;
pub const FMPC01_SEMANTIC_LINEWIDTH_HZ: u16 = 21;
pub const FMPC01_SEMANTIC_ETA_FMR: u16 = 22;
pub const FMPC01_SEMANTIC_BLS_INTENSITY: u16 = 23;
pub const FMPC01_SEMANTIC_IPR: u16 = 24;
pub const FMPC01_SEMANTIC_V_GROUP_M_PER_S: u16 = 25;
pub const FMPC01_SEMANTIC_ELLIPTICITY: u16 = 26;
pub const FMPC01_SEMANTIC_BRANCH_ID: u16 = 30;
pub const FMPC01_SEMANTIC_OVERLAP_PREV_AXIS0: u16 = 31;
pub const FMPC01_SEMANTIC_OVERLAP_PREV_K: u16 = 32;
pub const FMPC01_SEMANTIC_FIELD_RETAINED_MASK: u16 = 33;

pub const PARAMETRIC_CUBE_MANIFEST_SCHEMA_V1: &str = "fullmag.parametric_cube_manifest.v1";
const MAX_FMPC01_PAYLOAD_BYTES: usize = 512 * 1024 * 1024;
const MAX_DATASET_ID_LEN: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Fmpc01Dtype {
    F64 = 1,
    F32 = 2,
    I32 = 3,
    U32 = 4,
    U8 = 5,
}

impl Fmpc01Dtype {
    pub fn from_code(code: u8) -> Result<Self, String> {
        match code {
            1 => Ok(Self::F64),
            2 => Ok(Self::F32),
            3 => Ok(Self::I32),
            4 => Ok(Self::U32),
            5 => Ok(Self::U8),
            other => Err(format!("FMPC01 unknown dtype code {other}")),
        }
    }

    pub const fn byte_size(self) -> usize {
        match self {
            Self::F64 => 8,
            Self::F32 | Self::I32 | Self::U32 => 4,
            Self::U8 => 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Fmpc01RankScope {
    Axis = 0,
    Case = 1,
    CaseK = 2,
    CaseKMode = 3,
    EdgeAxis0 = 4,
    EdgeK = 5,
    KOnly = 6,
}

impl Fmpc01RankScope {
    pub fn from_code(code: u8) -> Result<Self, String> {
        match code {
            0 => Ok(Self::Axis),
            1 => Ok(Self::Case),
            2 => Ok(Self::CaseK),
            3 => Ok(Self::CaseKMode),
            4 => Ok(Self::EdgeAxis0),
            5 => Ok(Self::EdgeK),
            6 => Ok(Self::KOnly),
            other => Err(format!(
                "FMPC01 unknown rank_scope {other} (max supported is 6)"
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fmpc01Header {
    pub version: u16,
    pub flags: u16,
    pub axis_count: u16,
    pub column_count: u32,
    pub case_count: u32,
    pub k_count: u32,
    pub mode_count: u32,
    pub metadata_json_len: u32,
    pub metadata_padded_len: u32,
    pub column_table_offset: u32,
    pub data_offset: u64,
    pub total_payload_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Fmpc01AxisMetadata {
    pub name: String,
    pub si_unit: String,
    pub display_unit: String,
    pub shape: Vec<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Fmpc01ColumnMetadata {
    pub index: usize,
    pub name: String,
    pub semantic_id: u16,
    pub si_unit: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Fmpc01Metadata {
    pub dataset_id: String,
    pub revision: u64,
    pub status: String,
    pub topology_fingerprint: Option<String>,
    pub invalidation_scope: String,
    pub field_retention: ModalFieldRetentionPolicy,
    pub axes: Vec<Fmpc01AxisMetadata>,
    pub columns: Vec<Fmpc01ColumnMetadata>,
    pub switching_boundaries: Vec<SwitchingBoundaryMarkerIR>,
    pub plaquette_holonomy: Vec<PlaquetteHolonomyWarningIR>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fmpc01ColumnDescriptor {
    pub semantic_id: u16,
    pub dtype: Fmpc01Dtype,
    pub rank_scope: Fmpc01RankScope,
    pub components_per_entry: u32,
    pub byte_offset: u64,
    pub byte_length: u64,
    pub element_count: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Fmpc01ColumnData {
    F64(Vec<f64>),
    F32(Vec<f32>),
    I32(Vec<i32>),
    U32(Vec<u32>),
    U8(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct DecodedFmpc01Column {
    pub index: usize,
    pub name: String,
    pub si_unit: String,
    pub descriptor: Fmpc01ColumnDescriptor,
    pub data: Fmpc01ColumnData,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DecodedFmpc01Cube {
    pub header: Fmpc01Header,
    pub metadata: Fmpc01Metadata,
    pub columns: Vec<DecodedFmpc01Column>,
}

impl DecodedFmpc01Cube {
    pub fn column_by_semantic_id(&self, semantic_id: u16) -> Option<&DecodedFmpc01Column> {
        self.columns
            .iter()
            .find(|column| column.descriptor.semantic_id == semantic_id)
    }

    pub fn axis_columns(&self) -> Vec<&DecodedFmpc01Column> {
        self.columns
            .iter()
            .filter(|column| column.descriptor.semantic_id == FMPC01_SEMANTIC_AXIS_VALUES)
            .collect()
    }
}

struct EncodedColumnInput {
    semantic_id: u16,
    name: String,
    si_unit: String,
    dtype: Fmpc01Dtype,
    rank_scope: Fmpc01RankScope,
    components_per_entry: u32,
    element_count: u64,
    bytes: Vec<u8>,
}

fn cube_completeness_str(status: CubeCompleteness) -> &'static str {
    match status {
        CubeCompleteness::InProgress => "in_progress",
        CubeCompleteness::Partial => "partial",
        CubeCompleteness::Complete => "complete",
        CubeCompleteness::Failed => "failed",
    }
}

fn case_slot_status_str(status: CaseSlotStatus) -> &'static str {
    match status {
        CaseSlotStatus::Pending => "pending",
        CaseSlotStatus::Completed => "completed",
        CaseSlotStatus::Failed => "failed",
    }
}

fn expected_element_count_for_rank_scope(
    rank_scope: Fmpc01RankScope,
    case_count: u64,
    k_count: u64,
    mode_count: u64,
    axis0_len: u64,
) -> Result<u64, String> {
    match rank_scope {
        Fmpc01RankScope::Axis | Fmpc01RankScope::Case => Ok(case_count),
        Fmpc01RankScope::CaseK => case_count
            .checked_mul(k_count)
            .ok_or_else(|| "FMPC01 case_k element_count overflow".to_string()),
        Fmpc01RankScope::CaseKMode => case_count
            .checked_mul(k_count)
            .and_then(|v| v.checked_mul(mode_count))
            .ok_or_else(|| "FMPC01 case_k_mode element_count overflow".to_string()),
        Fmpc01RankScope::EdgeAxis0 => {
            if axis0_len <= 1 {
                return Ok(0);
            }
            if case_count % axis0_len != 0 {
                return Err(format!(
                    "FMPC01 axis0_len ({axis0_len}) does not divide case_count ({case_count})"
                ));
            }
            let inner_len = case_count / axis0_len;
            inner_len
                .checked_mul(axis0_len - 1)
                .and_then(|v| v.checked_mul(k_count))
                .and_then(|v| v.checked_mul(mode_count))
                .ok_or_else(|| "FMPC01 edge_axis0 element_count overflow".to_string())
        }
        Fmpc01RankScope::EdgeK => {
            if k_count <= 1 {
                return Ok(0);
            }
            case_count
                .checked_mul(k_count - 1)
                .and_then(|v| v.checked_mul(mode_count))
                .ok_or_else(|| "FMPC01 edge_k element_count overflow".to_string())
        }
        Fmpc01RankScope::KOnly => Ok(k_count),
    }
}

fn validate_canonical_semantic_column(
    semantic_id: u16,
    dtype: Fmpc01Dtype,
    rank_scope: Fmpc01RankScope,
    components_per_entry: u32,
) -> Result<(), String> {
    let ok = match semantic_id {
        FMPC01_SEMANTIC_AXIS_VALUES => {
            dtype == Fmpc01Dtype::F64
                && rank_scope == Fmpc01RankScope::Axis
                && components_per_entry >= 1
        }
        FMPC01_SEMANTIC_K_VEC => {
            dtype == Fmpc01Dtype::F64
                && rank_scope == Fmpc01RankScope::KOnly
                && components_per_entry == 3
        }
        FMPC01_SEMANTIC_K_PATH_S => {
            dtype == Fmpc01Dtype::F64
                && rank_scope == Fmpc01RankScope::KOnly
                && components_per_entry == 1
        }
        FMPC01_SEMANTIC_M_AVG => {
            dtype == Fmpc01Dtype::F64
                && rank_scope == Fmpc01RankScope::Case
                && components_per_entry == 3
        }
        FMPC01_SEMANTIC_E_TOTAL_J | FMPC01_SEMANTIC_MAX_TORQUE_A_PER_M => {
            dtype == Fmpc01Dtype::F64
                && rank_scope == Fmpc01RankScope::Case
                && components_per_entry == 1
        }
        FMPC01_SEMANTIC_FREQ_HZ | FMPC01_SEMANTIC_LINEWIDTH_HZ => {
            dtype == Fmpc01Dtype::F64
                && rank_scope == Fmpc01RankScope::CaseKMode
                && components_per_entry == 1
        }
        FMPC01_SEMANTIC_ETA_FMR
        | FMPC01_SEMANTIC_BLS_INTENSITY
        | FMPC01_SEMANTIC_IPR
        | FMPC01_SEMANTIC_V_GROUP_M_PER_S
        | FMPC01_SEMANTIC_ELLIPTICITY => {
            dtype == Fmpc01Dtype::F32
                && rank_scope == Fmpc01RankScope::CaseKMode
                && components_per_entry == 1
        }
        FMPC01_SEMANTIC_BRANCH_ID => {
            dtype == Fmpc01Dtype::I32
                && rank_scope == Fmpc01RankScope::CaseKMode
                && components_per_entry == 1
        }
        FMPC01_SEMANTIC_OVERLAP_PREV_AXIS0 => {
            dtype == Fmpc01Dtype::F32
                && rank_scope == Fmpc01RankScope::EdgeAxis0
                && components_per_entry == 1
        }
        FMPC01_SEMANTIC_OVERLAP_PREV_K => {
            dtype == Fmpc01Dtype::F32
                && rank_scope == Fmpc01RankScope::EdgeK
                && components_per_entry == 1
        }
        FMPC01_SEMANTIC_FIELD_RETAINED_MASK => {
            dtype == Fmpc01Dtype::U8
                && rank_scope == Fmpc01RankScope::CaseKMode
                && components_per_entry == 1
        }
        other => {
            return Err(format!(
                "FMPC01 unknown column semantic_id={other} (not in canonical v1 registry §4.4)"
            ));
        }
    };
    if !ok {
        return Err(format!(
            "FMPC01 column semantic_id={semantic_id} violates canonical (dtype={dtype:?}, rank_scope={rank_scope:?}, components={components_per_entry})"
        ));
    }
    Ok(())
}

fn encode_f64_slice(values: &[f64]) -> Vec<u8> {
    let mut out = Vec::with_capacity(values.len() * 8);
    for value in values {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

fn encode_f64_narrowed_f32_slice(values: &[f64]) -> Vec<u8> {
    let mut out = Vec::with_capacity(values.len() * 4);
    for &value in values {
        out.extend_from_slice(&(value as f32).to_le_bytes());
    }
    out
}

fn encode_i32_slice(values: &[i32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(values.len() * 4);
    for value in values {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

/// Encode a complete `ParametricCubeSnapshot` into the normative little-endian
/// `FMPC01` binary tensor format (spec §4.1–§4.4).
pub fn encode_parametric_cube_fmpc01(
    snapshot: &ParametricCubeSnapshot,
) -> Result<Vec<u8>, String> {
    let manifest = &snapshot.manifest;
    if snapshot.axes.is_empty() {
        return Err("FMPC01 requires at least 1 parametric axis".to_string());
    }
    if manifest.case_count == 0 {
        return Err("FMPC01 requires case_count >= 1".to_string());
    }
    if manifest.k_count == 0 {
        return Err("FMPC01 requires k_count >= 1".to_string());
    }
    if snapshot.axes.len() != manifest.axes.len() {
        return Err("FMPC01 snapshot.axes length mismatches manifest.axes".to_string());
    }
    if snapshot.k_vectors_rad_per_m.len() != manifest.k_count
        || snapshot.k_path_s_rad_per_m.len() != manifest.k_count
    {
        return Err("FMPC01 k_vec / k_path_s length mismatch with k_count".to_string());
    }

    let axis_count = u16::try_from(snapshot.axes.len())
        .map_err(|_| "FMPC01 axis_count exceeds u16 capacity".to_string())?;
    let case_count_u32 = u32::try_from(manifest.case_count)
        .map_err(|_| "FMPC01 case_count exceeds u32 capacity".to_string())?;
    let k_count_u32 = u32::try_from(manifest.k_count)
        .map_err(|_| "FMPC01 k_count exceeds u32 capacity".to_string())?;
    let mode_count_u32 = u32::try_from(manifest.mode_count)
        .map_err(|_| "FMPC01 mode_count exceeds u32 capacity".to_string())?;

    let axis0_len = manifest.axis0_len() as u64;
    let case_count_u64 = manifest.case_count as u64;
    let k_count_u64 = manifest.k_count as u64;
    let mode_count_u64 = manifest.mode_count as u64;
    let modal_count = expected_element_count_for_rank_scope(
        Fmpc01RankScope::CaseKMode,
        case_count_u64,
        k_count_u64,
        mode_count_u64,
        axis0_len,
    )?;
    let edge_axis0_count = expected_element_count_for_rank_scope(
        Fmpc01RankScope::EdgeAxis0,
        case_count_u64,
        k_count_u64,
        mode_count_u64,
        axis0_len,
    )?;
    let edge_k_count = expected_element_count_for_rank_scope(
        Fmpc01RankScope::EdgeK,
        case_count_u64,
        k_count_u64,
        mode_count_u64,
        axis0_len,
    )?;

    let mut columns: Vec<EncodedColumnInput> = Vec::with_capacity(snapshot.axes.len() + 16);

    // 1. Axis columns (semantic_id = 1, rank_scope = 0)
    for axis in &snapshot.axes {
        let comp = u32::try_from(axis.spec.components_per_entry)
            .map_err(|_| "FMPC01 axis components_per_entry exceeds u32".to_string())?;
        if comp == 0 {
            return Err("FMPC01 axis components_per_entry must be >= 1".to_string());
        }
        let expected_scalars = (case_count_u64 as usize)
            .checked_mul(axis.spec.components_per_entry)
            .ok_or_else(|| "FMPC01 axis scalar count overflow".to_string())?;
        if axis.values_si.len() != expected_scalars {
            return Err(format!(
                "FMPC01 axis '{}' value length {} != expected {}",
                axis.spec.name,
                axis.values_si.len(),
                expected_scalars
            ));
        }
        columns.push(EncodedColumnInput {
            semantic_id: FMPC01_SEMANTIC_AXIS_VALUES,
            name: axis.spec.name.clone(),
            si_unit: axis.spec.si_unit.clone(),
            dtype: Fmpc01Dtype::F64,
            rank_scope: Fmpc01RankScope::Axis,
            components_per_entry: comp,
            element_count: case_count_u64,
            bytes: encode_f64_slice(&axis.values_si),
        });
    }

    // 2. Shared reciprocal path columns (rank_scope = 6: k_only)
    let mut k_vec_flat = Vec::with_capacity(manifest.k_count * 3);
    for kv in &snapshot.k_vectors_rad_per_m {
        k_vec_flat.extend_from_slice(kv);
    }
    columns.push(EncodedColumnInput {
        semantic_id: FMPC01_SEMANTIC_K_VEC,
        name: "k_vec".to_string(),
        si_unit: "rad/m".to_string(),
        dtype: Fmpc01Dtype::F64,
        rank_scope: Fmpc01RankScope::KOnly,
        components_per_entry: 3,
        element_count: k_count_u64,
        bytes: encode_f64_slice(&k_vec_flat),
    });
    columns.push(EncodedColumnInput {
        semantic_id: FMPC01_SEMANTIC_K_PATH_S,
        name: "k_path_s".to_string(),
        si_unit: "rad/m".to_string(),
        dtype: Fmpc01Dtype::F64,
        rank_scope: Fmpc01RankScope::KOnly,
        components_per_entry: 1,
        element_count: k_count_u64,
        bytes: encode_f64_slice(&snapshot.k_path_s_rad_per_m),
    });

    // 3. Per-case equilibrium scalar / vector columns (rank_scope = 1: case)
    if snapshot.m_avg.len() != manifest.case_count * 3 {
        return Err("FMPC01 m_avg length mismatch".to_string());
    }
    if snapshot.e_total_j.len() != manifest.case_count
        || snapshot.max_torque_a_per_m.len() != manifest.case_count
    {
        return Err("FMPC01 equilibrium scalar length mismatch".to_string());
    }
    columns.push(EncodedColumnInput {
        semantic_id: FMPC01_SEMANTIC_M_AVG,
        name: "m_avg".to_string(),
        si_unit: "1".to_string(),
        dtype: Fmpc01Dtype::F64,
        rank_scope: Fmpc01RankScope::Case,
        components_per_entry: 3,
        element_count: case_count_u64,
        bytes: encode_f64_slice(&snapshot.m_avg),
    });
    columns.push(EncodedColumnInput {
        semantic_id: FMPC01_SEMANTIC_E_TOTAL_J,
        name: "e_total_j".to_string(),
        si_unit: "J".to_string(),
        dtype: Fmpc01Dtype::F64,
        rank_scope: Fmpc01RankScope::Case,
        components_per_entry: 1,
        element_count: case_count_u64,
        bytes: encode_f64_slice(&snapshot.e_total_j),
    });
    columns.push(EncodedColumnInput {
        semantic_id: FMPC01_SEMANTIC_MAX_TORQUE_A_PER_M,
        name: "max_torque_a_per_m".to_string(),
        si_unit: "A/m".to_string(),
        dtype: Fmpc01Dtype::F64,
        rank_scope: Fmpc01RankScope::Case,
        components_per_entry: 1,
        element_count: case_count_u64,
        bytes: encode_f64_slice(&snapshot.max_torque_a_per_m),
    });

    // 4. Dense modal spectrum & tracking columns (rank_scope = 3: case_k_mode)
    let modal_len = modal_count as usize;
    let check_modal_len = |actual: usize, name: &str| -> Result<(), String> {
        if actual != modal_len {
            Err(format!(
                "FMPC01 {name} length ({actual}) != expected modal count ({modal_len})"
            ))
        } else {
            Ok(())
        }
    };
    check_modal_len(snapshot.freq_hz.len(), "freq_hz")?;
    check_modal_len(snapshot.linewidth_hz.len(), "linewidth_hz")?;
    check_modal_len(snapshot.eta_fmr.len(), "eta_fmr")?;
    check_modal_len(snapshot.bls_intensity.len(), "bls_intensity")?;
    check_modal_len(snapshot.ipr.len(), "ipr")?;
    check_modal_len(snapshot.v_group_m_per_s.len(), "v_group_m_per_s")?;
    check_modal_len(snapshot.ellipticity.len(), "ellipticity")?;
    check_modal_len(snapshot.branch_id.len(), "branch_id")?;
    check_modal_len(snapshot.field_retained_mask.len(), "field_retained_mask")?;

    if snapshot.overlap_prev_axis0.len() != edge_axis0_count as usize {
        return Err(format!(
            "FMPC01 overlap_prev_axis0 length ({}) != expected ({edge_axis0_count})",
            snapshot.overlap_prev_axis0.len()
        ));
    }
    if snapshot.overlap_prev_k.len() != edge_k_count as usize {
        return Err(format!(
            "FMPC01 overlap_prev_k length ({}) != expected ({edge_k_count})",
            snapshot.overlap_prev_k.len()
        ));
    }

    columns.push(EncodedColumnInput {
        semantic_id: FMPC01_SEMANTIC_FREQ_HZ,
        name: "freq_hz".to_string(),
        si_unit: "Hz".to_string(),
        dtype: Fmpc01Dtype::F64,
        rank_scope: Fmpc01RankScope::CaseKMode,
        components_per_entry: 1,
        element_count: modal_count,
        bytes: encode_f64_slice(&snapshot.freq_hz),
    });
    columns.push(EncodedColumnInput {
        semantic_id: FMPC01_SEMANTIC_LINEWIDTH_HZ,
        name: "linewidth_hz".to_string(),
        si_unit: "Hz".to_string(),
        dtype: Fmpc01Dtype::F64,
        rank_scope: Fmpc01RankScope::CaseKMode,
        components_per_entry: 1,
        element_count: modal_count,
        bytes: encode_f64_slice(&snapshot.linewidth_hz),
    });
    for (semantic_id, name, si_unit, values) in [
        (FMPC01_SEMANTIC_ETA_FMR, "eta_fmr", "1", &snapshot.eta_fmr),
        (
            FMPC01_SEMANTIC_BLS_INTENSITY,
            "bls_intensity",
            "1",
            &snapshot.bls_intensity,
        ),
        (FMPC01_SEMANTIC_IPR, "ipr", "1", &snapshot.ipr),
        (
            FMPC01_SEMANTIC_V_GROUP_M_PER_S,
            "v_group_m_per_s",
            "m/s",
            &snapshot.v_group_m_per_s,
        ),
        (
            FMPC01_SEMANTIC_ELLIPTICITY,
            "ellipticity",
            "1",
            &snapshot.ellipticity,
        ),
    ] {
        columns.push(EncodedColumnInput {
            semantic_id,
            name: name.to_string(),
            si_unit: si_unit.to_string(),
            dtype: Fmpc01Dtype::F32,
            rank_scope: Fmpc01RankScope::CaseKMode,
            components_per_entry: 1,
            element_count: modal_count,
            bytes: encode_f64_narrowed_f32_slice(values),
        });
    }
    columns.push(EncodedColumnInput {
        semantic_id: FMPC01_SEMANTIC_BRANCH_ID,
        name: "branch_id".to_string(),
        si_unit: "1".to_string(),
        dtype: Fmpc01Dtype::I32,
        rank_scope: Fmpc01RankScope::CaseKMode,
        components_per_entry: 1,
        element_count: modal_count,
        bytes: encode_i32_slice(&snapshot.branch_id),
    });
    columns.push(EncodedColumnInput {
        semantic_id: FMPC01_SEMANTIC_OVERLAP_PREV_AXIS0,
        name: "overlap_prev_axis0".to_string(),
        si_unit: "1".to_string(),
        dtype: Fmpc01Dtype::F32,
        rank_scope: Fmpc01RankScope::EdgeAxis0,
        components_per_entry: 1,
        element_count: edge_axis0_count,
        bytes: encode_f64_narrowed_f32_slice(&snapshot.overlap_prev_axis0),
    });
    columns.push(EncodedColumnInput {
        semantic_id: FMPC01_SEMANTIC_OVERLAP_PREV_K,
        name: "overlap_prev_k".to_string(),
        si_unit: "1".to_string(),
        dtype: Fmpc01Dtype::F32,
        rank_scope: Fmpc01RankScope::EdgeK,
        components_per_entry: 1,
        element_count: edge_k_count,
        bytes: encode_f64_narrowed_f32_slice(&snapshot.overlap_prev_k),
    });
    columns.push(EncodedColumnInput {
        semantic_id: FMPC01_SEMANTIC_FIELD_RETAINED_MASK,
        name: "field_retained_mask".to_string(),
        si_unit: "1".to_string(),
        dtype: Fmpc01Dtype::U8,
        rank_scope: Fmpc01RankScope::CaseKMode,
        components_per_entry: 1,
        element_count: modal_count,
        bytes: snapshot.field_retained_mask.clone(),
    });

    let column_count_u32 = u32::try_from(columns.len())
        .map_err(|_| "FMPC01 column_count exceeds u32 capacity".to_string())?;

    let metadata = Fmpc01Metadata {
        dataset_id: manifest.dataset_id.clone(),
        revision: manifest.revision,
        status: cube_completeness_str(manifest.status).to_string(),
        topology_fingerprint: manifest
            .nominal_mesh
            .as_ref()
            .map(|mesh| mesh.topology_fingerprint.clone()),
        invalidation_scope: manifest.invalidation_scope.clone(),
        field_retention: manifest.field_retention.clone(),
        axes: snapshot
            .axes
            .iter()
            .map(|axis| Fmpc01AxisMetadata {
                name: axis.spec.name.clone(),
                si_unit: axis.spec.si_unit.clone(),
                display_unit: axis.spec.display_unit.clone(),
                shape: axis.spec.shape.clone(),
            })
            .collect(),
        columns: columns
            .iter()
            .enumerate()
            .map(|(index, col)| Fmpc01ColumnMetadata {
                index,
                name: col.name.clone(),
                semantic_id: col.semantic_id,
                si_unit: col.si_unit.clone(),
            })
            .collect(),
        switching_boundaries: snapshot.switching_boundaries.clone(),
        plaquette_holonomy: snapshot.plaquette_holonomy.clone(),
    };

    let metadata_json_bytes = serde_json::to_vec(&metadata)
        .map_err(|err| format!("FMPC01 metadata serialization failed: {err}"))?;
    let metadata_json_len = u32::try_from(metadata_json_bytes.len())
        .map_err(|_| "FMPC01 metadata JSON exceeds u32 capacity".to_string())?;
    let metadata_padded_len_usize = metadata_json_bytes.len().next_multiple_of(8);
    let metadata_padded_len = u32::try_from(metadata_padded_len_usize)
        .map_err(|_| "FMPC01 metadata_padded_len exceeds u32 capacity".to_string())?;

    let column_table_offset_usize = FMPC01_HEADER_BYTES
        .checked_add(metadata_padded_len_usize)
        .ok_or_else(|| "FMPC01 column_table_offset overflow".to_string())?;
    let column_table_offset = u32::try_from(column_table_offset_usize)
        .map_err(|_| "FMPC01 column_table_offset exceeds u32 capacity".to_string())?;

    let column_table_bytes = columns
        .len()
        .checked_mul(FMPC01_COLUMN_DESCRIPTOR_BYTES)
        .ok_or_else(|| "FMPC01 column table size overflow".to_string())?;
    let data_offset_usize = column_table_offset_usize
        .checked_add(column_table_bytes)
        .ok_or_else(|| "FMPC01 data_offset overflow".to_string())?;
    let data_offset = data_offset_usize as u64;

    // Plan 8-byte aligned relative offsets for every column.
    let mut descriptors = Vec::with_capacity(columns.len());
    let mut rel_cursor: usize = 0;
    for col in &columns {
        rel_cursor = rel_cursor
            .checked_add(7)
            .map(|v| v & !7)
            .ok_or_else(|| "FMPC01 column alignment overflow".to_string())?;
        let byte_offset = rel_cursor as u64;
        let byte_length = col.bytes.len() as u64;
        descriptors.push(Fmpc01ColumnDescriptor {
            semantic_id: col.semantic_id,
            dtype: col.dtype,
            rank_scope: col.rank_scope,
            components_per_entry: col.components_per_entry,
            byte_offset,
            byte_length,
            element_count: col.element_count,
        });
        rel_cursor = rel_cursor
            .checked_add(col.bytes.len())
            .ok_or_else(|| "FMPC01 column data size overflow".to_string())?;
    }

    let total_payload_usize = data_offset_usize
        .checked_add(rel_cursor)
        .ok_or_else(|| "FMPC01 total payload length overflow".to_string())?;
    if total_payload_usize > MAX_FMPC01_PAYLOAD_BYTES {
        return Err(format!(
            "FMPC01 payload ({total_payload_usize} bytes) exceeds safety bound {MAX_FMPC01_PAYLOAD_BYTES}"
        ));
    }

    let mut flags: u16 = 0;
    let has_k_axis = manifest.k_count > 1
        || snapshot
            .k_vectors_rad_per_m
            .iter()
            .any(|k| k[0] != 0.0 || k[1] != 0.0 || k[2] != 0.0)
        || snapshot.k_path_s_rad_per_m.iter().any(|&s| s != 0.0);
    if has_k_axis {
        flags |= FMPC01_FLAG_HAS_K_AXIS;
    }
    if manifest.has_tracking {
        flags |= FMPC01_FLAG_HAS_TRACKING;
    }
    if !snapshot.switching_boundaries.is_empty() {
        flags |= FMPC01_FLAG_HAS_SWITCHING_BOUNDARIES;
    }
    if !snapshot.plaquette_holonomy.is_empty() {
        flags |= FMPC01_FLAG_HAS_PLAQUETTE_HOLONOMY;
    }
    if matches!(
        manifest.status,
        CubeCompleteness::Partial | CubeCompleteness::InProgress
    ) {
        flags |= FMPC01_FLAG_IS_PARTIAL;
    }

    let mut out = Vec::with_capacity(total_payload_usize);
    // 64-byte header
    out.extend_from_slice(FMPC01_MAGIC);
    out.extend_from_slice(&FMPC01_VERSION.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&axis_count.to_le_bytes());
    out.extend_from_slice(&column_count_u32.to_le_bytes());
    out.extend_from_slice(&case_count_u32.to_le_bytes());
    out.extend_from_slice(&k_count_u32.to_le_bytes());
    out.extend_from_slice(&mode_count_u32.to_le_bytes());
    out.extend_from_slice(&metadata_json_len.to_le_bytes());
    out.extend_from_slice(&metadata_padded_len.to_le_bytes());
    out.extend_from_slice(&column_table_offset.to_le_bytes());
    out.extend_from_slice(&data_offset.to_le_bytes());
    out.extend_from_slice(&(total_payload_usize as u64).to_le_bytes());
    out.extend_from_slice(&[0u8; 8]);
    debug_assert_eq!(out.len(), FMPC01_HEADER_BYTES);

    // Metadata JSON + 0x00 padding to 8 bytes
    out.extend_from_slice(&metadata_json_bytes);
    out.resize(column_table_offset_usize, 0u8);
    debug_assert_eq!(out.len(), column_table_offset_usize);

    // Column descriptor table (32 B each)
    for desc in &descriptors {
        out.extend_from_slice(&desc.semantic_id.to_le_bytes());
        out.push(desc.dtype as u8);
        out.push(desc.rank_scope as u8);
        out.extend_from_slice(&desc.components_per_entry.to_le_bytes());
        out.extend_from_slice(&desc.byte_offset.to_le_bytes());
        out.extend_from_slice(&desc.byte_length.to_le_bytes());
        out.extend_from_slice(&desc.element_count.to_le_bytes());
    }
    debug_assert_eq!(out.len(), data_offset_usize);

    // Aligned column payload bytes with 0x00 inter-column alignment padding
    for (desc, col) in descriptors.iter().zip(columns.iter()) {
        let target_abs = data_offset_usize + (desc.byte_offset as usize);
        debug_assert!(target_abs >= out.len());
        out.resize(target_abs, 0u8);
        out.extend_from_slice(&col.bytes);
    }
    debug_assert_eq!(out.len(), total_payload_usize);

    Ok(out)
}

fn read_u16_le(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
}

fn read_u32_le(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn read_u64_le(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
}

/// Fail-closed `FMPC01` binary tensor decoder implementing all normative rules
/// in spec §4.1–§4.5.
pub fn decode_parametric_cube_fmpc01(bytes: &[u8]) -> Result<DecodedFmpc01Cube, String> {
    if bytes.len() < FMPC01_HEADER_BYTES {
        return Err(format!(
            "FMPC01 buffer too short: {} bytes (minimum header is {FMPC01_HEADER_BYTES})",
            bytes.len()
        ));
    }
    if bytes.len() > MAX_FMPC01_PAYLOAD_BYTES {
        return Err(format!(
            "FMPC01 buffer ({} bytes) exceeds safety bound {MAX_FMPC01_PAYLOAD_BYTES}",
            bytes.len()
        ));
    }

    if &bytes[0..6] != FMPC01_MAGIC {
        return Err(format!(
            "FMPC01 invalid magic: expected {:?}, got {:?}",
            FMPC01_MAGIC,
            &bytes[0..6]
        ));
    }

    let version = read_u16_le(bytes, 6);
    if version != FMPC01_VERSION {
        return Err(format!(
            "FMPC01 unsupported version: expected {FMPC01_VERSION}, got {version}"
        ));
    }

    let flags = read_u16_le(bytes, 8);
    if (flags & !FMPC01_KNOWN_FLAGS_MASK) != 0 {
        return Err(format!(
            "FMPC01 header contains unknown flag bits: 0x{flags:04x}"
        ));
    }

    if bytes[56..64].iter().any(|&b| b != 0) {
        return Err("FMPC01 header reserved bytes [56..64] must be all zero".to_string());
    }

    let axis_count = read_u16_le(bytes, 10);
    let column_count = read_u32_le(bytes, 12);
    let case_count = read_u32_le(bytes, 16);
    let k_count = read_u32_le(bytes, 20);
    let mode_count = read_u32_le(bytes, 24);
    let metadata_json_len = read_u32_le(bytes, 28);
    let metadata_padded_len = read_u32_le(bytes, 32);
    let column_table_offset = read_u32_le(bytes, 36);
    let data_offset = read_u64_le(bytes, 40);
    let total_payload_bytes = read_u64_le(bytes, 48);

    if axis_count < 1 {
        return Err("FMPC01 axis_count must be >= 1".to_string());
    }
    if column_count < 1 {
        return Err("FMPC01 column_count must be >= 1".to_string());
    }
    if case_count < 1 {
        return Err("FMPC01 case_count must be >= 1".to_string());
    }
    if k_count < 1 {
        return Err("FMPC01 k_count must be >= 1".to_string());
    }
    if total_payload_bytes != bytes.len() as u64 {
        return Err(format!(
            "FMPC01 total_payload_bytes mismatch: header declares {total_payload_bytes}, buffer length is {}",
            bytes.len()
        ));
    }
    if metadata_json_len == 0 {
        return Err("FMPC01 metadata_json_len must be > 0".to_string());
    }
    if metadata_padded_len < metadata_json_len {
        return Err(format!(
            "FMPC01 metadata_padded_len ({metadata_padded_len}) < metadata_json_len ({metadata_json_len})"
        ));
    }
    if metadata_padded_len % 8 != 0 {
        return Err(format!(
            "FMPC01 metadata_padded_len ({metadata_padded_len}) is not 8-byte aligned"
        ));
    }

    let expected_col_table_offset = (FMPC01_HEADER_BYTES as u64)
        .checked_add(u64::from(metadata_padded_len))
        .ok_or_else(|| "FMPC01 column_table_offset overflow".to_string())?;
    if u64::from(column_table_offset) != expected_col_table_offset {
        return Err(format!(
            "FMPC01 column_table_offset mismatch: expected {expected_col_table_offset}, got {column_table_offset}"
        ));
    }

    let expected_data_offset = expected_col_table_offset
        .checked_add(
            u64::from(column_count)
                .checked_mul(FMPC01_COLUMN_DESCRIPTOR_BYTES as u64)
                .ok_or_else(|| "FMPC01 column table size overflow".to_string())?,
        )
        .ok_or_else(|| "FMPC01 data_offset overflow".to_string())?;
    if data_offset != expected_data_offset {
        return Err(format!(
            "FMPC01 data_offset mismatch: expected {expected_data_offset}, got {data_offset}"
        ));
    }
    if data_offset % 8 != 0 {
        return Err(format!(
            "FMPC01 data_offset ({data_offset}) is not 8-byte aligned"
        ));
    }
    if data_offset > total_payload_bytes {
        return Err(format!(
            "FMPC01 data_offset ({data_offset}) exceeds total_payload_bytes ({total_payload_bytes})"
        ));
    }

    let meta_start = FMPC01_HEADER_BYTES;
    let meta_end = meta_start + (metadata_json_len as usize);
    let meta_padded_end = meta_start + (metadata_padded_len as usize);
    if meta_padded_end > bytes.len() {
        return Err("FMPC01 metadata block exceeds buffer length".to_string());
    }
    if bytes[meta_end..meta_padded_end].iter().any(|&b| b != 0) {
        return Err("FMPC01 metadata padding bytes must be 0x00".to_string());
    }

    let metadata: Fmpc01Metadata = serde_json::from_slice(&bytes[meta_start..meta_end])
        .map_err(|err| format!("FMPC01 invalid metadata JSON: {err}"))?;
    if metadata.dataset_id.trim().is_empty() {
        return Err("FMPC01 metadata dataset_id must not be empty".to_string());
    }
    if !matches!(
        metadata.status.as_str(),
        "complete" | "partial" | "failed" | "in_progress"
    ) {
        return Err(format!(
            "FMPC01 metadata status '{}' is invalid",
            metadata.status
        ));
    }
    if metadata.axes.len() != axis_count as usize {
        return Err(format!(
            "FMPC01 metadata axes length ({}) != header axis_count ({axis_count})",
            metadata.axes.len()
        ));
    }
    if metadata.columns.len() != column_count as usize {
        return Err(format!(
            "FMPC01 metadata columns length ({}) != header column_count ({column_count})",
            metadata.columns.len()
        ));
    }
    for (idx, axis) in metadata.axes.iter().enumerate() {
        if axis.shape.is_empty() || axis.shape.contains(&0) {
            return Err(format!(
                "FMPC01 metadata axes[{idx}].shape must be non-empty with dims >= 1"
            ));
        }
        if (case_count as usize) % axis.shape[0] != 0 {
            return Err(format!(
                "FMPC01 metadata axes[{idx}].shape[0] ({}) must divide case_count ({case_count})",
                axis.shape[0]
            ));
        }
    }
    let axis0_len = metadata.axes[0].shape[0] as u64;

    let col_table_start = column_table_offset as usize;
    let data_start = data_offset as usize;
    let payload_data_len = bytes.len() - data_start;

    let mut descriptors = Vec::with_capacity(column_count as usize);
    let mut ranges: Vec<(usize, usize, usize)> = Vec::with_capacity(column_count as usize);
    let mut axis_col_count = 0usize;
    let mut seen_non_axis_semantics = HashSet::<u16>::new();

    for col_idx in 0..(column_count as usize) {
        let off = col_table_start + col_idx * FMPC01_COLUMN_DESCRIPTOR_BYTES;
        let semantic_id = read_u16_le(bytes, off);
        let dtype = Fmpc01Dtype::from_code(bytes[off + 2])?;
        let rank_scope = Fmpc01RankScope::from_code(bytes[off + 3])?;
        let components_per_entry = read_u32_le(bytes, off + 4);
        let byte_offset = read_u64_le(bytes, off + 8);
        let byte_length = read_u64_le(bytes, off + 16);
        let element_count = read_u64_le(bytes, off + 24);

        let col_meta = &metadata.columns[col_idx];
        if col_meta.index != col_idx || col_meta.semantic_id != semantic_id {
            return Err(format!(
                "FMPC01 column[{col_idx}] metadata mismatch with descriptor"
            ));
        }
        if components_per_entry < 1 {
            return Err(format!(
                "FMPC01 column[{col_idx}] components_per_entry must be >= 1"
            ));
        }
        validate_canonical_semantic_column(semantic_id, dtype, rank_scope, components_per_entry)?;
        if semantic_id == FMPC01_SEMANTIC_AXIS_VALUES {
            axis_col_count += 1;
        } else if !seen_non_axis_semantics.insert(semantic_id) {
            return Err(format!(
                "FMPC01 duplicate non-axis column semantic_id={semantic_id} at column[{col_idx}]"
            ));
        }

        let expected_elements = expected_element_count_for_rank_scope(
            rank_scope,
            u64::from(case_count),
            u64::from(k_count),
            u64::from(mode_count),
            axis0_len,
        )?;
        if element_count != expected_elements {
            return Err(format!(
                "FMPC01 column[{col_idx}] ({}) element_count mismatch for {:?}: expected {expected_elements}, got {element_count}",
                col_meta.name, rank_scope
            ));
        }

        let expected_bytes = element_count
            .checked_mul(u64::from(components_per_entry))
            .and_then(|v| v.checked_mul(dtype.byte_size() as u64))
            .ok_or_else(|| format!("FMPC01 column[{col_idx}] byte_length overflow"))?;
        if byte_length != expected_bytes {
            return Err(format!(
                "FMPC01 column[{col_idx}] ({}) byte_length mismatch: expected {expected_bytes}, got {byte_length}",
                col_meta.name
            ));
        }
        if byte_offset % 8 != 0 {
            return Err(format!(
                "FMPC01 column[{col_idx}] ({}) byte_offset ({byte_offset}) is not 8-byte aligned",
                col_meta.name
            ));
        }
        let end_rel = byte_offset
            .checked_add(byte_length)
            .ok_or_else(|| format!("FMPC01 column[{col_idx}] offset+length overflow"))?;
        if end_rel > payload_data_len as u64 {
            return Err(format!(
                "FMPC01 column[{col_idx}] ({}) range [{byte_offset}, {end_rel}) exceeds data section ({payload_data_len} bytes)",
                col_meta.name
            ));
        }

        descriptors.push(Fmpc01ColumnDescriptor {
            semantic_id,
            dtype,
            rank_scope,
            components_per_entry,
            byte_offset,
            byte_length,
            element_count,
        });
        ranges.push((col_idx, byte_offset as usize, end_rel as usize));
    }

    if axis_col_count != axis_count as usize {
        return Err(format!(
            "FMPC01 axis column count ({axis_col_count}) != header axis_count ({axis_count})"
        ));
    }

    // Sort ranges to verify non-overlap, 0x00 inter-column padding, and zero trailing bytes.
    ranges.sort_by_key(|&(_, start, end)| (start, end));
    let mut covered_end = 0usize;
    for &(col_idx, start, end) in &ranges {
        if start < covered_end {
            return Err(format!(
                "FMPC01 column[{col_idx}] byte range [{start}, {end}) overlaps previous column ending at {covered_end}"
            ));
        }
        if start > covered_end
            && bytes[data_start + covered_end..data_start + start]
                .iter()
                .any(|&b| b != 0)
        {
            return Err(format!(
                "FMPC01 non-zero inter-column padding bytes before column[{col_idx}]"
            ));
        }
        covered_end = end;
    }
    if covered_end != payload_data_len {
        return Err(format!(
            "FMPC01 payload contains {} trailing bytes after final column",
            payload_data_len - covered_end
        ));
    }

    let mut columns = Vec::with_capacity(descriptors.len());
    for (idx, desc) in descriptors.into_iter().enumerate() {
        let abs_start = data_start + (desc.byte_offset as usize);
        let abs_end = abs_start + (desc.byte_length as usize);
        let slice = &bytes[abs_start..abs_end];
        let data = match desc.dtype {
            Fmpc01Dtype::F64 => Fmpc01ColumnData::F64(
                slice
                    .chunks_exact(8)
                    .map(|c| f64::from_le_bytes(c.try_into().unwrap()))
                    .collect(),
            ),
            Fmpc01Dtype::F32 => Fmpc01ColumnData::F32(
                slice
                    .chunks_exact(4)
                    .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
                    .collect(),
            ),
            Fmpc01Dtype::I32 => Fmpc01ColumnData::I32(
                slice
                    .chunks_exact(4)
                    .map(|c| i32::from_le_bytes(c.try_into().unwrap()))
                    .collect(),
            ),
            Fmpc01Dtype::U32 => Fmpc01ColumnData::U32(
                slice
                    .chunks_exact(4)
                    .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
                    .collect(),
            ),
            Fmpc01Dtype::U8 => Fmpc01ColumnData::U8(slice.to_vec()),
        };
        columns.push(DecodedFmpc01Column {
            index: idx,
            name: metadata.columns[idx].name.clone(),
            si_unit: metadata.columns[idx].si_unit.clone(),
            descriptor: desc,
            data,
        });
    }

    Ok(DecodedFmpc01Cube {
        header: Fmpc01Header {
            version,
            flags,
            axis_count,
            column_count,
            case_count,
            k_count,
            mode_count,
            metadata_json_len,
            metadata_padded_len,
            column_table_offset,
            data_offset,
            total_payload_bytes,
        },
        metadata,
        columns,
    })
}

// ============================================================================
// OpenAPI v2 JSON response, query, and §5.3 409 Conflict error schemas
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct ParametricCubeAxisSummary {
    pub index: usize,
    pub name: String,
    pub si_unit: String,
    pub display_unit: String,
    pub components_per_entry: usize,
    pub shape: Vec<usize>,
    pub ordering: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct ParametricCubeNominalMeshSummary {
    pub topology_fingerprint: String,
    pub node_count: usize,
    pub cell_count: usize,
    pub discretization: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid_shape: Option<[u32; 3]>,
}

impl From<&NominalMeshIdentity> for ParametricCubeNominalMeshSummary {
    fn from(mesh: &NominalMeshIdentity) -> Self {
        Self {
            topology_fingerprint: mesh.topology_fingerprint.clone(),
            node_count: mesh.node_count,
            cell_count: mesh.cell_count,
            discretization: mesh.discretization.clone(),
            grid_shape: mesh.grid_shape,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, ToSchema)]
pub struct ParametricCubeCaseExecutionSummary {
    pub case_index: u32,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub case_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_execution: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_execution: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shard_receipt_sha256: Option<String>,
    pub equilibrium_m_retained: bool,
    pub retained_mode_chunks: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub committed_at_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_message: Option<String>,
}

/// Thin JSON control-plane manifest for a `<stem>.zarr/parametric_cube`
/// dataset (spec §5.2). Never embeds dense spectral arrays or 3D fields.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, ToSchema)]
pub struct ParametricCubeManifestResponse {
    pub schema: String,
    pub dataset_id: String,
    pub sweep_node_id: String,
    pub revision: u64,
    pub etag: String,
    pub status: String,
    pub case_count: u32,
    pub k_count: u32,
    pub mode_count: u32,
    pub completed_cases: u32,
    pub failed_cases: u32,
    pub pending_cases: u32,
    pub failed_case_indices: Vec<u32>,
    pub retained_mode_field_chunks: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topology_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nominal_mesh: Option<ParametricCubeNominalMeshSummary>,
    pub invalidation_scope: String,
    pub state_policy: String,
    pub field_retention: ModalFieldRetentionPolicy,
    pub axes: Vec<ParametricCubeAxisSummary>,
    pub has_tracking: bool,
    pub switching_boundaries: Vec<SwitchingBoundaryMarkerIR>,
    pub plaquette_holonomy: Vec<PlaquetteHolonomyWarningIR>,
    pub cases: Vec<ParametricCubeCaseExecutionSummary>,
    pub tensor_url: String,
    pub mode_field_url: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ParametricModeFieldKind {
    #[default]
    EigenmodeDm,
    EquilibriumM,
}

impl ParametricModeFieldKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::EigenmodeDm => "eigenmode_dm",
            Self::EquilibriumM => "equilibrium_m",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ModeFieldView {
    #[default]
    Real,
    Imag,
    Abs,
    Phase,
}

impl ModeFieldView {
    fn as_str(self) -> &'static str {
        match self {
            Self::Real => "real",
            Self::Imag => "imag",
            Self::Abs => "abs",
            Self::Phase => "phase",
        }
    }
}

#[derive(Debug, Clone, Deserialize, IntoParams, ToSchema)]
pub struct ParametricModeFieldQuery {
    pub case_index: u32,
    #[serde(default)]
    pub field_kind: Option<ParametricModeFieldKind>,
    #[serde(default)]
    pub k_index: Option<u32>,
    #[serde(default)]
    pub mode_index: Option<u32>,
    #[serde(default)]
    pub view: Option<ModeFieldView>,
    #[serde(default)]
    pub phase_rad: Option<f64>,
    #[serde(default)]
    pub expected_topology_fingerprint: Option<String>,
}

#[derive(Debug, Clone, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SavedRunParametricModeFieldQuery {
    /// Optional explicit absolute host directory for standalone/external simulation folders.
    #[serde(default)]
    pub folder_path: Option<String>,
    /// Optional project identifier when resolving a durable project run.
    #[serde(default)]
    pub project_id: Option<String>,
    pub case_index: u32,
    #[serde(default)]
    pub field_kind: Option<ParametricModeFieldKind>,
    #[serde(default)]
    pub k_index: Option<u32>,
    #[serde(default)]
    pub mode_index: Option<u32>,
    #[serde(default)]
    pub view: Option<ModeFieldView>,
    #[serde(default)]
    pub phase_rad: Option<f64>,
    #[serde(default)]
    pub expected_topology_fingerprint: Option<String>,
}

impl SavedRunParametricModeFieldQuery {
    fn to_mode_field_query(&self) -> ParametricModeFieldQuery {
        ParametricModeFieldQuery {
            case_index: self.case_index,
            field_kind: self.field_kind,
            k_index: self.k_index,
            mode_index: self.mode_index,
            view: self.view,
            phase_rad: self.phase_rad,
            expected_topology_fingerprint: self.expected_topology_fingerprint.clone(),
        }
    }
}

/// Exact §5.3 `409 Conflict` payload when a requested 3D eigenmode or
/// equilibrium field chunk was omitted by `ModalFieldRetentionPolicy`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct ModeFieldOmittedByRetentionError {
    pub error_code: String,
    pub dataset_id: String,
    pub case_index: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub k_index: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_index: Option<u32>,
    pub retention_policy: ModalFieldRetentionPolicy,
    pub message: String,
}

/// Exact §5.3 `409 Conflict` payload when a persisted parametric cube mesh
/// topology fingerprint disagrees with the active session viewport mesh.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct StaleEigenModeMeshError {
    pub error_code: String,
    pub dataset_id: String,
    pub expected_topology_fingerprint: String,
    pub active_viewport_topology_fingerprint: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(untagged)]
pub enum ParametricCubeModeFieldConflictError {
    ModeFieldOmittedByRetention(ModeFieldOmittedByRetentionError),
    StaleEigenModeMesh(StaleEigenModeMeshError),
}

// ============================================================================
// Safe dataset_id resolution & standalone testable store/router
// ============================================================================

/// Strictly validate `dataset_id` as `[a-zA-Z0-9_-]{1,128}` to eliminate any
/// path-traversal, separator, or hidden-file attacks.
pub fn validate_parametric_dataset_id(dataset_id: &str) -> Result<(), ApiError> {
    if dataset_id.is_empty()
        || dataset_id.len() > MAX_DATASET_ID_LEN
        || !dataset_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(ApiError::bad_request(
            "invalid dataset_id: must match ^[a-zA-Z0-9_-]{1,128}$",
        ));
    }
    Ok(())
}

/// Self-contained lookup root + optional active viewport topology fingerprint
/// and active FDM/FEM mesh dimensions for serving `ParametricCube` routes in
/// both production and isolated tests.
#[derive(Debug, Clone)]
pub struct ParametricCubeStore {
    search_roots: Vec<PathBuf>,
    active_topology_fingerprint: Option<String>,
    active_fdm_grid_shape: Option<[u32; 3]>,
    active_fem_node_count: Option<usize>,
}

impl ParametricCubeStore {
    pub fn new(search_roots: Vec<PathBuf>, active_topology_fingerprint: Option<String>) -> Self {
        Self {
            search_roots,
            active_topology_fingerprint,
            active_fdm_grid_shape: None,
            active_fem_node_count: None,
        }
    }

    pub fn for_root(root: PathBuf, active_topology_fingerprint: Option<String>) -> Self {
        Self::new(vec![root], active_topology_fingerprint)
    }

    pub fn with_active_fdm_grid_shape(mut self, grid_shape: Option<[u32; 3]>) -> Self {
        self.active_fdm_grid_shape =
            grid_shape.filter(|shape| shape.iter().all(|&dim| dim > 0));
        self
    }

    pub fn with_active_fem_node_count(mut self, node_count: Option<usize>) -> Self {
        self.active_fem_node_count = node_count.filter(|&count| count > 0);
        self
    }

    pub fn active_topology_fingerprint(&self) -> Option<&str> {
        self.active_topology_fingerprint.as_deref()
    }

    pub fn active_fdm_grid_shape(&self) -> Option<[u32; 3]> {
        self.active_fdm_grid_shape
    }

    pub fn active_fem_node_count(&self) -> Option<usize> {
        self.active_fem_node_count
    }

    pub fn resolve_dataset_zarr_dir(&self, dataset_id: &str) -> Result<PathBuf, ApiError> {
        validate_parametric_dataset_id(dataset_id)?;
        let zarr_dirname = format!("{dataset_id}.zarr");
        for root in &self.search_roots {
            if !root.is_dir() {
                continue;
            }
            let Ok(canonical_root) = std::fs::canonicalize(root) else {
                continue;
            };
            if canonical_root
                .file_name()
                .and_then(|name| name.to_str())
                == Some(zarr_dirname.as_str())
                && canonical_root
                    .join("fullmag-study-manifest.v1.json")
                    .is_file()
            {
                return Ok(canonical_root);
            }
            let candidates = [
                root.join(&zarr_dirname),
                root.join("parametric_cubes").join(&zarr_dirname),
                root.join("results").join(&zarr_dirname),
            ];
            for candidate in candidates {
                if !candidate.is_dir() {
                    continue;
                }
                let Ok(canonical_candidate) = std::fs::canonicalize(&candidate) else {
                    continue;
                };
                if !canonical_candidate.starts_with(&canonical_root) {
                    continue;
                }
                if canonical_candidate
                    .join("fullmag-study-manifest.v1.json")
                    .is_file()
                {
                    return Ok(canonical_candidate);
                }
            }
        }
        Err(ApiError::not_found(format!(
            "parametric cube dataset '{dataset_id}' not found"
        )))
    }
}

/// Build an isolated Axum router exposing the 3 canonical `/v2/sessions/current/analysis/parametric-cubes/*`
/// routes backed directly by `root` and an optional active viewport mesh fingerprint.
pub fn router_for_cube_root(
    root: PathBuf,
    active_topology_fingerprint: Option<String>,
) -> Router {
    router_for_cube_store(Arc::new(ParametricCubeStore::for_root(
        root,
        active_topology_fingerprint,
    )))
}

/// Build an isolated Axum router backed by an explicit [`ParametricCubeStore`].
pub fn router_for_cube_store(store: Arc<ParametricCubeStore>) -> Router {
    Router::new()
        .route(
            "/v2/sessions/current/analysis/parametric-cubes/:dataset_id",
            get(get_parametric_cube_manifest_from_store),
        )
        .route(
            "/v2/sessions/current/analysis/parametric-cubes/:dataset_id/tensor.bin",
            get(get_parametric_cube_tensor_from_store),
        )
        .route(
            "/v2/sessions/current/analysis/parametric-cubes/:dataset_id/mode-field",
            get(get_parametric_cube_mode_field_from_store),
        )
        .with_state(store)
}

fn canonicalize_topology_fingerprint(fp: &str) -> String {
    let trimmed = fp.trim();
    let stripped = match trimmed.get(..7) {
        Some(prefix) if prefix.eq_ignore_ascii_case("sha256:") => &trimmed[7..],
        _ => trimmed,
    };
    stripped.trim().to_ascii_lowercase()
}

fn topology_fingerprints_match(lhs: &str, rhs: &str) -> bool {
    let left = canonicalize_topology_fingerprint(lhs);
    let right = canonicalize_topology_fingerprint(rhs);
    !left.is_empty() && left == right
}

async fn store_from_app_state(
    state: &Arc<AppState>,
    request_context: &CurrentLiveRequestContext,
) -> Result<ParametricCubeStore, ApiError> {
    let guard = state.current_live_state.read().await;
    let snapshot = guard
        .as_ref()
        .ok_or_else(crate::missing_current_live_workspace_error)?;
    crate::ensure_current_live_request_context(
        snapshot,
        request_context,
        state.current_live_session_epoch.load(Ordering::Acquire),
    )?;

    let mut roots = Vec::new();
    if let Some(session_dir) = snapshot_session_dir(snapshot) {
        roots.push(session_dir);
    }
    if let Some(artifact_dir) = current_artifact_dir(snapshot) {
        if !roots.contains(&artifact_dir) {
            roots.push(artifact_dir);
        }
    }

    let (active_fp, active_fdm_grid_shape, active_fem_node_count) = if is_fdm_snapshot(snapshot) {
        let active_fp = fdm_grid_fingerprint(snapshot)
            .map(canonicalize_topology_fingerprint)
            .filter(|hex| !hex.is_empty())
            .map(|hex| format!("sha256:{hex}"));
        let latest_grid = snapshot
            .live_state
            .as_ref()
            .map(|live| live.latest_step.grid);
        let grid = fdm_grid_shape(snapshot, latest_grid);
        let active_grid = grid.iter().all(|&dim| dim > 0).then_some(grid);
        (active_fp, active_grid, None)
    } else {
        let active_fp = snapshot
            .fem_mesh
            .as_ref()
            .map(|mesh| mesh.topology_fingerprint().to_owned());
        let fem_nodes = snapshot.fem_mesh.as_ref().map(|mesh| mesh.nodes.len());
        (active_fp, None, fem_nodes)
    };

    Ok(ParametricCubeStore::new(roots, active_fp)
        .with_active_fdm_grid_shape(active_fdm_grid_shape)
        .with_active_fem_node_count(active_fem_node_count))
}

async fn store_from_saved_run(
    state: &Arc<AppState>,
    run_id: &str,
    folder_path: Option<&str>,
    project_id: Option<&str>,
) -> Result<ParametricCubeStore, ApiError> {
    let artifact_dir =
        resolve_run_or_folder_artifact_dir(state, run_id, folder_path, project_id).await?;
    Ok(ParametricCubeStore::new(vec![artifact_dir], None))
}

// ============================================================================
// Core route implementations shared by AppState and ParametricCubeStore routers
// ============================================================================

fn map_cube_error(err: CubeWriteError) -> ApiError {
    match err {
        CubeWriteError::IndexOutOfBounds {
            dimension,
            index,
            len,
        } => ApiError::not_found(format!(
            "parametric cube index out of bounds for {dimension}: {index} >= {len}"
        )),
        CubeWriteError::InvalidSpecification(msg) | CubeWriteError::InvalidPayload(msg) => {
            ApiError::bad_request(msg)
        }
        other => ApiError::internal(other.to_string()),
    }
}

fn manifest_etag_token(dataset_id: &str, revision: u64) -> String {
    format!("parametric-cube:{dataset_id}:r{revision}")
}

fn tensor_etag_token(dataset_id: &str, revision: u64) -> String {
    format!("parametric-cube:{dataset_id}:r{revision}:fmpc01")
}

fn not_modified_binary_response(etag: &str, cube_fp: Option<&str>) -> Response {
    let mut resp = Response::new(axum::body::Body::empty());
    *resp.status_mut() = StatusCode::NOT_MODIFIED;
    if let Ok(etag_val) = HeaderValue::from_str(etag) {
        resp.headers_mut().insert(ETAG, etag_val);
    }
    resp.headers_mut()
        .insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    if let Some(fp) = cube_fp {
        insert_mesh_topology_hash_header(&mut resp, fp);
    }
    resp
}

fn build_manifest_response(
    dataset_id: &str,
    etag: &str,
    manifest: &ParametricCubeManifest,
    switching_boundaries: Vec<SwitchingBoundaryMarkerIR>,
    plaquette_holonomy: Vec<PlaquetteHolonomyWarningIR>,
    saved_run_id: Option<&str>,
) -> ParametricCubeManifestResponse {
    let base_url = match saved_run_id {
        Some(run_id) => format!("/v2/analysis/runs/{run_id}/parametric-cubes/{dataset_id}"),
        None => format!("/v2/sessions/current/analysis/parametric-cubes/{dataset_id}"),
    };
    ParametricCubeManifestResponse {
        schema: PARAMETRIC_CUBE_MANIFEST_SCHEMA_V1.to_string(),
        dataset_id: manifest.dataset_id.clone(),
        sweep_node_id: manifest.sweep_node_id.clone(),
        revision: manifest.revision,
        etag: etag.to_string(),
        status: cube_completeness_str(manifest.status).to_string(),
        case_count: manifest.case_count as u32,
        k_count: manifest.k_count as u32,
        mode_count: manifest.mode_count as u32,
        completed_cases: manifest.completed_cases as u32,
        failed_cases: manifest.failed_cases as u32,
        pending_cases: manifest.pending_cases as u32,
        failed_case_indices: manifest
            .failed_case_indices
            .iter()
            .map(|&idx| idx as u32)
            .collect(),
        retained_mode_field_chunks: manifest.retained_mode_field_chunks as u32,
        topology_fingerprint: manifest
            .nominal_mesh
            .as_ref()
            .map(|mesh| mesh.topology_fingerprint.clone()),
        nominal_mesh: manifest
            .nominal_mesh
            .as_ref()
            .map(ParametricCubeNominalMeshSummary::from),
        invalidation_scope: manifest.invalidation_scope.clone(),
        state_policy: manifest.state_policy.clone(),
        field_retention: manifest.field_retention.clone(),
        axes: manifest
            .axes
            .iter()
            .map(|axis| ParametricCubeAxisSummary {
                index: axis.index,
                name: axis.name.clone(),
                si_unit: axis.si_unit.clone(),
                display_unit: axis.display_unit.clone(),
                components_per_entry: axis.components_per_entry,
                shape: axis.shape.clone(),
                ordering: axis.ordering.clone(),
            })
            .collect(),
        has_tracking: manifest.has_tracking,
        switching_boundaries,
        plaquette_holonomy,
        cases: manifest
            .cases
            .iter()
            .map(|slot| ParametricCubeCaseExecutionSummary {
                case_index: slot.case_index as u32,
                status: case_slot_status_str(slot.status).to_string(),
                case_id: slot.case_id.clone(),
                requested_execution: slot.requested_execution.clone(),
                resolved_execution: slot.resolved_execution.clone(),
                shard_receipt_sha256: slot.shard_receipt_sha256.clone(),
                equilibrium_m_retained: slot.equilibrium_m_retained,
                retained_mode_chunks: slot.retained_mode_chunks as u32,
                committed_at_revision: slot.committed_at_revision,
                failure_code: slot.failure.as_ref().map(|f| f.code.clone()),
                failure_message: slot.failure.as_ref().map(|f| f.message.clone()),
            })
            .collect(),
        tensor_url: format!("{base_url}/tensor.bin"),
        mode_field_url: format!("{base_url}/mode-field"),
    }
}

fn format_retention_description(policy: &ModalFieldRetentionPolicy) -> String {
    match policy.policy {
        ModalFieldRetentionKind::All => "all".to_string(),
        ModalFieldRetentionKind::TopModes => {
            format!("top_modes, top_k={}", policy.top_k.unwrap_or(0))
        }
        ModalFieldRetentionKind::Stride => {
            format!("stride, stride={}", policy.stride.unwrap_or(1))
        }
        ModalFieldRetentionKind::SpectrumOnly => "spectrum_only".to_string(),
    }
}

fn conflict_omitted_response(
    dataset_id: &str,
    case_index: u32,
    k_index: Option<u32>,
    mode_index: Option<u32>,
    policy: &ModalFieldRetentionPolicy,
) -> Response {
    let policy_desc = format_retention_description(policy);
    let message = match (k_index, mode_index) {
        (Some(k), Some(m)) => format!(
            "3D eigenmode field (case={case_index}, k={k}, mode={m}) was omitted by ModalFieldRetentionPolicy ({policy_desc})."
        ),
        _ => format!(
            "3D equilibrium magnetization field (case={case_index}) was omitted by ModalFieldRetentionPolicy (store_equilibrium_m={}, {policy_desc}).",
            policy.store_equilibrium_m
        ),
    };
    let payload = ModeFieldOmittedByRetentionError {
        error_code: "mode_field_omitted_by_retention".to_string(),
        dataset_id: dataset_id.to_string(),
        case_index,
        k_index,
        mode_index,
        retention_policy: policy.clone(),
        message,
    };
    (StatusCode::CONFLICT, Json(payload)).into_response()
}

fn conflict_stale_mesh_response(
    dataset_id: &str,
    expected_topology_fingerprint: &str,
    active_viewport_topology_fingerprint: &str,
) -> Response {
    let payload = StaleEigenModeMeshError {
        error_code: "stale_eigen_mode_mesh".to_string(),
        dataset_id: dataset_id.to_string(),
        expected_topology_fingerprint: expected_topology_fingerprint.to_string(),
        active_viewport_topology_fingerprint: active_viewport_topology_fingerprint.to_string(),
        message: "stale_eigen_mode_mesh: persisted parametric cube mesh identity does not match the active session viewport mesh.".to_string(),
    };
    (StatusCode::CONFLICT, Json(payload)).into_response()
}

fn checked_fdm_grid_cell_count(grid: [u32; 3]) -> Result<usize, ApiError> {
    let [nx, ny, nz] = grid;
    if nx == 0 || ny == 0 || nz == 0 {
        return Err(ApiError::unprocessable(format!(
            "corrupt FDM parametric cube: invalid grid_shape [{nx}, {ny}, {nz}]"
        )));
    }
    let product_u64 = u64::from(nx)
        .checked_mul(u64::from(ny))
        .and_then(|v| v.checked_mul(u64::from(nz)))
        .ok_or_else(|| ApiError::unprocessable("corrupt FDM parametric cube: grid_shape overflow"))?;
    usize::try_from(product_u64)
        .map_err(|_| ApiError::unprocessable("corrupt FDM parametric cube: grid_shape exceeds usize"))
}

enum ResolvedFmvpGrid {
    Grid([u32; 3]),
    StaleMesh(Response),
}

fn resolve_and_validate_fmvp_grid(
    dataset_id: &str,
    manifest: &ParametricCubeManifest,
    store: &ParametricCubeStore,
    observed_node_count: Option<usize>,
) -> Result<ResolvedFmvpGrid, ApiError> {
    let nominal_mesh = manifest.nominal_mesh.as_ref();
    let expected_fp_label = nominal_mesh
        .map(|mesh| mesh.topology_fingerprint.as_str())
        .unwrap_or("none");
    let active_fp_label = store.active_topology_fingerprint().unwrap_or("unknown");

    let is_fdm = match nominal_mesh.map(|mesh| mesh.discretization.as_str()) {
        Some("fdm") => true,
        Some("fem") => false,
        _ => store.active_fdm_grid_shape().is_some(),
    };

    if is_fdm {
        let manifest_grid = nominal_mesh.and_then(|mesh| mesh.grid_shape);
        let active_grid = store.active_fdm_grid_shape();
        if let (Some(mg), Some(ag)) = (manifest_grid, active_grid) {
            if mg != ag {
                return Ok(ResolvedFmvpGrid::StaleMesh(conflict_stale_mesh_response(
                    dataset_id,
                    expected_fp_label,
                    active_fp_label,
                )));
            }
        }
        let chosen_grid = manifest_grid.or(active_grid).ok_or_else(|| {
            ApiError::unprocessable(
                "corrupt FDM parametric cube: missing valid 3D grid_shape [nx, ny, nz]",
            )
        })?;
        let grid_cells = checked_fdm_grid_cell_count(chosen_grid)?;
        if let Some(manifest_nodes) = nominal_mesh.map(|mesh| mesh.node_count) {
            if grid_cells != manifest_nodes {
                if manifest_grid.is_none() && active_grid.is_some() {
                    return Ok(ResolvedFmvpGrid::StaleMesh(conflict_stale_mesh_response(
                        dataset_id,
                        expected_fp_label,
                        active_fp_label,
                    )));
                }
                return Err(ApiError::unprocessable(format!(
                    "corrupt FDM parametric cube: grid_shape {chosen_grid:?} ({grid_cells} cells) != nominal_mesh.node_count ({manifest_nodes})"
                )));
            }
        }
        if let Some(actual_nodes) = observed_node_count {
            if grid_cells != actual_nodes {
                if manifest_grid.is_none() && active_grid.is_some() {
                    return Ok(ResolvedFmvpGrid::StaleMesh(conflict_stale_mesh_response(
                        dataset_id,
                        expected_fp_label,
                        active_fp_label,
                    )));
                }
                return Err(ApiError::unprocessable(format!(
                    "corrupt FDM parametric cube: grid_shape {chosen_grid:?} ({grid_cells} cells) != field node_count ({actual_nodes})"
                )));
            }
        }
        Ok(ResolvedFmvpGrid::Grid(chosen_grid))
    } else {
        if let Some(active_fem_nodes) = store.active_fem_node_count() {
            if let Some(manifest_nodes) = nominal_mesh.map(|mesh| mesh.node_count) {
                if manifest_nodes != active_fem_nodes {
                    return Ok(ResolvedFmvpGrid::StaleMesh(conflict_stale_mesh_response(
                        dataset_id,
                        expected_fp_label,
                        active_fp_label,
                    )));
                }
            }
            if let Some(actual_nodes) = observed_node_count {
                if actual_nodes != active_fem_nodes {
                    return Ok(ResolvedFmvpGrid::StaleMesh(conflict_stale_mesh_response(
                        dataset_id,
                        expected_fp_label,
                        active_fp_label,
                    )));
                }
            }
        }
        let n = match observed_node_count {
            Some(actual_nodes) => u32::try_from(actual_nodes)
                .map_err(|_| ApiError::internal("field node count exceeds u32 capacity"))?,
            None => 0,
        };
        Ok(ResolvedFmvpGrid::Grid([n, 1, 1]))
    }
}

fn project_complex_mode_field(
    dm_re_im: &[f32],
    view: ModeFieldView,
    phase_rad: f64,
) -> Result<Vec<f32>, ApiError> {
    if dm_re_im.is_empty() || dm_re_im.len() % 6 != 0 {
        return Err(ApiError::internal(format!(
            "corrupt eigenmode_dm chunk: float length {} is not a positive multiple of 6",
            dm_re_im.len()
        )));
    }
    let node_count = dm_re_im.len() / 6;
    let cos_p = phase_rad.cos();
    let sin_p = phase_rad.sin();
    let mut projected = Vec::with_capacity(node_count * 3);

    for pair in dm_re_im.chunks_exact(2) {
        let re = f64::from(pair[0]);
        let im = f64::from(pair[1]);
        if !re.is_finite() || !im.is_finite() {
            return Err(ApiError::internal(
                "corrupt eigenmode_dm chunk: non-finite complex component",
            ));
        }
        let rot_re = re * cos_p - im * sin_p;
        let rot_im = re * sin_p + im * cos_p;
        let value = match view {
            ModeFieldView::Real => rot_re,
            ModeFieldView::Imag => rot_im,
            ModeFieldView::Abs => re.hypot(im),
            ModeFieldView::Phase => {
                if rot_re == 0.0 && rot_im == 0.0 {
                    0.0
                } else {
                    rot_im.atan2(rot_re)
                }
            }
        };
        let narrowed = value as f32;
        if !narrowed.is_finite() {
            return Err(ApiError::internal(
                "projected eigenmode_dm value overflowed f32",
            ));
        }
        projected.push(narrowed);
    }

    Ok(projected)
}

fn serve_manifest_blocking(
    store: &ParametricCubeStore,
    headers: &HeaderMap,
    dataset_id: &str,
) -> Result<Response, ApiError> {
    serve_manifest_blocking_for_scope(store, headers, dataset_id, None)
}

fn serve_manifest_blocking_for_scope(
    store: &ParametricCubeStore,
    headers: &HeaderMap,
    dataset_id: &str,
    saved_run_id: Option<&str>,
) -> Result<Response, ApiError> {
    let zarr_root = store.resolve_dataset_zarr_dir(dataset_id)?;
    let (manifest, switching_boundaries, plaquette_holonomy) =
        ParametricCubeWriter::load_manifest_and_markers(&zarr_root).map_err(map_cube_error)?;
    let etag = stable_strong_etag(&manifest_etag_token(dataset_id, manifest.revision));
    let response_body = build_manifest_response(
        dataset_id,
        &etag,
        &manifest,
        switching_boundaries,
        plaquette_holonomy,
        saved_run_id,
    );
    Ok(conditional_json_response(headers, &etag, &response_body))
}

fn serve_tensor_blocking(
    store: &ParametricCubeStore,
    headers: &HeaderMap,
    dataset_id: &str,
) -> Result<Response, ApiError> {
    let zarr_root = store.resolve_dataset_zarr_dir(dataset_id)?;
    let manifest = ParametricCubeWriter::load_manifest(&zarr_root).map_err(map_cube_error)?;
    let etag = stable_strong_etag(&tensor_etag_token(dataset_id, manifest.revision));
    if if_none_match_matches(headers, &etag) {
        return Ok(not_modified_binary_response(&etag, None));
    }
    let snapshot = ParametricCubeWriter::load_snapshot(&zarr_root).map_err(map_cube_error)?;
    let bytes = encode_parametric_cube_fmpc01(&snapshot).map_err(ApiError::internal)?;
    Ok(conditional_binary_response(headers, &etag, bytes))
}

fn serve_mode_field_blocking(
    store: &ParametricCubeStore,
    headers: &HeaderMap,
    dataset_id: &str,
    query: &ParametricModeFieldQuery,
) -> Result<Response, ApiError> {
    let field_kind = query.field_kind.unwrap_or_default();
    let view = query.view.unwrap_or_default();
    let raw_phase_rad = query.phase_rad.unwrap_or(0.0);
    if !raw_phase_rad.is_finite() {
        return Err(ApiError::bad_request("phase_rad must be finite"));
    }
    let phase_rad = if raw_phase_rad == 0.0 {
        0.0_f64
    } else {
        raw_phase_rad
    };

    let (k_index, mode_index) = match field_kind {
        ParametricModeFieldKind::EigenmodeDm => {
            let k = query.k_index.ok_or_else(|| {
                ApiError::bad_request(
                    "k_index query parameter is required when field_kind is eigenmode_dm",
                )
            })?;
            let m = query.mode_index.ok_or_else(|| {
                ApiError::bad_request(
                    "mode_index query parameter is required when field_kind is eigenmode_dm",
                )
            })?;
            (Some(k), Some(m))
        }
        ParametricModeFieldKind::EquilibriumM => (None, None),
    };

    let zarr_root = store.resolve_dataset_zarr_dir(dataset_id)?;
    let manifest = ParametricCubeWriter::load_manifest(&zarr_root).map_err(map_cube_error)?;

    let case_idx = query.case_index as usize;
    if case_idx >= manifest.case_count {
        return Err(ApiError::not_found(format!(
            "case_index {} out of range for case_count {}",
            query.case_index, manifest.case_count
        )));
    }
    if let (Some(k), Some(m)) = (k_index, mode_index) {
        if (k as usize) >= manifest.k_count {
            return Err(ApiError::not_found(format!(
                "k_index {k} out of range for k_count {}",
                manifest.k_count
            )));
        }
        if (m as usize) >= manifest.mode_count {
            return Err(ApiError::not_found(format!(
                "mode_index {m} out of range for mode_count {}",
                manifest.mode_count
            )));
        }
    }

    // 1. Fail-closed mesh topology verification (409 stale_eigen_mode_mesh) BEFORE 304/read!
    let cube_fp = manifest
        .nominal_mesh
        .as_ref()
        .map(|mesh| mesh.topology_fingerprint.as_str());
    if let Some(expected_fp) = cube_fp {
        if let Some(active_fp) = store.active_topology_fingerprint() {
            if !topology_fingerprints_match(active_fp, expected_fp) {
                return Ok(conflict_stale_mesh_response(
                    dataset_id,
                    expected_fp,
                    active_fp,
                ));
            }
        }
        if let Some(client_fp) = query
            .expected_topology_fingerprint
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if !topology_fingerprints_match(client_fp, expected_fp) {
                return Ok(conflict_stale_mesh_response(
                    dataset_id,
                    expected_fp,
                    client_fp,
                ));
            }
        }
    } else if let Some(client_fp) = query
        .expected_topology_fingerprint
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Ok(conflict_stale_mesh_response(dataset_id, "none", client_fp));
    }

    // 2. Fail-closed 3D retention check (409 mode_field_omitted_by_retention) BEFORE 304/read!
    match field_kind {
        ParametricModeFieldKind::EigenmodeDm => {
            let k = k_index.unwrap();
            let m = mode_index.unwrap();
            let policy_retains = should_retain_mode_field(
                &manifest.field_retention,
                case_idx,
                manifest.case_count,
                manifest.axis0_len(),
                m as usize,
            );
            if !policy_retains {
                return Ok(conflict_omitted_response(
                    dataset_id,
                    query.case_index,
                    Some(k),
                    Some(m),
                    &manifest.field_retention,
                ));
            }
        }
        ParametricModeFieldKind::EquilibriumM => {
            if !manifest.field_retention.store_equilibrium_m {
                return Ok(conflict_omitted_response(
                    dataset_id,
                    query.case_index,
                    None,
                    None,
                    &manifest.field_retention,
                ));
            }
        }
    }

    // 3. Case completion + O(1) chunk presence check BEFORE early 304 short-circuit!
    let slot = &manifest.cases[case_idx];
    if slot.status != CaseSlotStatus::Completed {
        return Err(ApiError::not_found(format!(
            "parametric cube case {case_idx} is not completed"
        )));
    }
    let chunk_exists = match field_kind {
        ParametricModeFieldKind::EigenmodeDm => {
            let k = k_index.unwrap();
            let m = mode_index.unwrap();
            slot.retained_mode_chunks > 0
                && ParametricCubeWriter::mode_field_chunk_path(
                    &zarr_root,
                    case_idx,
                    k as usize,
                    m as usize,
                )
                .is_file()
        }
        ParametricModeFieldKind::EquilibriumM => {
            slot.equilibrium_m_retained
                && ParametricCubeWriter::equilibrium_m_chunk_path(&zarr_root, case_idx).is_file()
        }
    };
    if !chunk_exists {
        return Ok(conflict_omitted_response(
            dataset_id,
            query.case_index,
            k_index,
            mode_index,
            &manifest.field_retention,
        ));
    }

    // 4. Pre-read mesh dimension / FDM 3D grid-shape check BEFORE early 304 short-circuit!
    let slot_node_count = match field_kind {
        ParametricModeFieldKind::EigenmodeDm => slot.mode_field_node_count,
        ParametricModeFieldKind::EquilibriumM => slot.equilibrium_m_node_count,
    };
    if let ResolvedFmvpGrid::StaleMesh(resp) =
        resolve_and_validate_fmvp_grid(dataset_id, &manifest, store, slot_node_count)?
    {
        return Ok(resp);
    }

    let etag_token = match field_kind {
        ParametricModeFieldKind::EigenmodeDm => format!(
            "parametric-cube-field:{dataset_id}:r{}:{}:c{}:k{}:m{}:{}:p{:016x}",
            manifest.revision,
            field_kind.as_str(),
            query.case_index,
            k_index.unwrap(),
            mode_index.unwrap(),
            view.as_str(),
            phase_rad.to_bits()
        ),
        ParametricModeFieldKind::EquilibriumM => format!(
            "parametric-cube-field:{dataset_id}:r{}:{}:c{}",
            manifest.revision,
            field_kind.as_str(),
            query.case_index,
        ),
    };
    let etag = stable_strong_etag(&etag_token);

    // 5. Early 304 Not Modified short-circuit BEFORE reading the 3D field chunk from disk!
    if if_none_match_matches(headers, &etag) {
        return Ok(not_modified_binary_response(&etag, cube_fp));
    }

    let fmvp_bytes = match field_kind {
        ParametricModeFieldKind::EigenmodeDm => {
            let k = k_index.unwrap();
            let m = mode_index.unwrap();
            let chunk = ParametricCubeWriter::read_mode_field_chunk(
                &zarr_root,
                case_idx,
                k as usize,
                m as usize,
            )
            .map_err(map_cube_error)?;
            let Some(dm_re_im) = chunk else {
                return Ok(conflict_omitted_response(
                    dataset_id,
                    query.case_index,
                    Some(k),
                    Some(m),
                    &manifest.field_retention,
                ));
            };
            let values_f32 = project_complex_mode_field(&dm_re_im, view, phase_rad)?;
            let actual_node_count = values_f32.len() / 3;
            let grid = match resolve_and_validate_fmvp_grid(
                dataset_id,
                &manifest,
                store,
                Some(actual_node_count),
            )? {
                ResolvedFmvpGrid::Grid(grid) => grid,
                ResolvedFmvpGrid::StaleMesh(resp) => return Ok(resp),
            };
            serialize_field_vector_binary_v2_f32(field_kind.as_str(), 3, grid, &values_f32)
                .map_err(ApiError::internal)?
        }
        ParametricModeFieldKind::EquilibriumM => {
            let chunk = ParametricCubeWriter::read_equilibrium_m_chunk(&zarr_root, case_idx)
                .map_err(map_cube_error)?;
            let Some(eq_nodes) = chunk else {
                return Ok(conflict_omitted_response(
                    dataset_id,
                    query.case_index,
                    None,
                    None,
                    &manifest.field_retention,
                ));
            };
            let actual_node_count = eq_nodes.len();
            let grid = match resolve_and_validate_fmvp_grid(
                dataset_id,
                &manifest,
                store,
                Some(actual_node_count),
            )? {
                ResolvedFmvpGrid::Grid(grid) => grid,
                ResolvedFmvpGrid::StaleMesh(resp) => return Ok(resp),
            };
            let mut values_f32 = Vec::with_capacity(actual_node_count * 3);
            for node in &eq_nodes {
                for &component in node {
                    let narrowed = component as f32;
                    if !narrowed.is_finite() {
                        return Err(ApiError::internal(
                            "equilibrium_m contains non-finite component",
                        ));
                    }
                    values_f32.push(narrowed);
                }
            }
            serialize_field_vector_binary_v2_f32(field_kind.as_str(), 3, grid, &values_f32)
                .map_err(ApiError::internal)?
        }
    };

    let mut response = conditional_binary_response(headers, &etag, fmvp_bytes);
    if let Some(fp) = cube_fp {
        insert_mesh_topology_hash_header(&mut response, fp);
    }
    Ok(response)
}

async fn get_parametric_cube_manifest_from_store(
    State(store): State<Arc<ParametricCubeStore>>,
    AxumPath(dataset_id): AxumPath<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    tokio::task::spawn_blocking(move || serve_manifest_blocking(&store, &headers, &dataset_id))
        .await
        .map_err(|err| ApiError::internal(format!("parametric cube manifest task failed: {err}")))?
}

async fn get_parametric_cube_tensor_from_store(
    State(store): State<Arc<ParametricCubeStore>>,
    AxumPath(dataset_id): AxumPath<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    tokio::task::spawn_blocking(move || serve_tensor_blocking(&store, &headers, &dataset_id))
        .await
        .map_err(|err| ApiError::internal(format!("parametric cube tensor task failed: {err}")))?
}

async fn get_parametric_cube_mode_field_from_store(
    State(store): State<Arc<ParametricCubeStore>>,
    AxumPath(dataset_id): AxumPath<String>,
    Query(query): Query<ParametricModeFieldQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    tokio::task::spawn_blocking(move || {
        serve_mode_field_blocking(&store, &headers, &dataset_id, &query)
    })
    .await
    .map_err(|err| ApiError::internal(format!("parametric cube mode-field task failed: {err}")))?
}

// ============================================================================
// Live AppState OpenAPI v2 Axum handlers
// ============================================================================

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/parametric-cubes/{dataset_id}",
    params(
        ("dataset_id" = String, Path, description = "Parametric cube dataset identifier ([a-zA-Z0-9_-]{1,128})"),
        ("If-None-Match" = Option<String>, Header, description = "Strong or weak ETag from a previous parametric cube manifest response"),
    ),
    responses(
        (
            status = 200,
            description = "Thin JSON control-plane manifest for a parametric study cube",
            body = ParametricCubeManifestResponse,
            headers(
                ("ETag" = String, description = "Strong revision-scoped ETag for conditional requests"),
            )
        ),
        (status = 304, description = "Not Modified — manifest matches If-None-Match ETag"),
        (status = 400, description = "Invalid dataset_id", body = crate::schemas::common::ApiErrorResponse),
        (status = 404, description = "Active session or parametric cube dataset not found", body = crate::schemas::common::ApiErrorResponse),
        (status = 409, description = "Stale x-fullmag-session-scope or replaced live session", body = crate::schemas::common::ApiErrorResponse),
    ),
    tag = "analysis"
)]
pub(crate) async fn get_parametric_cube_manifest(
    State(state): State<Arc<AppState>>,
    AxumPath(dataset_id): AxumPath<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let request_context = crate::capture_current_live_read_context(&state).await?;
    let store = store_from_app_state(&state, &request_context).await?;
    let response =
        tokio::task::spawn_blocking(move || serve_manifest_blocking(&store, &headers, &dataset_id))
            .await
            .map_err(|err| {
                ApiError::internal(format!("parametric cube manifest task failed: {err}"))
            })??;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(response)
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/parametric-cubes/{dataset_id}/tensor.bin",
    params(
        ("dataset_id" = String, Path, description = "Parametric cube dataset identifier ([a-zA-Z0-9_-]{1,128})"),
        ("If-None-Match" = Option<String>, Header, description = "Strong or weak ETag from a previous FMPC01 tensor response"),
    ),
    responses(
        (
            status = 200,
            description = "Complete little-endian FMPC01 columnar parametric hypercube binary tensor",
            content_type = "application/octet-stream",
            headers(
                ("ETag" = String, description = "Strong revision-scoped ETag for conditional requests"),
            )
        ),
        (status = 304, description = "Not Modified — tensor matches If-None-Match ETag"),
        (status = 400, description = "Invalid dataset_id", body = crate::schemas::common::ApiErrorResponse),
        (status = 404, description = "Active session or parametric cube dataset not found", body = crate::schemas::common::ApiErrorResponse),
        (status = 409, description = "Stale x-fullmag-session-scope or replaced live session", body = crate::schemas::common::ApiErrorResponse),
    ),
    tag = "analysis"
)]
pub(crate) async fn get_parametric_cube_tensor(
    State(state): State<Arc<AppState>>,
    AxumPath(dataset_id): AxumPath<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let request_context = crate::capture_current_live_read_context(&state).await?;
    let store = store_from_app_state(&state, &request_context).await?;
    let response =
        tokio::task::spawn_blocking(move || serve_tensor_blocking(&store, &headers, &dataset_id))
            .await
            .map_err(|err| {
                ApiError::internal(format!("parametric cube tensor task failed: {err}"))
            })??;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(response)
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/parametric-cubes/{dataset_id}/mode-field",
    params(
        ("dataset_id" = String, Path, description = "Parametric cube dataset identifier ([a-zA-Z0-9_-]{1,128})"),
        ParametricModeFieldQuery,
        ("If-None-Match" = Option<String>, Header, description = "Strong or weak ETag from a previous FMVP mode-field response"),
    ),
    responses(
        (
            status = 200,
            description = "On-demand 3D field slice in FMVP v2 binary framing (eigenmode_dm or equilibrium_m)",
            content_type = "application/octet-stream",
            headers(
                ("ETag" = String, description = "Strong ETag for this field slice"),
                ("x-fullmag-mesh-topology-hash" = String, description = "Nominal mesh topology fingerprint when present"),
            )
        ),
        (status = 304, description = "Not Modified — field slice matches If-None-Match ETag"),
        (status = 400, description = "Missing required eigenmode_dm indices or invalid query parameter", body = crate::schemas::common::ApiErrorResponse),
        (status = 404, description = "Active session, dataset, or requested (case, k, mode) index not found", body = crate::schemas::common::ApiErrorResponse),
        (
            status = 409,
            description = "Conflict: mode_field_omitted_by_retention, stale_eigen_mode_mesh (spec §5.3), or stale x-fullmag-session-scope",
            body = ParametricCubeModeFieldConflictError
        ),
    ),
    tag = "analysis"
)]
pub(crate) async fn get_parametric_cube_mode_field(
    State(state): State<Arc<AppState>>,
    AxumPath(dataset_id): AxumPath<String>,
    Query(query): Query<ParametricModeFieldQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let request_context = crate::capture_current_live_read_context(&state).await?;
    let store = store_from_app_state(&state, &request_context).await?;
    let response = tokio::task::spawn_blocking(move || {
        serve_mode_field_blocking(&store, &headers, &dataset_id, &query)
    })
    .await
    .map_err(|err| {
        ApiError::internal(format!("parametric cube mode-field task failed: {err}"))
    })??;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(response)
}

// ============================================================================
// Sessionless Saved-Run OpenAPI v2 Axum handlers (Analyze Studio)
// ============================================================================

#[utoipa::path(
    get,
    path = "/v2/analysis/runs/{run_id}/parametric-cubes/{dataset_id}",
    params(
        ("run_id" = String, Path, description = "Saved run identifier or standalone folder label"),
        ("dataset_id" = String, Path, description = "Parametric cube dataset identifier ([a-zA-Z0-9_-]{1,128})"),
        RunScopedFolderQuery,
        ("If-None-Match" = Option<String>, Header, description = "Strong or weak ETag from a previous parametric cube manifest response"),
    ),
    responses(
        (
            status = 200,
            description = "Thin JSON control-plane manifest for a saved-run parametric study cube",
            body = ParametricCubeManifestResponse,
            headers(
                ("ETag" = String, description = "Strong revision-scoped ETag for conditional requests"),
            )
        ),
        (status = 304, description = "Not Modified — manifest matches If-None-Match ETag"),
        (status = 400, description = "Invalid dataset_id or folder_path", body = crate::schemas::common::ApiErrorResponse),
        (status = 404, description = "Saved run or parametric cube dataset not found", body = crate::schemas::common::ApiErrorResponse),
    ),
    tag = "analysis"
)]
pub(crate) async fn get_saved_run_parametric_cube_manifest(
    State(state): State<Arc<AppState>>,
    AxumPath((run_id, dataset_id)): AxumPath<(String, String)>,
    Query(query): Query<RunScopedFolderQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let store = store_from_saved_run(
        &state,
        &run_id,
        query.folder_path.as_deref(),
        query.project_id.as_deref(),
    )
    .await?;
    tokio::task::spawn_blocking(move || {
        serve_manifest_blocking_for_scope(&store, &headers, &dataset_id, Some(&run_id))
    })
    .await
    .map_err(|err| ApiError::internal(format!("saved-run parametric cube manifest task failed: {err}")))?
}

#[utoipa::path(
    get,
    path = "/v2/analysis/runs/{run_id}/parametric-cubes/{dataset_id}/tensor.bin",
    params(
        ("run_id" = String, Path, description = "Saved run identifier or standalone folder label"),
        ("dataset_id" = String, Path, description = "Parametric cube dataset identifier ([a-zA-Z0-9_-]{1,128})"),
        RunScopedFolderQuery,
        ("If-None-Match" = Option<String>, Header, description = "Strong or weak ETag from a previous FMPC01 tensor response"),
    ),
    responses(
        (
            status = 200,
            description = "Complete little-endian FMPC01 columnar parametric hypercube binary tensor for a saved run",
            content_type = "application/octet-stream",
            headers(
                ("ETag" = String, description = "Strong revision-scoped ETag for conditional requests"),
            )
        ),
        (status = 304, description = "Not Modified — tensor matches If-None-Match ETag"),
        (status = 400, description = "Invalid dataset_id or folder_path", body = crate::schemas::common::ApiErrorResponse),
        (status = 404, description = "Saved run or parametric cube dataset not found", body = crate::schemas::common::ApiErrorResponse),
    ),
    tag = "analysis"
)]
pub(crate) async fn get_saved_run_parametric_cube_tensor(
    State(state): State<Arc<AppState>>,
    AxumPath((run_id, dataset_id)): AxumPath<(String, String)>,
    Query(query): Query<RunScopedFolderQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let store = store_from_saved_run(
        &state,
        &run_id,
        query.folder_path.as_deref(),
        query.project_id.as_deref(),
    )
    .await?;
    tokio::task::spawn_blocking(move || serve_tensor_blocking(&store, &headers, &dataset_id))
        .await
        .map_err(|err| {
            ApiError::internal(format!("saved-run parametric cube tensor task failed: {err}"))
        })?
}

#[utoipa::path(
    get,
    path = "/v2/analysis/runs/{run_id}/parametric-cubes/{dataset_id}/mode-field",
    params(
        ("run_id" = String, Path, description = "Saved run identifier or standalone folder label"),
        ("dataset_id" = String, Path, description = "Parametric cube dataset identifier ([a-zA-Z0-9_-]{1,128})"),
        SavedRunParametricModeFieldQuery,
        ("If-None-Match" = Option<String>, Header, description = "Strong or weak ETag from a previous FMVP mode-field response"),
    ),
    responses(
        (
            status = 200,
            description = "On-demand 3D field slice in FMVP v2 binary framing (eigenmode_dm or equilibrium_m) for a saved run",
            content_type = "application/octet-stream",
            headers(
                ("ETag" = String, description = "Strong ETag for this field slice"),
                ("x-fullmag-mesh-topology-hash" = String, description = "Nominal mesh topology fingerprint when present"),
            )
        ),
        (status = 304, description = "Not Modified — field slice matches If-None-Match ETag"),
        (status = 400, description = "Missing required eigenmode_dm indices or invalid query parameter", body = crate::schemas::common::ApiErrorResponse),
        (status = 404, description = "Saved run, dataset, or requested (case, k, mode) index not found", body = crate::schemas::common::ApiErrorResponse),
        (
            status = 409,
            description = "Conflict: mode_field_omitted_by_retention or stale_eigen_mode_mesh (spec §5.3)",
            body = ParametricCubeModeFieldConflictError
        ),
    ),
    tag = "analysis"
)]
pub(crate) async fn get_saved_run_parametric_cube_mode_field(
    State(state): State<Arc<AppState>>,
    AxumPath((run_id, dataset_id)): AxumPath<(String, String)>,
    Query(query): Query<SavedRunParametricModeFieldQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let store = store_from_saved_run(
        &state,
        &run_id,
        query.folder_path.as_deref(),
        query.project_id.as_deref(),
    )
    .await?;
    let mode_query = query.to_mode_field_query();
    tokio::task::spawn_blocking(move || {
        serve_mode_field_blocking(&store, &headers, &dataset_id, &mode_query)
    })
    .await
    .map_err(|err| {
        ApiError::internal(format!(
            "saved-run parametric cube mode-field task failed: {err}"
        ))
    })?
}

#[cfg(test)]
mod app_state_tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use fullmag_application::{
        CompletedCasePayload, EquilibriumScalarsPayload, ModalPointScalarsPayload,
        ModeField3DPayload, ParametricAxisInitSpec, ParametricCubeInitSpec,
    };
    use fullmag_runner::{FemMeshObjectSegment, FemMeshPayload};
    use serde_json::json;
    use std::path::Path;
    use std::sync::atomic::AtomicU64;
    use tower::ServiceExt;

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "fullmag-{prefix}-{}-{nonce}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            ));
            std::fs::create_dir_all(&path).expect("create temp dir");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn write_minimal_cube(
        root: &Path,
        dataset_id: &str,
        nominal_mesh: NominalMeshIdentity,
    ) -> PathBuf {
        let node_count = nominal_mesh.node_count;
        let zarr_root = root.join(format!("{dataset_id}.zarr"));
        let spec = ParametricCubeInitSpec {
            dataset_id: dataset_id.to_string(),
            sweep_node_id: "sweep_app_state".to_string(),
            axes: vec![ParametricAxisInitSpec {
                name: "B_ext_x".to_string(),
                si_unit: "A/m".to_string(),
                display_unit: "T".to_string(),
                components_per_entry: 1,
                values_si: vec![1000.0],
                shape: vec![1],
            }],
            case_count: 1,
            k_vectors_rad_per_m: vec![[0.0, 0.0, 0.0]],
            k_path_s_rad_per_m: vec![0.0],
            mode_count: 1,
            field_retention: ModalFieldRetentionPolicy {
                policy: ModalFieldRetentionKind::All,
                top_k: None,
                stride: None,
                store_equilibrium_m: true,
            },
            invalidation_scope: "equilibrium_fixed_mesh".to_string(),
            state_policy: "independent".to_string(),
            nominal_mesh: Some(nominal_mesh),
            study_pipeline_snapshot: None,
        };
        let mut writer =
            ParametricCubeWriter::initialize_study_zarr(&zarr_root, &spec).expect("init cube");
        let dm = vec![1.0_f32; node_count * 6];
        let eq = vec![[1.0_f64, 0.0, 0.0]; node_count];
        writer
            .commit_case_result(
                0,
                CompletedCasePayload {
                    case_id: "case_0000".to_string(),
                    requested_execution: json!({"backend": "auto", "device": "cpu"}),
                    resolved_execution: json!({"backend": "fdm_cpu", "device": "cpu", "fallback_used": false}),
                    equilibrium_scalars: EquilibriumScalarsPayload {
                        m_avg: [1.0, 0.0, 0.0],
                        e_total_j: -1.0e-16,
                        e_zeeman_j: -1.0e-16,
                        e_demag_j: 0.0,
                        e_exchange_j: 0.0,
                        e_anisotropy_j: 0.0,
                        e_dmi_j: 0.0,
                        max_torque_a_per_m: 1.0e-6,
                    },
                    equilibrium_m_nodes: Some(eq),
                    modal_scalars: vec![vec![ModalPointScalarsPayload {
                        freq_hz: 5.0e9,
                        linewidth_hz: 1.0e7,
                        eta_fmr: 0.8,
                        bls_intensity: 0.5,
                        ipr: 0.2,
                        v_group_m_per_s: 0.0,
                        ellipticity: 0.3,
                    }]],
                    mode_fields_3d: vec![ModeField3DPayload {
                        k_index: 0,
                        mode_index: 0,
                        dm_re_im_interleaved_f32: dm,
                    }],
                    shard_receipt_sha256: None,
                },
            )
            .expect("commit case");
        zarr_root
    }

    fn fdm_metadata(grid: [u32; 3], fingerprint: &str) -> Value {
        json!({
            "execution_plan": {
                "backend_plan": {
                    "kind": "fdm",
                    "grid": { "cells": [grid[0], grid[1], grid[2]] },
                    "grid_certificate": {
                        "grid_fingerprint": fingerprint
                    }
                }
            }
        })
    }

    fn fem_mesh_with_nodes(node_count: usize) -> FemMeshPayload {
        assert!(node_count >= 4);
        let mut nodes = vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ];
        for idx in 4..node_count {
            nodes.push([idx as f64, 0.0, 0.0]);
        }
        FemMeshPayload {
            quadratic_geometry: None,
            mesh_name: "fem-test".to_string(),
            mesh_id: format!("fem-test:{node_count}"),
            nodes,
            cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
            element_markers: vec![1],
            facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2]]),
            boundary_markers: vec![1],
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            object_segments: vec![FemMeshObjectSegment {
                object_id: "body".to_string(),
                geometry_id: Some("body".to_string()),
                node_start: 0,
                node_count: node_count as u32,
                element_start: 0,
                element_count: 1,
                boundary_face_start: 0,
                boundary_face_count: 1,
            }],
            mesh_parts: Vec::new(),
            domain_mesh_mode: Some("shared_domain".to_string()),
            domain_frame: None,
            generation_id: Some("1".to_string()),
            per_domain_quality: Default::default(),
            build_report: None,
        }
    }

    #[tokio::test]
    async fn app_state_returns_404_without_active_session_and_never_scans_global_dirs() {
        let tmp = TempDirGuard::new("pcube-no-session");
        let state_base = crate::router_v2::tests::test_app_state();
        let mut state_clone = (*state_base).clone();
        state_clone.current_workspace_root = tmp.path().to_path_buf();
        state_clone.data_root_policy =
            Arc::new(crate::data_root::DataRootPolicy::local_for_workspace(tmp.path()));
        let state = Arc::new(state_clone);

        // Place a valid cube in the global workspace root; with NO active session it MUST NOT be served!
        write_minimal_cube(
            tmp.path(),
            "ds_global_leak",
            NominalMeshIdentity {
                topology_fingerprint:
                    "sha256:1111111111111111111111111111111111111111111111111111111111111111"
                        .to_string(),
                node_count: 4,
                cell_count: 1,
                discretization: "fem".to_string(),
                grid_shape: None,
            },
        );

        let app = crate::router_v2::build_v2_app(state);
        for uri in [
            "/v2/sessions/current/analysis/parametric-cubes/ds_global_leak",
            "/v2/sessions/current/analysis/parametric-cubes/ds_global_leak/tensor.bin",
            "/v2/sessions/current/analysis/parametric-cubes/ds_global_leak/mode-field?case_index=0&k_index=0&mode_index=0",
        ] {
            let resp = app
                .clone()
                .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(
                resp.status(),
                StatusCode::NOT_FOUND,
                "route {uri} must return 404 without an active live session"
            );
        }
    }

    #[tokio::test]
    async fn app_state_enforces_x_fullmag_session_scope_across_all_three_routes() {
        let tmp = TempDirGuard::new("pcube-scope");
        let fp_hex = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        {
            let mut guard = state.current_live_state.write().await;
            let snap = guard.as_mut().unwrap();
            snap.session.session_dir = tmp.path().to_string_lossy().to_string();
            snap.session.artifact_dir = tmp.path().to_string_lossy().to_string();
            snap.metadata = Some(fdm_metadata([2, 2, 1], fp_hex).into());
        }

        write_minimal_cube(
            tmp.path(),
            "ds_scoped",
            NominalMeshIdentity {
                topology_fingerprint: format!("sha256:{fp_hex}"),
                node_count: 4,
                cell_count: 4,
                discretization: "fdm".to_string(),
                grid_shape: Some([2, 2, 1]),
            },
        );

        let valid_scope = {
            let guard = state.current_live_state.read().await;
            let snap = guard.as_ref().unwrap();
            crate::router_v2::session_scope_for_live_snapshot(
                &state.request_scope_instance_id,
                state.current_live_session_epoch.load(Ordering::Acquire),
                snap,
            )
        };
        let stale_scope =
            "session=old-session&epoch=old-session%401700000000000&request_scope_epoch=test-api-instance%3A0";

        let app = crate::router_v2::build_v2_app(state);
        for uri in [
            "/v2/sessions/current/analysis/parametric-cubes/ds_scoped",
            "/v2/sessions/current/analysis/parametric-cubes/ds_scoped/tensor.bin",
            "/v2/sessions/current/analysis/parametric-cubes/ds_scoped/mode-field?case_index=0&k_index=0&mode_index=0",
        ] {
            let ok_resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(uri)
                        .header("x-fullmag-session-scope", valid_scope.as_str())
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(ok_resp.status(), StatusCode::OK, "valid scope on {uri}");

            let stale_resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(uri)
                        .header("x-fullmag-session-scope", stale_scope)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                stale_resp.status(),
                StatusCode::CONFLICT,
                "stale x-fullmag-session-scope must return 409 on {uri}"
            );
        }
    }

    #[tokio::test]
    async fn app_state_explicit_session_id_isolates_cubes_and_fdm_topology_per_session() {
        let dir_a = TempDirGuard::new("pcube-sess-a");
        let dir_b = TempDirGuard::new("pcube-sess-b");
        let fp_a_hex = "1111111111111111111111111111111111111111111111111111111111111111";
        let fp_b_hex = "2222222222222222222222222222222222222222222222222222222222222222";
        let fp_stale_hex = "9999999999999999999999999999999999999999999999999999999999999999";

        // Session A (current default): 2x2x1 FDM grid with fp_a_hex, owns `ds_shared` (fp_a) and `ds_only_a`.
        // Session B (explicit non-current): 4x3x2 FDM grid with fp_b_hex, owns `ds_shared` (fp_b) and `ds_stale_fdm` (fp_stale).
        write_minimal_cube(
            dir_a.path(),
            "ds_shared",
            NominalMeshIdentity {
                topology_fingerprint: format!("sha256:{fp_a_hex}"),
                node_count: 4,
                cell_count: 4,
                discretization: "fdm".to_string(),
                grid_shape: Some([2, 2, 1]),
            },
        );
        write_minimal_cube(
            dir_a.path(),
            "ds_only_a",
            NominalMeshIdentity {
                topology_fingerprint: format!("sha256:{fp_a_hex}"),
                node_count: 4,
                cell_count: 4,
                discretization: "fdm".to_string(),
                grid_shape: Some([2, 2, 1]),
            },
        );
        write_minimal_cube(
            dir_b.path(),
            "ds_shared",
            NominalMeshIdentity {
                topology_fingerprint: format!("sha256:{fp_b_hex}"),
                node_count: 24,
                cell_count: 24,
                discretization: "fdm".to_string(),
                grid_shape: Some([4, 3, 2]),
            },
        );
        write_minimal_cube(
            dir_b.path(),
            "ds_stale_fdm",
            NominalMeshIdentity {
                topology_fingerprint: format!("sha256:{fp_stale_hex}"),
                node_count: 24,
                cell_count: 24,
                discretization: "fdm".to_string(),
                grid_shape: Some([4, 3, 2]),
            },
        );

        let template = crate::router_v2::tests::test_app_state_with_live_session().await;
        let base_snapshot = template.current_live_state.read().await.clone().unwrap();
        let state = crate::router_v2::tests::test_app_state();

        let mut snap_a = base_snapshot.clone();
        snap_a.session.session_id = "sess-a".to_string();
        snap_a.session.session_dir = dir_a.path().to_string_lossy().to_string();
        snap_a.session.artifact_dir = dir_a.path().to_string_lossy().to_string();
        snap_a.metadata = Some(fdm_metadata([2, 2, 1], fp_a_hex).into());
        let ctx_a = state.new_live_session_context(16, 1_700_000_000_000);
        *ctx_a.current_live_state.write().await = Some(snap_a);
        state.register_or_rekey_live_session(None, "sess-a".to_string(), ctx_a, true);

        let mut snap_b = base_snapshot;
        snap_b.session.session_id = "sess-b".to_string();
        snap_b.session.session_dir = dir_b.path().to_string_lossy().to_string();
        snap_b.session.artifact_dir = dir_b.path().to_string_lossy().to_string();
        snap_b.metadata = Some(fdm_metadata([4, 3, 2], fp_b_hex).into());
        let ctx_b = state.new_live_session_context(16, 1_700_000_000_000);
        *ctx_b.current_live_state.write().await = Some(snap_b);
        state.register_or_rekey_live_session(None, "sess-b".to_string(), ctx_b, false);

        let app = crate::router_v2::build_v2_app(state);

        // 1. Explicit /v2/sessions/sess-b/... resolves sess-b's cube (4x3x2, fp_b) — NOT current sess-a!
        let resp_b_manifest = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/v2/sessions/sess-b/analysis/parametric-cubes/ds_shared")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp_b_manifest.status(), StatusCode::OK);
        let manifest_b: ParametricCubeManifestResponse = serde_json::from_slice(
            &to_bytes(resp_b_manifest.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            manifest_b.topology_fingerprint.as_deref(),
            Some(format!("sha256:{fp_b_hex}").as_str())
        );
        assert_eq!(
            manifest_b.nominal_mesh.as_ref().and_then(|m| m.grid_shape),
            Some([4, 3, 2])
        );

        // 2. Explicit /v2/sessions/sess-b/... CANNOT read sess-a's cube `ds_only_a` (strict session isolation).
        let resp_cross = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/v2/sessions/sess-b/analysis/parametric-cubes/ds_only_a")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp_cross.status(), StatusCode::NOT_FOUND);

        // 3. Explicit /v2/sessions/sess-b/... mode-field emits exact 3D FDM grid [4, 3, 2] in FMVP v2 header.
        let resp_b_field = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/v2/sessions/sess-b/analysis/parametric-cubes/ds_shared/mode-field?case_index=0&k_index=0&mode_index=0")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp_b_field.status(), StatusCode::OK);
        let fmvp = to_bytes(resp_b_field.into_body(), usize::MAX).await.unwrap();
        assert_eq!(&fmvp[0..4], b"FMVP");
        let gx = u32::from_le_bytes(fmvp[16..20].try_into().unwrap());
        let gy = u32::from_le_bytes(fmvp[20..24].try_into().unwrap());
        let gz = u32::from_le_bytes(fmvp[24..28].try_into().unwrap());
        assert_eq!([gx, gy, gz], [4, 3, 2]);

        // 4. FDM AppState active topology fingerprint mismatch -> 409 stale_eigen_mode_mesh!
        let resp_b_stale = app
            .oneshot(
                Request::builder()
                    .uri("/v2/sessions/sess-b/analysis/parametric-cubes/ds_stale_fdm/mode-field?case_index=0&k_index=0&mode_index=0")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp_b_stale.status(), StatusCode::CONFLICT);
        let stale: StaleEigenModeMeshError = serde_json::from_slice(
            &to_bytes(resp_b_stale.into_body(), usize::MAX).await.unwrap(),
        )
        .unwrap();
        assert_eq!(stale.error_code, "stale_eigen_mode_mesh");
        assert_eq!(stale.expected_topology_fingerprint, format!("sha256:{fp_stale_hex}"));
        assert_eq!(
            stale.active_viewport_topology_fingerprint,
            format!("sha256:{fp_b_hex}")
        );
    }

    #[tokio::test]
    async fn app_state_fem_active_node_count_mismatch_returns_409_stale_mesh() {
        let tmp = TempDirGuard::new("pcube-fem-nodes");
        let fem_mesh: crate::shared_mesh::SharedFemMesh = fem_mesh_with_nodes(6).into();
        let mesh_fp = fem_mesh.topology_fingerprint().to_owned();

        // Cube has matching fingerprint but 4 nodes while active FEM mesh has 6 nodes -> 409 stale_eigen_mode_mesh!
        write_minimal_cube(
            tmp.path(),
            "ds_fem_mismatch",
            NominalMeshIdentity {
                topology_fingerprint: mesh_fp.clone(),
                node_count: 4,
                cell_count: 1,
                discretization: "fem".to_string(),
                grid_shape: None,
            },
        );

        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        {
            let mut guard = state.current_live_state.write().await;
            let snap = guard.as_mut().unwrap();
            snap.session.session_dir = tmp.path().to_string_lossy().to_string();
            snap.session.artifact_dir = tmp.path().to_string_lossy().to_string();
            snap.session.resolved_backend = Some("cpu-fem".to_string());
            snap.metadata = None;
            snap.fem_mesh = Some(fem_mesh);
        }

        let app = crate::router_v2::build_v2_app(state);
        let resp = app
            .oneshot(
                Request::builder()
                    .uri("/v2/sessions/current/analysis/parametric-cubes/ds_fem_mismatch/mode-field?case_index=0&k_index=0&mode_index=0")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let stale: StaleEigenModeMeshError =
            serde_json::from_slice(&to_bytes(resp.into_body(), usize::MAX).await.unwrap()).unwrap();
        assert_eq!(stale.error_code, "stale_eigen_mode_mesh");
        assert_eq!(stale.expected_topology_fingerprint, mesh_fp);
    }

    #[tokio::test]
    async fn saved_run_parametric_cube_routes_serve_manifest_tensor_and_mode_field_without_live_session() {
        let tmp = TempDirGuard::new("pcube-saved-run");
        let run_dir = tmp.path().join("projects/proj-pcube/runs/run-saved-01");
        std::fs::create_dir_all(&run_dir).expect("create run dir");
        let nominal_fp = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        write_minimal_cube(
            &run_dir,
            "ds_saved_fdm",
            NominalMeshIdentity {
                topology_fingerprint: nominal_fp.to_string(),
                node_count: 24,
                cell_count: 24,
                discretization: "fdm".to_string(),
                grid_shape: Some([4, 3, 2]),
            },
        );

        let base = crate::router_v2::tests::test_app_state_with_live_session().await;
        let mut cloned = (*base).clone();
        cloned.current_workspace_root = tmp.path().to_path_buf();
        let state = Arc::new(cloned);
        // Clear live session to prove complete sessionless Analyze Studio operation.
        *state.current_live_state.write().await = None;

        let app = crate::router_v2::build_v2_app(state);

        // 1. Manifest via project_id without any active live session
        let manifest_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/v2/analysis/runs/run-saved-01/parametric-cubes/ds_saved_fdm?project_id=proj-pcube")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(manifest_resp.status(), StatusCode::OK);
        let manifest_etag = manifest_resp
            .headers()
            .get(ETAG)
            .expect("ETag header")
            .to_str()
            .unwrap()
            .to_string();
        let manifest: ParametricCubeManifestResponse = serde_json::from_slice(
            &to_bytes(manifest_resp.into_body(), usize::MAX).await.unwrap(),
        )
        .unwrap();
        assert_eq!(manifest.dataset_id, "ds_saved_fdm");
        assert_eq!(
            manifest.tensor_url,
            "/v2/analysis/runs/run-saved-01/parametric-cubes/ds_saved_fdm/tensor.bin"
        );
        assert_eq!(
            manifest.mode_field_url,
            "/v2/analysis/runs/run-saved-01/parametric-cubes/ds_saved_fdm/mode-field"
        );

        // 2. Conditional 304 Not Modified on manifest
        let not_modified = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/v2/analysis/runs/run-saved-01/parametric-cubes/ds_saved_fdm?project_id=proj-pcube")
                    .header("if-none-match", &manifest_etag)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(not_modified.status(), StatusCode::NOT_MODIFIED);

        // 3. FMPC01 tensor.bin
        let tensor_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/v2/analysis/runs/run-saved-01/parametric-cubes/ds_saved_fdm/tensor.bin?project_id=proj-pcube")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(tensor_resp.status(), StatusCode::OK);
        let tensor_bytes = to_bytes(tensor_resp.into_body(), usize::MAX).await.unwrap();
        assert_eq!(&tensor_bytes[0..6], FMPC01_MAGIC);

        // 4. FMVP mode-field slice (with matching grid_shape [4,3,2])
        let field_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/v2/analysis/runs/run-saved-01/parametric-cubes/ds_saved_fdm/mode-field?project_id=proj-pcube&case_index=0&k_index=0&mode_index=0")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(field_resp.status(), StatusCode::OK);
        let fmvp = to_bytes(field_resp.into_body(), usize::MAX).await.unwrap();
        assert_eq!(&fmvp[0..4], b"FMVP");
        let gx = u32::from_le_bytes(fmvp[16..20].try_into().unwrap());
        let gy = u32::from_le_bytes(fmvp[20..24].try_into().unwrap());
        let gz = u32::from_le_bytes(fmvp[24..28].try_into().unwrap());
        assert_eq!([gx, gy, gz], [4, 3, 2]);

        // 5. Client expected_topology_fingerprint mismatch -> 409 stale_eigen_mode_mesh
        let stale_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/v2/analysis/runs/run-saved-01/parametric-cubes/ds_saved_fdm/mode-field?project_id=proj-pcube&case_index=0&k_index=0&mode_index=0&expected_topology_fingerprint=sha256:ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(stale_resp.status(), StatusCode::CONFLICT);
        let stale: StaleEigenModeMeshError = serde_json::from_slice(
            &to_bytes(stale_resp.into_body(), usize::MAX).await.unwrap(),
        )
        .unwrap();
        assert_eq!(stale.error_code, "stale_eigen_mode_mesh");

        // 6. Unknown saved run -> 404
        let missing_resp = app
            .oneshot(
                Request::builder()
                    .uri("/v2/analysis/runs/run-does-not-exist/parametric-cubes/ds_saved_fdm?project_id=proj-pcube")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(missing_resp.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn saved_run_mode_field_omitted_by_retention_preserves_manifest_and_tensor_reads() {
        let tmp = TempDirGuard::new("pcube-retention-omitted");
        let run_dir = tmp.path().join("projects/proj-ret/runs/run-ret-01");
        std::fs::create_dir_all(&run_dir).expect("create run dir");
        let nominal_fp = "sha256:abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789";

        let zarr_root = run_dir.join("ds_ret_none.zarr");
        let spec = ParametricCubeInitSpec {
            dataset_id: "ds_ret_none".to_string(),
            sweep_node_id: "sweep_retention_none".to_string(),
            axes: vec![ParametricAxisInitSpec {
                name: "B_ext_x".to_string(),
                si_unit: "A/m".to_string(),
                display_unit: "T".to_string(),
                components_per_entry: 1,
                values_si: vec![1000.0],
                shape: vec![1],
            }],
            case_count: 1,
            k_vectors_rad_per_m: vec![[0.0, 0.0, 0.0]],
            k_path_s_rad_per_m: vec![0.0],
            mode_count: 2,
            field_retention: ModalFieldRetentionPolicy {
                policy: ModalFieldRetentionKind::SpectrumOnly,
                top_k: None,
                stride: None,
                store_equilibrium_m: false,
            },
            invalidation_scope: "equilibrium_fixed_mesh".to_string(),
            state_policy: "independent".to_string(),
            nominal_mesh: Some(NominalMeshIdentity {
                topology_fingerprint: nominal_fp.to_string(),
                node_count: 8,
                cell_count: 8,
                discretization: "fdm".to_string(),
                grid_shape: Some([2, 2, 2]),
            }),
            study_pipeline_snapshot: None,
        };
        let mut writer = ParametricCubeWriter::initialize_study_zarr(&zarr_root, &spec)
            .expect("create retention-none cube");
        writer
            .commit_case_result(
                0,
                CompletedCasePayload {
                    case_id: "case_0000".to_string(),
                    requested_execution: json!({"backend": "auto", "device": "cpu"}),
                    resolved_execution: json!({"backend": "fdm_cpu", "device": "cpu", "fallback_used": false}),
                    equilibrium_scalars: EquilibriumScalarsPayload {
                        m_avg: [1.0, 0.0, 0.0],
                        e_total_j: -1.0e-18,
                        e_zeeman_j: -1.0e-18,
                        e_demag_j: 0.0,
                        e_exchange_j: 0.0,
                        e_anisotropy_j: 0.0,
                        e_dmi_j: 0.0,
                        max_torque_a_per_m: 1.0e-6,
                    },
                    equilibrium_m_nodes: None,
                    modal_scalars: vec![vec![
                        ModalPointScalarsPayload {
                            freq_hz: 10.0e9,
                            linewidth_hz: 0.1e9,
                            eta_fmr: 1.0,
                            bls_intensity: 1.0,
                            ipr: 0.2,
                            v_group_m_per_s: 0.0,
                            ellipticity: 1.1,
                        },
                        ModalPointScalarsPayload {
                            freq_hz: 15.0e9,
                            linewidth_hz: 0.2e9,
                            eta_fmr: 0.5,
                            bls_intensity: 0.5,
                            ipr: 0.3,
                            v_group_m_per_s: 0.0,
                            ellipticity: 1.2,
                        },
                    ]],
                    mode_fields_3d: Vec::new(),
                    shard_receipt_sha256: None,
                },
            )
            .expect("commit case");

        let base = crate::router_v2::tests::test_app_state_with_live_session().await;
        let mut cloned = (*base).clone();
        cloned.current_workspace_root = tmp.path().to_path_buf();
        let state = Arc::new(cloned);
        *state.current_live_state.write().await = None;
        let app = crate::router_v2::build_v2_app(state);

        // Manifest & spectrum tensor remain 200 OK without a live session
        let manifest_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/v2/analysis/runs/run-ret-01/parametric-cubes/ds_ret_none?project_id=proj-ret")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(manifest_resp.status(), StatusCode::OK);

        let tensor_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/v2/analysis/runs/run-ret-01/parametric-cubes/ds_ret_none/tensor.bin?project_id=proj-ret")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(tensor_resp.status(), StatusCode::OK);

        // Only the omitted 3D mode-field read returns 409 mode_field_omitted_by_retention
        let field_resp = app
            .oneshot(
                Request::builder()
                    .uri("/v2/analysis/runs/run-ret-01/parametric-cubes/ds_ret_none/mode-field?project_id=proj-ret&case_index=0&k_index=0&mode_index=0")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(field_resp.status(), StatusCode::CONFLICT);
        let omitted: ModeFieldOmittedByRetentionError = serde_json::from_slice(
            &to_bytes(field_resp.into_body(), usize::MAX).await.unwrap(),
        )
        .unwrap();
        assert_eq!(omitted.error_code, "mode_field_omitted_by_retention");
    }
}


