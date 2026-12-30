//! Session-independent FDM Bloch analysis resources. Complex fields use FMVP v2.
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
pub enum FdmBlochRoute {
    #[serde(rename = "GXMYG")]
    Gxmyg,
    #[serde(rename = "GX")]
    Gx,
    #[serde(rename = "GY")]
    Gy,
    #[serde(rename = "GXMG")]
    Gxmg,
    G,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FdmBlochRequest {
    /// Absolute server path of a completed Fullmag FDM equilibrium Zarr bundle.
    pub path: String,
    pub route: FdmBlochRoute,
    /// Number of intervals on each path segment.
    #[schema(minimum = 1, maximum = 16, default = 2)]
    pub intervals: u32,
    /// Lowest positive frequencies per point, up to 256 modes across the path.
    #[schema(minimum = 1, maximum = 32, default = 4)]
    pub count: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FdmBlochState {
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FdmBlochJob {
    pub job_id: String,
    pub state: FdmBlochState,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<FdmBlochResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FdmBlochResult {
    pub grid: [u32; 3],
    pub cell_m: [f64; 3],
    pub m0_dir: [f64; 3],
    pub source_hash: String,
    pub max_residual: f64,
    pub samples: Vec<FdmBlochSample>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FdmBlochSample {
    pub sample_index: u32,
    pub sample_id: String,
    pub label: String,
    pub k_vector_rad_per_m: [f64; 3],
    pub modes: Vec<FdmBlochMode>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FdmBlochMode {
    pub mode_index: u32,
    pub branch_id: String,
    pub frequency_hz: f64,
    pub residual: f64,
    pub overlap: f64,
    pub quantity_id: String,
}
