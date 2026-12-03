//! Schemas for Time-Domain Zarr/HDF5 Trajectory Postprocessing.
//!
//! Covers metadata-first inspection of `.zarr` (v2/v3), `.zarr.zip`, and
//! `.h5`/`.hdf5` trajectories as well as interactive preprocessing and
//! spectral/dispersion/STFT/topological transforms.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TrajectoryFormat {
    ZarrV2,
    ZarrV3,
    ZarrZip,
    Hdf5,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct TrajectoryFileSummary {
    pub path: String,
    pub name: String,
    pub format: TrajectoryFormat,
    pub size_bytes: u64,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified_unix_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct TrajectoryListResponse {
    pub trajectories: Vec<TrajectoryFileSummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scanned_roots: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct TrajectoryInspectRequest {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub array_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct TrajectoryArrayInfo {
    pub name: String,
    pub shape: Vec<usize>,
    pub chunks: Vec<usize>,
    pub dtype: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct TrajectoryInspectResponse {
    pub format: TrajectoryFormat,
    pub path: String,
    pub selected_array: String,
    pub arrays: Vec<TrajectoryArrayInfo>,
    pub dt_s: f64,
    pub uniform_sampling: bool,
    pub nyquist_hz: f64,
    pub k_max_rad_per_m: f64,
    pub cell_size_m: [f64; 3],
    pub time_s_preview: Vec<f64>,
    pub mean_m_preview: [Vec<f64>; 3],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct TrajectoryFrameRequest {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub array_name: Option<String>,
    pub frame_index: usize,
    /// Optional upper bound on returned spatial cells (defaults to 262,144).
    /// Larger 3D grids are uniformly strided along spatial axes to stay responsive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_cells: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct TrajectoryFrameResponse {
    pub format: TrajectoryFormat,
    pub path: String,
    pub selected_array: String,
    pub frame_index: usize,
    pub total_frames: usize,
    pub time_s: f64,
    pub dt_s: f64,
    /// `[nx, ny, nz]` dimensions of the returned (possibly strided) spatial grid.
    pub grid_shape: [usize; 3],
    /// `[nx, ny, nz]` dimensions of the source array before any downsampling stride.
    pub source_grid_shape: [usize; 3],
    /// Spatial cell spacing `[dx, dy, dz]` in meters (scaled by stride when downsampled).
    pub cell_size_m: [f64; 3],
    /// Global spatially averaged magnetization `[mx, my, mz]` across the full source frame.
    pub mean_m: [f64; 3],
    /// Flattened interleaved `[mx, my, mz, ...]` vectors of length `nx * ny * nz * 3`,
    /// indexed in canonical z-major order `((iz * ny + iy) * nx + ix) * 3`.
    pub vectors: Vec<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TrajectoryBaseline {
    #[default]
    Initial,
    Mean,
    Raw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TrajectoryWindow {
    #[default]
    Hann,
    BlackmanHarris,
    Kaiser,
    Rect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TrajectoryComponent {
    Mx,
    My,
    #[default]
    Mz,
    Transverse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TrajectoryOperation {
    #[default]
    TemporalFft,
    Dispersion1d,
    Dispersion3d,
    Stft,
    CoreTracking,
}

fn default_zero_pad_factor() -> u8 {
    1
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct TrajectoryPipelineSpec {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub array_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t_start_s: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t_end_s: Option<f64>,
    #[serde(default)]
    pub baseline: TrajectoryBaseline,
    #[serde(default)]
    pub roi_crop_absorber: bool,
    /// Optional explicit 2D spatial crop `[x0, x1, y0, y1]` (half-open cell indices).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roi_box: Option<[usize; 4]>,
    #[serde(default)]
    pub window: TrajectoryWindow,
    #[serde(default = "default_zero_pad_factor")]
    pub zero_pad_factor: u8,
    #[serde(default)]
    pub component: TrajectoryComponent,
    #[serde(default)]
    pub operation: TrajectoryOperation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis_angle_deg: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_frequency_hz: Option<f64>,
    #[serde(default)]
    pub persist_to_results: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stft_window_samples: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stft_hop_samples: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub absorber_margin_cells: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct TrajectorySpectralPeak {
    pub frequency_hz: f64,
    pub power: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fwhm_hz: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub q_factor: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct TrajectoryHeatmap2D {
    /// Row-major flattened values of length `shape[0] * shape[1]`.
    pub values: Vec<f64>,
    /// `[rows, cols]`.
    pub shape: [usize; 2],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct TrajectorySurface3D {
    /// Row-major flattened ridge frequencies in Hz of length `shape[0] * shape[1]`.
    pub values: Vec<f64>,
    /// `[nk1, nk2]`.
    pub shape: [usize; 2],
    /// Row-major iso-frequency contour slice `S(k1, k2, focus_frequency_hz)`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ifc_slice_values: Vec<f64>,
    pub focus_frequency_hz: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct TrajectoryModeSlice2D {
    /// Row-major `ny * nx` (index `y * nx + x`) amplitude `|m_tilde(x, y, f0)|`.
    pub amplitude: Vec<f64>,
    /// Row-major `ny * nx` (index `y * nx + x`) phase `arg(m_tilde(x, y, f0))` in radians `[-pi, pi]`.
    pub phase: Vec<f64>,
    pub nx: usize,
    pub ny: usize,
    pub focus_frequency_hz: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct TrajectoryCoreTrajectory {
    pub t_s: Vec<f64>,
    pub x_m: Vec<f64>,
    pub y_m: Vec<f64>,
    pub topological_charge: Vec<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gyrotropic_frequency_hz: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct TrajectoryPostprocessResult {
    pub cache_key: String,
    pub cached: bool,
    pub operation: TrajectoryOperation,
    pub frequencies_hz: Vec<f64>,
    pub psd: Vec<f64>,
    pub chi_real: Vec<f64>,
    pub chi_imag: Vec<f64>,
    pub peaks: Vec<TrajectorySpectralPeak>,
    pub k_axis_rad_per_m: Vec<f64>,
    pub k2_axis_rad_per_m: Vec<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heatmap_2d: Option<TrajectoryHeatmap2D>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface_3d_freq_hz: Option<TrajectorySurface3D>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_slice_2d: Option<TrajectoryModeSlice2D>,
    pub stft_times_s: Vec<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core_trajectory: Option<TrajectoryCoreTrajectory>,
    pub python_script: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persisted_artifact_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dt_s_effective: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n_fft: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub psd_unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amplitude_spectrum: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power_spectrum: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spectrum_quantity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_sampling_method: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct TrajectoryFolderScanRequest {
    pub folder_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recursive: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glob: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FolderScanMemberKind {
    Trajectory,
    RunDir,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct FolderScanMember {
    pub path: String,
    pub name: String,
    pub kind: FolderScanMemberKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<TrajectoryFormat>,
    pub size_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified_unix_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sweep_value: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sweep_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discretization: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct DetectedSweepParameter {
    pub name: String,
    pub unit: String,
    pub source: String,
    pub values: Vec<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct TrajectoryFolderScanResponse {
    pub root_path: String,
    pub members: Vec<FolderScanMember>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detected_sweep: Option<DetectedSweepParameter>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}
