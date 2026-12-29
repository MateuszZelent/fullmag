//! Synchronous ABI in native/include/fullmag_fem_lagrange_p2.h.
#[repr(C)]
pub struct Request {
    pub struct_size: u32,
    pub max_steps: u32,
    pub max_refinements: u32,
    pub nodes: u64,
    pub cells: u64,
    pub exterior_faces: u64,
    pub budget_bytes: u64,
    pub xyz_m: *const f64,
    pub m: *const f64,
    pub tet10: *const u32,
    pub magnetic_cell: *const u8,
    pub dirichlet: *const u8,
    pub exterior_tri6: *const u32,
    pub robin_beta_per_m: f64,
    pub ms: f64,
    pub exchange: f64,
    pub gamma_b: f64,
    pub alpha: f64,
    pub bias_t: [f64; 3],
    pub drive_t: [f64; 3],
    pub frequency_hz: f64,
    pub torque_tolerance_apm: f64,
    pub rf_rtol: f64,
    pub poisson_rtol: f64,
    pub user: *mut std::ffi::c_void,
    pub cancel: Option<extern "C" fn(*mut std::ffi::c_void) -> bool>,
    pub progress: Option<extern "C" fn(*mut std::ffi::c_void, u32, f64, f64, *const f64, f64, f64, f64)>,
}

#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
pub struct Diagnostics {
    pub struct_size: u32,
    pub steps: u32,
    pub refinements: u32,
    pub mass_iterations: u32,
    pub active_nodes: u64,
    pub free_potential: u64,
    pub mixed_dofs: u64,
    pub peak_estimate_bytes: u64,
    pub factor_bytes: u64,
    pub factor_count: u64,
    pub energy_exchange_j: f64,
    pub energy_demag_j: f64,
    pub energy_zeeman_j: f64,
    pub volume_m3: f64,
    pub torque_apm: f64,
    pub initial_torque_apm: f64,
    pub initial_static_residual: f64,
    pub mass_residual: f64,
    pub static_residual: f64,
    pub poisson_residual: f64,
    pub rf_residual: f64,
    pub rf_rhs_norm: f64,
    pub mean_m: [f64; 3],
    pub mean_dm: [[f64; 2]; 3],
}

unsafe extern "C" {
    pub fn fullmag_fem_lagrange_available_v1() -> i32;
    pub fn fullmag_fem_lagrange_solve_v1(
        request: *const Request,
        diagnostics: *mut Diagnostics,
        m_out: *mut f64,
        dm_out: *mut f64,
        error: *mut std::ffi::c_char,
    ) -> i32;
}
