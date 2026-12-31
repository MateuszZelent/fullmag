//! Schemas for Time-Domain Zarr/HDF5 Trajectory Postprocessing.
//!
//! Covers metadata-first inspection of `.zarr` (v2/v3), `.zarr.zip`, and
//! `.h5`/`.hdf5` trajectories as well as GPU/CPU accelerated preprocessing,
//! slicing/striding/block-mean downsampling, Method 1/2 spectral FFT,
//! 2D/3D spatial mode extraction, 1D/2D/FEM dispersion, ALS baseline removal,
//! STFT, and topological core tracking.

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
pub struct PostprocessDeviceInfo {
    pub native_linked: bool,
    pub has_cuda: bool,
    pub has_cufft: bool,
    pub has_cublas: bool,
    pub has_cudss: bool,
    pub has_mkl_dfti: bool,
    pub has_openmp: bool,
    pub cpu_threads: u32,
    pub cuda_device_count: u32,
    pub total_vram_bytes: u64,
    pub free_vram_bytes: u64,
    pub device_name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct PostprocessComputeTelemetry {
    pub requested_device: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_device: Option<String>,
    pub executed_mode: String,
    pub backend_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_reason: Option<String>,
    pub estimated_vram_bytes: u64,
    pub free_vram_bytes: u64,
    pub usable_vram_bytes: u64,
    pub tile_count: u32,
    pub elapsed_ms: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TargetDiscretizationKind {
    Fdm,
    FdmMultilayer,
    FemNodal,
    SampleOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AnalysisTargetKind {
    #[default]
    #[serde(alias = "entire_domain")]
    EntireMagneticDomain,
    AllRecordedSamples,
    Ferromagnet,
    Region,
    CustomSelection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TargetCoordinateFrame {
    #[default]
    WorldCartesianM,
    ObjectLocalM,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TargetWeightRule {
    #[default]
    Auto,
    FdmUniformActiveMask,
    FemP1LumpedVolumeClipped,
    UniformAllRecordedSamples,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct PhysicalRoiBoxM {
    pub min_m: [f64; 3],
    pub max_m: [f64; 3],
    #[serde(default)]
    pub coordinate_frame: TargetCoordinateFrame,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_object_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct AnalysisTargetScope {
    #[serde(default)]
    pub kind: AnalysisTargetKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physical_roi_m: Option<PhysicalRoiBoxM>,
    #[serde(default)]
    pub coordinate_frame: TargetCoordinateFrame,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topology_fingerprint: Option<String>,
    #[serde(default)]
    pub weight_rule: TargetWeightRule,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_indices: Option<Vec<u32>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct TargetCatalogObjectEntry {
    pub object_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_id: Option<String>,
    pub active_sample_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds_min_m: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds_max_m: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_grid_shape: Option<[usize; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_cell_size_m: Option<[f64; 3]>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct TargetCatalogRegionEntry {
    pub region_id: String,
    pub object_id: String,
    pub name: String,
    pub active_sample_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds_min_m: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds_max_m: Option<[f64; 3]>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct TargetCatalogMethodSupport {
    pub operation: TrajectoryOperation,
    pub allowed_target_kinds: Vec<AnalysisTargetKind>,
    pub supports_index_roi: bool,
    pub supports_physical_roi: bool,
    pub supports_z_slice: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct TrajectoryTargetCatalog {
    pub discretization: TargetDiscretizationKind,
    pub domain_source: String,
    pub has_verified_magnetic_domain: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topology_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region_legend_fingerprint: Option<String>,
    pub coordinate_frame: TargetCoordinateFrame,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_m: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds_min_m: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds_max_m: Option<[f64; 3]>,
    pub total_sample_count: usize,
    pub magnetic_sample_count: usize,
    pub default_target_kind: AnalysisTargetKind,
    pub allowed_target_kinds: Vec<AnalysisTargetKind>,
    pub supports_index_roi: bool,
    pub supports_physical_roi: bool,
    pub supports_z_slice: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<TargetCatalogObjectEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub regions: Vec<TargetCatalogRegionEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub method_support: Vec<TargetCatalogMethodSupport>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct SimulationExecutionProvenance {
    pub discretization: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_device: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_device: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precision: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct ResolvedTargetScopeSummary {
    pub requested_scope: AnalysisTargetScope,
    pub discretization: TargetDiscretizationKind,
    pub domain_source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topology_fingerprint: Option<String>,
    pub total_sample_count: usize,
    pub active_sample_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intersected_element_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clipped_element_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_volume_m3: Option<f64>,
    pub weighting_rule: TargetWeightRule,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_bounds_min_m: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_bounds_max_m: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask_sha256: Option<String>,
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
    /// Source of the Zarr time scale. `assumed_1ps` indicates an unverified physical axis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_sampling_method: Option<String>,
    pub uniform_sampling: bool,
    pub nyquist_hz: f64,
    pub k_max_rad_per_m: f64,
    pub cell_size_m: [f64; 3],
    pub time_s_preview: Vec<f64>,
    pub mean_m_preview: [Vec<f64>; 3],
    /// Canonical `[nx, ny, nz]` spatial grid dimensions of `selected_array`.
    #[serde(default)]
    pub grid_shape: [usize; 3],
    /// Total number of time samples along axis 0 of `selected_array`.
    #[serde(default)]
    pub total_frames: usize,
    /// Detected storage axis order (e.g. `t_x_y_z_c`, `t_z_y_x_c`, `soa_t_c_cell`, `stage_2d`).
    #[serde(default)]
    pub axis_order: String,
    /// Estimated f64 memory footprint of the full selected array in bytes.
    #[serde(default)]
    pub estimated_full_bytes: u64,
    /// Current postprocessing hardware capabilities and CUDA VRAM budget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_info: Option<PostprocessDeviceInfo>,
    /// Verified target domain catalog (objects, regions, topology, allowed target kinds & ROI modes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_catalog: Option<TrajectoryTargetCatalog>,
    /// Simulation backend/device provenance recorded in the trajectory store (separate from analysis compute).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub simulation_provenance: Option<SimulationExecutionProvenance>,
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
    /// Subtract initial state `m(0)` and then remove temporal mean (mmpp `remove_static + remove_mean`).
    InitialAndMean,
    /// Subtract an external relaxation/equilibrium snapshot `m0` (`reference_m0_path`).
    ReferenceM0,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TrajectoryDetrend {
    #[default]
    None,
    Mean,
    Linear,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TrajectoryWindow {
    #[default]
    Hann,
    Hamming,
    BlackmanHarris,
    Kaiser,
    Tukey,
    Flattop,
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
    /// Sum power / extract full vector modes across all 3 Cartesian components `(mx, my, mz)`.
    All,
    MxMy,
    MxMz,
    MyMz,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TrajectoryFftMethod {
    /// Method 1: spatial average first, then FFT (`|FFT(<m(r, t)>_r)|^2`).
    #[default]
    CoherentMean,
    /// Method 2: per-cell FFT first, then spatial average of power (`<|FFT(m(r, t))|^2>_r`).
    /// Preserves antisymmetric/higher-order standing modes that cancel under spatial averaging.
    IncoherentPower,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TrajectoryOrthAvgMode {
    #[default]
    CoherentMagnetization,
    IncoherentPower,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TrajectoryFoldAgg {
    #[default]
    Sum,
    Max,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TrajectoryComputeDevice {
    #[default]
    Auto,
    Gpu,
    Cpu,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TrajectoryOperation {
    #[default]
    TemporalFft,
    #[serde(rename = "dispersion_1d", alias = "dispersion1d")]
    Dispersion1d,
    #[serde(rename = "dispersion_3d", alias = "dispersion3d")]
    Dispersion3d,
    Stft,
    CoreTracking,
}

fn default_zero_pad_factor() -> u8 {
    1
}

fn default_space_window() -> TrajectoryWindow {
    TrajectoryWindow::Rect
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
    /// Optional explicit frame index range `[frame_start, frame_end)` (overrides `t_start_s`/`t_end_s` when set).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_start: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_end: Option<usize>,
    #[serde(default)]
    pub baseline: TrajectoryBaseline,
    /// Optional path to an external equilibrium / post-relaxation trajectory or snapshot for `reference_m0`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_m0_path: Option<String>,
    #[serde(default)]
    pub detrend: TrajectoryDetrend,
    #[serde(default)]
    pub roi_crop_absorber: bool,
    /// Optional explicit 2D spatial crop `[x0, x1, y0, y1]` (half-open cell indices).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roi_box: Option<[usize; 4]>,
    /// Optional Z-layer range `[z0, z1)` (half-open cell indices).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub z_range: Option<[usize; 2]>,
    /// Optional decimation strides `[st, sz, sy, sx]` (e.g. `[1, 1, 2, 2]` = `[::1, ::1, ::2, ::2]`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strides: Option<[usize; 4]>,
    /// Optional block-mean spatial downsampling target `[tz, ty, tx]` (e.g. `[1, 50, 50]` for fast draft FFT).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub downsample_shape: Option<[usize; 3]>,
    #[serde(default)]
    pub window: TrajectoryWindow,
    /// Optional window shape parameter (Kaiser `beta`, default `6.0`; Tukey `alpha`, default `0.5`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_param: Option<f64>,
    /// Explicitly zero the 0 Hz (DC) frequency bin after FFT.
    #[serde(default)]
    pub remove_dc_bin: bool,
    /// Optional frequency band cutoff `[f_min_hz, f_max_hz]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub f_min_hz: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub f_max_hz: Option<f64>,
    #[serde(default = "default_zero_pad_factor")]
    pub zero_pad_factor: u8,
    #[serde(default)]
    pub component: TrajectoryComponent,
    #[serde(default)]
    pub fft_method: TrajectoryFftMethod,
    #[serde(default)]
    pub operation: TrajectoryOperation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis_angle_deg: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_frequency_hz: Option<f64>,
    /// Signed [k] on the dispersion axis or [kx, ky] in rad/m for a single temporal FFT field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_wavevector_rad_per_m: Option<Vec<f64>>,
    /// Optional batch of focus frequencies for simultaneous multi-peak mode extraction.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub focus_frequencies_hz: Vec<f64>,
    /// When true, also return full 3D complex vector mode volumes (`mode_volumes_3d`).
    #[serde(default)]
    pub extract_mode_3d: bool,
    /// Spatial window applied before k-space FFT in dispersion transforms.
    #[serde(default = "default_space_window")]
    pub space_window: TrajectoryWindow,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_window_param: Option<f64>,
    /// Spatial zero-padding factor (`1`, `2`, `4`) for dispersion k-space interpolation.
    #[serde(default = "default_zero_pad_factor")]
    pub k_zero_pad_factor: u8,
    /// Orthogonal axis reduction mode for dispersion (`coherent_magnetization` or `incoherent_power`).
    #[serde(default)]
    pub orth_avg_mode: TrajectoryOrthAvgMode,
    /// Optional lattice period `a` in meters for 1st Brillouin zone folding `[-pi/a, +pi/a]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fold_period_m: Option<f64>,
    #[serde(default)]
    pub fold_agg: TrajectoryFoldAgg,
    /// Optional Asymmetric Least Squares (ALS / Tikhonov) background removal on output PSD / heatmap.
    #[serde(default)]
    pub apply_als_baseline: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub als_lambda: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub als_p: Option<f64>,
    /// Execution device policy (`auto` = GPU with automatic VRAM check & CPU fallback, `gpu`, `cpu`).
    #[serde(default)]
    pub compute_device: TrajectoryComputeDevice,
    /// Optional VRAM budget cap in MiB for GPU execution / testing VRAM fallback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vram_budget_mb: Option<u64>,
    #[serde(default)]
    pub persist_to_results: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stft_window_samples: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stft_hop_samples: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub absorber_margin_cells: Option<usize>,
    /// Explicit domain/object/region/physical-ROI target scope applied BEFORE computation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_scope: Option<AnalysisTargetScope>,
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
    /// Signed [k] on the dispersion axis or [kx, ky] in rad/m for a single temporal FFT field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_wavevector_rad_per_m: Option<Vec<f64>>,
    /// Effective spatial cell spacing `[dx, dy, dz]` in meters after striding/downsampling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cell_size_m: Option<[f64; 3]>,
    /// Component channel represented by this 2D slice (`mx`, `my`, `mz`, `transverse`, `all`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component: Option<String>,
    /// Equilibrium magnetization unit vector `m0` estimated from the ROI initial frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub m0_dir: Option<[f64; 3]>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct TrajectoryModeVolume3D {
    pub focus_frequency_hz: f64,
    /// Signed [k] on the dispersion axis or [kx, ky] in rad/m for a single temporal FFT field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_wavevector_rad_per_m: Option<Vec<f64>>,
    pub nx: usize,
    pub ny: usize,
    pub nz: usize,
    pub cell_size_m: [f64; 3],
    /// Ordered list of extracted components (e.g. `["mx", "my", "mz"]` or `["mz"]`).
    pub components: Vec<String>,
    /// Flattened `[((iz * ny + iy) * nx + ix) * n_comp + ch]` real part.
    pub re: Vec<f64>,
    /// Flattened `[((iz * ny + iy) * nx + ix) * n_comp + ch]` imaginary part.
    pub im: Vec<f64>,
    /// Equilibrium magnetization unit vector `m0` estimated from the ROI initial frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub m0_dir: Option<[f64; 3]>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_volumes_3d: Option<Vec<TrajectoryModeVolume3D>>,
    /// The spatial carrier is canonical FEM nodes. Use the binary FEM mode resource at a selected peak.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fem_nodal: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folded_k_axis_rad_per_m: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folded_heatmap_2d: Option<TrajectoryHeatmap2D>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_grid_shape: Option<[usize; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_cell_size_m: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_nt: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub als_baseline: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compute_telemetry: Option<PostprocessComputeTelemetry>,
    /// Resolved target domain scope, active DOF count, FEM volume/clipping counts, and weighting rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_target: Option<ResolvedTargetScopeSummary>,
    /// Simulation execution provenance recorded in the trajectory store (separate from analysis compute).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub simulation_provenance: Option<SimulationExecutionProvenance>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct FemDispersionRequest {
    pub n_nodes: usize,
    pub n_freq: usize,
    pub n_components: usize,
    /// Flattened `[n_nodes * 3]` Cartesian coordinates `(x, y, z)` in meters.
    pub positions_m: Vec<f64>,
    /// Optional nodal weights `[n_nodes]` (uniform `1 / n_nodes` when omitted).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weights: Option<Vec<f64>>,
    /// Flattened `[n_k * 3]` wavevectors `(kx, ky, kz)` in rad/m.
    pub k_vectors_rad_per_m: Vec<f64>,
    /// Flattened `[n_components * n_nodes * n_freq]` complex temporal spectra.
    pub spectra_re: Vec<f64>,
    pub spectra_im: Vec<f64>,
    #[serde(default)]
    pub compute_device: TrajectoryComputeDevice,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vram_budget_mb: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct FemDispersionResponse {
    /// Flattened `[n_freq * n_k]` dispersion intensity `S(f, k)`.
    pub power_fk: Vec<f64>,
    pub shape: [usize; 2],
    pub compute_telemetry: PostprocessComputeTelemetry,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct AlsBaselineRequest {
    pub rows: usize,
    pub cols: usize,
    pub values: Vec<f64>,
    #[serde(default = "default_als_lambda")]
    pub lambda: f64,
    #[serde(default = "default_als_p")]
    pub p_asymmetry: f64,
    #[serde(default = "default_als_iterations")]
    pub n_iterations: u32,
    #[serde(default)]
    pub compute_device: TrajectoryComputeDevice,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vram_budget_mb: Option<u64>,
}

fn default_als_lambda() -> f64 {
    1.0e4
}

fn default_als_p() -> f64 {
    0.01
}

fn default_als_iterations() -> u32 {
    10
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct AlsBaselineResponse {
    pub baseline: Vec<f64>,
    pub corrected: Vec<f64>,
    pub shape: [usize; 2],
    pub compute_telemetry: PostprocessComputeTelemetry,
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
