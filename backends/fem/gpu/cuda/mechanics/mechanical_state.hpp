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
#include "cpu/mfem/mechanics/piezo_operators.hpp"
#include "fullmag_fem.h"
#if FULLMAG_HAS_CUDA_RUNTIME
#include "gpu/cuda/mechanics/ceed_elastic_operator.hpp"
#include "gpu/cuda/mechanics/cudss_elastic_solver.hpp"
#include "gpu/cuda/mechanics/hypre_elastic_device_solver.hpp"
#include <cuda_runtime.h>
#endif

#include <array>
#include <cstddef>
#include <cstdint>
#include <limits>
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
    double kc2 = 0.0;
    double kc3 = 0.0;
    double easy_axis[3]{0.0, 0.0, 1.0};
    double R_cryst_to_lab[9]{1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0};
    double R_cubic_to_lab[9]{1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0};
    double C21[21]{}; // symmetric upper-triangle lab stiffness (for reconstruction)
    double eta21[21]{}; // lab Kelvin-Voigt + stiffness-proportional Rayleigh viscosity, Pa s
    bool viscous_stress = false;
    double rho = 0.0;
    // v2.1 magnetoelastic pillars:
    uint32_t include_barnett = 0u;
    uint32_t include_shape_rotation = 0u;
    uint32_t use_taylor_hood = 0u;
    double gamma0 = 0.0;
    double alpha = 0.0;
    double shape_normal[3]{0.0, 0.0, 1.0};
    double lambda_split = 0.0;
    double C_red21[21]{}; // reduced lab stiffness C_red = C - lambda_split * m_tr m_tr^T for Taylor-Hood
    // v2.2 finite-strain kinematics & constitutive model:
    uint32_t kinematics = FULLMAG_FEM_KINEMATICS_SMALL_STRAIN;
    uint32_t constitutive_model = FULLMAG_FEM_CONSTITUTIVE_SVK;
    double lambda_eff = 0.0;
    double mu_eff = 0.0;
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

/// Optional spatial anisotropy at an MFEM quadrature point.
struct DeviceMelAnisotropy {
    double ku1, ku2, kc1, kc2, kc3;
    double axis[3];
};

/// Non-owning device view. A row is a quadrature point of one mechanical element.
/// Connectivity is stored once per element. Both variational derivatives use its
/// physical gradients, quadrature weight and linear magnetic interpolation weights.
struct MelQuadratureView {
    int n_rows = 0;
    int n_parent_nodes = 0;
    int n_mech_scalar_dofs = 0;
    int *d_elem_q_offsets = nullptr;
    // B-bar elements append stiffness-rule rows after their coupling-rule rows.
    int *d_elem_coupling_end = nullptr;
    int *d_elem_mean_offset = nullptr; // in scalar DOFs, -1 for standard elements
    double *d_mean_grad = nullptr;
    int *d_elem_vert_offsets = nullptr;
    int *d_elem_dof_offsets = nullptr;
    int *d_mech_vertices = nullptr;
    int *d_parent_vertices = nullptr;
    int *d_scalar_dofs = nullptr;
    int *d_elem_mat = nullptr;
    uint8_t *d_coupled = nullptr;
    int *d_q_elem = nullptr;
    int *d_q_shape_offsets = nullptr;
    int *d_q_grad_offsets = nullptr;
    double *d_m_shape = nullptr;
    double *d_u_shape = nullptr;
    double *d_grad_xyz = nullptr;
    double *d_q_weight = nullptr;
    double *d_vertex_inv_volume = nullptr;
    double *d_parent_inv_mu0_ms_w = nullptr;
    DeviceMelMaterial *d_materials = nullptr;
    DeviceMelAnisotropy *d_q_anisotropy = nullptr;
    // Optional non-owning per-parent-node spatial magnetic fields (nullptr => uniform material value)
    const double *d_alpha_node = nullptr;
    const double *d_ms_node = nullptr;
};

struct MechDeviceCsrTriple : MelQuadratureView {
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

    double *d_q_shape = nullptr;     // [n_total_qpts * max_elem_dofs]
    double *d_q_inertia = nullptr;   // rho * d * alpha at each quadrature point
    size_t inertia_bytes() const noexcept { return size_t(n_total_qpts) * 3u * sizeof(double); }

    // Mutable GPU state & transactional snapshot buffers
    double *d_psi_q = nullptr;       // [n_total_qpts * 9]
    double *d_p_v = nullptr;         // [3 * n_total_qpts]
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
    // Packed 6-column test strains of active B-bar / MITC6 elements only.
    uint64_t *d_projected_offsets = nullptr; // [n_elems + 1], consecutive equal entries select standard B
    double *d_projected_strains = nullptr;   // [point][local vector DOF][Voigt component]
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

/// Non-owning output pointers in mechanical vertex order.
struct MechanicalProjectionView {
    double *d_out_eps6 = nullptr;
    double *d_out_sigma6 = nullptr;
    double *d_out_eden_el = nullptr;
    double *d_out_eden_mel = nullptr;
    double *d_out_eden_kin = nullptr;
    double *d_out_omega3 = nullptr;
    double *d_out_sigma_rot3 = nullptr;
    // v2.1 snapshot fields (field_kind 9/10/11):
    double *d_out_pressure = nullptr;
    double *d_out_omega_lat_dot3 = nullptr;
    double *d_out_sigma_edh3 = nullptr;
    // v2.2 finite-strain snapshot fields (field_kind 12/13/14):
    double *d_out_gl_strain6 = nullptr;
    double *d_out_pk2_stress6 = nullptr;
    double *d_out_pk1_stress9 = nullptr;
    // Track B1 piezoelectric snapshot fields (field_kind 15/16/17):
    double *d_out_phi_e = nullptr;
    double *d_out_e_field3 = nullptr;
    double *d_out_d_field3 = nullptr;

};

/// Compact POD electric boundary condition temporal spec on GPU (zero H2D hot loop!).
struct DevicePiezoElectricBcSpec {
    uint32_t kind = 0u;
    uint32_t env_kind = 0u;
    uint32_t interp_mode = 0u;
    uint32_t extrap_mode = 0u;
    double voltage_v = 0.0;
    double freq_hz = 0.0;
    double phase_rad = 0.0;
    double env_params[4]{0.0, 0.0, 0.0, 0.0};
    int tab_offset = 0;
    int tab_count = 0;
};

/// Compact POD lab-frame piezoelectric material constants for GPU field reconstruction.
struct DevicePiezoMaterial {
    double e_voigt[18]{};   // row-major 3x6 lab-frame e_{kM} [C/m^2]
    double eps_s[9]{};      // row-major 3x3 lab-frame epsilon^S_{ij} [F/m]
};

/// GPU-resident piezoelectric quadrature reconstruction tables (for phi_e, E, D, and +e^T grad(phi_e) in sigma).
struct DevicePiezoReconTable {
    int n_mech_vertices = 0;
    int n_piezo_rows = 0;
    int *d_vertex_to_cond = nullptr;       // [n_mech_vertices], -1 if non-piezo
    double *d_vertex_inv_piezo_vol = nullptr; // [n_mech_vertices]
    double *d_vertex_inv_mech_vol = nullptr;  // [n_mech_vertices]
    DevicePiezoMaterial *d_materials = nullptr;
    int *d_q_elem = nullptr;
    int *d_elem_mat = nullptr;
    int *d_elem_vert_offsets = nullptr;
    int *d_elem_verts = nullptr;
    int *d_elem_u_dof_offsets = nullptr;
    int *d_elem_u_sdofs = nullptr;
    int *d_elem_phi_dof_offsets = nullptr;
    int *d_elem_phi_cond_dofs = nullptr;
    int *d_q_shape_offsets = nullptr;
    int *d_q_u_grad_offsets = nullptr;
    int *d_q_phi_grad_offsets = nullptr;
    double *d_q_vert_shape = nullptr;
    double *d_q_u_grad = nullptr;
    double *d_q_phi_grad = nullptr;
    double *d_q_weight = nullptr;

    void release() noexcept;
    ~DevicePiezoReconTable() { release(); }
    DevicePiezoReconTable() = default;
    DevicePiezoReconTable(const DevicePiezoReconTable &) = delete;
    DevicePiezoReconTable &operator=(const DevicePiezoReconTable &) = delete;
};

/// GPU-resident Track B1 piezoelectric state, operators, and pre-factored SPD Gauss solver.
struct DevicePiezoData {
    bool active = false;
    uint32_t potential_order = 1u;
    int n_phi_raw = 0;
    int n_phi_cond = 0;
    int n_floating_dofs = 0;
    double s_phi_scale = 1.0;
    bool has_time_varying_dirichlet = false;
    double elec_time_min = -std::numeric_limits<double>::infinity();
    double elec_time_max = std::numeric_limits<double>::infinity();

#if FULLMAG_HAS_MFEM_STACK
    std::unique_ptr<FemPiezoOperators> cpu_piezo_ops;
#endif

    // Pre-allocated state, work, snapshot & primal-dual buffers on GPU (length n_phi_cond)
    double *d_phi = nullptr;
    double *d_phi_prev = nullptr;
    double *d_phi_snap = nullptr;
    double *d_phi_prev_snap = nullptr;
    double *d_phi_trial = nullptr;
    double *d_phi_dir = nullptr;
    double *d_q_phi_static = nullptr;   // -(q_free + q_elec)
    double *d_q_gauss_rhs = nullptr;    // +(q_free + q_elec)
    double *d_phi_tmp1 = nullptr;
    double *d_phi_tmp2 = nullptr;
    double *d_phi_tmp3 = nullptr;
    double *d_pd_phi0 = nullptr;
    double *d_pd_phi_trial = nullptr;
    double *d_pd_rphi0 = nullptr;

    // Electric BC metadata on GPU (zero H2D during time-stepping!)
    uint8_t *d_phi_ess_mask = nullptr;
    int *d_phi_ess_bc_owner = nullptr;
    double *d_phi_ess_weight = nullptr;
    int n_elec_bcs = 0;
    DevicePiezoElectricBcSpec *d_elec_bc_specs = nullptr;
    double *d_elec_tab_times = nullptr;
    double *d_elec_tab_values = nullptr;

#if FULLMAG_HAS_CUDA_RUNTIME
    // GPU CSR & cuSPARSE operators for K_phi_u (N_phi x N_u) and K_phi_phi (N_phi x N_phi)
    int kpu_nnz = 0;
    int *d_Kpu_offsets = nullptr;
    int *d_Kpu_columns = nullptr;
    double *d_Kpu_val = nullptr;
    int kpp_nnz = 0;
    int *d_Kpp_offsets = nullptr;
    int *d_Kpp_columns = nullptr;
    double *d_Kpp_val = nullptr;
    cusparseSpMatDescr_t spmv_Kpu = nullptr;
    cusparseSpMatDescr_t spmv_Kpp = nullptr;
    cusparseDnVecDescr_t spmv_vec_phi_in = nullptr;
    cusparseDnVecDescr_t spmv_vec_phi_out = nullptr;
    void *d_piezo_spmv_buf = nullptr;
    size_t piezo_spmv_buf_bytes = 0;

    // Dedicated pre-factored SPD cuDSS solver on K_phi_phi_elim (Central Difference / t=0 / Gauss solve)
    std::unique_ptr<GpuElasticCudssSolver> gauss_solver;
#endif

    DevicePiezoReconTable recon_table{};

    void release() noexcept;
    ~DevicePiezoData() { release(); }
    DevicePiezoData() = default;
    DevicePiezoData(const DevicePiezoData &) = delete;
    DevicePiezoData &operator=(const DevicePiezoData &) = delete;
};

struct DeviceFieldReconData : MechanicalProjectionView {
    int n_mech_vertices = 0;
    void release() noexcept;
    ~DeviceFieldReconData() { release(); }
    DeviceFieldReconData() = default;
    DeviceFieldReconData(const DeviceFieldReconData &) = delete;
    DeviceFieldReconData &operator=(const DeviceFieldReconData &) = delete;
};

struct KrotScatterOffset {
    std::size_t full;
    std::size_t lower;
};

#ifdef __CUDACC__
__host__ __device__
#endif
inline constexpr std::size_t krot_lower_pair(std::size_t row, std::size_t col) {
    const auto hi = row < col ? col : row;
    const auto lo = row < col ? row : col;
    return hi * (hi + 1) / 2 + lo;
}

/// Rotational stiffness scatters into lab and roller-frame CSR matrices.
struct DeviceKrotTable {
    bool enabled = false;
    int n_fm_elems = 0;
    int *d_rot_elems = nullptr;
    KrotScatterOffset *d_scatter_offsets = nullptr;
    int *d_elem_lab_full_csr_idx = nullptr;
    int *d_elem_solver_lower_csr_idx = nullptr;
    // Populated only when the two full CSR patterns differ.
    int *d_distinct_solver_full_csr_idx = nullptr;
    const int *solver_full_indices() const {
        return d_distinct_solver_full_csr_idx ? d_distinct_solver_full_csr_idx : d_elem_lab_full_csr_idx;
    }
    int lab_full_nnz = 0;
    int solver_lower_nnz = 0;
    int solver_full_nnz = 0;

    void release() noexcept;
    ~DeviceKrotTable() { release(); }
    DeviceKrotTable() = default;
    DeviceKrotTable(const DeviceKrotTable &) = delete;
    DeviceKrotTable &operator=(const DeviceKrotTable &) = delete;
};

/// v2.2 Total-Lagrangian Green-Lagrange residual & consistent tangent GPU table + workspace.
struct DeviceNonlinearTable {
    bool enabled = false;
    int n_elems = 0;
    KrotScatterOffset *d_scatter_offsets = nullptr;
    int *d_elem_lab_full_csr_idx = nullptr;
    int *d_elem_solver_lower_csr_idx = nullptr;
    int *d_distinct_solver_full_csr_idx = nullptr;
    const int *solver_full_indices() const {
        return d_distinct_solver_full_csr_idx ? d_distinct_solver_full_csr_idx : d_elem_lab_full_csr_idx;
    }
    int lab_full_nnz = 0;
    int solver_lower_nnz = 0;
    int solver_full_nnz = 0;

    // Optional Schoenberg cohesive CSR values aligned to solver lower & full patterns
    double *d_Kif_solver_lower_val = nullptr;
    double *d_Kif_solver_full_val = nullptr;

    // Pre-allocated Newton & dynamic nonlinear work buffers (length n_vdofs; ZERO hot-loop malloc!)
    double *d_r_int = nullptr;
    double *d_u_trial = nullptr;
    double *d_du_lab = nullptr;
    double *d_du_ess = nullptr;
    double *d_f_step = nullptr;
    double *d_u_alpha = nullptr;
    double *d_v_alpha = nullptr;
    double *d_a_alpha = nullptr;
    double *d_a_next = nullptr;
    double *d_diag = nullptr;      // [4]: [0]=strain_energy_j, [1]=min_J, [2]=max_abs_e, [3]=inverted_flag
    double *d_diag_init = nullptr; // [4]: constant {0.0, 1e300, 0.0, 0.0} for zero-H2D D2D reset

    void release() noexcept;
    ~DeviceNonlinearTable() { release(); }
    DeviceNonlinearTable() = default;
    DeviceNonlinearTable(const DeviceNonlinearTable &) = delete;
    DeviceNonlinearTable &operator=(const DeviceNonlinearTable &) = delete;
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
    int n_p_dofs = 0;

    // v2.1 physics flags, scaling, and state metadata
    bool has_barnett = false;
    bool has_shape_rotation = false;
    bool use_taylor_hood = false;
    double alpha_p_scale = 1.0;
    double rho_ref_kg_m3 = 0.0;
    double max_pressure_residual_rel = 0.0;
    bool barnett_t0_initialized = false;
    bool snap_barnett_t0_initialized = false;

    // v2.2 finite-strain & Schoenberg linear-slip configuration and telemetry
    bool green_lagrange_active = false;
    uint32_t schoenberg_interface_count = 0u;
    uint64_t split_interface_dof_count = 0ull;
    uint32_t nl_max_iterations = 25u;
    uint32_t nl_load_steps = 1u;
    double nl_rtol = 1.0e-10;
    double nl_atol = 1.0e-12;
    uint32_t last_newton_iterations = 0u;
    uint32_t total_newton_iterations = 0u;
    double last_newton_rel_residual = 0.0;
    double last_interface_energy_j = 0.0;
    double min_deformation_jacobian = 1.0;
    double max_green_lagrange_strain = 0.0;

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

    // v2.1 pre-allocated Barnett / EdH GPU buffers (ZERO hot-loop malloc!)
    double *d_parent_omega_lat = nullptr;    // [3 * n_parent_nodes] SoA [ox.., oy.., oz..]
    double *d_parent_omega_weight = nullptr; // [n_parent_nodes]
    double *d_dm_dt_parent = nullptr;        // [3 * n_parent_nodes] SoA [dmx.., dmy.., dmz..]
    double *d_v_stage_override = nullptr;    // [n_vdofs]
    int *d_barnett_pcg_status = nullptr;     // [2] device status for step-0 consistent-mass PCG

    // v2.1 pre-allocated Taylor-Hood [H1(P2)]^3 x H1(P1^cont) GPU buffers (ZERO hot-loop malloc!)
    double *d_p = nullptr;                   // [n_p_dofs]
    double *d_p_prev = nullptr;              // [n_p_dofs]
    double *d_p_snap = nullptr;              // [n_p_dofs]
    double *d_p_prev_snap = nullptr;         // [n_p_dofs]
    double *d_p_trial = nullptr;             // [n_p_dofs]
    double *d_pd_p0 = nullptr;               // [n_p_dofs]
    double *d_pd_p_trial = nullptr;          // [n_p_dofs]
    double *d_pd_rp0 = nullptr;              // [n_p_dofs] reference pressure residual B*u0 - C_pp*p0
    double *d_p_tmp1 = nullptr;              // [n_p_dofs]
    double *d_p_tmp2 = nullptr;              // [n_p_dofs]
    double *d_mixed_rhs = nullptr;           // [n_vdofs + n_p_dofs]
    double *d_mixed_sol = nullptr;           // [n_vdofs + n_p_dofs]
    double *d_max_pressure_res_rel = nullptr;// [1] device scalar max relative pressure residual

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
    double drive_time_min = -std::numeric_limits<double>::infinity();
    double drive_time_max = std::numeric_limits<double>::infinity();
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
    double *d_Kif_lab_val = nullptr;
    cusparseSpMatDescr_t spmv_Kif = nullptr;
    cusparseDnVecDescr_t spmv_vec_x = nullptr;
    cusparseDnVecDescr_t spmv_vec_y = nullptr;
    void *d_spmv_buf = nullptr;
    size_t spmv_buf_bytes = 0;
    cublasHandle_t cublas_handle = nullptr;
    double *d_one = nullptr;
    double *d_zero = nullptr;
    double *d_scalar_tmp = nullptr; // 8 doubles on device
    double *h_scalar_pinned = nullptr; // 8 pinned host doubles for control-scalar readbacks

    // v2.1 Taylor-Hood GPU CSR & cuSPARSE operators for B (N_p x N_u) and C_pp (N_p x N_p)
    int b_pu_nnz = 0;
    int *d_B_offsets = nullptr;
    int *d_B_columns = nullptr;
    double *d_B_val = nullptr;
    int c_pp_nnz = 0;
    int *d_Cpp_offsets = nullptr;
    int *d_Cpp_columns = nullptr;
    double *d_Cpp_val = nullptr;
    cusparseSpMatDescr_t spmv_B = nullptr;
    cusparseSpMatDescr_t spmv_Cpp = nullptr;
    cusparseDnVecDescr_t spmv_vec_p_in = nullptr;
    cusparseDnVecDescr_t spmv_vec_p_out = nullptr;
    void *d_th_spmv_buf = nullptr;
    size_t th_spmv_buf_bytes = 0;
#endif

    // Core GPU subsystems
    MechDeviceCsrTriple csr_triple{};
    DeviceAdeCfsPmlData pml{};
    DevicePhiloxFdtData fdt{};
    DeviceFieldReconData recon{};
    DeviceKrotTable krot_table{};
    DeviceNonlinearTable nl_table{};
    DevicePiezoData piezo{};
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
    double last_e_elec_j = 0.0;
    double last_h_piezo_j = 0.0;
    double last_gauss_residual_norm = 0.0;
    double last_max_abs_phi_e_v = 0.0;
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
bool gpu_mechanics_has_barnett_direct_torque(const Context &ctx) noexcept;
uint64_t gpu_mechanics_required_operator_mask(const Context &ctx) noexcept;
uint64_t gpu_mechanics_config_signature(const Context &ctx) noexcept;

void destroy_gpu_mechanics_runtime(Context &ctx) noexcept;

bool configure_gpu_mechanics_from_abi(
    Context &ctx,
    const fullmag_fem_mechanics_desc_v1 &desc,
    const fullmag_fem_mechanics_ext_v1 *ext,
    std::string &error,
    const fullmag_fem_mechanics_v21_ext_v1 *v21 = nullptr,
    const fullmag_fem_mechanics_v22_ext_v1 *v22 = nullptr,
    const fullmag_fem_mechanics_piezo_ext_v1 *piezo = nullptr);

bool query_gpu_mechanics_v21_telemetry(
    const Context &ctx,
    fullmag_fem_mechanics_v21_telemetry_v1 &out,
    std::string &error);

bool query_gpu_mechanics_v22_telemetry(
    const Context &ctx,
    fullmag_fem_mechanics_v22_telemetry_v1 &out,
    std::string &error);

bool query_gpu_mechanics_piezo_telemetry(
    Context &ctx,
    fullmag_fem_mechanics_piezo_telemetry_v1 &out,
    std::string &error);

/// Evaluate inertial lab-frame direct Barnett LLG torque (v2.1 Pillar 1) on GPU:
///   tau_Barnett = (1/(1+alpha^2)) * [alpha * m x (m x Omega) - alpha^2 * (m x Omega)]
/// where Omega = 0.5 * curl(v_stage). No-op when Barnett is disabled or in quasistatics.
bool evaluate_gpu_mechanics_barnett_direct_torque(
    Context &ctx,
    const FemGpuComponentField &m_field,
    FemGpuComponentField &rhs_io,
    double evaluation_time_s,
    cudaStream_t stream,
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
    std::string &error,
    const FemGpuComponentField *dm_dt_next_opt = nullptr,
    const FemGpuComponentField *m_prev_opt = nullptr,
    const FemGpuComponentField *dm_dt_prev_opt = nullptr);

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
inline bool gpu_mechanics_has_barnett_direct_torque(const Context &) noexcept { return false; }
inline uint64_t gpu_mechanics_required_operator_mask(const Context &) noexcept { return 0ull; }
inline uint64_t gpu_mechanics_config_signature(const Context &) noexcept { return 0ull; }
inline void destroy_gpu_mechanics_runtime(Context &) noexcept {}
inline bool configure_gpu_mechanics_from_abi(
    Context &, const fullmag_fem_mechanics_desc_v1 &, const fullmag_fem_mechanics_ext_v1 *,
    std::string &error, const fullmag_fem_mechanics_v21_ext_v1 * = nullptr,
    const fullmag_fem_mechanics_v22_ext_v1 * = nullptr,
    const fullmag_fem_mechanics_piezo_ext_v1 * = nullptr) {
    error = "FEM GPU mechanics requires CUDA runtime build";
    return false;
}
inline bool query_gpu_mechanics_v21_telemetry(
    const Context &, fullmag_fem_mechanics_v21_telemetry_v1 &out, std::string &) {
    out = {};
    out.abi_version = FULLMAG_FEM_MECHANICS_V21_TELEMETRY_ABI_VERSION;
    out.struct_size = static_cast<uint32_t>(sizeof(fullmag_fem_mechanics_v21_telemetry_v1));
    return true;
}
inline bool query_gpu_mechanics_v22_telemetry(
    const Context &, fullmag_fem_mechanics_v22_telemetry_v1 &out, std::string &) {
    out = {};
    out.abi_version = FULLMAG_FEM_MECHANICS_V22_TELEMETRY_ABI_VERSION;
    out.struct_size = static_cast<uint32_t>(sizeof(fullmag_fem_mechanics_v22_telemetry_v1));
    out.min_deformation_jacobian = 1.0;
    return true;
}
inline bool query_gpu_mechanics_piezo_telemetry(
    Context &, fullmag_fem_mechanics_piezo_telemetry_v1 &out, std::string &) {
    out = {};
    out.abi_version = FULLMAG_FEM_MECHANICS_PIEZO_TELEMETRY_ABI_VERSION;
    out.struct_size = static_cast<uint32_t>(sizeof(fullmag_fem_mechanics_piezo_telemetry_v1));
    return true;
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
    cudaStream_t stream);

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
    cudaStream_t stream);

void launch_assemble_krot_csr_kernel(
    const DeviceKrotTable &table,
    const MelQuadratureView &quadrature,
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

void launch_hermite_interpolate_v_kernel(
    int n_vdofs,
    double s, // normalized [0, 1]
    double dt_s,
    const double *d_u0,
    const double *d_v0,
    const double *d_u1,
    const double *d_v1,
    double *d_v_out,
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

void launch_eval_barnett_omega_lat_kernel(
    const MelQuadratureView &quadrature,
    const double *d_v_mech,
    double *d_parent_omega_soa,
    double *d_parent_weight,
    cudaStream_t stream);

void launch_add_barnett_direct_torque_kernel(
    int n_nodes,
    const double *d_mx,
    const double *d_my,
    const double *d_mz,
    const double *d_parent_omega_soa,
    const double *d_alpha_node,
    double uniform_alpha,
    const uint8_t *d_active_mask,
    const uint8_t *d_frozen_mask,
    double *d_rhs_x,
    double *d_rhs_y,
    double *d_rhs_z,
    cudaStream_t stream);

void launch_accumulate_barnett_edh_rhs_kernel(
    const MelQuadratureView &quadrature,
    const double *d_mx,
    const double *d_my,
    const double *d_mz,
    const double *d_dm_dt_x,
    const double *d_dm_dt_y,
    const double *d_dm_dt_z,
    const double *d_v_opt,
    bool full_drag_in_lhs_damping,
    double *d_force_io,
    cudaStream_t stream);

void launch_compute_dm_dt_fd_perp_kernel(
    int n_nodes,
    double inv_dt_s,
    const double *d_m_prev_x,
    const double *d_m_prev_y,
    const double *d_m_prev_z,
    const double *d_m_next_x,
    const double *d_m_next_y,
    const double *d_m_next_z,
    double *d_dm_dt_soa,
    cudaStream_t stream);

void launch_update_max_pressure_residual_kernel(
    const double *d_num_norm,
    const double *d_bu_norm,
    const double *d_cp_norm,
    double *d_max_rel_io,
    cudaStream_t stream);

void launch_reconstruct_mechanical_fields_kernel(
    const DeviceFieldReconData &recon,
    const MelQuadratureView &quadrature,
    const double *d_mx,
    const double *d_my,
    const double *d_mz,
    const double *d_u,
    const double *d_v,
    cudaStream_t stream,
    const double *d_p_opt = nullptr,
    const double *d_dm_dt_x_opt = nullptr,
    const double *d_dm_dt_y_opt = nullptr,
    const double *d_dm_dt_z_opt = nullptr,
    bool allow_barnett_edh = false);

void launch_eval_green_lagrange_residual_and_tangent_kernel(
    const DeviceNonlinearTable &table,
    const MelQuadratureView &quadrature,
    const double *d_u,
    const double *d_roller_Q9_opt,
    bool assemble_tangent,
    double *d_r_int_io,
    double *d_diag_out4,
    const int *d_elem_lower_idx,
    double *d_lower_K_io,
    const int *d_elem_full_idx,
    double *d_full_K_io,
    cudaStream_t stream);

void launch_compute_dirichlet_increment_kernel(
    int n_vdofs,
    const uint8_t *d_dir_mask,
    const double *d_u_dir,
    double alpha,
    const double *d_u_curr,
    double *d_du_ess_out,
    double *d_bc_err_max_out,
    cudaStream_t stream);

void launch_evaluate_piezo_dirichlet_kernel(
    int n_phi_cond,
    const uint8_t *d_phi_ess_mask,
    const int *d_phi_ess_bc_owner,
    const double *d_phi_ess_weight,
    int n_elec_bcs,
    const DevicePiezoElectricBcSpec *d_specs,
    const double *d_tab_times,
    const double *d_tab_values,
    double t_s,
    double *d_phi_dir_out,
    cudaStream_t stream);

void launch_combine_piezo_potential_kernel(
    int n_phi_cond,
    const uint8_t *d_phi_ess_mask,
    double s_phi_scale,
    const double *d_phi_tilde_free,
    const double *d_phi_dir,
    double *d_phi_out,
    cudaStream_t stream);

void launch_reconstruct_piezo_fields_kernel(
    const DevicePiezoReconTable &table,
    const double *d_u,
    const double *d_phi_cond,
    double *d_out_phi_e,
    double *d_out_e_field3,
    double *d_out_d_field3,
    double *d_out_sigma6_accum,
    cudaStream_t stream);

#endif // FULLMAG_HAS_CUDA_RUNTIME

} // namespace fullmag::fem
