//! Atomic, incremental `<stem>.zarr/parametric_cube` writer and snapshot reader
//! (ADR 0093 §4–§5, Parametric Study Loops Specification v1 §3 & §3.1).
//!
//! # Key Guarantees
//! - **Declared axis ordering (`ordering = "declared"`):** Axis coordinate arrays
//!   are persisted verbatim in their declared scan order and are NEVER sorted
//!   ascending (preserving descending/minor hysteresis loops).
//! - **Atomic crash-safe commits:** Every chunk file and JSON metadata document
//!   is written to `<zarr_root>/.staging/stage-<uuid>.tmp`, synced with
//!   `sync_all()`, atomically renamed into place, followed by best-effort
//!   parent-directory `sync_all()`. Empty `.staging/` directories are removed
//!   after each commit. `fullmag-study-manifest.v1.json` is published last as
//!   the commit barrier.
//! - **Per-case Zarr v3 chunk isolation:** Case-indexed scalar, spectral, and
//!   retention-mask arrays are chunked with `chunk_shape[0] = 1`, and 3D field
//!   chunks live at `fields/eigenmodes_dm/{case}.{k}.{mode}` and
//!   `fields/equilibrium_m/{case}.0.0`. Out-of-order shard arrival and selective
//!   single-case retry never rewrite or touch unrelated committed cases.
//! - **Strict `ModalFieldRetentionPolicy` enforcement:**
//!   - `All`: retain all supplied 3D eigenmode chunks.
//!   - `TopModes { top_k }`: retain 3D eigenmode chunks only for `mode_index < top_k`.
//!   - `Stride { stride }`: retain 3D eigenmode chunks on every `stride`-th outer
//!     parameter case (`outer_idx % stride == 0`) **and always on outer endpoints**
//!     (`0` and `outer_len - 1`, per ADR 0093 §4 and Note 0835). For 1D sweeps
//!     and `zip` combinators `outer_idx == case_index` and `outer_len == case_count`.
//!   - `SpectrumOnly`: omit all `fields/eigenmodes_dm/*` chunks.
//!   - `store_equilibrium_m`: independently gates `fields/equilibrium_m/{case}.0.0`.
//!   Full scalar and spectral arrays (`freq_hz`, `linewidth_hz`, `eta_fmr`,
//!   `bls_intensity`, `ipr`, `v_group_m_per_s`, `ellipticity`) are ALWAYS written
//!   for all modes regardless of 3D field retention.
//! - **Fail-closed GPU provenance:** When `requested_execution.device == "gpu"`,
//!   any non-GPU `resolved_execution.device`, `fallback_used == true`, or blank
//!   `gpu_uuid` is rejected fail-closed with [`CubeWriteError::ExecutionLaneViolation`]
//!   before any disk mutation occurs. Authored `"auto"` tokens in
//!   `requested_execution` are preserved verbatim.

use fullmag_ir::{
    ModalFieldRetentionKind, ModalFieldRetentionPolicy, PlaquetteHolonomyWarningIR,
    SwitchingBoundaryMarkerIR,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// Canonical schema identifier for `parametric_cube/zarr.json`.
pub const PARAMETRIC_CUBE_SCHEMA_V1: &str = "fullmag.parametric_cube.v1";

/// Canonical schema identifier for `<stem>.zarr/fullmag-study-manifest.v1.json`.
pub const FULLMAG_STUDY_MANIFEST_SCHEMA_V1: &str = "fullmag.study_manifest.v1";

const ZARR_FORMAT_V3: u32 = 3;
const ROOT_ZARR_META: &str = "zarr.json";
const STUDY_MANIFEST_FILE: &str = "fullmag-study-manifest.v1.json";
const NOMINAL_MESH_IDENTITY_REL: &str = "shared/nominal_mesh/mesh_identity.v1.json";
const PARAMETRIC_CUBE_DIR: &str = "parametric_cube";
const SWITCHING_BOUNDARIES_REL: &str = "parametric_cube/tracking/switching_boundaries.v1.json";
const PLAQUETTE_HOLONOMY_REL: &str = "parametric_cube/tracking/plaquette_holonomy.v1.json";
const STAGING_DIR: &str = ".staging";

const EQUILIBRIUM_SCALAR_ARRAYS: &[(&str, &str)] = &[
    ("e_total_j", "J"),
    ("e_zeeman_j", "J"),
    ("e_demag_j", "J"),
    ("e_exchange_j", "J"),
    ("e_anisotropy_j", "J"),
    ("e_dmi_j", "J"),
    ("max_torque_a_per_m", "A/m"),
];

const SPECTRUM_ARRAYS: &[(&str, &str)] = &[
    ("freq_hz", "Hz"),
    ("linewidth_hz", "Hz"),
    ("eta_fmr", "1"),
    ("bls_intensity", "1"),
    ("ipr", "1"),
    ("v_group_m_per_s", "m/s"),
    ("ellipticity", "1"),
];

/// Overall dataset completeness state recorded in `fullmag-study-manifest.v1.json`
/// and `parametric_cube/zarr.json`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CubeCompleteness {
    InProgress,
    Partial,
    Complete,
    Failed,
}

/// Per-case persistence lifecycle status.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CaseSlotStatus {
    Pending,
    Completed,
    Failed,
}

/// Initialization specification for one parametric sweep axis.
///
/// `values_si` is preserved verbatim in declared order (`ordering = "declared"`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ParametricAxisInitSpec {
    pub name: String,
    pub si_unit: String,
    pub display_unit: String,
    pub components_per_entry: usize,
    pub values_si: Vec<f64>,
    pub shape: Vec<usize>,
}

/// Immutable nominal mesh identity stored in `shared/nominal_mesh/mesh_identity.v1.json`
/// for `spectral_only` and `equilibrium_fixed_mesh` sweeps.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NominalMeshIdentity {
    pub topology_fingerprint: String,
    pub node_count: usize,
    pub cell_count: usize,
    pub discretization: String,
}

/// Initialization specification for creating a new `<stem>.zarr` parametric cube.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ParametricCubeInitSpec {
    pub dataset_id: String,
    pub sweep_node_id: String,
    pub axes: Vec<ParametricAxisInitSpec>,
    pub case_count: usize,
    pub k_vectors_rad_per_m: Vec<[f64; 3]>,
    pub k_path_s_rad_per_m: Vec<f64>,
    pub mode_count: usize,
    pub field_retention: ModalFieldRetentionPolicy,
    pub invalidation_scope: String,
    pub state_policy: String,
    pub nominal_mesh: Option<NominalMeshIdentity>,
    pub study_pipeline_snapshot: Option<Value>,
}

/// Per-case equilibrium scalar observables in SI units.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EquilibriumScalarsPayload {
    pub m_avg: [f64; 3],
    pub e_total_j: f64,
    pub e_zeeman_j: f64,
    pub e_demag_j: f64,
    pub e_exchange_j: f64,
    pub e_anisotropy_j: f64,
    pub e_dmi_j: f64,
    pub max_torque_a_per_m: f64,
}

/// Per-`(k_index, mode_index)` modal scalar observables in SI units.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModalPointScalarsPayload {
    pub freq_hz: f64,
    pub linewidth_hz: f64,
    pub eta_fmr: f64,
    pub bls_intensity: f64,
    pub ipr: f64,
    pub v_group_m_per_s: f64,
    pub ellipticity: f64,
}

/// Complex 3D linearized eigenmode field payload (`complex64` interleaved `[re, im]`
/// per Cartesian component `x, y, z` for every active mesh node).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModeField3DPayload {
    pub k_index: usize,
    pub mode_index: usize,
    /// Interleaved `[re, im]` `f32` values of length `node_count * 3 * 2`.
    pub dm_re_im_interleaved_f32: Vec<f32>,
}

/// Completed shard payload committed atomically for a single `case_index`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CompletedCasePayload {
    pub case_id: String,
    pub requested_execution: Value,
    pub resolved_execution: Value,
    pub equilibrium_scalars: EquilibriumScalarsPayload,
    pub equilibrium_m_nodes: Option<Vec<[f64; 3]>>,
    /// Spectral observables indexed as `[k_index][mode_index]` (`k_count` × `<= mode_count`).
    pub modal_scalars: Vec<Vec<ModalPointScalarsPayload>>,
    pub mode_fields_3d: Vec<ModeField3DPayload>,
    pub shard_receipt_sha256: Option<String>,
}

/// Structured failure record persisted for failed shards to drive diagnostics
/// and selective `retry_failed_cases`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CaseFailureRecord {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
}

impl CaseFailureRecord {
    pub fn new(
        code: impl Into<String>,
        message: impl Into<String>,
        details: Option<String>,
    ) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            details,
        }
    }

    pub fn oom(message: impl Into<String>) -> Self {
        Self::new("OOM", message, None)
    }

    pub fn timeout(message: impl Into<String>) -> Self {
        Self::new("TIMEOUT", message, None)
    }

    pub fn lane_violation(message: impl Into<String>) -> Self {
        Self::new("EXECUTION_LANE_VIOLATION", message, None)
    }
}

/// Summary returned after every atomic cube mutation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CommittedCubeRevision {
    pub revision: u64,
    pub status: CubeCompleteness,
    pub completed_cases: usize,
    pub failed_cases: usize,
    pub pending_cases: usize,
    pub retained_mode_field_chunks: usize,
}

/// Persisted axis metadata entry in `fullmag-study-manifest.v1.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ParametricAxisManifestEntry {
    pub index: usize,
    pub name: String,
    pub array_name: String,
    pub si_unit: String,
    pub display_unit: String,
    pub components_per_entry: usize,
    pub shape: Vec<usize>,
    pub ordering: String,
}

/// Persisted per-case slot metadata and requested/resolved execution provenance.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ParametricCaseSlotManifest {
    pub case_index: usize,
    pub status: CaseSlotStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub case_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_execution: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_execution: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shard_receipt_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<CaseFailureRecord>,
    pub equilibrium_m_retained: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equilibrium_m_node_count: Option<usize>,
    pub retained_mode_chunks: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_field_node_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub committed_at_revision: Option<u64>,
}

/// Thin JSON control-plane manifest persisted at `<stem>.zarr/fullmag-study-manifest.v1.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ParametricCubeManifest {
    pub schema: String,
    pub cube_schema: String,
    pub dataset_id: String,
    pub sweep_node_id: String,
    pub revision: u64,
    pub status: CubeCompleteness,
    pub case_count: usize,
    pub k_count: usize,
    pub mode_count: usize,
    pub completed_cases: usize,
    pub failed_cases: usize,
    pub pending_cases: usize,
    pub failed_case_indices: Vec<usize>,
    pub retained_mode_field_chunks: usize,
    pub axes: Vec<ParametricAxisManifestEntry>,
    pub field_retention: ModalFieldRetentionPolicy,
    pub invalidation_scope: String,
    pub state_policy: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nominal_mesh: Option<NominalMeshIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub study_pipeline_snapshot: Option<Value>,
    pub has_tracking: bool,
    pub switching_boundary_count: usize,
    pub plaquette_holonomy_warning_count: usize,
    pub cases: Vec<ParametricCaseSlotManifest>,
}

impl ParametricCubeManifest {
    /// Outer sweep axis length (`axes[0].shape[0]`), dividing `case_count` under
    /// `product` and equaling `case_count` for 1D or `zip` sweeps.
    pub fn axis0_len(&self) -> usize {
        self.axes
            .first()
            .and_then(|axis| axis.shape.first().copied())
            .unwrap_or(self.case_count)
    }

    /// Number of adjacent outer-axis steps `(case_count / axis0_len) * (axis0_len - 1)`
    /// (zero when `axis0_len <= 1`).
    pub fn edge_axis0_steps(&self) -> usize {
        let axis0_len = self.axis0_len();
        if axis0_len <= 1 {
            0
        } else {
            (self.case_count / axis0_len) * (axis0_len - 1)
        }
    }

    /// Expected flat length of `[case_count, k_count, mode_count]` arrays.
    pub fn modal_element_count(&self) -> usize {
        self.case_count * self.k_count * self.mode_count
    }

    /// Expected flat length of `overlap_prev_axis0`.
    pub fn overlap_axis0_element_count(&self) -> usize {
        self.edge_axis0_steps() * self.k_count * self.mode_count
    }

    /// Expected flat length of `overlap_prev_k`.
    pub fn overlap_k_element_count(&self) -> usize {
        if self.k_count <= 1 {
            0
        } else {
            self.case_count * (self.k_count - 1) * self.mode_count
        }
    }

    fn recompute_aggregates(&mut self) {
        let mut completed = 0usize;
        let mut failed = 0usize;
        let mut pending = 0usize;
        let mut failed_indices = Vec::new();
        let mut retained_chunks = 0usize;

        for slot in &self.cases {
            match slot.status {
                CaseSlotStatus::Completed => completed += 1,
                CaseSlotStatus::Failed => {
                    failed += 1;
                    failed_indices.push(slot.case_index);
                }
                CaseSlotStatus::Pending => pending += 1,
            }
            retained_chunks += slot.retained_mode_chunks;
        }

        self.completed_cases = completed;
        self.failed_cases = failed;
        self.pending_cases = pending;
        self.failed_case_indices = failed_indices;
        self.retained_mode_field_chunks = retained_chunks;
        self.status = compute_completeness(self.case_count, completed, failed);
    }

    fn to_revision_summary(&self) -> CommittedCubeRevision {
        CommittedCubeRevision {
            revision: self.revision,
            status: self.status,
            completed_cases: self.completed_cases,
            failed_cases: self.failed_cases,
            pending_cases: self.pending_cases,
            retained_mode_field_chunks: self.retained_mode_field_chunks,
        }
    }
}

/// Decoded axis metadata paired with its full `f64` coordinate array in declared order.
#[derive(Debug, Clone, PartialEq)]
pub struct ParametricAxisData {
    pub spec: ParametricAxisManifestEntry,
    pub values_si: Vec<f64>,
}

/// Complete in-memory columnar snapshot of `<stem>.zarr/parametric_cube`, ready
/// for JSON manifest projection and `FMPC01` binary tensor encoding (Task 9).
#[derive(Debug, Clone, PartialEq)]
pub struct ParametricCubeSnapshot {
    pub manifest: ParametricCubeManifest,
    pub axes: Vec<ParametricAxisData>,
    pub k_vectors_rad_per_m: Vec<[f64; 3]>,
    pub k_path_s_rad_per_m: Vec<f64>,
    /// Flat row-major `[case_count, 3]` mean equilibrium magnetization.
    pub m_avg: Vec<f64>,
    pub e_total_j: Vec<f64>,
    pub e_zeeman_j: Vec<f64>,
    pub e_demag_j: Vec<f64>,
    pub e_exchange_j: Vec<f64>,
    pub e_anisotropy_j: Vec<f64>,
    pub e_dmi_j: Vec<f64>,
    pub max_torque_a_per_m: Vec<f64>,
    /// Flat row-major `[case_count, k_count, mode_count]` arrays.
    pub freq_hz: Vec<f64>,
    pub linewidth_hz: Vec<f64>,
    pub eta_fmr: Vec<f64>,
    pub bls_intensity: Vec<f64>,
    pub ipr: Vec<f64>,
    pub v_group_m_per_s: Vec<f64>,
    pub ellipticity: Vec<f64>,
    pub branch_id: Vec<i32>,
    pub overlap_prev_axis0: Vec<f64>,
    pub overlap_prev_k: Vec<f64>,
    pub field_retained_mask: Vec<u8>,
    pub switching_boundaries: Vec<SwitchingBoundaryMarkerIR>,
    pub plaquette_holonomy: Vec<PlaquetteHolonomyWarningIR>,
}

impl ParametricCubeSnapshot {
    /// Compute the row-major flat index `(case_index * k_count + k_index) * mode_count + mode_index`.
    pub fn flat_modal_index(
        &self,
        case_index: usize,
        k_index: usize,
        mode_index: usize,
    ) -> Option<usize> {
        if case_index >= self.manifest.case_count
            || k_index >= self.manifest.k_count
            || mode_index >= self.manifest.mode_count
        {
            return None;
        }
        Some((case_index * self.manifest.k_count + k_index) * self.manifest.mode_count + mode_index)
    }
}

/// Fail-closed error variants for `<stem>.zarr/parametric_cube` initialization,
/// atomic incremental commits, and snapshot reading.
#[derive(Debug)]
pub enum CubeWriteError {
    InvalidSpecification(String),
    InvalidPayload(String),
    IndexOutOfBounds {
        dimension: &'static str,
        index: usize,
        len: usize,
    },
    ExecutionLaneViolation {
        case_index: usize,
        requested_device: String,
        resolved_device: String,
        reason: String,
    },
    CorruptStore(String),
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    Json {
        path: PathBuf,
        source: serde_json::Error,
    },
}

impl fmt::Display for CubeWriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSpecification(msg) => write!(f, "invalid parametric cube spec: {msg}"),
            Self::InvalidPayload(msg) => write!(f, "invalid parametric case payload: {msg}"),
            Self::IndexOutOfBounds {
                dimension,
                index,
                len,
            } => write!(
                f,
                "parametric cube index out of bounds for {dimension}: {index} >= {len}"
            ),
            Self::ExecutionLaneViolation {
                case_index,
                requested_device,
                resolved_device,
                reason,
            } => write!(
                f,
                "execution lane provenance violation for case {case_index} (requested={requested_device}, resolved={resolved_device}): {reason}"
            ),
            Self::CorruptStore(msg) => write!(f, "corrupt parametric cube store: {msg}"),
            Self::Io { path, source } => write!(f, "I/O error at {}: {source}", path.display()),
            Self::Json { path, source } => {
                write!(f, "JSON error at {}: {source}", path.display())
            }
        }
    }
}

impl Error for CubeWriteError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Json { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Evaluate whether a 3D eigenmode chunk `(case_index, *, mode_index)` should be
/// persisted under `policy`.
///
/// For `ModalFieldRetentionKind::Stride`, retains every `stride`-th outer
/// parameter case **and always retains both outer endpoints (`0` and
/// `outer_len - 1`)** per ADR 0093 §4 and Note 0835.
pub fn should_retain_mode_field(
    policy: &ModalFieldRetentionPolicy,
    case_index: usize,
    case_count: usize,
    axis0_len: usize,
    mode_index: usize,
) -> bool {
    match policy.policy {
        ModalFieldRetentionKind::All => true,
        ModalFieldRetentionKind::TopModes => mode_index < policy.top_k.unwrap_or(0) as usize,
        ModalFieldRetentionKind::Stride => {
            let stride = policy.stride.unwrap_or(1).max(1) as usize;
            let inner_len = if axis0_len > 0 && case_count % axis0_len == 0 {
                (case_count / axis0_len).max(1)
            } else {
                1
            };
            let outer_len = case_count / inner_len;
            let outer_idx = case_index / inner_len;
            outer_idx % stride == 0 || (outer_len > 0 && outer_idx + 1 == outer_len)
        }
        ModalFieldRetentionKind::SpectrumOnly => false,
    }
}

/// Atomic incremental writer and reader for a host-local `<stem>.zarr`
/// parametric study store.
#[derive(Debug, Clone)]
pub struct ParametricCubeWriter {
    zarr_root: PathBuf,
    manifest: ParametricCubeManifest,
}

impl ParametricCubeWriter {
    /// Create and initialize a fresh `<stem>.zarr` store matching spec §3.
    ///
    /// Fails closed if `zarr_root` already contains a study manifest (call
    /// [`Self::open_existing`] to resume or retry an existing store).
    pub fn initialize_study_zarr(
        zarr_root: &Path,
        spec: &ParametricCubeInitSpec,
    ) -> Result<Self, CubeWriteError> {
        validate_init_spec(spec)?;

        if zarr_root.exists() {
            if !zarr_root.is_dir() {
                return Err(CubeWriteError::InvalidSpecification(format!(
                    "zarr root {} exists and is not a directory",
                    zarr_root.display()
                )));
            }
            if zarr_root.join(STUDY_MANIFEST_FILE).exists() {
                return Err(CubeWriteError::InvalidSpecification(format!(
                    "zarr store {} already initialized; use open_existing() to resume",
                    zarr_root.display()
                )));
            }
        }

        fs::create_dir_all(zarr_root).map_err(|source| CubeWriteError::Io {
            path: zarr_root.to_path_buf(),
            source,
        })?;

        let k_count = spec.k_vectors_rad_per_m.len();
        let axes_manifest: Vec<ParametricAxisManifestEntry> = spec
            .axes
            .iter()
            .enumerate()
            .map(|(index, axis)| ParametricAxisManifestEntry {
                index,
                name: axis.name.clone(),
                array_name: format!("axis_{index:02}_{}", axis.name),
                si_unit: axis.si_unit.clone(),
                display_unit: axis.display_unit.clone(),
                components_per_entry: axis.components_per_entry,
                shape: axis.shape.clone(),
                ordering: "declared".to_string(),
            })
            .collect();

        let cases: Vec<ParametricCaseSlotManifest> = (0..spec.case_count)
            .map(|case_index| ParametricCaseSlotManifest {
                case_index,
                status: CaseSlotStatus::Pending,
                case_id: None,
                requested_execution: None,
                resolved_execution: None,
                shard_receipt_sha256: None,
                failure: None,
                equilibrium_m_retained: false,
                equilibrium_m_node_count: None,
                retained_mode_chunks: 0,
                mode_field_node_count: None,
                committed_at_revision: None,
            })
            .collect();

        let manifest = ParametricCubeManifest {
            schema: FULLMAG_STUDY_MANIFEST_SCHEMA_V1.to_string(),
            cube_schema: PARAMETRIC_CUBE_SCHEMA_V1.to_string(),
            dataset_id: spec.dataset_id.clone(),
            sweep_node_id: spec.sweep_node_id.clone(),
            revision: 0,
            status: CubeCompleteness::InProgress,
            case_count: spec.case_count,
            k_count,
            mode_count: spec.mode_count,
            completed_cases: 0,
            failed_cases: 0,
            pending_cases: spec.case_count,
            failed_case_indices: Vec::new(),
            retained_mode_field_chunks: 0,
            axes: axes_manifest,
            field_retention: spec.field_retention.clone(),
            invalidation_scope: spec.invalidation_scope.clone(),
            state_policy: spec.state_policy.clone(),
            nominal_mesh: spec.nominal_mesh.clone(),
            study_pipeline_snapshot: spec.study_pipeline_snapshot.clone(),
            has_tracking: false,
            switching_boundary_count: 0,
            plaquette_holonomy_warning_count: 0,
            cases,
        };

        // 1. Root Zarr v3 group metadata
        write_json_atomic(
            zarr_root,
            &zarr_root.join(ROOT_ZARR_META),
            &zarr_v3_group_metadata(json!({
                "schema": FULLMAG_STUDY_MANIFEST_SCHEMA_V1,
                "dataset_id": &manifest.dataset_id,
                "sweep_node_id": &manifest.sweep_node_id,
            })),
        )?;

        // 2. Shared nominal mesh identity (when fixed-mesh / spectral-only)
        if let Some(ref mesh) = spec.nominal_mesh {
            write_json_atomic(zarr_root, &zarr_root.join(NOMINAL_MESH_IDENTITY_REL), mesh)?;
        }

        // 3. Subgroup Zarr v3 metadata
        for rel in [
            "parametric_cube/axes/zarr.json",
            "parametric_cube/equilibrium_scalars/zarr.json",
            "parametric_cube/spectrum/zarr.json",
            "parametric_cube/tracking/zarr.json",
            "fields/zarr.json",
        ] {
            write_json_atomic(
                zarr_root,
                &zarr_root.join(rel),
                &zarr_v3_group_metadata(json!({})),
            )?;
        }

        // 4. Axes arrays (STRICTLY declared order — NEVER sorted!)
        for (axis_spec, axis_meta) in spec.axes.iter().zip(manifest.axes.iter()) {
            let array_dir = zarr_root
                .join(PARAMETRIC_CUBE_DIR)
                .join("axes")
                .join(&axis_meta.array_name);
            let array_shape = if axis_spec.components_per_entry == 1 {
                vec![spec.case_count]
            } else {
                vec![spec.case_count, axis_spec.components_per_entry]
            };
            write_json_atomic(
                zarr_root,
                &array_dir.join(ROOT_ZARR_META),
                &zarr_v3_array_metadata(
                    &array_shape,
                    &array_shape,
                    "float64",
                    json!("NaN"),
                    "default",
                    "/",
                    json!({
                        "name": &axis_spec.name,
                        "si_unit": &axis_spec.si_unit,
                        "display_unit": &axis_spec.display_unit,
                        "components_per_entry": axis_spec.components_per_entry,
                        "declared_shape": &axis_spec.shape,
                        "ordering": "declared",
                    }),
                ),
            )?;
            let chunk_rel = if axis_spec.components_per_entry == 1 {
                "c/0"
            } else {
                "c/0/0"
            };
            atomic_write_bytes(
                zarr_root,
                &array_dir.join(chunk_rel),
                &encode_f64_le(&axis_spec.values_si),
            )?;
        }

        // k_vec [N_k, 3] and k_path_s [N_k]
        let k_vec_dir = zarr_root.join("parametric_cube/axes/k_vec");
        write_json_atomic(
            zarr_root,
            &k_vec_dir.join(ROOT_ZARR_META),
            &zarr_v3_array_metadata(
                &[k_count, 3],
                &[k_count, 3],
                "float64",
                json!("NaN"),
                "default",
                "/",
                json!({ "si_unit": "rad/m", "ordering": "declared" }),
            ),
        )?;
        let k_vec_flat: Vec<f64> = spec
            .k_vectors_rad_per_m
            .iter()
            .flat_map(|v| v.iter().copied())
            .collect();
        atomic_write_bytes(zarr_root, &k_vec_dir.join("c/0/0"), &encode_f64_le(&k_vec_flat))?;

        let k_path_dir = zarr_root.join("parametric_cube/axes/k_path_s");
        write_json_atomic(
            zarr_root,
            &k_path_dir.join(ROOT_ZARR_META),
            &zarr_v3_array_metadata(
                &[k_count],
                &[k_count],
                "float64",
                json!("NaN"),
                "default",
                "/",
                json!({ "si_unit": "rad/m", "ordering": "declared" }),
            ),
        )?;
        atomic_write_bytes(
            zarr_root,
            &k_path_dir.join("c/0"),
            &encode_f64_le(&spec.k_path_s_rad_per_m),
        )?;

        // 5. Equilibrium scalar arrays (per-case chunked, initialized to NaN)
        let m_avg_dir = zarr_root.join("parametric_cube/equilibrium_scalars/m_avg");
        write_json_atomic(
            zarr_root,
            &m_avg_dir.join(ROOT_ZARR_META),
            &zarr_v3_array_metadata(
                &[spec.case_count, 3],
                &[1, 3],
                "float64",
                json!("NaN"),
                "default",
                "/",
                json!({ "si_unit": "1", "component_order": ["x", "y", "z"] }),
            ),
        )?;
        let nan_vec3 = encode_f64_le(&[f64::NAN, f64::NAN, f64::NAN]);
        for case_idx in 0..spec.case_count {
            atomic_write_bytes(
                zarr_root,
                &m_avg_dir.join(format!("c/{case_idx}/0")),
                &nan_vec3,
            )?;
        }

        let nan_scalar = encode_f64_le(&[f64::NAN]);
        for (name, si_unit) in EQUILIBRIUM_SCALAR_ARRAYS {
            let dir = zarr_root
                .join("parametric_cube/equilibrium_scalars")
                .join(name);
            write_json_atomic(
                zarr_root,
                &dir.join(ROOT_ZARR_META),
                &zarr_v3_array_metadata(
                    &[spec.case_count],
                    &[1],
                    "float64",
                    json!("NaN"),
                    "default",
                    "/",
                    json!({ "si_unit": si_unit }),
                ),
            )?;
            for case_idx in 0..spec.case_count {
                atomic_write_bytes(zarr_root, &dir.join(format!("c/{case_idx}")), &nan_scalar)?;
            }
        }

        // 6. Spectrum arrays (per-case chunked [1, N_k, N_modes], initialized to NaN)
        let case_modal_len = k_count * spec.mode_count;
        let nan_modal_case = encode_f64_le(&vec![f64::NAN; case_modal_len]);
        for (name, si_unit) in SPECTRUM_ARRAYS {
            let dir = zarr_root.join("parametric_cube/spectrum").join(name);
            write_json_atomic(
                zarr_root,
                &dir.join(ROOT_ZARR_META),
                &zarr_v3_array_metadata(
                    &[spec.case_count, k_count, spec.mode_count],
                    &[1, k_count, spec.mode_count.max(1)],
                    "float64",
                    json!("NaN"),
                    "default",
                    "/",
                    json!({ "si_unit": si_unit }),
                ),
            )?;
            if spec.mode_count > 0 {
                for case_idx in 0..spec.case_count {
                    atomic_write_bytes(
                        zarr_root,
                        &dir.join(format!("c/{case_idx}/0/0")),
                        &nan_modal_case,
                    )?;
                }
            }
        }

        // 7. Tracking arrays & JSON records
        let branch_dir = zarr_root.join("parametric_cube/tracking/branch_id");
        write_json_atomic(
            zarr_root,
            &branch_dir.join(ROOT_ZARR_META),
            &zarr_v3_array_metadata(
                &[spec.case_count, k_count, spec.mode_count],
                &[spec.case_count, k_count, spec.mode_count.max(1)],
                "int32",
                json!(-1),
                "default",
                "/",
                json!({ "si_unit": "1" }),
            ),
        )?;
        if manifest.modal_element_count() > 0 {
            let init_branches = encode_i32_le(&vec![-1i32; manifest.modal_element_count()]);
            atomic_write_bytes(zarr_root, &branch_dir.join("c/0/0/0"), &init_branches)?;
        }

        let edge_axis0_steps = manifest.edge_axis0_steps();
        let overlap_axis0_dir = zarr_root.join("parametric_cube/tracking/overlap_prev_axis0");
        write_json_atomic(
            zarr_root,
            &overlap_axis0_dir.join(ROOT_ZARR_META),
            &zarr_v3_array_metadata(
                &[edge_axis0_steps, k_count, spec.mode_count],
                &[edge_axis0_steps.max(1), k_count, spec.mode_count.max(1)],
                "float64",
                json!("NaN"),
                "default",
                "/",
                json!({ "si_unit": "1" }),
            ),
        )?;
        if manifest.overlap_axis0_element_count() > 0 {
            let init_ov = encode_f64_le(&vec![f64::NAN; manifest.overlap_axis0_element_count()]);
            atomic_write_bytes(zarr_root, &overlap_axis0_dir.join("c/0/0/0"), &init_ov)?;
        }

        let edge_k_steps = k_count.saturating_sub(1);
        let overlap_k_dir = zarr_root.join("parametric_cube/tracking/overlap_prev_k");
        write_json_atomic(
            zarr_root,
            &overlap_k_dir.join(ROOT_ZARR_META),
            &zarr_v3_array_metadata(
                &[spec.case_count, edge_k_steps, spec.mode_count],
                &[
                    spec.case_count,
                    edge_k_steps.max(1),
                    spec.mode_count.max(1),
                ],
                "float64",
                json!("NaN"),
                "default",
                "/",
                json!({ "si_unit": "1" }),
            ),
        )?;
        if manifest.overlap_k_element_count() > 0 {
            let init_ov_k = encode_f64_le(&vec![f64::NAN; manifest.overlap_k_element_count()]);
            atomic_write_bytes(zarr_root, &overlap_k_dir.join("c/0/0/0"), &init_ov_k)?;
        }

        let mask_dir = zarr_root.join("parametric_cube/tracking/field_retained_mask");
        write_json_atomic(
            zarr_root,
            &mask_dir.join(ROOT_ZARR_META),
            &zarr_v3_array_metadata(
                &[spec.case_count, k_count, spec.mode_count],
                &[1, k_count, spec.mode_count.max(1)],
                "uint8",
                json!(0),
                "default",
                "/",
                json!({ "si_unit": "1" }),
            ),
        )?;
        if spec.mode_count > 0 {
            let zero_mask = vec![0u8; case_modal_len];
            for case_idx in 0..spec.case_count {
                atomic_write_bytes(
                    zarr_root,
                    &mask_dir.join(format!("c/{case_idx}/0/0")),
                    &zero_mask,
                )?;
            }
        }

        write_json_atomic(
            zarr_root,
            &zarr_root.join(SWITCHING_BOUNDARIES_REL),
            &Vec::<SwitchingBoundaryMarkerIR>::new(),
        )?;
        write_json_atomic(
            zarr_root,
            &zarr_root.join(PLAQUETTE_HOLONOMY_REL),
            &Vec::<PlaquetteHolonomyWarningIR>::new(),
        )?;

        // 8. 3D field array metadata (sparse chunks written on demand per retention policy)
        let declared_nodes = spec.nominal_mesh.as_ref().map_or(0, |m| m.node_count);
        let eq_m_dir = zarr_root.join("fields/equilibrium_m");
        write_json_atomic(
            zarr_root,
            &eq_m_dir.join(ROOT_ZARR_META),
            &zarr_v3_array_metadata(
                &[spec.case_count, declared_nodes, 3],
                &[1, declared_nodes.max(1), 3],
                "float64",
                json!("NaN"),
                "v2",
                ".",
                json!({
                    "fullmag_chunk_key_format": "{case_index}.0.0",
                    "component_order": ["x", "y", "z"],
                    "si_unit": "1",
                }),
            ),
        )?;

        let eig_dm_dir = zarr_root.join("fields/eigenmodes_dm");
        write_json_atomic(
            zarr_root,
            &eig_dm_dir.join(ROOT_ZARR_META),
            &zarr_v3_array_metadata(
                &[
                    spec.case_count,
                    k_count,
                    spec.mode_count,
                    declared_nodes,
                    3,
                ],
                &[1, 1, 1, declared_nodes.max(1), 3],
                "complex64",
                json!([0.0, 0.0]),
                "v2",
                ".",
                json!({
                    "fullmag_chunk_key_format": "{case_index}.{k_index}.{mode_index}",
                    "complex_layout": "interleaved_re_im_f32_le",
                    "component_order": ["x", "y", "z"],
                    "si_unit": "1",
                }),
            ),
        )?;

        // 9. Publish parametric_cube/zarr.json and root manifest last (publication barrier)
        publish_cube_and_study_manifest(zarr_root, &manifest)?;
        cleanup_staging_dir(zarr_root);

        Ok(Self {
            zarr_root: zarr_root.to_path_buf(),
            manifest,
        })
    }

    /// Re-open an existing `<stem>.zarr` store, validating its Zarr v3 metadata,
    /// schema versions, nominal mesh identity, and slot consistency.
    pub fn open_existing(zarr_root: &Path) -> Result<Self, CubeWriteError> {
        let manifest = read_and_validate_manifest(zarr_root)?;
        Ok(Self {
            zarr_root: zarr_root.to_path_buf(),
            manifest,
        })
    }

    /// Root `<stem>.zarr` directory path.
    pub fn zarr_root(&self) -> &Path {
        &self.zarr_root
    }

    /// Current committed manifest revision.
    pub fn revision(&self) -> u64 {
        self.manifest.revision
    }

    /// Current manifest metadata snapshot.
    pub fn manifest(&self) -> &ParametricCubeManifest {
        &self.manifest
    }

    /// Ascending list of case indices whose status is `Pending` or `Failed`,
    /// driving selective `retry_failed_cases`.
    pub fn pending_or_failed_case_indices(&self) -> Vec<usize> {
        self.manifest
            .cases
            .iter()
            .filter(|slot| {
                matches!(
                    slot.status,
                    CaseSlotStatus::Pending | CaseSlotStatus::Failed
                )
            })
            .map(|slot| slot.case_index)
            .collect()
    }

    /// Ascending list of case indices currently in `Failed` state.
    pub fn failed_case_indices(&self) -> Vec<usize> {
        self.manifest.failed_case_indices.clone()
    }

    /// Atomically commit one completed case result into `<stem>.zarr`.
    ///
    /// Safe for out-of-order shard arrival and single-case retries: never
    /// touches or rewrites chunk files belonging to any other `case_index`.
    pub fn commit_case_result(
        &mut self,
        case_index: usize,
        payload: CompletedCasePayload,
    ) -> Result<CommittedCubeRevision, CubeWriteError> {
        // 1. Validate everything BEFORE mutating disk or self.
        if case_index >= self.manifest.case_count {
            return Err(CubeWriteError::IndexOutOfBounds {
                dimension: "case_index",
                index: case_index,
                len: self.manifest.case_count,
            });
        }
        validate_completed_case_payload(&self.manifest, case_index, &payload)?;

        let k_count = self.manifest.k_count;
        let mode_count = self.manifest.mode_count;
        let axis0_len = self.manifest.axis0_len();

        // Map supplied 3D mode fields by (k_index, mode_index).
        let mut supplied_fields = std::collections::BTreeMap::new();
        for field in &payload.mode_fields_3d {
            supplied_fields.insert((field.k_index, field.mode_index), field);
        }

        // 2. Atomically write (or omit/clean) 3D eigenmode field chunks for this case only.
        let mut retained_mask = vec![0u8; k_count * mode_count];
        let mut retained_count = 0usize;
        let mut retained_mode_node_count: Option<usize> = None;

        for k_idx in 0..k_count {
            for m_idx in 0..mode_count {
                let retain = should_retain_mode_field(
                    &self.manifest.field_retention,
                    case_index,
                    self.manifest.case_count,
                    axis0_len,
                    m_idx,
                );
                let chunk_path =
                    Self::mode_field_chunk_path(&self.zarr_root, case_index, k_idx, m_idx);
                if retain {
                    if let Some(field) = supplied_fields.get(&(k_idx, m_idx)) {
                        let bytes = encode_f32_le(&field.dm_re_im_interleaved_f32);
                        atomic_write_bytes(&self.zarr_root, &chunk_path, &bytes)?;
                        retained_mask[k_idx * mode_count + m_idx] = 1;
                        retained_count += 1;
                        retained_mode_node_count = Some(field.dm_re_im_interleaved_f32.len() / 6);
                    } else {
                        remove_if_exists(&chunk_path)?;
                    }
                } else {
                    remove_if_exists(&chunk_path)?;
                }
            }
        }

        // 3. Atomically write (or omit/clean) 3D equilibrium_m chunk for this case only.
        let eq_chunk_path = Self::equilibrium_m_chunk_path(&self.zarr_root, case_index);
        let (equilibrium_m_retained, equilibrium_m_node_count) =
            if self.manifest.field_retention.store_equilibrium_m {
                if let Some(ref nodes) = payload.equilibrium_m_nodes {
                    let flat: Vec<f64> = nodes.iter().flat_map(|v| v.iter().copied()).collect();
                    atomic_write_bytes(&self.zarr_root, &eq_chunk_path, &encode_f64_le(&flat))?;
                    (true, Some(nodes.len()))
                } else {
                    remove_if_exists(&eq_chunk_path)?;
                    (false, None)
                }
            } else {
                remove_if_exists(&eq_chunk_path)?;
                (false, None)
            };

        // 4. Atomically write per-case equilibrium scalar chunks (case_index only).
        let eq = &payload.equilibrium_scalars;
        atomic_write_bytes(
            &self.zarr_root,
            &self
                .zarr_root
                .join(format!("parametric_cube/equilibrium_scalars/m_avg/c/{case_index}/0")),
            &encode_f64_le(&eq.m_avg),
        )?;
        let scalar_values = [
            ("e_total_j", eq.e_total_j),
            ("e_zeeman_j", eq.e_zeeman_j),
            ("e_demag_j", eq.e_demag_j),
            ("e_exchange_j", eq.e_exchange_j),
            ("e_anisotropy_j", eq.e_anisotropy_j),
            ("e_dmi_j", eq.e_dmi_j),
            ("max_torque_a_per_m", eq.max_torque_a_per_m),
        ];
        for (name, val) in scalar_values {
            atomic_write_bytes(
                &self.zarr_root,
                &self
                    .zarr_root
                    .join(format!("parametric_cube/equilibrium_scalars/{name}/c/{case_index}")),
                &encode_f64_le(&[val]),
            )?;
        }

        // 5. Atomically write full per-case spectral arrays (ALL modes) and field_retained_mask.
        if mode_count > 0 {
            let case_modal_len = k_count * mode_count;
            let mut freq_hz = vec![f64::NAN; case_modal_len];
            let mut linewidth_hz = vec![f64::NAN; case_modal_len];
            let mut eta_fmr = vec![f64::NAN; case_modal_len];
            let mut bls_intensity = vec![f64::NAN; case_modal_len];
            let mut ipr = vec![f64::NAN; case_modal_len];
            let mut v_group = vec![f64::NAN; case_modal_len];
            let mut ellipticity = vec![f64::NAN; case_modal_len];

            for (k_idx, modes) in payload.modal_scalars.iter().enumerate() {
                for (m_idx, point) in modes.iter().enumerate() {
                    let flat = k_idx * mode_count + m_idx;
                    freq_hz[flat] = point.freq_hz;
                    linewidth_hz[flat] = point.linewidth_hz;
                    eta_fmr[flat] = point.eta_fmr;
                    bls_intensity[flat] = point.bls_intensity;
                    ipr[flat] = point.ipr;
                    v_group[flat] = point.v_group_m_per_s;
                    ellipticity[flat] = point.ellipticity;
                }
            }

            let spectrum_slices: [(&str, &[f64]); 7] = [
                ("freq_hz", &freq_hz),
                ("linewidth_hz", &linewidth_hz),
                ("eta_fmr", &eta_fmr),
                ("bls_intensity", &bls_intensity),
                ("ipr", &ipr),
                ("v_group_m_per_s", &v_group),
                ("ellipticity", &ellipticity),
            ];
            for (name, values) in spectrum_slices {
                atomic_write_bytes(
                    &self.zarr_root,
                    &self
                        .zarr_root
                        .join(format!("parametric_cube/spectrum/{name}/c/{case_index}/0/0")),
                    &encode_f64_le(values),
                )?;
            }

            atomic_write_bytes(
                &self.zarr_root,
                &self.zarr_root.join(format!(
                    "parametric_cube/tracking/field_retained_mask/c/{case_index}/0/0"
                )),
                &retained_mask,
            )?;
        }

        // If tracking was previously committed and this case had tracked branch_ids,
        // reset ONLY this case's branch_id slice back to -1 until tracking is re-run.
        if self.manifest.has_tracking && mode_count > 0 {
            reset_case_branch_ids_if_needed(&self.zarr_root, &self.manifest, case_index)?;
        }

        // 6. Prepare candidate manifest, advance revision, and publish atomically.
        let mut next_manifest = self.manifest.clone();
        let next_revision = next_manifest.revision + 1;
        next_manifest.revision = next_revision;
        next_manifest.cases[case_index] = ParametricCaseSlotManifest {
            case_index,
            status: CaseSlotStatus::Completed,
            case_id: Some(payload.case_id),
            requested_execution: Some(payload.requested_execution),
            resolved_execution: Some(payload.resolved_execution),
            shard_receipt_sha256: payload.shard_receipt_sha256,
            failure: None,
            equilibrium_m_retained,
            equilibrium_m_node_count,
            retained_mode_chunks: retained_count,
            mode_field_node_count: retained_mode_node_count,
            committed_at_revision: Some(next_revision),
        };
        next_manifest.recompute_aggregates();

        publish_cube_and_study_manifest(&self.zarr_root, &next_manifest)?;
        cleanup_staging_dir(&self.zarr_root);

        self.manifest = next_manifest;
        Ok(self.manifest.to_revision_summary())
    }

    /// Record a case failure without mutating any other case slot.
    ///
    /// Keeps the failed slot filled with `NaN` / `-1` / `0` and updates cube
    /// completeness (`Partial` if other cases completed, `Failed` if every case
    /// has failed, `InProgress` while other cases remain pending).
    pub fn mark_case_failed(
        &mut self,
        case_index: usize,
        failure: CaseFailureRecord,
    ) -> Result<CommittedCubeRevision, CubeWriteError> {
        if case_index >= self.manifest.case_count {
            return Err(CubeWriteError::IndexOutOfBounds {
                dimension: "case_index",
                index: case_index,
                len: self.manifest.case_count,
            });
        }
        if failure.code.trim().is_empty() {
            return Err(CubeWriteError::InvalidPayload(
                "failure.code must not be empty".to_string(),
            ));
        }
        if failure.message.trim().is_empty() {
            return Err(CubeWriteError::InvalidPayload(
                "failure.message must not be empty".to_string(),
            ));
        }

        // If the slot had previously been completed, reset ONLY this case's chunks back to NaN/0
        // and remove ONLY this case's 3D chunks.
        if self.manifest.cases[case_index].status == CaseSlotStatus::Completed {
            reset_case_chunks_to_fill(&self.zarr_root, &self.manifest, case_index)?;
        }
        if self.manifest.has_tracking && self.manifest.mode_count > 0 {
            reset_case_branch_ids_if_needed(&self.zarr_root, &self.manifest, case_index)?;
        }

        let mut next_manifest = self.manifest.clone();
        let next_revision = next_manifest.revision + 1;
        next_manifest.revision = next_revision;
        next_manifest.cases[case_index] = ParametricCaseSlotManifest {
            case_index,
            status: CaseSlotStatus::Failed,
            case_id: next_manifest.cases[case_index].case_id.clone(),
            requested_execution: next_manifest.cases[case_index].requested_execution.clone(),
            resolved_execution: None,
            shard_receipt_sha256: None,
            failure: Some(failure),
            equilibrium_m_retained: false,
            equilibrium_m_node_count: None,
            retained_mode_chunks: 0,
            mode_field_node_count: None,
            committed_at_revision: Some(next_revision),
        };
        next_manifest.recompute_aggregates();

        publish_cube_and_study_manifest(&self.zarr_root, &next_manifest)?;
        cleanup_staging_dir(&self.zarr_root);

        self.manifest = next_manifest;
        Ok(self.manifest.to_revision_summary())
    }

    /// Atomically commit parametric mode-tracking results (`branch_id`,
    /// `overlap_prev_axis0`, `overlap_prev_k`, `switching_boundaries.v1.json`,
    /// `plaquette_holonomy.v1.json`) and advance `revision`.
    pub fn commit_tracking_overlay(
        &mut self,
        branch_ids: &[i32],
        overlap_prev_axis0: &[f64],
        overlap_prev_k: &[f64],
        switching_boundaries: &[SwitchingBoundaryMarkerIR],
        holonomy_warnings: &[PlaquetteHolonomyWarningIR],
    ) -> Result<CommittedCubeRevision, CubeWriteError> {
        let expected_branch_len = self.manifest.modal_element_count();
        if branch_ids.len() != expected_branch_len {
            return Err(CubeWriteError::InvalidPayload(format!(
                "branch_ids length mismatch: got {}, expected {expected_branch_len}",
                branch_ids.len()
            )));
        }

        let expected_ov_axis0_len = self.manifest.overlap_axis0_element_count();
        if overlap_prev_axis0.len() != expected_ov_axis0_len {
            return Err(CubeWriteError::InvalidPayload(format!(
                "overlap_prev_axis0 length mismatch: got {}, expected {expected_ov_axis0_len}",
                overlap_prev_axis0.len()
            )));
        }

        let expected_ov_k_len = self.manifest.overlap_k_element_count();
        if overlap_prev_k.len() != expected_ov_k_len {
            return Err(CubeWriteError::InvalidPayload(format!(
                "overlap_prev_k length mismatch: got {}, expected {expected_ov_k_len}",
                overlap_prev_k.len()
            )));
        }

        for (idx, marker) in switching_boundaries.iter().enumerate() {
            if marker.axis_index >= self.manifest.axes.len() {
                return Err(CubeWriteError::InvalidPayload(format!(
                    "switching_boundaries[{idx}].axis_index {} >= axis_count {}",
                    marker.axis_index,
                    self.manifest.axes.len()
                )));
            }
            if marker.between_samples.0 >= self.manifest.case_count
                || marker.between_samples.1 >= self.manifest.case_count
            {
                return Err(CubeWriteError::InvalidPayload(format!(
                    "switching_boundaries[{idx}].between_samples {:?} out of range for case_count {}",
                    marker.between_samples, self.manifest.case_count
                )));
            }
            if !marker.max_delta_m.is_finite() || marker.max_delta_m < 0.0 {
                return Err(CubeWriteError::InvalidPayload(format!(
                    "switching_boundaries[{idx}].max_delta_m must be finite and >= 0, got {}",
                    marker.max_delta_m
                )));
            }
        }

        let axis0_len = self.manifest.axis0_len();
        for (idx, warning) in holonomy_warnings.iter().enumerate() {
            if warning.axis0_index >= axis0_len {
                return Err(CubeWriteError::InvalidPayload(format!(
                    "holonomy_warnings[{idx}].axis0_index {} >= axis0_len {axis0_len}",
                    warning.axis0_index
                )));
            }
            if warning.k_index >= self.manifest.k_count {
                return Err(CubeWriteError::InvalidPayload(format!(
                    "holonomy_warnings[{idx}].k_index {} >= k_count {}",
                    warning.k_index, self.manifest.k_count
                )));
            }
            if warning.kind.trim().is_empty() {
                return Err(CubeWriteError::InvalidPayload(format!(
                    "holonomy_warnings[{idx}].kind must not be empty"
                )));
            }
        }

        if expected_branch_len > 0 {
            atomic_write_bytes(
                &self.zarr_root,
                &self
                    .zarr_root
                    .join("parametric_cube/tracking/branch_id/c/0/0/0"),
                &encode_i32_le(branch_ids),
            )?;
        }
        if expected_ov_axis0_len > 0 {
            atomic_write_bytes(
                &self.zarr_root,
                &self
                    .zarr_root
                    .join("parametric_cube/tracking/overlap_prev_axis0/c/0/0/0"),
                &encode_f64_le(overlap_prev_axis0),
            )?;
        }
        if expected_ov_k_len > 0 {
            atomic_write_bytes(
                &self.zarr_root,
                &self
                    .zarr_root
                    .join("parametric_cube/tracking/overlap_prev_k/c/0/0/0"),
                &encode_f64_le(overlap_prev_k),
            )?;
        }

        write_json_atomic(
            &self.zarr_root,
            &self.zarr_root.join(SWITCHING_BOUNDARIES_REL),
            &switching_boundaries,
        )?;
        write_json_atomic(
            &self.zarr_root,
            &self.zarr_root.join(PLAQUETTE_HOLONOMY_REL),
            &holonomy_warnings,
        )?;

        let mut next_manifest = self.manifest.clone();
        next_manifest.revision += 1;
        next_manifest.has_tracking = true;
        next_manifest.switching_boundary_count = switching_boundaries.len();
        next_manifest.plaquette_holonomy_warning_count = holonomy_warnings.len();

        publish_cube_and_study_manifest(&self.zarr_root, &next_manifest)?;
        cleanup_staging_dir(&self.zarr_root);

        self.manifest = next_manifest;
        Ok(self.manifest.to_revision_summary())
    }

    /// Load the complete columnar scalar, spectral, and tracking snapshot from
    /// `<stem>.zarr` for API manifest / `FMPC01` binary serving (Task 9).
    pub fn load_snapshot(zarr_root: &Path) -> Result<ParametricCubeSnapshot, CubeWriteError> {
        let manifest = read_and_validate_manifest(zarr_root)?;
        let case_count = manifest.case_count;
        let k_count = manifest.k_count;
        let mode_count = manifest.mode_count;

        // Read declared axes verbatim
        let mut axes = Vec::with_capacity(manifest.axes.len());
        for axis_meta in &manifest.axes {
            let chunk_rel = if axis_meta.components_per_entry == 1 {
                "c/0"
            } else {
                "c/0/0"
            };
            let path = zarr_root
                .join(PARAMETRIC_CUBE_DIR)
                .join("axes")
                .join(&axis_meta.array_name)
                .join(chunk_rel);
            let values_si =
                read_f64_array(&path, case_count * axis_meta.components_per_entry)?;
            axes.push(ParametricAxisData {
                spec: axis_meta.clone(),
                values_si,
            });
        }

        let k_vec_flat = read_f64_array(
            &zarr_root.join("parametric_cube/axes/k_vec/c/0/0"),
            k_count * 3,
        )?;
        let k_vectors_rad_per_m: Vec<[f64; 3]> = k_vec_flat
            .chunks_exact(3)
            .map(|c| [c[0], c[1], c[2]])
            .collect();
        let k_path_s_rad_per_m = read_f64_array(
            &zarr_root.join("parametric_cube/axes/k_path_s/c/0"),
            k_count,
        )?;

        // Read per-case equilibrium scalars
        let mut m_avg = Vec::with_capacity(case_count * 3);
        for case_idx in 0..case_count {
            let path = zarr_root.join(format!(
                "parametric_cube/equilibrium_scalars/m_avg/c/{case_idx}/0"
            ));
            let chunk = read_f64_array_or_fill(&path, 3, f64::NAN)?;
            m_avg.extend_from_slice(&chunk);
        }

        let read_eq_scalar = |name: &str| -> Result<Vec<f64>, CubeWriteError> {
            let mut out = Vec::with_capacity(case_count);
            for case_idx in 0..case_count {
                let path = zarr_root.join(format!(
                    "parametric_cube/equilibrium_scalars/{name}/c/{case_idx}"
                ));
                let chunk = read_f64_array_or_fill(&path, 1, f64::NAN)?;
                out.push(chunk[0]);
            }
            Ok(out)
        };

        let e_total_j = read_eq_scalar("e_total_j")?;
        let e_zeeman_j = read_eq_scalar("e_zeeman_j")?;
        let e_demag_j = read_eq_scalar("e_demag_j")?;
        let e_exchange_j = read_eq_scalar("e_exchange_j")?;
        let e_anisotropy_j = read_eq_scalar("e_anisotropy_j")?;
        let e_dmi_j = read_eq_scalar("e_dmi_j")?;
        let max_torque_a_per_m = read_eq_scalar("max_torque_a_per_m")?;

        // Read per-case spectrum arrays
        let case_modal_len = k_count * mode_count;
        let read_spectrum = |name: &str| -> Result<Vec<f64>, CubeWriteError> {
            if mode_count == 0 {
                return Ok(Vec::new());
            }
            let mut out = Vec::with_capacity(case_count * case_modal_len);
            for case_idx in 0..case_count {
                let path = zarr_root.join(format!(
                    "parametric_cube/spectrum/{name}/c/{case_idx}/0/0"
                ));
                let chunk = read_f64_array_or_fill(&path, case_modal_len, f64::NAN)?;
                out.extend_from_slice(&chunk);
            }
            Ok(out)
        };

        let freq_hz = read_spectrum("freq_hz")?;
        let linewidth_hz = read_spectrum("linewidth_hz")?;
        let eta_fmr = read_spectrum("eta_fmr")?;
        let bls_intensity = read_spectrum("bls_intensity")?;
        let ipr = read_spectrum("ipr")?;
        let v_group_m_per_s = read_spectrum("v_group_m_per_s")?;
        let ellipticity = read_spectrum("ellipticity")?;

        // Read tracking arrays
        let branch_id = if manifest.modal_element_count() == 0 {
            Vec::new()
        } else {
            read_i32_array_or_fill(
                &zarr_root.join("parametric_cube/tracking/branch_id/c/0/0/0"),
                manifest.modal_element_count(),
                -1,
            )?
        };
        let overlap_prev_axis0 = if manifest.overlap_axis0_element_count() == 0 {
            Vec::new()
        } else {
            read_f64_array_or_fill(
                &zarr_root.join("parametric_cube/tracking/overlap_prev_axis0/c/0/0/0"),
                manifest.overlap_axis0_element_count(),
                f64::NAN,
            )?
        };
        let overlap_prev_k = if manifest.overlap_k_element_count() == 0 {
            Vec::new()
        } else {
            read_f64_array_or_fill(
                &zarr_root.join("parametric_cube/tracking/overlap_prev_k/c/0/0/0"),
                manifest.overlap_k_element_count(),
                f64::NAN,
            )?
        };

        let field_retained_mask = if mode_count == 0 {
            Vec::new()
        } else {
            let mut out = Vec::with_capacity(case_count * case_modal_len);
            for case_idx in 0..case_count {
                let path = zarr_root.join(format!(
                    "parametric_cube/tracking/field_retained_mask/c/{case_idx}/0/0"
                ));
                let chunk = read_u8_array_or_fill(&path, case_modal_len, 0)?;
                out.extend_from_slice(&chunk);
            }
            out
        };

        let switching_boundaries: Vec<SwitchingBoundaryMarkerIR> =
            read_json_file(&zarr_root.join(SWITCHING_BOUNDARIES_REL))?;
        let plaquette_holonomy: Vec<PlaquetteHolonomyWarningIR> =
            read_json_file(&zarr_root.join(PLAQUETTE_HOLONOMY_REL))?;

        Ok(ParametricCubeSnapshot {
            manifest,
            axes,
            k_vectors_rad_per_m,
            k_path_s_rad_per_m,
            m_avg,
            e_total_j,
            e_zeeman_j,
            e_demag_j,
            e_exchange_j,
            e_anisotropy_j,
            e_dmi_j,
            max_torque_a_per_m,
            freq_hz,
            linewidth_hz,
            eta_fmr,
            bls_intensity,
            ipr,
            v_group_m_per_s,
            ellipticity,
            branch_id,
            overlap_prev_axis0,
            overlap_prev_k,
            field_retained_mask,
            switching_boundaries,
            plaquette_holonomy,
        })
    }

    /// Read a single retained 3D eigenmode chunk (`fields/eigenmodes_dm/{case}.{k}.{mode}`)
    /// as interleaved little-endian `f32` `[re, im]` values (`node_count * 6`).
    ///
    /// Returns `Ok(None)` when the chunk was omitted by `ModalFieldRetentionPolicy`
    /// or belongs to an unsolved/failed case.
    pub fn read_mode_field_chunk(
        zarr_root: &Path,
        case_index: usize,
        k_index: usize,
        mode_index: usize,
    ) -> Result<Option<Vec<f32>>, CubeWriteError> {
        let manifest = read_and_validate_manifest(zarr_root)?;
        if case_index >= manifest.case_count {
            return Err(CubeWriteError::IndexOutOfBounds {
                dimension: "case_index",
                index: case_index,
                len: manifest.case_count,
            });
        }
        if k_index >= manifest.k_count {
            return Err(CubeWriteError::IndexOutOfBounds {
                dimension: "k_index",
                index: k_index,
                len: manifest.k_count,
            });
        }
        if mode_index >= manifest.mode_count {
            return Err(CubeWriteError::IndexOutOfBounds {
                dimension: "mode_index",
                index: mode_index,
                len: manifest.mode_count,
            });
        }

        let path = Self::mode_field_chunk_path(zarr_root, case_index, k_index, mode_index);
        if !path.exists() {
            return Ok(None);
        }
        let bytes = fs::read(&path).map_err(|source| CubeWriteError::Io {
            path: path.clone(),
            source,
        })?;
        if bytes.is_empty() || bytes.len() % 24 != 0 {
            return Err(CubeWriteError::CorruptStore(format!(
                "mode field chunk {} has invalid byte length {} (expected non-zero multiple of 24)",
                path.display(),
                bytes.len()
            )));
        }
        let values = decode_f32_le(&bytes);
        let expected_nodes = manifest
            .nominal_mesh
            .as_ref()
            .map(|m| m.node_count)
            .or(manifest.cases[case_index].mode_field_node_count);
        if let Some(expected_nodes) = expected_nodes {
            let expected_floats = expected_nodes * 6;
            if values.len() != expected_floats {
                return Err(CubeWriteError::CorruptStore(format!(
                    "mode field chunk {} has {} f32 values, expected {} for node_count={expected_nodes}",
                    path.display(),
                    values.len(),
                    expected_floats,
                )));
            }
        }
        Ok(Some(values))
    }

    /// Read a single retained 3D equilibrium magnetization chunk
    /// (`fields/equilibrium_m/{case}.0.0`) as `[mx, my, mz]` per active node.
    ///
    /// Returns `Ok(None)` when `store_equilibrium_m == false` or the case has no
    /// retained equilibrium field chunk.
    pub fn read_equilibrium_m_chunk(
        zarr_root: &Path,
        case_index: usize,
    ) -> Result<Option<Vec<[f64; 3]>>, CubeWriteError> {
        let manifest = read_and_validate_manifest(zarr_root)?;
        if case_index >= manifest.case_count {
            return Err(CubeWriteError::IndexOutOfBounds {
                dimension: "case_index",
                index: case_index,
                len: manifest.case_count,
            });
        }

        let path = Self::equilibrium_m_chunk_path(zarr_root, case_index);
        if !path.exists() {
            return Ok(None);
        }
        let bytes = fs::read(&path).map_err(|source| CubeWriteError::Io {
            path: path.clone(),
            source,
        })?;
        if bytes.is_empty() || bytes.len() % 24 != 0 {
            return Err(CubeWriteError::CorruptStore(format!(
                "equilibrium_m chunk {} has invalid byte length {} (expected non-zero multiple of 24)",
                path.display(),
                bytes.len()
            )));
        }
        let flat = decode_f64_le(&bytes);
        let nodes: Vec<[f64; 3]> = flat.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
        let expected_nodes = manifest
            .nominal_mesh
            .as_ref()
            .map(|m| m.node_count)
            .or(manifest.cases[case_index].equilibrium_m_node_count);
        if let Some(expected_nodes) = expected_nodes {
            if nodes.len() != expected_nodes {
                return Err(CubeWriteError::CorruptStore(format!(
                    "equilibrium_m chunk {} has {} nodes, expected {} for node_count",
                    path.display(),
                    nodes.len(),
                    expected_nodes
                )));
            }
        }
        Ok(Some(nodes))
    }

    /// Canonical filesystem path of a 3D eigenmode chunk.
    pub fn mode_field_chunk_path(
        zarr_root: &Path,
        case_index: usize,
        k_index: usize,
        mode_index: usize,
    ) -> PathBuf {
        zarr_root
            .join("fields/eigenmodes_dm")
            .join(format!("{case_index}.{k_index}.{mode_index}"))
    }

    /// Canonical filesystem path of a 3D equilibrium magnetization chunk.
    pub fn equilibrium_m_chunk_path(zarr_root: &Path, case_index: usize) -> PathBuf {
        zarr_root
            .join("fields/equilibrium_m")
            .join(format!("{case_index}.0.0"))
    }
}

fn compute_completeness(
    case_count: usize,
    completed: usize,
    failed: usize,
) -> CubeCompleteness {
    if completed == case_count {
        CubeCompleteness::Complete
    } else if completed > 0 {
        CubeCompleteness::Partial
    } else if failed == case_count {
        CubeCompleteness::Failed
    } else {
        CubeCompleteness::InProgress
    }
}

fn validate_init_spec(spec: &ParametricCubeInitSpec) -> Result<(), CubeWriteError> {
    if spec.dataset_id.trim().is_empty() || spec.dataset_id.trim() != spec.dataset_id {
        return Err(CubeWriteError::InvalidSpecification(
            "dataset_id must be non-empty without leading/trailing whitespace".to_string(),
        ));
    }
    if spec.sweep_node_id.trim().is_empty() || spec.sweep_node_id.trim() != spec.sweep_node_id {
        return Err(CubeWriteError::InvalidSpecification(
            "sweep_node_id must be non-empty without leading/trailing whitespace".to_string(),
        ));
    }
    if spec.case_count == 0 {
        return Err(CubeWriteError::InvalidSpecification(
            "case_count must be >= 1".to_string(),
        ));
    }
    if spec.axes.is_empty() {
        return Err(CubeWriteError::InvalidSpecification(
            "axes must not be empty".to_string(),
        ));
    }
    if spec.k_vectors_rad_per_m.is_empty() {
        return Err(CubeWriteError::InvalidSpecification(
            "k_vectors_rad_per_m must contain at least 1 wavevector (use [0,0,0] for K0)"
                .to_string(),
        ));
    }
    if spec.k_path_s_rad_per_m.len() != spec.k_vectors_rad_per_m.len() {
        return Err(CubeWriteError::InvalidSpecification(format!(
            "k_path_s_rad_per_m length ({}) must match k_vectors_rad_per_m length ({})",
            spec.k_path_s_rad_per_m.len(),
            spec.k_vectors_rad_per_m.len()
        )));
    }
    for (idx, kv) in spec.k_vectors_rad_per_m.iter().enumerate() {
        if !kv.iter().all(|v| v.is_finite()) {
            return Err(CubeWriteError::InvalidSpecification(format!(
                "k_vectors_rad_per_m[{idx}] contains non-finite value"
            )));
        }
    }
    for (idx, s) in spec.k_path_s_rad_per_m.iter().enumerate() {
        if !s.is_finite() {
            return Err(CubeWriteError::InvalidSpecification(format!(
                "k_path_s_rad_per_m[{idx}] must be finite"
            )));
        }
    }

    spec.field_retention
        .validate()
        .map_err(CubeWriteError::InvalidSpecification)?;

    if spec.invalidation_scope.trim().is_empty() {
        return Err(CubeWriteError::InvalidSpecification(
            "invalidation_scope must not be empty".to_string(),
        ));
    }
    if spec.state_policy.trim().is_empty() {
        return Err(CubeWriteError::InvalidSpecification(
            "state_policy must not be empty".to_string(),
        ));
    }

    let mut seen_axes = BTreeSet::new();
    for (idx, axis) in spec.axes.iter().enumerate() {
        validate_axis_name(&axis.name).map_err(|msg| {
            CubeWriteError::InvalidSpecification(format!("axes[{idx}].name: {msg}"))
        })?;
        if !seen_axes.insert(axis.name.as_str()) {
            return Err(CubeWriteError::InvalidSpecification(format!(
                "duplicate axis name '{}'",
                axis.name
            )));
        }
        if axis.si_unit.trim().is_empty() {
            return Err(CubeWriteError::InvalidSpecification(format!(
                "axes[{idx}].si_unit must not be empty"
            )));
        }
        if axis.display_unit.trim().is_empty() {
            return Err(CubeWriteError::InvalidSpecification(format!(
                "axes[{idx}].display_unit must not be empty"
            )));
        }
        if axis.components_per_entry == 0 {
            return Err(CubeWriteError::InvalidSpecification(format!(
                "axes[{idx}].components_per_entry must be >= 1"
            )));
        }
        let expected_values = spec
            .case_count
            .checked_mul(axis.components_per_entry)
            .ok_or_else(|| {
                CubeWriteError::InvalidSpecification("axis element count overflow".to_string())
            })?;
        if axis.values_si.len() != expected_values {
            return Err(CubeWriteError::InvalidSpecification(format!(
                "axes[{idx}].values_si length ({}) must equal case_count * components_per_entry ({expected_values})",
                axis.values_si.len()
            )));
        }
        if !axis.values_si.iter().all(|v| v.is_finite()) {
            return Err(CubeWriteError::InvalidSpecification(format!(
                "axes[{idx}].values_si contains non-finite values"
            )));
        }
        if axis.shape.is_empty() || axis.shape.contains(&0) {
            return Err(CubeWriteError::InvalidSpecification(format!(
                "axes[{idx}].shape must be non-empty with all dimensions >= 1"
            )));
        }
        if spec.case_count % axis.shape[0] != 0 {
            return Err(CubeWriteError::InvalidSpecification(format!(
                "axes[{idx}].shape[0] ({}) must divide case_count ({})",
                axis.shape[0], spec.case_count
            )));
        }
    }

    if let Some(ref mesh) = spec.nominal_mesh {
        if mesh.topology_fingerprint.trim().is_empty() {
            return Err(CubeWriteError::InvalidSpecification(
                "nominal_mesh.topology_fingerprint must not be empty".to_string(),
            ));
        }
        if mesh.node_count == 0 || mesh.cell_count == 0 {
            return Err(CubeWriteError::InvalidSpecification(
                "nominal_mesh.node_count and cell_count must be >= 1".to_string(),
            ));
        }
        if !matches!(mesh.discretization.as_str(), "fem" | "fdm") {
            return Err(CubeWriteError::InvalidSpecification(format!(
                "nominal_mesh.discretization must be 'fem' or 'fdm', got '{}'",
                mesh.discretization
            )));
        }
    }

    Ok(())
}

fn validate_axis_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > 128 {
        return Err("must be 1..=128 ASCII identifier characters".to_string());
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(format!(
            "'{name}' must contain only ASCII letters, digits, '_' or '-'"
        ));
    }
    Ok(())
}

fn validate_completed_case_payload(
    manifest: &ParametricCubeManifest,
    case_index: usize,
    payload: &CompletedCasePayload,
) -> Result<(), CubeWriteError> {
    if payload.case_id.trim().is_empty() {
        return Err(CubeWriteError::InvalidPayload(format!(
            "case {case_index}: case_id must not be empty"
        )));
    }

    // Strict execution lane provenance guard (fail-closed GPU-to-CPU check).
    validate_execution_provenance(
        case_index,
        &payload.requested_execution,
        &payload.resolved_execution,
    )?;

    if let Some(ref digest) = payload.shard_receipt_sha256 {
        let hex = digest.strip_prefix("sha256:").unwrap_or(digest.as_str());
        if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(CubeWriteError::InvalidPayload(format!(
                "case {case_index}: shard_receipt_sha256 must be a 64-char hex SHA-256 digest"
            )));
        }
    }

    // Validate equilibrium scalars finiteness
    let eq = &payload.equilibrium_scalars;
    let eq_floats = [
        eq.m_avg[0],
        eq.m_avg[1],
        eq.m_avg[2],
        eq.e_total_j,
        eq.e_zeeman_j,
        eq.e_demag_j,
        eq.e_exchange_j,
        eq.e_anisotropy_j,
        eq.e_dmi_j,
        eq.max_torque_a_per_m,
    ];
    if !eq_floats.iter().all(|v| v.is_finite()) {
        return Err(CubeWriteError::InvalidPayload(format!(
            "case {case_index}: equilibrium_scalars contains non-finite values"
        )));
    }

    // Validate equilibrium_m_nodes
    let mut inferred_case_nodes: Option<usize> = manifest.nominal_mesh.as_ref().map(|m| m.node_count);
    if let Some(ref nodes) = payload.equilibrium_m_nodes {
        if nodes.is_empty() {
            return Err(CubeWriteError::InvalidPayload(format!(
                "case {case_index}: equilibrium_m_nodes must not be empty when Some"
            )));
        }
        if let Some(expected_nodes) = inferred_case_nodes {
            if nodes.len() != expected_nodes {
                return Err(CubeWriteError::InvalidPayload(format!(
                    "case {case_index}: equilibrium_m_nodes length ({}) != expected node_count ({expected_nodes})",
                    nodes.len()
                )));
            }
        } else {
            inferred_case_nodes = Some(nodes.len());
        }
        if !nodes.iter().all(|v| v.iter().all(|c| c.is_finite())) {
            return Err(CubeWriteError::InvalidPayload(format!(
                "case {case_index}: equilibrium_m_nodes contains non-finite values"
            )));
        }
    }

    // Validate modal_scalars shape
    if manifest.mode_count == 0 {
        let non_empty = payload.modal_scalars.iter().any(|k| !k.is_empty());
        if non_empty || !payload.mode_fields_3d.is_empty() {
            return Err(CubeWriteError::InvalidPayload(format!(
                "case {case_index}: modal payloads must be empty when mode_count == 0"
            )));
        }
    } else {
        if payload.modal_scalars.len() != manifest.k_count {
            return Err(CubeWriteError::InvalidPayload(format!(
                "case {case_index}: modal_scalars k-dimension ({}) != expected k_count ({})",
                payload.modal_scalars.len(),
                manifest.k_count
            )));
        }
        for (k_idx, modes) in payload.modal_scalars.iter().enumerate() {
            if modes.len() > manifest.mode_count {
                return Err(CubeWriteError::InvalidPayload(format!(
                    "case {case_index}: modal_scalars[{k_idx}] length ({}) exceeds mode_count ({})",
                    modes.len(),
                    manifest.mode_count
                )));
            }
        }
    }

    // Validate 3D mode fields bounds, uniqueness, dimensions, and finiteness
    let mut seen_fields = BTreeSet::new();
    for field in &payload.mode_fields_3d {
        if field.k_index >= manifest.k_count {
            return Err(CubeWriteError::IndexOutOfBounds {
                dimension: "k_index",
                index: field.k_index,
                len: manifest.k_count,
            });
        }
        if field.mode_index >= manifest.mode_count {
            return Err(CubeWriteError::IndexOutOfBounds {
                dimension: "mode_index",
                index: field.mode_index,
                len: manifest.mode_count,
            });
        }
        if !seen_fields.insert((field.k_index, field.mode_index)) {
            return Err(CubeWriteError::InvalidPayload(format!(
                "case {case_index}: duplicate mode_fields_3d entry for (k={}, mode={})",
                field.k_index, field.mode_index
            )));
        }
        if field.dm_re_im_interleaved_f32.is_empty()
            || field.dm_re_im_interleaved_f32.len() % 6 != 0
        {
            return Err(CubeWriteError::InvalidPayload(format!(
                "case {case_index}: mode field (k={}, mode={}) length {} must be a non-zero multiple of 6",
                field.k_index,
                field.mode_index,
                field.dm_re_im_interleaved_f32.len()
            )));
        }
        let field_nodes = field.dm_re_im_interleaved_f32.len() / 6;
        if let Some(expected_nodes) = inferred_case_nodes {
            if field_nodes != expected_nodes {
                return Err(CubeWriteError::InvalidPayload(format!(
                    "case {case_index}: mode field (k={}, mode={}) node_count ({field_nodes}) != expected ({expected_nodes})",
                    field.k_index, field.mode_index
                )));
            }
        } else {
            inferred_case_nodes = Some(field_nodes);
        }
        if !field.dm_re_im_interleaved_f32.iter().all(|v| v.is_finite()) {
            return Err(CubeWriteError::InvalidPayload(format!(
                "case {case_index}: mode field (k={}, mode={}) contains non-finite values",
                field.k_index, field.mode_index
            )));
        }
    }

    Ok(())
}

fn validate_execution_provenance(
    case_index: usize,
    requested: &Value,
    resolved: &Value,
) -> Result<(), CubeWriteError> {
    let req_obj = requested.as_object().ok_or_else(|| {
        CubeWriteError::InvalidPayload(format!(
            "case {case_index}: requested_execution must be a JSON object"
        ))
    })?;
    let res_obj = resolved.as_object().ok_or_else(|| {
        CubeWriteError::InvalidPayload(format!(
            "case {case_index}: resolved_execution must be a JSON object"
        ))
    })?;

    let req_device = req_obj
        .get("device")
        .or_else(|| req_obj.get("requested_device"))
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase());
    let res_device = res_obj
        .get("device")
        .or_else(|| res_obj.get("resolved_device"))
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase());
    let fallback_used = res_obj
        .get("fallback_used")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    if req_device.as_deref() == Some("gpu") {
        if res_device.as_deref() != Some("gpu") {
            return Err(CubeWriteError::ExecutionLaneViolation {
                case_index,
                requested_device: "gpu".to_string(),
                resolved_device: res_device.unwrap_or_else(|| "<missing>".to_string()),
                reason: "forced GPU execution forbids silent CPU or non-GPU fallback".to_string(),
            });
        }
        if fallback_used {
            return Err(CubeWriteError::ExecutionLaneViolation {
                case_index,
                requested_device: "gpu".to_string(),
                resolved_device: "gpu".to_string(),
                reason:
                    "resolved_execution.fallback_used=true is forbidden for forced GPU execution"
                        .to_string(),
            });
        }
        if let Some(gpu_uuid_val) = res_obj.get("gpu_uuid") {
            if !gpu_uuid_val.is_null() {
                let valid = gpu_uuid_val
                    .as_str()
                    .map(str::trim)
                    .is_some_and(|s| !s.is_empty());
                if !valid {
                    return Err(CubeWriteError::ExecutionLaneViolation {
                        case_index,
                        requested_device: "gpu".to_string(),
                        resolved_device: "gpu".to_string(),
                        reason: "resolved_execution.gpu_uuid must be non-empty when present"
                            .to_string(),
                    });
                }
            }
        }
    } else if req_device.as_deref() == Some("cpu") {
        if let Some(res_dev) = res_device.as_deref() {
            if res_dev != "cpu" {
                return Err(CubeWriteError::ExecutionLaneViolation {
                    case_index,
                    requested_device: "cpu".to_string(),
                    resolved_device: res_dev.to_string(),
                    reason: "explicit CPU request cannot resolve to a non-CPU device".to_string(),
                });
            }
        }
    }

    let req_backend = req_obj
        .get("backend")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase());
    let res_backend = res_obj
        .get("backend")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase());
    if let (Some(req_b), Some(res_b)) = (req_backend.as_deref(), res_backend.as_deref()) {
        if req_b != "auto" && res_b != req_b {
            return Err(CubeWriteError::ExecutionLaneViolation {
                case_index,
                requested_device: req_device.unwrap_or_else(|| req_b.to_string()),
                resolved_device: res_device.unwrap_or_else(|| res_b.to_string()),
                reason: format!(
                    "requested backend '{req_b}' does not match resolved backend '{res_b}'"
                ),
            });
        }
    }

    Ok(())
}

fn reset_case_branch_ids_if_needed(
    zarr_root: &Path,
    manifest: &ParametricCubeManifest,
    case_index: usize,
) -> Result<(), CubeWriteError> {
    let total = manifest.modal_element_count();
    if total == 0 {
        return Ok(());
    }
    let path = zarr_root.join("parametric_cube/tracking/branch_id/c/0/0/0");
    let mut branch_ids = read_i32_array_or_fill(&path, total, -1)?;
    let case_stride = manifest.k_count * manifest.mode_count;
    let start = case_index * case_stride;
    let end = start + case_stride;
    if branch_ids[start..end].iter().any(|&v| v != -1) {
        branch_ids[start..end].fill(-1);
        atomic_write_bytes(zarr_root, &path, &encode_i32_le(&branch_ids))?;
    }
    Ok(())
}

fn reset_case_chunks_to_fill(
    zarr_root: &Path,
    manifest: &ParametricCubeManifest,
    case_index: usize,
) -> Result<(), CubeWriteError> {
    atomic_write_bytes(
        zarr_root,
        &zarr_root.join(format!(
            "parametric_cube/equilibrium_scalars/m_avg/c/{case_index}/0"
        )),
        &encode_f64_le(&[f64::NAN, f64::NAN, f64::NAN]),
    )?;

    let nan_scalar = encode_f64_le(&[f64::NAN]);
    for (name, _) in EQUILIBRIUM_SCALAR_ARRAYS {
        atomic_write_bytes(
            zarr_root,
            &zarr_root.join(format!(
                "parametric_cube/equilibrium_scalars/{name}/c/{case_index}"
            )),
            &nan_scalar,
        )?;
    }

    let case_modal_len = manifest.k_count * manifest.mode_count;
    if case_modal_len > 0 {
        let nan_modal = encode_f64_le(&vec![f64::NAN; case_modal_len]);
        for (name, _) in SPECTRUM_ARRAYS {
            atomic_write_bytes(
                zarr_root,
                &zarr_root.join(format!(
                    "parametric_cube/spectrum/{name}/c/{case_index}/0/0"
                )),
                &nan_modal,
            )?;
        }
        atomic_write_bytes(
            zarr_root,
            &zarr_root.join(format!(
                "parametric_cube/tracking/field_retained_mask/c/{case_index}/0/0"
            )),
            &vec![0u8; case_modal_len],
        )?;
    }

    remove_if_exists(&ParametricCubeWriter::equilibrium_m_chunk_path(
        zarr_root, case_index,
    ))?;
    for k_idx in 0..manifest.k_count {
        for m_idx in 0..manifest.mode_count {
            remove_if_exists(&ParametricCubeWriter::mode_field_chunk_path(
                zarr_root, case_index, k_idx, m_idx,
            ))?;
        }
    }
    Ok(())
}

fn publish_cube_and_study_manifest(
    zarr_root: &Path,
    manifest: &ParametricCubeManifest,
) -> Result<(), CubeWriteError> {
    let cube_group = zarr_v3_group_metadata(json!({
        "schema": &manifest.cube_schema,
        "dataset_id": &manifest.dataset_id,
        "sweep_node_id": &manifest.sweep_node_id,
        "revision": manifest.revision,
        "status": manifest.status,
        "case_count": manifest.case_count,
        "k_count": manifest.k_count,
        "mode_count": manifest.mode_count,
        "completed_cases": manifest.completed_cases,
        "failed_cases": manifest.failed_cases,
        "pending_cases": manifest.pending_cases,
        "failed_case_indices": &manifest.failed_case_indices,
        "retained_mode_field_chunks": manifest.retained_mode_field_chunks,
        "field_retention": &manifest.field_retention,
        "invalidation_scope": &manifest.invalidation_scope,
        "state_policy": &manifest.state_policy,
        "has_tracking": manifest.has_tracking,
    }));
    write_json_atomic(
        zarr_root,
        &zarr_root.join(PARAMETRIC_CUBE_DIR).join(ROOT_ZARR_META),
        &cube_group,
    )?;
    write_json_atomic(zarr_root, &zarr_root.join(STUDY_MANIFEST_FILE), manifest)?;
    Ok(())
}

fn read_and_validate_manifest(zarr_root: &Path) -> Result<ParametricCubeManifest, CubeWriteError> {
    let root_meta: Value = read_json_file(&zarr_root.join(ROOT_ZARR_META))?;
    if root_meta.get("zarr_format").and_then(Value::as_u64) != Some(u64::from(ZARR_FORMAT_V3))
        || root_meta.get("node_type").and_then(Value::as_str) != Some("group")
    {
        return Err(CubeWriteError::CorruptStore(format!(
            "{} is not a valid Zarr v3 root group",
            zarr_root.join(ROOT_ZARR_META).display()
        )));
    }

    let cube_meta: Value =
        read_json_file(&zarr_root.join(PARAMETRIC_CUBE_DIR).join(ROOT_ZARR_META))?;
    let cube_attrs = cube_meta.get("attributes").ok_or_else(|| {
        CubeWriteError::CorruptStore("parametric_cube/zarr.json missing attributes".to_string())
    })?;
    if cube_attrs.get("schema").and_then(Value::as_str) != Some(PARAMETRIC_CUBE_SCHEMA_V1) {
        return Err(CubeWriteError::CorruptStore(format!(
            "parametric_cube/zarr.json schema mismatch (expected {PARAMETRIC_CUBE_SCHEMA_V1})"
        )));
    }

    let manifest: ParametricCubeManifest = read_json_file(&zarr_root.join(STUDY_MANIFEST_FILE))?;
    if manifest.schema != FULLMAG_STUDY_MANIFEST_SCHEMA_V1 {
        return Err(CubeWriteError::CorruptStore(format!(
            "unexpected study manifest schema '{}' (expected {FULLMAG_STUDY_MANIFEST_SCHEMA_V1})",
            manifest.schema
        )));
    }
    if manifest.cube_schema != PARAMETRIC_CUBE_SCHEMA_V1 {
        return Err(CubeWriteError::CorruptStore(format!(
            "unexpected cube schema '{}' (expected {PARAMETRIC_CUBE_SCHEMA_V1})",
            manifest.cube_schema
        )));
    }
    if cube_attrs.get("revision").and_then(Value::as_u64) != Some(manifest.revision) {
        return Err(CubeWriteError::CorruptStore(format!(
            "revision mismatch between parametric_cube/zarr.json and {STUDY_MANIFEST_FILE}"
        )));
    }
    if manifest.case_count == 0 || manifest.cases.len() != manifest.case_count {
        return Err(CubeWriteError::CorruptStore(format!(
            "manifest case slots ({}) do not match case_count ({})",
            manifest.cases.len(),
            manifest.case_count
        )));
    }
    if manifest.k_count == 0 {
        return Err(CubeWriteError::CorruptStore(
            "manifest k_count must be >= 1".to_string(),
        ));
    }
    if manifest.axes.is_empty() {
        return Err(CubeWriteError::CorruptStore(
            "manifest axes must not be empty".to_string(),
        ));
    }
    manifest
        .field_retention
        .validate()
        .map_err(CubeWriteError::CorruptStore)?;

    for (idx, axis) in manifest.axes.iter().enumerate() {
        validate_axis_name(&axis.name).map_err(|msg| {
            CubeWriteError::CorruptStore(format!("manifest axes[{idx}].name invalid: {msg}"))
        })?;
        validate_axis_name(&axis.array_name).map_err(|msg| {
            CubeWriteError::CorruptStore(format!(
                "manifest axes[{idx}].array_name invalid: {msg}"
            ))
        })?;
        if axis.components_per_entry == 0 {
            return Err(CubeWriteError::CorruptStore(format!(
                "manifest axes[{idx}].components_per_entry must be >= 1"
            )));
        }
        if axis.shape.is_empty()
            || axis.shape.contains(&0)
            || manifest.case_count % axis.shape[0] != 0
        {
            return Err(CubeWriteError::CorruptStore(format!(
                "manifest axes[{idx}].shape {:?} incompatible with case_count {}",
                axis.shape, manifest.case_count
            )));
        }
    }

    for (idx, slot) in manifest.cases.iter().enumerate() {
        if slot.case_index != idx {
            return Err(CubeWriteError::CorruptStore(format!(
                "manifest cases[{idx}].case_index is {}, expected {idx}",
                slot.case_index
            )));
        }
    }

    let mut expected = manifest.clone();
    expected.recompute_aggregates();
    if manifest.completed_cases != expected.completed_cases
        || manifest.failed_cases != expected.failed_cases
        || manifest.pending_cases != expected.pending_cases
        || manifest.failed_case_indices != expected.failed_case_indices
        || manifest.retained_mode_field_chunks != expected.retained_mode_field_chunks
        || manifest.status != expected.status
    {
        return Err(CubeWriteError::CorruptStore(
            "manifest aggregate counts/status do not match per-case slots".to_string(),
        ));
    }

    if let Some(ref expected_mesh) = manifest.nominal_mesh {
        let disk_mesh: NominalMeshIdentity =
            read_json_file(&zarr_root.join(NOMINAL_MESH_IDENTITY_REL))?;
        if &disk_mesh != expected_mesh {
            return Err(CubeWriteError::CorruptStore(
                "shared/nominal_mesh/mesh_identity.v1.json does not match study manifest"
                    .to_string(),
            ));
        }
    }

    Ok(manifest)
}

fn zarr_v3_group_metadata(attributes: Value) -> Value {
    json!({
        "zarr_format": ZARR_FORMAT_V3,
        "node_type": "group",
        "attributes": attributes,
    })
}

fn zarr_v3_array_metadata(
    shape: &[usize],
    chunk_shape: &[usize],
    data_type: &str,
    fill_value: Value,
    chunk_key_encoding_name: &str,
    chunk_key_separator: &str,
    attributes: Value,
) -> Value {
    let bytes_codec = if data_type == "uint8" {
        json!({ "name": "bytes" })
    } else {
        json!({ "name": "bytes", "configuration": { "endian": "little" } })
    };
    json!({
        "zarr_format": ZARR_FORMAT_V3,
        "node_type": "array",
        "shape": shape,
        "data_type": data_type,
        "chunk_grid": {
            "name": "regular",
            "configuration": {
                "chunk_shape": chunk_shape,
            }
        },
        "chunk_key_encoding": {
            "name": chunk_key_encoding_name,
            "configuration": {
                "separator": chunk_key_separator,
            }
        },
        "fill_value": fill_value,
        "codecs": [bytes_codec],
        "attributes": attributes,
    })
}

fn write_json_atomic<T: Serialize + ?Sized>(
    zarr_root: &Path,
    target_path: &Path,
    value: &T,
) -> Result<(), CubeWriteError> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|source| CubeWriteError::Json {
        path: target_path.to_path_buf(),
        source,
    })?;
    atomic_write_bytes(zarr_root, target_path, &bytes)
}

fn read_json_file<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, CubeWriteError> {
    let bytes = fs::read(path).map_err(|source| CubeWriteError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    serde_json::from_slice(&bytes).map_err(|source| CubeWriteError::Json {
        path: path.to_path_buf(),
        source,
    })
}

/// Write `bytes` atomically via `<zarr_root>/.staging/stage-<uuid>.tmp`,
/// `sync_all()`, `fs::rename`, and best-effort parent directory `sync_all()`.
fn atomic_write_bytes(
    zarr_root: &Path,
    target_path: &Path,
    bytes: &[u8],
) -> Result<(), CubeWriteError> {
    let parent = target_path.parent().ok_or_else(|| {
        CubeWriteError::InvalidSpecification(format!(
            "target path {} has no parent directory",
            target_path.display()
        ))
    })?;
    fs::create_dir_all(parent).map_err(|source| CubeWriteError::Io {
        path: parent.to_path_buf(),
        source,
    })?;

    let staging_dir = zarr_root.join(STAGING_DIR);
    fs::create_dir_all(&staging_dir).map_err(|source| CubeWriteError::Io {
        path: staging_dir.clone(),
        source,
    })?;

    let temp_path = staging_dir.join(format!("stage-{}.tmp", Uuid::new_v4().simple()));
    let write_result = (|| -> Result<(), CubeWriteError> {
        let mut file = File::create_new(&temp_path).map_err(|source| CubeWriteError::Io {
            path: temp_path.clone(),
            source,
        })?;
        file.write_all(bytes).map_err(|source| CubeWriteError::Io {
            path: temp_path.clone(),
            source,
        })?;
        file.sync_all().map_err(|source| CubeWriteError::Io {
            path: temp_path.clone(),
            source,
        })?;
        drop(file);

        fs::rename(&temp_path, target_path).map_err(|source| CubeWriteError::Io {
            path: target_path.to_path_buf(),
            source,
        })?;
        sync_directory(parent)?;
        Ok(())
    })();

    if write_result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    write_result
}

fn sync_directory(dir: &Path) -> Result<(), CubeWriteError> {
    #[cfg(unix)]
    {
        let handle = File::open(dir).map_err(|source| CubeWriteError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        match handle.sync_all() {
            Ok(()) => Ok(()),
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::InvalidInput | std::io::ErrorKind::Unsupported
                ) =>
            {
                Ok(())
            }
            Err(source) => Err(CubeWriteError::Io {
                path: dir.to_path_buf(),
                source,
            }),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

fn remove_if_exists(path: &Path) -> Result<(), CubeWriteError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(CubeWriteError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn cleanup_staging_dir(zarr_root: &Path) {
    let staging = zarr_root.join(STAGING_DIR);
    // `remove_dir` only succeeds when empty, so concurrent/unlinked files are never harmed.
    let _ = fs::remove_dir(staging);
}

fn encode_f64_le(values: &[f64]) -> Vec<u8> {
    let mut out = Vec::with_capacity(values.len() * 8);
    for v in values {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

fn decode_f64_le(bytes: &[u8]) -> Vec<f64> {
    bytes
        .chunks_exact(8)
        .map(|chunk| f64::from_le_bytes([
            chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7],
        ]))
        .collect()
}

fn encode_f32_le(values: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(values.len() * 4);
    for v in values {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

fn decode_f32_le(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(4)
        .map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
        .collect()
}

fn encode_i32_le(values: &[i32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(values.len() * 4);
    for v in values {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

fn decode_i32_le(bytes: &[u8]) -> Vec<i32> {
    bytes
        .chunks_exact(4)
        .map(|chunk| i32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
        .collect()
}

fn read_f64_array(path: &Path, expected_len: usize) -> Result<Vec<f64>, CubeWriteError> {
    let bytes = fs::read(path).map_err(|source| CubeWriteError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let expected_bytes = expected_len * 8;
    if bytes.len() != expected_bytes {
        return Err(CubeWriteError::CorruptStore(format!(
            "float64 chunk {} has {} bytes, expected {expected_bytes}",
            path.display(),
            bytes.len()
        )));
    }
    Ok(decode_f64_le(&bytes))
}

fn read_f64_array_or_fill(
    path: &Path,
    expected_len: usize,
    fill: f64,
) -> Result<Vec<f64>, CubeWriteError> {
    if !path.exists() {
        return Ok(vec![fill; expected_len]);
    }
    read_f64_array(path, expected_len)
}

fn read_i32_array_or_fill(
    path: &Path,
    expected_len: usize,
    fill: i32,
) -> Result<Vec<i32>, CubeWriteError> {
    if !path.exists() {
        return Ok(vec![fill; expected_len]);
    }
    let bytes = fs::read(path).map_err(|source| CubeWriteError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let expected_bytes = expected_len * 4;
    if bytes.len() != expected_bytes {
        return Err(CubeWriteError::CorruptStore(format!(
            "int32 chunk {} has {} bytes, expected {expected_bytes}",
            path.display(),
            bytes.len()
        )));
    }
    Ok(decode_i32_le(&bytes))
}

fn read_u8_array_or_fill(
    path: &Path,
    expected_len: usize,
    fill: u8,
) -> Result<Vec<u8>, CubeWriteError> {
    if !path.exists() {
        return Ok(vec![fill; expected_len]);
    }
    let bytes = fs::read(path).map_err(|source| CubeWriteError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    if bytes.len() != expected_len {
        return Err(CubeWriteError::CorruptStore(format!(
            "uint8 chunk {} has {} bytes, expected {expected_len}",
            path.display(),
            bytes.len()
        )));
    }
    Ok(bytes)
}
