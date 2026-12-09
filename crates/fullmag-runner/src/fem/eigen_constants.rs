/// Numerical Gamma routing threshold in SI, matching the FEM planner.
pub(super) const GAMMA_K_TOLERANCE_RAD_PER_M: f64 = 1.0e-12;
pub(super) const FLOQUET_DYNAMIC_DEMAG_UNSUPPORTED: &str = "dynamic demag for Floquet periodic FEM requires the validated native CPU Poisson-airbox provider (full_2x2, nonzero-k, shared-domain airbox); unsupported combinations must disable demag or use a qualified reference lane.";
pub(super) const NATIVE_CPU_MODAL_WINDOW_SOLVER_KIND: &str =
    "slepc_multi_shift_invert_production_cpu_dense";
pub(super) const NATIVE_GPU_MODAL_SHARED_DOMAIN_SOLVER_KIND: &str = "gpu_modal_device_krylov";
pub(super) const NATIVE_GPU_K0_KITTEL_SOLVER_KIND: &str = "gpu_dense_k0_macrospin_modal_eigen";
pub(super) const PERIODIC_TANGENT_TRANSPORT_TOLERANCE: f64 = 1.0e-8;
pub(super) const TANGENT_FRAME_IDENTITY_TOLERANCE: f64 = PERIODIC_TANGENT_TRANSPORT_TOLERANCE;
pub(super) const MODAL_LINEARIZATION_TERM_EXCHANGE: u32 = 1 << 0;
pub(super) const MODAL_LINEARIZATION_TERM_FIELD: u32 = 1 << 1;
pub(super) const MODAL_LINEARIZATION_TERM_ANISOTROPY: u32 = 1 << 2;
pub(super) const MODAL_LINEARIZATION_TERM_DMI: u32 = 1 << 3;
pub(super) const MODAL_LINEARIZATION_TERM_DEMAG: u32 = 1 << 4;
pub(super) const MODAL_LINEARIZATION_TERM_SURFACE_ANISOTROPY: u32 = 1 << 5;
#[allow(dead_code)]
pub(super) const MODAL_LINEARIZATION_TERM_IEC: u32 = 1 << 6;
pub(super) const MODAL_LINEARIZATION_TERM_DAMPING: u32 = 1 << 7;
pub(super) const MODAL_INTERACTIONS_FLAG_LOCAL_ROBIN: u32 = 1 << 0;
pub(super) const MODAL_INTERACTIONS_FLAG_HAS_ROBIN_ORIGIN: u32 = 1 << 1;
#[allow(dead_code)]
pub(super) const MODAL_INTERACTIONS_FLAG_DAMPING_PERTURBATIVE_FIRST_ORDER: u32 = 1 << 2;
pub(super) const MODAL_INTERACTIONS_FLAG_ENFORCE_STATIC_DEMAG_P1_TORQUE: u32 = 1 << 3;
#[allow(dead_code)]
pub(super) const MODAL_INTERACTIONS_FLAG_CONSISTENT_STATIC_EXCHANGE: u32 = 1 << 4;
pub(super) const MODAL_INTERACTIONS_FLAG_DTN_ROBIN_STATIC_PURE_NEUMANN: u32 = 1 << 5;
pub(super) const MODAL_INTERACTIONS_FLAG_POTENTIAL_ORDER_P2: u32 = 1 << 6;
pub(super) const MODAL_INTERACTIONS_FLAG_POTENTIAL_ORDER_P1: u32 = 1 << 7;
pub(super) const MODAL_INTERACTIONS_FLAG_LUMPED_NODAL_LLG: u32 = 1 << 8;
pub(crate) const SHARED_DOMAIN_K0_RUNTIME_UNAVAILABLE_REASON: &str =
    "k0_poisson_airbox_real_fem_assembly_unavailable";
pub(super) const SHARED_DOMAIN_K0_RUNTIME_UNAVAILABLE_DETAIL: &str =
    "shared-domain A_qq must be assembled by the native MFEM magnetic operator and bound to a non-null certificate_binding_v6 producer; runner-owned assembly is forbidden";
