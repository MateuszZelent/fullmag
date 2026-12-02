#pragma once

/*
 * FEM GPU mechanical state, DeviceCsrTriple (strictly WITHOUT w_a nodal volume
 * factor!), transactional pre-step snapshot/rollback buffers, and runtime
 * orchestrator for bidirectional magnetoelastic coupling on CUDA GPUs.
 *
 * Implements 04-implementacja-numeryczna-fem-cudss-mkl-mpi.md §2.3 & §4.1-4.2:
 *   - GPU-resident state: u, v, a, f_mel, f_ext, f_prev, pml_psi, pml_p_v,
 *     mech_vertex_to_parent, fm_vertex_to_mech
 *   - DeviceCsrTriple: G_x, G_y, G_z and GT_x, GT_y, GT_z with exact variational
 *     adjoint H_mel = -(1/(mu0 Ms w_a)) dE_mel/dm_a and f_mel = -sum G_beta^T Sigma^mag
 *     (strictly NO erroneous w_a factor!)
 *   - Zero hot-loop compute H2D / D2H / host sync
 *   - Transactional GPU D2D snapshot/rollback for adaptive RK & PGBB/NCG trials
 *   - Supports both GpuElasticCudssSolver (direct + Frozen-Factor PCG) and
 *     HypreElasticDeviceSolver + CeedElasticOperator (Dual-Path GPU BoomerAMG)
 */

#include "core/fem_elastic_material_bond.hpp"
#include "core/fem_mechanical_mesh.hpp"
#include "core/fem_mechanical_solver_policy.hpp"
#include "cpu/mfem/mechanics/absorbers_drives_fdt.hpp"
#include "cpu/mfem/mechanics/elastic_operators.hpp"
#include "fullmag_fem.h"
#if FULLMAG_HAS_CUDA_RUNTIME
#include "gpu/cuda/mechanics/ceed_elastic_operator.hpp"
#include "gpu/cuda/mechanics/cudss_elastic_solver.hpp"
#include "gpu/cuda/mechanics/hypre_elastic_device_solver.hpp"
#include <cuda_runtime.h>
#endif

#include <array>
#include <cstdint>
#include <memory>
#include <string>
#include <unordered_map>
#include <vector>

namespace fullmag::fem {

struct Context;
struct TransferAudit;
struct FemGpuComponentField;

// Canonical ABI v1 wire aliases matching core/fem_mechanical_solver_policy.hpp
constexpr uint32_t kFemMechModeNone = kFemMechModeDisabled;
constexpr uint32_t kFemMechModeElastodynamics = kFemMechModeElastodynamic;
constexpr uint32_t kFemMechTimeSchemeQuasistatic = kFemMechSchemeQuasistatic;
constexpr uint32_t kFemMechTimeSchemeGeneralizedAlpha = kFemMechSchemeGeneralizedAlpha;
constexpr uint32_t kFemMechTimeSchemeCentralDifference = kFemMechSchemeCentralDifference;
constexpr uint32_t kFemMechTimeSchemeTangentPlaneImex = kFemMechSchemeTangentPlaneImex;
constexpr uint32_t kFemMechLinearSolverAuto = kFemMechSolverAuto;
constexpr uint32_t kFemMechLinearSolverCudssDirect = kFemMechSolverCudssDirect;
constexpr uint32_t kFemMechLinearSolverMklPardiso = kFemMechSolverMklPardiso;
constexpr uint32_t kFemMechLinearSolverMumps = kFemMechSolverMumps;
constexpr uint32_t kFemMechLinearSolverCeedHyprePcgAmg = kFemMechSolverHypreBoomerAmg;
constexpr uint32_t kFemMechBcPeriodic = 6u;

/// Compact POD material parameters stored on GPU for DeviceCsrTriple & field reconstruction.
struct DeviceMelMaterial {
    uint32_t mel_kind = 0u; // 0=None, 1=Cubic, 2=Isotropic, 3=Hexagonal
    uint32_t include_rotation = 0u;
    double b1 = 0.0;
    double b2 = 0.0;
    double b3 = 0.0;
    double b4 = 0.0;
    double ms = 0.0;
    double ku1 = 0.0;
    double ku2 = 0.0;
    double kc1 = 0.0;
    double easy_axis[3]{0.0, 0.0, 1.0};
    double R_cryst_to_lab[9]{1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0};
    double C21[21]{}; // symmetric upper-triangle lab stiffness (for reconstruction)
    double rho = 0.0;
};

/// Compact POD temporal waveform descriptor on GPU for pre-assembled spatial drive basis vectors.
struct DeviceAcousticDriveSpec {
    uint32_t drive_kind = 0u; // 1=IDT (.cos()), 2=PicosecondLaser (tau_rise/tau_cool), 3=Harmonic, 4=StaticLoad
    uint32_t env_kind = 0u;   // 0=None, 1=Constant, 2=Sinusoidal, 3=Pulse, 4=PiecewiseLinear, 5=Sinc, 6=Tabulated
    uint32_t interp_mode = 0u;
    uint32_t extrap_mode = 0u;
    double freq_hz = 0.0;
    double phase_rad = 0.0;
    double t0_s = 0.0;
    double tau_rise_s = 0.0;
    double tau_cool_s = 0.0;
    double env_params[4]{0.0, 0.0, 0.0, 0.0};
    int tab_offset = 0;
    int tab_count = 0;
};

/// DeviceCsrTriple: G_x, G_y, G_z (n_rows x n_mech_scalar_dofs) and their exact transposes
/// GT_x, GT_y, GT_z (n_mech_scalar_dofs x n_rows).
/// Row r corresponds to a (homogeneous FM region, FM vertex) pair so multi-material FM1/FM2
/// interfaces preserve the exact discrete variational adjoint!
/// CRITICAL: f_mel uses GT * Sigma^mag STRICTLY WITHOUT any nodal volume factor w_a!
struct MechDeviceCsrTriple {
    int n_rows = 0;
    int n_mech_scalar_dofs = 0;
    int nnz = 0;

    // Forward CSR G_beta[r, j] = integral_{Omega_r} psi_a * d_beta phi_j dV [m^2]
    int *d_G_offsets = nullptr;
    int *d_G_cols = nullptr;
    double *d_Gx_val = nullptr;
    double *d_Gy_val = nullptr;
    double *d_Gz_val = nullptr;

    // Exact transpose CSR (G_beta^T)[j, r]
    int *d_GT_offsets = nullptr;
    int *d_GT_cols = nullptr;
    double *d_GTx_val = nullptr;
    double *d_GTy_val = nullptr;
    double *d_GTz_val = nullptr;

    // Row metadata (length n_rows)
    int *d_row_parent_node = nullptr;
    int *d_row_mat_idx = nullptr;
    double *d_row_w = nullptr;     // w_a^{(r)} [m^3] (used ONLY for grad_u = (1/w)*G*u and E_mel = sum w*e)
    double *d_row_inv_w = nullptr; // 1.0 / w_a^{(r)} [m^-3]

    // Parent nodal magnetic factor: 1.0 / (mu0 * Ms_a * w_a_parent) (length n_parent_nodes)
    int n_parent_nodes = 0;
    double *d_parent_inv_mu0_ms_w = nullptr;

    // Materials table on GPU
    int n_materials = 0;
    DeviceMelMaterial *d_materials = nullptr;

    // Pre-allocated scratch buffers (length 9*n_rows and n_rows)
    double *d_row_sigma9 = nullptr;
    double *d_row_energy = nullptr;

    void release() noexcept;
    ~MechDeviceCsrTriple() { release(); }
    MechDeviceCsrTriple() = default;
    MechDeviceCsrTriple(const MechDeviceCsrTriple &) = delete;
    MechDeviceCsrTriple &operator=(const MechDeviceCsrTriple &) = delete;
};

namespace mechanics {
using DeviceCsrTriple = MechDeviceCsrTriple;
}

/// GPU-resident ADE-CFS-PML state & element tables (for zero-H2D hot-loop PML execution).
struct DeviceAdeCfsPmlData {
    bool enabled = false;
    int n_pml_elems = 0;
    int n_total_qpts = 0;
    int max_elem_dofs = 0; // max scalar DOFs per PML element (e.g. 4 for Tet4, 6 for Prism6, 10 for Tet10)
    int n_vdofs = 0;

    // Per-element indexing: [n_pml_elems]
    int *d_elem_ndofs = nullptr;
    int *d_elem_vdofs = nullptr;     // [n_pml_elems * max_elem_dofs * 3]
    int *d_elem_q_offset = nullptr;
    int *d_elem_nq = nullptr;
    double *d_elem_C21 = nullptr;    // [n_pml_elems * 21]

    // Per-qp geometry & PML profile: [n_total_qpts]
    double *d_q_dshape = nullptr;    // [n_total_qpts * max_elem_dofs * 3] physical dN_a/dx_j
    double *d_q_w_detJ = nullptr;    // [n_total_qpts]
    double *d_q_d = nullptr;         // [n_total_qpts * 3]
    double *d_q_kappa = nullptr;     // [n_total_qpts * 3]
    double *d_q_alpha = nullptr;     // [n_total_qpts * 3]

    // Per-DOF inertia memory parameters: [n_vdofs]
    double *d_dof_d_alpha_m = nullptr; // d_a * alpha_a * m_L_a
    double *d_dof_d = nullptr;
    double *d_dof_alpha = nullptr;

    // Mutable GPU state & transactional snapshot buffers
    double *d_psi_q = nullptr;       // [n_total_qpts * 9]
    double *d_p_v = nullptr;         // [n_vdofs]
    double *d_snap_psi_q = nullptr;
    double *d_snap_p_v = nullptr;
    // Dedicated Generalized-alpha 3-pass PML save buffers (independent of RK snapshot!)
    double *d_ga_psi_save = nullptr;
    double *d_ga_pv_save = nullptr;

    void release() noexcept;
    ~DeviceAdeCfsPmlData() { release(); }
    DeviceAdeCfsPmlData() = default;
    DeviceAdeCfsPmlData(const DeviceAdeCfsPmlData &) = delete;
    DeviceAdeCfsPmlData &operator=(const DeviceAdeCfsPmlData &) = delete;
};

/// GPU-resident quadrature FDT Langevin thermal noise tables (Philox cuRAND on GPU!).
struct DevicePhiloxFdtData {
    bool enabled = false;
    double temperature_k = 0.0;
    uint64_t rng_seed = 0x9e3779b97f4a7c15ull;
    uint64_t step_counter = 0ull;
    uint64_t snap_step_counter = 0ull;

    int n_elems = 0;
    int n_total_qpts = 0;
    int max_elem_dofs = 0;
    int *d_elem_ndofs = nullptr;
    int *d_elem_vdofs = nullptr;   // [n_elems * max_elem_dofs * 3]
    int *d_elem_q_offset = nullptr;
    int *d_elem_nq = nullptr;
    double *d_elem_mass_coeff = nullptr; // sqrt(eta_m * rho) per element
    double *d_elem_L_kv = nullptr;       // [n_elems * 36] row-major 6x6 PSD sqrt of eta_lab
    uint8_t *d_elem_has_kv = nullptr;
    double *d_q_shape = nullptr;         // [n_total_qpts * max_elem_dofs]
    double *d_q_dshape = nullptr;        // [n_total_qpts * max_elem_dofs * 3]
    double *d_q_w_detJ = nullptr;        // [n_total_qpts]

    void release() noexcept;
    ~DevicePhiloxFdtData() { release(); }
    DevicePhiloxFdtData() = default;
    DevicePhiloxFdtData(const DevicePhiloxFdtData &) = delete;
    DevicePhiloxFdtData &operator=(const DevicePhiloxFdtData &) = delete;
};

/// GPU-resident submesh vertex reconstruction tables (maps DOFs/elements -> n_mech_vertices!).
struct DeviceFieldReconData {
    int n_mech_vertices = 0;
    int n_elems = 0;
    int max_elem_verts = 0;
    int max_elem_dofs = 0;
    int *d_elem_nverts = nullptr;
    int *d_elem_verts = nullptr;       // [n_elems * max_elem_verts]
    int *d_elem_ndofs = nullptr;
    int *d_elem_vdofs = nullptr;       // [n_elems * max_elem_dofs * 3]
    double *d_elem_dshape_c = nullptr; // [n_elems * max_elem_dofs * 3] dN/dx at element centroid
    double *d_elem_vol = nullptr;      // [n_elems]
    int *d_elem_mat_idx = nullptr;     // [n_elems]
    double *d_vert_vol_inv = nullptr;  // [n_mech_vertices]
    int *d_vert_parent = nullptr;      // [n_mech_vertices] -> parent node index (for m lookup)
    uint8_t *d_vert_is_fm = nullptr;   // [n_mech_vertices]

    // Pre-allocated output buffers on GPU for all 9 mechanical fields
    double *d_out_eps6 = nullptr;
    double *d_out_sigma6 = nullptr;
    double *d_out_eden_el = nullptr;
    double *d_out_eden_mel = nullptr;
    double *d_out_eden_kin = nullptr;
    double *d_out_omega3 = nullptr;
    double *d_out_sigma_rot3 = nullptr;

    void release() noexcept;
    ~DeviceFieldReconData() { release(); }
    DeviceFieldReconData() = default;
    DeviceFieldReconData(const DeviceFieldReconData &) = delete;
    DeviceFieldReconData &operator=(const DeviceFieldReconData &) = delete;
};

/// GPU-resident Melcher O(omega^2) rotational stiffness K_rot(m) and exact-quadrature
/// rotational RHS/adjoint table (supports both p_u = 1 and p_u = 2 + oblique roller Q-frame!).
struct DeviceKrotTable {
    bool enabled = false;
    int n_fm_elems = 0;
    int n_total_qpts = 0;
    int max_elem_verts = 0;
    int max_elem_dofs = 0;
    int *d_elem_nverts = nullptr;
    int *d_elem_ndofs = nullptr;
    int *d_elem_mat_idx = nullptr;
    int *d_elem_parent_verts = nullptr; // [n_fm_elems * max_elem_verts]
    int *d_elem_sdofs = nullptr;        // [n_fm_elems * max_elem_dofs] (for roller Q9 lookup)
    int *d_elem_vdofs = nullptr;        // [n_fm_elems * max_elem_dofs * 3]
    int *d_elem_q_offset = nullptr;
    int *d_elem_nq = nullptr;
    double *d_q_mshape = nullptr;       // [n_total_qpts * max_elem_verts] linear vertex shape funcs for m
    double *d_q_dshape = nullptr;       // [n_total_qpts * max_elem_dofs * 3] physical dN/dx for u
    double *d_q_w_detJ = nullptr;       // [n_total_qpts]
    // Exact CSR scatter indices for (e, local_i, local_j) -> CSR index (-1 if absent)
    int *d_elem_lab_full_csr_idx = nullptr;     // [n_fm_elems * (3*max_elem_dofs)^2] -> lab base_csr
    int *d_elem_solver_lower_csr_idx = nullptr; // [n_fm_elems * (3*max_elem_dofs)^2] -> solver lower CSR
    int *d_elem_solver_full_csr_idx = nullptr;  // [n_fm_elems * (3*max_elem_dofs)^2] -> solver full CSR
    int lab_full_nnz = 0;
    int solver_lower_nnz = 0;
    int solver_full_nnz = 0;

    void release() noexcept;
    ~DeviceKrotTable() { release(); }
    DeviceKrotTable() = default;
    DeviceKrotTable(const DeviceKrotTable &) = delete;
    DeviceKrotTable &operator=(const DeviceKrotTable &) = delete;
};

/// Full FEM GPU bidirectional mechanics runtime embedded via opaque pointer in Context.
struct FemGpuMechanicsRuntime {
    bool active = false;
    uint32_t mode = kFemMechModeNone;
    uint32_t time_scheme = kFemMechTimeSchemeGeneralizedAlpha;
    uint32_t linear_solver_policy = kFemMechLinearSolverAuto;
    bool using_hypre_krylov_amg = false;
    bool strong_coupling_corrector = true;
    double rho_inf = 0.8;
    double mech_rel_tol = 1.0e-10;
    double mech_abs_tol = 1.0e-18;
    double dt_refactor_min_ratio = 0.80;
    double dt_refactor_max_ratio = 1.25;
    uint32_t max_frozen_pcg_iters = 12u;
    double cfl_max_dt_s = 0.0;
    bool cd_has_damping_remainder = false;

    int n_parent_nodes = 0;
    int n_mech_vertices = 0;
    int n_mech_scalar_dofs = 0;
    int n_vdofs = 0;

    // Host-side bijections & metadata (for airbox export & setup)
    std::vector<uint32_t> mech_vertex_to_parent;
    std::vector<int32_t> fm_vertex_to_mech;
    std::vector<uint8_t> essential_mask_host;            // rotated-frame essential mask (solvers)
    std::vector<uint8_t> dirichlet_lab_mask_host;        // lab-frame Dirichlet/cardinal mask (time steppers!)
    std::vector<uint8_t> oblique_roller_lock_count_host; // per scalar DOF: 0 (none), 1 or 2 (locked Q rows)
    std::vector<int> pin_dofs_host;
    int num_rbm = 0;
    bool has_oblique_roller = false;
    bool has_nonzero_dirichlet = false;

    // Persistent CPU setup artifacts kept for optional AMG rebuilds / metadata
    std::unique_ptr<MechanicalSubMeshSpace> mesh_space;
#if FULLMAG_HAS_MFEM_STACK
    std::unique_ptr<FemElasticOperators> cpu_ops;
#endif

    // GPU-resident state vectors (length n_vdofs, pre-allocated BEFORE hot loop!)
    double *d_u = nullptr;
    double *d_v = nullptr;
    double *d_a = nullptr;
    double *d_u_prev = nullptr;
    double *d_v_prev = nullptr;
    double *d_f_mel = nullptr;
    double *d_f_ext = nullptr;
    double *d_f_th = nullptr;
    double *d_f_prev = nullptr;
    double *d_u_dirichlet = nullptr;          // prescribed Dirichlet values (0 when homogeneous)
    double *d_lumped_mass = nullptr;
    double *d_lumped_damp = nullptr;
    uint8_t *d_ess_mask = nullptr;            // rotated-frame essential mask
    uint8_t *d_dirichlet_lab_mask = nullptr;  // lab-frame essential mask (NEVER oblique roller local DOF 0!)
    uint8_t *d_oblique_roller_lock_count = nullptr; // [n_mech_scalar_dofs]
    double *d_roller_Q9 = nullptr;            // [n_mech_scalar_dofs * 9] (identity if non-roller)

    // Work vectors (length n_vdofs, ZERO hot-loop malloc!)
    double *d_u_pred = nullptr;
    double *d_v_pred = nullptr;
    double *d_a_pred = nullptr;
    double *d_u_interp = nullptr;
    double *d_rhs = nullptr;
    double *d_du = nullptr;
    double *d_tmp1 = nullptr;
    double *d_tmp2 = nullptr;
    double *d_tmp3 = nullptr;
    double *d_v_half = nullptr;
    double *d_ga_r_static = nullptr;
    double *d_ga_u_trial = nullptr;
    double *d_ga_v_trial = nullptr;
    double *d_ga_f_tot = nullptr;

    // Transactional pre-step snapshot buffers on GPU (D2D copy ONLY!)
    double *d_snap_u = nullptr;
    double *d_snap_v = nullptr;
    double *d_snap_a = nullptr;
    double *d_snap_u_prev = nullptr;
    double *d_snap_v_prev = nullptr;
    double *d_snap_f_mel = nullptr;
    double *d_snap_f_prev = nullptr;
    double snap_step_t0_s = 0.0;
    double snap_step_t1_s = 0.0;
    bool has_snapshot = false;

    // PGBB/NCG primal-dual reference state on GPU (zero trial mutation!)
    double *d_pd_u0 = nullptr;
    double *d_pd_f0 = nullptr;
    double *d_pd_r0 = nullptr;
    double *d_pd_Krot0_u0 = nullptr;
    double *d_pd_u_trial = nullptr;
    double *d_pd_f_trial = nullptr;
    double *d_pd_r_trial = nullptr;
    double *d_pd_Krot_trial_val = nullptr;     // [base_csr.nnz] isolated trial K_rot(m_trial)
    double *d_pd_solver_lower_Krot0 = nullptr; // saved solver lower K_rot(m_0)
    double *d_pd_solver_full_Krot0 = nullptr;  // saved solver full K_rot(m_0)
    int pd_solver_lower_nnz = 0;
    int pd_solver_full_nnz = 0;
    bool pd_ref_valid = false;

    // Pre-assembled GPU acoustic drives & static loads
    int n_drives = 0;
    double *d_drive_spatial_basis = nullptr; // [n_drives * n_vdofs]
    DeviceAcousticDriveSpec *d_drive_specs = nullptr;
    double *d_drive_tab_times = nullptr;
    double *d_drive_tab_values = nullptr;
    double *d_static_load_vec = nullptr;     // [n_vdofs] (time-independent BodyForce / PrescribedStress)
    bool has_static_load = false;

    // GPU mapping arrays
    uint32_t *d_mech_vertex_to_parent = nullptr;
    int32_t *d_fm_vertex_to_mech = nullptr;

#if FULLMAG_HAS_CUDA_RUNTIME
    // GPU CSR operator for M, D, K SpMV (used by Central Diff, Gen-alpha RHS, energies & primal-dual!)
    UnionFullCsrDevice base_csr{};
    cusparseHandle_t spmv_handle = nullptr;
    cusparseSpMatDescr_t spmv_M = nullptr;
    cusparseSpMatDescr_t spmv_D = nullptr;
    cusparseSpMatDescr_t spmv_K = nullptr;
    cusparseSpMatDescr_t spmv_Krot = nullptr;
    cusparseSpMatDescr_t spmv_Krot_trial = nullptr;
    cusparseDnVecDescr_t spmv_vec_x = nullptr;
    cusparseDnVecDescr_t spmv_vec_y = nullptr;
    void *d_spmv_buf = nullptr;
    size_t spmv_buf_bytes = 0;
    cublasHandle_t cublas_handle = nullptr;
    double *d_one = nullptr;
    double *d_zero = nullptr;
    double *d_scalar_tmp = nullptr; // 8 doubles on device
    double *h_scalar_pinned = nullptr; // 8 pinned host doubles for control-scalar readbacks
#endif

    // Core GPU subsystems
    MechDeviceCsrTriple csr_triple{};
    DeviceAdeCfsPmlData pml{};
    DevicePhiloxFdtData fdt{};
    DeviceFieldReconData recon{};
    DeviceKrotTable krot_table{};
#if FULLMAG_HAS_CUDA_RUNTIME
    std::unique_ptr<GpuElasticCudssSolver> cudss_solver;
    std::unique_ptr<CeedElasticOperator> ceed_operator;
    std::unique_ptr<HypreElasticDeviceSolver> hypre_solver;
#endif

    // Active time interval for cubic Hermite stage interpolation & kinematic predictor
    double current_mech_time_s = 0.0;
    double snap_current_mech_time_s = 0.0;
    double step_t0_s = 0.0;
    double step_t1_s = 0.0;
    bool has_hermite_interval = false;
    bool use_hermite_stage_override = false;
    bool in_direct_minimizer_trial = false;

    // Latest physical energies & solver telemetry (updated cleanly)
    double last_e_el_j = 0.0;
    double last_e_kin_el_j = 0.0;
    double last_e_mel_j = 0.0;
    double last_elastic_residual_norm = 0.0;
    uint32_t max_pcg_iters = 0u;
    uint32_t dt_refactor_count = 0u;
    int observed_amg_coarse_relax_type = 0;
    bool last_step_used_frozen_pcg = false;
    uint64_t config_signature = 0ull;

    void release() noexcept;
    ~FemGpuMechanicsRuntime() { release(); }
};

// ─────────────────────────────────────────────────────────────────────────────
// Public Lifecycle & Hot-Loop Integration API (called by api.cpp, RK, PGBB, NCG)
// ─────────────────────────────────────────────────────────────────────────────

#if FULLMAG_HAS_CUDA_RUNTIME
bool gpu_mechanics_is_active(const Context &ctx) noexcept;
uint64_t gpu_mechanics_required_operator_mask(const Context &ctx) noexcept;
uint64_t gpu_mechanics_config_signature(const Context &ctx) noexcept;

void destroy_gpu_mechanics_runtime(Context &ctx) noexcept;

bool configure_gpu_mechanics_from_abi(
    Context &ctx,
    const fullmag_fem_mechanics_desc_v1 &desc,
    const fullmag_fem_mechanics_ext_v1 *ext,
    std::string &error);

/// Evaluate GPU magnetoelastic field H_mel(m, u(evaluation_time_s)) and energy E_mel directly on GPU!
/// - In Quasistatic mode: solves K*u = f_mel(m) + f_ext(t) on GPU first (unless reuse_existing_u == true).
/// - In Elastodynamics mode: interpolates u(evaluation_time_s) via cubic Hermite (or uses current u).
/// - Writes H_mel directly into ctx.gpu_state.device.fields.h_mel and optionally reduces E_mel into d_e_mel_slot!
bool evaluate_gpu_mechanics_h_mel(
    Context &ctx,
    const FemGpuComponentField &m_field,
    double evaluation_time_s,
    double *d_e_mel_slot, // optional device double* to receive E_mel [J]
    bool reuse_existing_u,
    bool is_trial_eval,
    std::string &error);

/// Advance GPU elastodynamics state across [t_n, t_n + dt_s] (Central Difference or Generalized-alpha)
/// after magnetization m^{n+1} is formed, optionally applying 1-iteration Defect Correction!
bool advance_gpu_mechanics_elastodynamics(
    Context &ctx,
    const FemGpuComponentField &m_next,
    double t_n_s,
    double dt_s,
    bool &out_used_frozen_pcg,
    std::string &error);

/// Smooth cubic-Hermite stiffness filter phi_stiff(dt / dt_CFL) from spec 04 line 549.
double gpu_mechanics_stiffness_filter(double dt_s, double dt_cfl_s) noexcept;

/// Transactional GPU snapshot / rollback for adaptive RK attempts (zero host transfers!).
bool capture_gpu_mechanics_snapshot(Context &ctx, std::string &error);
bool restore_gpu_mechanics_snapshot(Context &ctx, std::string &error);

/// 1-iteration Defect Correction helpers (save predictor end state into d_u_pred/d_v_pred,
/// restore pre-step mechanics snapshot, and enable cubic Hermite U(c_s) across [t_n, t_n + dt]).
bool prepare_gpu_mechanics_hermite_dc_pass(
    Context &ctx,
    double t_n_s,
    double dt_s,
    std::string &error);
void finish_gpu_mechanics_hermite_dc_pass(Context &ctx) noexcept;

/// GPU PGBB / NCG primal-dual Delta E_mech* helpers (exact sign +0.5*(r1+r0)^T(u1-u0),
/// non-zero Dirichlet work, K_rot(m0) vs K_rot(m1), zero trial mutation!).
bool capture_gpu_mechanics_primal_dual_reference(
    Context &ctx,
    const FemGpuComponentField &m0,
    std::string &error);

bool restore_gpu_mechanics_primal_dual_reference(
    Context &ctx,
    std::string &error);

bool evaluate_gpu_mechanics_primal_dual_increment(
    Context &ctx,
    const FemGpuComponentField &m_trial,
    double &out_delta_e_mech_star_j,
    double &out_e_mel_trial_j,
    std::string &error);

bool commit_gpu_mechanics_quasistatic_accepted(
    Context &ctx,
    const FemGpuComponentField &m_accepted,
    std::string &error);

/// Refresh cached energies (E_el, E_kin_el, E_mel, residual) after accepted step (outside hot loop!).
bool refresh_gpu_mechanics_energies(Context &ctx, std::string &error);

bool query_gpu_mechanics_energies(
    Context &ctx,
    fullmag_fem_mechanics_energies_v1 &out,
    std::string &error);

bool query_gpu_mechanics_solver_stats(
    const Context &ctx,
    uint32_t &out_max_pcg_iters,
    uint32_t &out_dt_refactor_count,
    double &out_max_rel_residual,
    std::string &error);

bool query_gpu_mechanics_amg_coarse_relax_type(
    const Context &ctx,
    int32_t &out_relax_type,
    std::string &error);

bool query_gpu_mechanics_resolved_solver(
    const Context &ctx,
    std::string &out_solver,
    std::string &error);

bool copy_gpu_mechanics_vertex_to_parent(
    const Context &ctx,
    uint32_t *out_indices,
    uint64_t out_len,
    uint64_t &out_count,
    std::string &error);

bool copy_gpu_mechanics_field_f64(
    Context &ctx,
    uint32_t field_kind,
    double *out_buf,
    uint64_t out_len,
    std::string &error);

/// Execute a real GPU verification probe case (for Task 11 validation suite).
bool run_fem_gpu_mechanics_probe_json(
    const std::string &case_name,
    std::string &out_json,
    std::string &error);
#else
inline bool gpu_mechanics_is_active(const Context &) noexcept { return false; }
inline uint64_t gpu_mechanics_required_operator_mask(const Context &) noexcept { return 0ull; }
inline uint64_t gpu_mechanics_config_signature(const Context &) noexcept { return 0ull; }
inline void destroy_gpu_mechanics_runtime(Context &) noexcept {}
inline bool configure_gpu_mechanics_from_abi(
    Context &, const fullmag_fem_mechanics_desc_v1 &, const fullmag_fem_mechanics_ext_v1 *, std::string &error) {
    error = "FEM GPU mechanics requires CUDA runtime build";
    return false;
}
inline bool restore_gpu_mechanics_snapshot(Context &, std::string &) { return true; }
inline bool query_gpu_mechanics_energies(Context &, fullmag_fem_mechanics_energies_v1 &out, std::string &) {
    out = {};
    return true;
}
inline bool query_gpu_mechanics_solver_stats(const Context &, uint32_t &a, uint32_t &b, double &c, std::string &) {
    a = 0u; b = 0u; c = 0.0; return true;
}
inline bool query_gpu_mechanics_amg_coarse_relax_type(const Context &, int32_t &r, std::string &) {
    r = 0; return true;
}
inline bool query_gpu_mechanics_resolved_solver(const Context &, std::string &s, std::string &) {
    s.clear(); return true;
}
inline bool copy_gpu_mechanics_vertex_to_parent(const Context &, uint32_t *, uint64_t, uint64_t &c, std::string &) {
    c = 0u; return false;
}
inline bool copy_gpu_mechanics_field_f64(Context &, uint32_t, double *, uint64_t, std::string &error) {
    error = "FEM GPU mechanics requires CUDA runtime build";
    return false;
}
inline bool run_fem_gpu_mechanics_probe_json(const std::string &, std::string &, std::string &error) {
    error = "FEM GPU mechanics probe requires CUDA runtime build";
    return false;
}
#endif

// ─────────────────────────────────────────────────────────────────────────────
// CUDA kernel launch wrappers implemented in mechanics_kernels.cu
// ─────────────────────────────────────────────────────────────────────────────

#if FULLMAG_HAS_CUDA_RUNTIME

void launch_device_csr_triple_f_mel_kernel(
    const MechDeviceCsrTriple &triple,
    const double *d_mx,
    const double *d_my,
    const double *d_mz,
    double *d_f_mel_out,
    cudaStream_t stream,
    bool skip_rotation = false);

void launch_device_csr_triple_h_mel_kernel(
    const MechDeviceCsrTriple &triple,
    const double *d_mx,
    const double *d_my,
    const double *d_mz,
    const double *d_u_mech,
    double *d_h_mel_x,
    double *d_h_mel_y,
    double *d_h_mel_z,
    double *d_e_mel_scalar_out,
    cudaStream_t stream,
    bool skip_rotation = false);

void launch_assemble_krot_csr_kernel(
    const DeviceKrotTable &table,
    const DeviceMelMaterial *d_materials,
    const double *d_mx,
    const double *d_my,
    const double *d_mz,
    const double *d_roller_Q9_opt,
    const int *d_elem_lower_idx,
    int lower_nnz,
    double *d_lower_krot,
    const int *d_elem_full_idx,
    int full_nnz,
    double *d_full_krot,
    cudaStream_t stream);

void launch_krot_quadrature_f_mel_kernel(
    const DeviceKrotTable &table,
    const DeviceMelMaterial *d_materials,
    const double *d_mx,
    const double *d_my,
    const double *d_mz,
    double *d_f_mel_io,
    cudaStream_t stream);

void launch_krot_quadrature_h_mel_kernel(
    const DeviceKrotTable &table,
    const DeviceMelMaterial *d_materials,
    const double *d_parent_inv_mu0_ms_w,
    const double *d_mx,
    const double *d_my,
    const double *d_mz,
    const double *d_u_mech,
    double *d_h_mel_x,
    double *d_h_mel_y,
    double *d_h_mel_z,
    double *d_e_mel_scalar_out,
    cudaStream_t stream);

void launch_apply_roller_transform_kernel(
    int n_nodes,
    const double *d_roller_Q9,
    bool transpose,
    const double *d_in,
    double *d_out,
    cudaStream_t stream);

void launch_project_oblique_roller_vector_kernel(
    int n_sdofs,
    const double *d_roller_Q9,
    const uint8_t *d_lock_count,
    double *d_vec_io,
    cudaStream_t stream);

void launch_apply_dirichlet_values_kernel(
    int n_vdofs,
    const uint8_t *d_dir_mask,
    const double *d_u_dir,
    double *d_u_io,
    cudaStream_t stream);

void launch_lumped_mass_accel_kernel(
    int n_vdofs,
    const uint8_t *d_dir_mask,
    const double *d_lumped_mass,
    const double *d_rhs,
    double *d_a_out,
    cudaStream_t stream);

void launch_elementwise_mul_kernel(
    int n,
    const double *d_a,
    const double *d_b,
    double *d_out,
    cudaStream_t stream);

void launch_evaluate_acoustic_drives_kernel(
    int n_vdofs,
    int n_drives,
    const double *d_drive_spatial_basis,
    const DeviceAcousticDriveSpec *d_specs,
    const double *d_tab_times,
    const double *d_tab_values,
    const double *d_static_load,
    bool has_static_load,
    double t_s,
    double *d_f_ext_out,
    cudaStream_t stream);

void launch_pml_rhs_correction_kernel(
    const DeviceAdeCfsPmlData &pml,
    const double *d_u,
    double *d_rhs_io,
    cudaStream_t stream);

void launch_pml_advance_memory_kernel(
    const DeviceAdeCfsPmlData &pml,
    const double *d_u_prev,
    const double *d_u_curr,
    const double *d_v_prev,
    const double *d_v_curr,
    double dt_s,
    cudaStream_t stream);

void launch_philox_fdt_noise_kernel(
    const DevicePhiloxFdtData &fdt,
    double dt_s,
    uint64_t step_counter,
    double *d_f_th_out,
    cudaStream_t stream);

void launch_central_diff_predict_kernel(
    int n_vdofs,
    const uint8_t *d_ess_mask,
    const double *d_u_dir,
    double dt_s,
    const double *d_u_n,
    const double *d_v_n,
    const double *d_a_n,
    double *d_v_half,
    double *d_u_next,
    cudaStream_t stream);

void launch_central_diff_correct_kernel(
    int n_vdofs,
    const uint8_t *d_ess_mask,
    double dt_s,
    const double *d_lumped_mass,
    const double *d_lumped_damp,
    const double *d_f_tot,
    const double *d_Ku_next,
    const double *d_v_half,
    double *d_a_next,
    double *d_v_next,
    cudaStream_t stream,
    const double *d_full_damping_velocity = nullptr);

void launch_central_diff_remainder_kernel(
    int n, const uint8_t *mask, double dt, const double *mass, const double *diagonal,
    const double *provisional, const double *damping_force, const double *v_half,
    double *acceleration, double *velocity, cudaStream_t stream);

void launch_gen_alpha_predict_kernel(
    int n_vdofs,
    const uint8_t *d_ess_mask,
    const double *d_u_dir,
    double dt_s,
    double beta,
    double gamma,
    const double *d_u_n,
    const double *d_v_n,
    const double *d_a_n,
    double *d_u_pred,
    double *d_v_pred,
    double *d_a_pred,
    cudaStream_t stream);

void launch_gen_alpha_assemble_rhs_kernel(
    int n_vdofs,
    double one_minus_af,
    double af,
    double one_minus_am,
    double am,
    const double *d_f_next,
    const double *d_f_prev,
    const double *d_K_upred,
    const double *d_K_un,
    const double *d_D_vpred,
    const double *d_D_vn,
    const double *d_M_apred,
    const double *d_M_an,
    double *d_rhs_out,
    cudaStream_t stream);

void launch_gen_alpha_correct_kernel(
    int n_vdofs,
    const uint8_t *d_ess_mask,
    const double *d_u_dir,
    double dt_s,
    double beta,
    double gamma,
    const double *d_u_pred,
    const double *d_v_pred,
    const double *d_a_pred,
    const double *d_du,
    double *d_u_next,
    double *d_v_next,
    double *d_a_next,
    cudaStream_t stream);

void launch_hermite_interpolate_u_kernel(
    int n_vdofs,
    double s, // normalized [0, 1]
    double dt_s,
    const double *d_u0,
    const double *d_v0,
    const double *d_u1,
    const double *d_v1,
    double *d_u_out,
    cudaStream_t stream);

void launch_axpy_combine3_kernel(
    int n,
    double a,
    const double *d_x,
    double b,
    const double *d_y,
    double c,
    const double *d_z,
    double *d_out,
    cudaStream_t stream);

void launch_reconstruct_mechanical_fields_kernel(
    const DeviceFieldReconData &recon,
    const DeviceMelMaterial *d_materials,
    const double *d_mx,
    const double *d_my,
    const double *d_mz,
    const double *d_u,
    const double *d_v,
    cudaStream_t stream);

#endif // FULLMAG_HAS_CUDA_RUNTIME

} // namespace fullmag::fem
