#ifndef FULLMAG_FDM_GPU_CUDA_ELASTODYNAMICS_HPP
#define FULLMAG_FDM_GPU_CUDA_ELASTODYNAMICS_HPP

/*
 * elastodynamics_gpu.hpp — Native CUDA FDM GPU Elastodynamics Engine (`fdm_gpu_cuda`).
 *
 * Implements the race-free 3.5D ping-pong Virieux staggered-grid elastodynamics
 * architecture from:
 *   - 03-implementacja-numeryczna-fdm-i-optymalizacja-gpu-cpu.md (§§1–4)
 *   - docs/physics/0710-fdm-magnetoelastic-small-strain.md
 *   - Reference Rust oracle: crates/fullmag-engine/src/fdm/cpu/elastodynamics/
 *
 * Key invariants enforced across all 9 modules:
 *   1. All device workspace allocations occur strictly during setup inside
 *      `fullmag_fdm_context_bind_elastodynamics_v1` / `_ext_v1` via
 *      `context_gpu_workspace_cuda_malloc`, so `step_device_allocation_count == 0`.
 *   2. Every CUDA host<->device transfer uses ONLY `fullmag_fdm_receipt_cuda_memcpy`
 *      or `fullmag_fdm_receipt_cuda_memcpy_async` (transfer manifest clean).
 *   3. Zero hot-loop full-vector D2H transfers (`hot_loop_full_vector_d2h_bytes == 0`).
 *   4. Operator residency bits 19..22 are set in required/device/executed masks.
 *   5. Guard-band padded displacement/velocity layout:
 *        pad_x = E_128 (16 for FP64, 32 for FP32),
 *        pitch_y = ny + 3, nz_alloc = nz + 3.
 *   6. Exact discrete parity (< 1e-11 in FP64) with Task 7 `fdm_cpu_reference`.
 */

#include "../../../include/context.hpp"

#include <cuda_runtime.h>
#include <cufft.h>
#if defined(FULLMAG_FDM_CUDSS_ENABLED) && FULLMAG_FDM_CUDSS_ENABLED
#include <cudss.h>
#else
using cudssHandle_t = void *;
using cudssConfig_t = void *;
using cudssData_t = void *;
using cudssMatrix_t = void *;
#endif

#include <cstdint>
#include <vector>

#include "../../../core/magnetic_overlap.hpp"
#include "../../../core/pml_face_profile.hpp"

namespace fullmag {
namespace fdm {
namespace elastodynamics {

using mel::MagneticQuadrature;
using mel::evaluate_magnetic_cell;
using mel::magnetic_cell_rotation;
using mel::magnetic_cell_stress;

/* ── Physical constants ── */
static constexpr double kMu0 = 1.25663706212e-6;
static constexpr double kPi = 3.14159265358979323846;
static constexpr double kBoltzmann = 1.380649e-23;

/* Internal aliases mapped cleanly onto the frozen fullmag_fdm.h ABI v1 enums */
static constexpr uint32_t FULLMAG_FDM_MECH_MODE_PRESCRIBED_STRAIN = FULLMAG_FDM_MECH_MODE_PRESCRIBED;
static constexpr uint32_t FULLMAG_FDM_MECH_MODE_ELASTODYNAMIC     = FULLMAG_FDM_MECH_MODE_VERLET_SUBCYC;
static constexpr uint32_t FULLMAG_FDM_MECH_SCHEME_VERLET          = FULLMAG_FDM_MECH_MODE_VERLET_SUBCYC;
static constexpr uint32_t FULLMAG_FDM_MECH_SCHEME_IMEX_Z          = FULLMAG_FDM_MECH_MODE_IMEX_Z_HEVI;
static constexpr uint32_t FULLMAG_FDM_MECH_SCHEME_IMPLICIT_HHT    = FULLMAG_FDM_MECH_MODE_IMPLICIT_HHT;
static constexpr uint32_t FULLMAG_FDM_MECH_SOLVER_AUTO            = FULLMAG_FDM_LINEAR_SOLVER_AUTO;
static constexpr uint32_t FULLMAG_FDM_MECH_SOLVER_DIRECT          = FULLMAG_FDM_LINEAR_SOLVER_DIRECT_CUDSS_MKL;
static constexpr uint32_t FULLMAG_FDM_MECH_SOLVER_SPECTRAL_Z_THOMAS_PCG = FULLMAG_FDM_LINEAR_SOLVER_SPECTRAL_Z_PCG;
static constexpr uint32_t FULLMAG_FDM_MECH_SOLVER_GEOMETRIC_MG    = FULLMAG_FDM_LINEAR_SOLVER_GEOMETRIC_MG;
static constexpr uint32_t FULLMAG_FDM_MECH_SOLVER_ITERATIVE       = 4u;
static constexpr uint32_t FULLMAG_FDM_MECH_BC_ROLLER_SYMMETRY     = FULLMAG_FDM_MECH_BC_ROLLER_SYM;
static constexpr uint32_t FULLMAG_FDM_MECH_BC_PRESCRIBED_TRACTION = FULLMAG_FDM_MECH_BC_TRACTION_DRIVE;
static constexpr uint32_t FULLMAG_FDM_MECH_BC_LYSMER_KUHLEMEYER   = 7u;
static constexpr uint32_t FULLMAG_FDM_MECH_BC_PRESCRIBED_DISP     = 8u;

inline void fullmag_fdm_mark_device_operator(Context &ctx, uint64_t operator_mask) {
    fullmag_fdm_note_operator_device_execution(ctx, operator_mask);
}

/* ── Guard-band alignment constants (128-byte cache-line aligned) ── */
static constexpr uint32_t kGuardAlignFp64 = 16u; /* 16 * 8 B = 128 B */
static constexpr uint32_t kGuardAlignFp32 = 32u; /* 32 * 4 B = 128 B */

/* ── Edge families (match Task 7 EdgeFamily: 0=Yz, 1=Xz, 2=Xy) ── */
enum EdgeFamilyId : uint8_t {
    kEdgeYz = 0, /* shear Voigt index 3 (eps_yz), axes p=1 (y), q=2 (z) */
    kEdgeXz = 1, /* shear Voigt index 4 (eps_xz), axes p=0 (x), q=2 (z) */
    kEdgeXy = 2, /* shear Voigt index 5 (eps_xy), axes p=0 (x), q=1 (y) */
};

/* ── Edge closure kinds (1-to-1 match with Task 7 EdgeClosureKind) ── */
enum EdgeClosureKindId : uint8_t {
    kEdgeAir = 0,
    kEdgeInterior = 1,
    kEdgeDirichletQ = 2,
    kEdgeDirichletP = 3,
    kEdgeCornerBothDirichlet = 4,
    kEdgeGhostQ = 5,
    kEdgeGhostP = 6,
    kEdgeCornerBothFree = 7,
};

/* ── Magnetostriction law kinds (1-to-1 match with Task 7 MagnetostrictionLawIR) ── */
enum MelLawKindId : uint8_t {
    kMelNone = 0,
    kMelCubic = 1,
    kMelIsotropic = 2,
    kMelHexagonal = 3,
};

/* ── Stiffness operator mode (Full / Reduced C_red for mixed u-p / Augmented-Lagrangian C_AL) ── */
enum ElasticStiffnessModeId : uint8_t {
    kStiffFull = 0,
    kStiffReduced = 1,
    kStiffAugmentedLagrangian = 2,
};

/* ── Extended cell-reconstructed mechanical field IDs for snapshot readback ── */
enum MechFieldSnapshotId : uint32_t {
    kMechFieldU = 0,          /* 3 components (m) */
    kMechFieldUDot = 1,       /* 3 components (m/s) */
    kMechFieldEps = 2,        /* 6 components tensor shear [xx,yy,zz,yz,xz,xy] */
    kMechFieldSigma = 3,      /* 6 components symmetric Cauchy stress [Pa] */
    kMechFieldEdenEl = 4,     /* 1 component elastic energy density [J/m^3] */
    kMechFieldEdenMel = 5,    /* 1 component magnetoelastic energy density [J/m^3] */
    kMechFieldEdenKinEl = 6,  /* 1 component kinetic energy density [J/m^3] */
    kMechFieldOmegaRot = 7,   /* 3 components [omega_yz, omega_xz, omega_xy] */
    kMechFieldSigmaRot = 8,   /* 3 components [sigma_rot_yz, sigma_rot_xz, sigma_rot_xy] */
    kMechFieldHMel = 9,       /* 3 components on magnetic grid (single-grid or concatenated multilayer) [A/m] */
    kMechFieldOmegaLatDot = FULLMAG_FDM_MECH_FIELD_OMEGA_LAT_DOT, /* 11: cell-avg 0.5*curl(v) [rad/s], 3/cell */
    kMechFieldSigmaEdh = FULLMAG_FDM_MECH_FIELD_SIGMA_EDH,        /* 12: cell-avg sigma_EdH [yz,xz,xy] [Pa], 3/cell */
    kMechFieldPressure = FULLMAG_FDM_MECH_FIELD_PRESSURE,         /* 13: mixed u-p cell pressure p_c [Pa], 1/cell */
    kMechFieldGlStrain = FULLMAG_FDM_MECH_FIELD_GL_STRAIN,        /* 14: GL engineering Voigt [E11,E22,E33,2E23,2E13,2E12], 6/cell */
    kMechFieldPk2Stress = FULLMAG_FDM_MECH_FIELD_PK2_STRESS,      /* 15: PK2 Voigt [S11,S22,S33,S23,S13,S12], 6/cell */
    kMechFieldPk1Stress = FULLMAG_FDM_MECH_FIELD_PK1_STRESS,      /* 16: PK1 3x3 row-major, 9/cell */
    kMechFieldPhiE = FULLMAG_FDM_MECH_FIELD_PHI_E,                /* 17: cell-center electric potential phi_e [V], 1/cell */
    kMechFieldEField = FULLMAG_FDM_MECH_FIELD_E_FIELD,            /* 18: cell-center E = -grad(phi_e) [V/m], 3/cell */
    kMechFieldDField = FULLMAG_FDM_MECH_FIELD_D_FIELD,            /* 19: cell-center D = e:eps + eps^S E [C/m^2], 3/cell */
};

/* ── Device material table entry (1-based indexed; 0 = air/void) ── */
struct DeviceElasticMaterial {
    double c_voigt[6][6];
    double delta_c_anis[6][6];
    double c_red[6][6];          /* v2.1 volumetric-deviatoric split: C - lambda_split * m_tr m_tr^T */
    double c_al[6][6];           /* v2.1 HHT augmented-Lagrangian stiffness: C_red + gamma_al * m_tr m_tr^T */
    double eta_voigt[6][6];
    double delta_eta_anis[6][6];
    double crystal_rot[3][3];
    double bond_m_sigma[6][6];
    /* PlaneStress2D 3x3 Schur condensation: C_2d = C_in - C_io * C_oo^-1 * C_oi */
    double ps2d_c_oo_inv[3][3];
    double ps2d_c_in_eff[3][3];
    double ps2d_eta_in_eff[3][3];
    double ps2d_c_io[3][3];
    double rho;
    double alpha_m;
    double beta_k;
    double b1;
    double b2;
    double b3;
    double b4;
    double iso_b_pa;
    double ms;
    double v_max;
    double theta_c_plan;
    double alpha_z;
    double alpha_kv_z;
    double delta_kc1_ms;
    double ku1;
    double ku2;
    double u_axis[3];
    double kc1;
    double kc2;
    double kc3;
    double c1[3];
    double c2[3];
    double c3[3];
    /* v2.1 magnetoelastic physics parameters */
    double lambda_split;
    double mu_eff;
    double gamma_al;
    double shape_normal[3];      /* unit reference surface normal n0 */
    double gamma0_m_a_s;         /* Gilbert gamma_0 [m/(A*s)] */
    double alpha_llg;            /* Gilbert damping alpha */
    uint32_t material_id;
    uint8_t mel_law_kind;
    uint8_t has_kv;
    uint8_t has_aniso_kv;
    uint8_t is_magnetic;
    uint8_t include_rotation;
    uint8_t anisotropy_reference_stress_free;
    uint8_t has_uniaxial;
    uint8_t has_cubic;
    uint8_t thermal_bath;
    uint8_t has_aniso_coupling;  /* non-zero off-block C_{ij} */
    uint8_t include_barnett;     /* v2.1 Pillar 1: Barnett/EdH rotational coupling */
    uint8_t include_shape_rotation; /* v2.1 Pillar 2: Nanson surface-tilt shape anisotropy */
};

/* ── Staggered face metadata (active face arrays indexed by ix, iy, iz) ── */
struct DeviceFaceInfo {
    int32_t c_minus;        /* -1 if outside/air */
    int32_t c_plus;         /* -1 if outside/air */
    int32_t dof_idx;        /* -1 if inactive or Dirichlet */
    int32_t comp_id;        /* connected-component id for RBM nullspace (-1 if clamped) */
    double mass;
    double control_volume;
    double rayleigh_damping;
    double thermal_mass_damping;
    double abl_damping;
    double impedance_normal;
    double dirichlet_value;
    double static_force_n;  /* static surface traction + body force [N] */
    uint8_t active;
    uint8_t is_dirichlet;
    int8_t outward_sign;    /* -1 on minus boundary, +1 on plus boundary, 0 interior */
    uint8_t pad0;
};

/* ── Staggered edge metadata (3 families: Yz=0, Xz=1, Xy=2) ── */
struct DeviceEdgeInfo {
    int32_t cells[4];            /* incident active mechanical cells (up to 4) */
    int32_t opp_corner_cells[4]; /* inverse adjoint links for Theorem 1.1 corner rotation transpose */
    int32_t f_p_m;               /* compact face index of u_p on q- side (-1 if missing) */
    int32_t f_p_p;               /* compact face index of u_p on q+ side (-1 if missing) */
    int32_t f_q_m;               /* compact face index of u_q on p- side (-1 if missing) */
    int32_t f_q_p;               /* compact face index of u_q on p+ side (-1 if missing) */
    int32_t ghost_idx;           /* index in ghost_edges [0..n_ghost), -1 if not ghost */
    int32_t opp_edge_idx;        /* opposite interior edge index for CornerBothFree (-1 if none) */
    double volume;               /* edge control volume (n_mech / 4) * vc */
    double c_eff;                /* harmonic shear modulus */
    double eta_eff;              /* harmonic shear viscosity */
    double u_dirichlet_p;
    double u_dirichlet_q;
    double static_t_p_on_q;      /* static tangential traction on q-face [Pa] */
    double static_t_q_on_p;      /* static tangential traction on p-face [Pa] */
    double impedance_p;          /* Lysmer-Kuhlemeyer tangential impedance on q-face */
    double impedance_q;          /* Lysmer-Kuhlemeyer tangential impedance on p-face */
    uint8_t family;              /* 0=Yz, 1=Xz, 2=Xy */
    uint8_t kind;                /* EdgeClosureKindId */
    uint8_t n_mech;              /* number of active incident cells (0..4) */
    uint8_t opp_corner_count;    /* number of CornerBothFree edges copying this edge's rotation */
    int8_t sign_q;               /* +1 if free on q+, -1 if free on q-, 0 otherwise */
    int8_t sign_p;               /* +1 if free on p+, -1 if free on p-, 0 otherwise */
    uint8_t pad0[2];
};

/* ── Compact ghost edge entry (only O(N^{2/3}) boundary edges!) ── */
struct DeviceGhostEdgeRef {
    uint8_t family;
    uint8_t pad0;
    uint16_t pad1;
    int32_t edge_idx;
    int32_t primary_cell;
    int32_t primary_mat;
    double static_t_p_on_q;  /* static tangential traction on q-face [Pa] */
    double static_t_q_on_p;  /* static tangential traction on p-face [Pa] */
};

/* ── Guard-band padded displacement/velocity vector triple ── */
struct PaddedFaceFieldFp64 {
    double *x = nullptr; /* size = nz_alloc * pitch_y * pitch_x_fx */
    double *y = nullptr; /* size = nz_alloc * pitch_y_fy * pitch_x */
    double *z = nullptr; /* size = nz_alloc_fz * pitch_y * pitch_x */
};

struct PaddedFaceFieldFp32 {
    float *x = nullptr;
    float *y = nullptr;
    float *z = nullptr;
};

/* ── Device Multilayer Overlap Push/Pull Maps (exact partial-fill volume weights) ── */
struct DeviceOverlapEntry {
    uint32_t layer_idx;
    uint32_t src_idx;
    double weight;
};

struct DeviceMultilayerPushMap {
    /* For each mech_cell c in [0, n_cells): entries[offsets[c]..offsets[c+1]) */
    DeviceOverlapEntry *entries = nullptr;
    uint64_t entry_count = 0;
    bool active = false;
};

struct DeviceMultilayerPullMap {
    /* For each layer L, for each mag_cell i: entries[offsets[i]..offsets[i+1]) */
    std::vector<uint32_t *> layer_offsets;
    std::vector<DeviceOverlapEntry *> layer_entries;
    std::vector<uint64_t> layer_entry_counts;
    std::vector<uint64_t> layer_cell_counts;
    bool active = false;
};

/* ── ADE-CFS-PML axis parameters & sparse device state ── */
using DevicePmlAxis = PmlProfileView;

struct DeviceAdeCfsPmlState {
    bool enabled = false;
    DevicePmlAxis axes[3]{};
    double *psi_cell_eps = nullptr;    /* 3 * n_cells */
    double *psi_edge_gamma[3]{};       /* 2 * n_edges[fam] */
    double *psi_face_x = nullptr;      /* 3 * n_fx */
    double *psi_face_y = nullptr;      /* 3 * n_fy */
    double *psi_face_z = nullptr;      /* 3 * n_fz */
    /* Rollback & predictor copies */
    double *psi_cell_eps_pre = nullptr;
    double *psi_edge_gamma_pre[3]{};
    double *psi_face_x_pre = nullptr;
    double *psi_face_y_pre = nullptr;
    double *psi_face_z_pre = nullptr;
    double *psi_cell_eps_pred = nullptr;
    double *psi_edge_gamma_pred[3]{};
    double *psi_face_x_pred = nullptr;
    double *psi_face_y_pred = nullptr;
    double *psi_face_z_pred = nullptr;
};

/* ── Compiled Acoustic Drives on Device ── */
struct DeviceDriveFaceEntry {
    uint8_t axis;
    uint8_t pad0;
    uint16_t pad1;
    uint32_t drive_idx;
    uint32_t face_idx;
    uint32_t pad2;
    double re_force_n;
    double im_force_n;
};

struct DeviceDriveGhostEntry {
    uint32_t drive_idx;
    uint32_t ghost_idx;
    double re_tp;
    double im_tp;
    double re_tq;
    double im_tq;
};

struct DeviceDriveCellStressEntry {
    uint32_t drive_idx;
    uint32_t cell_idx;
    double peak_iso_stress_pa;
};

struct DeviceAcousticDriveMeta {
    uint32_t kind;        /* 0=IDT, 1=ThomsenLaser, 2=Harmonic */
    uint32_t env_kind;    /* 0=None(1.0), 1=Constant, 2=Sinusoidal, 3=Pulse, 4=PiecewiseLinear, 5=Sinc, 6=Tabulated */
    uint32_t interp_mode; /* 0=Linear, 1=Previous */
    uint32_t extrap_mode; /* 0=Zero, 1=Hold, 2=Error */
    double frequency_hz;
    double phase_rad;
    double t0_s;
    double tau_rise_s;
    double tau_cool_s;
    double env_p0;
    double env_p1;
    double env_p2;
    double env_p3;
    uint32_t table_offset;
    uint32_t table_count;
};

struct DeviceAcousticDrives {
    std::vector<DeviceAcousticDriveMeta> host_meta;
    std::vector<double> host_table_t;
    std::vector<double> host_table_v;
    DeviceAcousticDriveMeta *d_meta = nullptr;
    double *d_table_t = nullptr;
    double *d_table_v = nullptr;
    uint32_t meta_count = 0;
    DeviceDriveFaceEntry *d_face_entries = nullptr;
    DeviceDriveGhostEntry *d_ghost_entries = nullptr;
    DeviceDriveCellStressEntry *d_cell_entries = nullptr;
    uint32_t face_entry_count = 0;
    uint32_t ghost_entry_count = 0;
    uint32_t cell_entry_count = 0;
    /* Pre-allocated per-drive time multipliers [2 * n_drives] = (re_factor, im_factor) */
    double *d_drive_factors = nullptr;
    std::vector<double> host_drive_factors;
    bool has_any = false;
    bool has_cell_stresses = false;
    bool has_ghost_tractions = false;
    bool has_face_forces = false;
};

/* ── Multi-component RBM nullspace metadata (up to 6 basis modes per free component) ── */
struct RbmComponentBasis {
    int32_t comp_id;
    uint32_t first_dof, n_dofs, first_mode, n_modes;
    uint64_t basis_offset;
};

struct RbmTile {
    uint32_t component, first_local_dof;
};

struct DeviceRbmNullspace {
    uint32_t total_modes = 0, n_tiles = 0, n_components = 0;
    RbmComponentBasis *d_components = nullptr;
    RbmTile *d_tiles = nullptr;
    uint32_t *d_dofs = nullptr;
    double *d_basis = nullptr;  /* packed component-local columns */
    double *d_dots = nullptr;   /* mode dot products followed by component load norms */
    int *d_bad_component = nullptr, *d_negative_curvature = nullptr;
    double *d_mode = nullptr, *d_action = nullptr;
    double *d_gram = nullptr, *d_null_projector = nullptr, *d_stiff_inverse = nullptr;
    std::vector<int32_t> pinned_dofs;
    bool has_any = false;
};

/* ── cuDSS Direct SPD / Mixed u-p Saddle-Point Solver (`elastic_cudss_solver.cu`) ── */
struct FdmElasticCudssSolver {
    bool initialized = false;
    bool is_mixed_up = false;
    bool is_piezo_coupled = false;
    uint32_t n_dof = 0;       /* displacement DOF count N_u */
    uint32_t n_p_dof = 0;     /* pressure cell DOF count N_p (active cells when is_mixed_up) */
    uint32_t n_phi_dof = 0;   /* piezoelectric DOF count N_phi (when is_piezo_coupled) */
    uint32_t n_tot_dof = 0;   /* N_u (SPD) or N_u + N_p (mixed u-p) or N_u + N_phi (piezo saddle) */
    double alpha_p = 1.0;     /* pressure scaling mu_ref / h_ref */
    double alpha_phi = 1.0;   /* piezo potential scaling sqrt(mu_ref / eps_ref) */
    uint64_t nnz_lower = 0;
    uint64_t estimated_vram_bytes = 0;
    cudssHandle_t handle = nullptr;
    cudssConfig_t config = nullptr;
    cudssData_t data = nullptr;
    cudssMatrix_t mat_a = nullptr;
    cudssMatrix_t vec_b = nullptr;
    cudssMatrix_t vec_x = nullptr;
    /* Morton permutation maps: perm[orig_dof] = permuted_dof, inv_perm[perm_dof] = orig_dof */
    int32_t *d_perm = nullptr;
    int32_t *d_inv_perm = nullptr;
    int32_t *d_row_ptr = nullptr;
    int32_t *d_col_idx = nullptr;
    double *d_values = nullptr;
    double *d_b_perm = nullptr;
    double *d_x_perm = nullptr;
    /* Unpermuted DOF RHS/solution scratch */
    double *d_rhs = nullptr;
    double *d_sol = nullptr;
    double *d_res_scratch = nullptr;
    /* Mixed u-p cell<->pressure DOF maps and saddle-point GMRES refinement scratch (all setup-allocated!) */
    int32_t *d_p_idx_to_cell = nullptr;
    int32_t *d_cell_to_p_idx = nullptr;
    double *d_mixed_b = nullptr;
    double *d_mixed_x = nullptr;
    double *d_mixed_r = nullptr;
    double *d_mixed_ax = nullptr;
    uint32_t gmres_restart = 20u;
    double *d_gmres_v = nullptr;
    double *d_gmres_z = nullptr;
    double *d_gmres_w = nullptr;
    /* Pre-created device-side events for zero-stall non-blocking stream handoff */
    cudaEvent_t ev_pre = nullptr;
    cudaEvent_t ev_post = nullptr;
};

/* ── Matrix-Free Geometric Multigrid & Spectral Z-Thomas PCG (`geometric_mg_and_spectral_pcg.cu`) ── */
struct GeometricMgLevel {
    uint32_t nx = 0, ny = 0, nz = 0;
    uint32_t n_dof = 0;
    uint32_t parent_n_dof = 0;
    uint32_t nnz = 0;
    double omega = 0.5;
    /* Prolongation/restriction map from parent level (length = parent_n_dof) */
    int32_t *d_fine_to_coarse = nullptr;
    /* Sparse symmetric Galerkin coarse operator A_l = P_{l-1}^T A_{l-1} P_{l-1} in CSR */
    int32_t *d_row_ptr = nullptr;
    int32_t *d_col_idx = nullptr;
    double *d_vals = nullptr;
    /* Coarse diagonal inverse and recursive V-cycle work buffers */
    double *d_diag_inv = nullptr;
    double *d_x = nullptr;
    double *d_b = nullptr;
    double *d_r = nullptr;
    double *d_tmp = nullptr;
};

struct FdmGeometricMgSolver {
    bool initialized = false;
    uint32_t n_dof = 0;
    double omega_fine = 0.5;
    /* Diagonal smoother inverse (pre-allocated at setup -> 0 step allocations!) */
    double *d_diag_inv = nullptr;
    /* PCG scratch vectors (pre-allocated at setup -> 0 step allocations!) */
    double *d_r = nullptr;
    double *d_z = nullptr;
    double *d_p = nullptr;
    double *d_ap = nullptr;
    double *d_b = nullptr;
    double *d_x = nullptr;
    double *d_vtmp = nullptr;
    double *d_reduce = nullptr;
    /* Coarse hierarchy for recursive multi-level V-cycle MG */
    std::vector<GeometricMgLevel> levels;
};

struct FdmSpectralZThomasPcgSolver {
    bool initialized = false;
    uint32_t n_dof = 0;
    uint32_t nx = 0, ny = 0, nz = 0;
    uint32_t nx_half = 0; /* nx/2 + 1 */
    double c11_ref = 0.0, c12_ref = 0.0, c44_ref = 0.0;
    /* 2D cuFFT plans (created ONCE during setup with manual work area!) */
    cufftHandle fft_r2c = 0;
    cufftHandle fft_c2r = 0;
    void *d_fft_work = nullptr;
    bool fft_plans_valid = false;
    /* Spectral scratch arrays */
    double *d_real_xy = nullptr;             /* 3 * nz * nx * ny */
    cufftDoubleComplex *d_freq_xy = nullptr; /* 3 * nz * nx_half * ny */
    cufftDoubleComplex *d_block_dl = nullptr;
    cufftDoubleComplex *d_block_dd = nullptr;
    cufftDoubleComplex *d_block_du = nullptr;
    cufftDoubleComplex *d_block_rhs = nullptr;
    /* PCG scratch */
    double *d_r = nullptr;
    double *d_z = nullptr;
    double *d_p = nullptr;
    double *d_ap = nullptr;
    double *d_b = nullptr;
    double *d_x = nullptr;
    double *d_reduce = nullptr;
};

/* ── IMEX-z Batched 3-Scalar Thomas / Cyclic-Thomas Workspace (`imex_z_thomas.cu`) ── */
struct FdmImexZWorkspace {
    bool initialized = false;
    bool periodic_z = false;
    double alpha_z = 1.0;
    double alpha_kv_z = 1.0;
    double cached_dt = -1.0;
    double cached_dt_pre = -1.0;
    double cached_dt_pred = -1.0;
    /* Batched z-line tridiagonal coefficients for (u_x, u_y, u_z) columns */
    double *d_fx_a = nullptr, *d_fx_b = nullptr, *d_fx_c = nullptr;
    double *d_fy_a = nullptr, *d_fy_b = nullptr, *d_fy_c = nullptr;
    double *d_fz_a = nullptr, *d_fz_b = nullptr, *d_fz_c = nullptr;
    /* Scratch for Thomas / Sherman-Morrison cyclic solve (arbitrary nz!) & PC2 stage */
    double *d_scratch_fx = nullptr, *d_scratch_fy = nullptr, *d_scratch_fz = nullptr;
    double *d_scratch2_fx = nullptr, *d_scratch2_fy = nullptr, *d_scratch2_fz = nullptr;
    double *d_cyc_w_fx = nullptr, *d_cyc_w_fy = nullptr, *d_cyc_w_fz = nullptr;
    double *d_cyc_y_fx = nullptr, *d_cyc_y_fy = nullptr, *d_cyc_y_fz = nullptr;
    double *d_rhs_fx = nullptr, *d_rhs_fy = nullptr, *d_rhs_fz = nullptr;
    double *d_v_stage_x = nullptr, *d_v_stage_y = nullptr, *d_v_stage_z = nullptr;
    double *d_f_rem0_x = nullptr, *d_f_rem0_y = nullptr, *d_f_rem0_z = nullptr;
    double *d_f_el0_x = nullptr, *d_f_el0_y = nullptr, *d_f_el0_z = nullptr;
    double *d_u_prev_x = nullptr, *d_u_prev_y = nullptr, *d_u_prev_z = nullptr;
    double *d_u_prev_pre_x = nullptr, *d_u_prev_pre_y = nullptr, *d_u_prev_pre_z = nullptr;
    double *d_u_prev_pred_x = nullptr, *d_u_prev_pred_y = nullptr, *d_u_prev_pred_z = nullptr;
    bool has_u_prev = false;
    bool has_u_prev_pre = false;
    bool has_u_prev_pred = false;
};

/* ── Implicit HHT-alpha Matrix-Free PCG Workspace (`implicit_hht_gpu.cu`) ── */
struct FdmImplicitHhtWorkspace {
    bool initialized = false;
    uint32_t n_dof = 0;
    double alpha_hht = -0.05;
    double beta_nm = 0.275625;  /* (1 - alpha_hht)^2 / 4 */
    double gamma_nm = 0.55;     /* 0.5 - alpha_hht */
    /* Acceleration state a^n on faces + rollback/predictor copies */
    double *d_ax = nullptr, *d_ay = nullptr, *d_az = nullptr;
    double *d_ax_pre = nullptr, *d_ay_pre = nullptr, *d_az_pre = nullptr;
    double *d_ax_pred = nullptr, *d_ay_pred = nullptr, *d_az_pred = nullptr;
    bool accel_initialized = false;
    bool accel_init_pre = false;
    bool accel_init_pred = false;
    /* PCG scratch on active DOFs */
    double *d_rhs = nullptr;
    double *d_du = nullptr;
    double *d_r = nullptr;
    double *d_z = nullptr;
    double *d_p = nullptr;
    double *d_ap = nullptr;
    double *d_diag_inv = nullptr;
    double *d_reduce = nullptr;
    /* Trial face buffers for matrix-free A*p */
    double *d_tmp_ux = nullptr, *d_tmp_uy = nullptr, *d_tmp_uz = nullptr;
    double *d_tmp_vx = nullptr, *d_tmp_vy = nullptr, *d_tmp_vz = nullptr;
    double *d_tmp_fx = nullptr, *d_tmp_fy = nullptr, *d_tmp_fz = nullptr;
    /* v2.1 Augmented-Lagrangian Uzawa mixed u-p scratch (setup-allocated when needed) */
    double *d_p_prev = nullptr;
    double *d_p_work = nullptr;
    double *d_p_stress_shift = nullptr;
    double *d_p_reduce = nullptr;
    double *d_f0_x = nullptr, *d_f0_y = nullptr, *d_f0_z = nullptr;
};

/* ── Track B2 (v2.2) Schoenberg Linear-Slip Interfaces & Green-Lagrange Finite-Strain GPU State ── */
struct DeviceSchoenbergInterface {
    uint32_t material_id_a;
    uint32_t material_id_b;
    uint32_t axis;
    uint8_t has_offdiag_k;
    uint8_t has_offdiag_d;
    uint16_t pad0;
    double k_lab[3][3];
    double d_lab[3][3];
};

struct DeviceSchoenbergFaceSplit {
    uint32_t face_idx;
    uint32_t iface_idx;
    int32_t c_minus;
    int32_t c_plus;
    uint8_t axis;
    uint8_t tan_axes[2];
    uint8_t pad0;
    uint8_t tan_slip_counts[2];
    uint16_t pad1;
    uint32_t tan_slip_edges[2][4];
    double area;
    double k_nn;
    double d_nn;
    double mass_minus;
    double mass_plus;
    double rayleigh_minus;
    double rayleigh_plus;
    double abl_minus;
    double abl_plus;
};

struct DeviceSchoenbergEdgeSlip {
    uint32_t edge_idx;
    uint32_t iface_idx;
    uint8_t family;
    uint8_t normal_is_q;
    uint8_t slip_comp;
    uint8_t pad0;
    double area_e;
    double h_axis;
    double k_slip;
    double d_slip;
    double bulk_drag;  // Kelvin-Voigt shear viscosity divided by the normal spacing.
};

struct DeviceV22State {
    bool has_v22 = false;
    bool has_schoenberg = false;
    bool has_green_lagrange = false;
    bool has_offdiag_interface = false;
    bool has_normal_dashpot = false;
    bool has_viscous_slip = false;
    uint32_t kinematics = FULLMAG_FDM_KINEMATICS_SMALL_STRAIN;
    uint32_t newton_max_iterations = 25u;
    uint32_t load_steps = 1u;
    double newton_rtol = 1.0e-10;
    double newton_atol = 1.0e-12;
    double dt_mech_v22_s = 0.0;

    /* Packed vector offsets for unified GPU Newton-PCG / HHT / Verlet operators */
    uint32_t n_interfaces = 0u;
    uint32_t n_split = 0u;
    uint32_t n_slip = 0u;
    uint64_t off_ux = 0u;
    uint64_t off_uy = 0u;
    uint64_t off_uz = 0u;
    uint64_t off_usp = 0u;
    uint64_t off_g = 0u;
    uint64_t off_w = 0u;
    uint64_t n_pack = 0u;

    /* Host topology copies */
    std::vector<uint32_t> h_mat_kinematics;
    std::vector<uint32_t> h_mat_constitutive;
    std::vector<DeviceSchoenbergInterface> h_interfaces;
    std::vector<DeviceSchoenbergFaceSplit> h_split_faces;
    std::vector<DeviceSchoenbergEdgeSlip> h_slip_edges;

    /* Device topology & material v2.2 metadata (setup-allocated via ws_alloc) */
    uint32_t *d_mat_kinematics = nullptr;
    uint32_t *d_mat_constitutive = nullptr;
    DeviceSchoenbergInterface *d_interfaces = nullptr;
    DeviceSchoenbergFaceSplit *d_split_faces = nullptr;
    DeviceSchoenbergEdgeSlip *d_slip_edges = nullptr;
    uint32_t *d_face_to_split[3]{};
    uint32_t *d_edge_to_slip[3]{};
    uint8_t *d_face_free_mask = nullptr; /* n_fx + n_fy + n_fz: 1 if active && !is_dirichlet */

    /* Primary & rollback/predictor v2.2 state arrays (setup-allocated) */
    double *d_u_split_plus = nullptr;
    double *d_v_split_plus = nullptr;
    double *d_a_split_plus = nullptr;
    double *d_u_split_plus_pre = nullptr;
    double *d_v_split_plus_pre = nullptr;
    double *d_a_split_plus_pre = nullptr;
    double *d_u_split_plus_pred = nullptr;
    double *d_v_split_plus_pred = nullptr;
    double *d_a_split_plus_pred = nullptr;

    double *d_edge_slip_w = nullptr;
    double *d_edge_slip_w_dot = nullptr;
    double *d_edge_slip_w_pre = nullptr;
    double *d_edge_slip_w_dot_pre = nullptr;
    double *d_edge_slip_w_pred = nullptr;
    double *d_edge_slip_w_dot_pred = nullptr;

    double *d_gl_ghost_g = nullptr;
    double *d_gl_ghost_g_dot = nullptr;
    double *d_gl_ghost_g_pre = nullptr;
    double *d_gl_ghost_g_dot_pre = nullptr;
    double *d_gl_ghost_g_pred = nullptr;
    double *d_gl_ghost_g_dot_pred = nullptr;
    bool ghost_seeded = false;
    bool ghost_seeded_pre = false;
    bool ghost_seeded_pred = false;
    bool hht_initialized = false;
    bool hht_initialized_pre = false;
    bool hht_initialized_pred = false;

    /* Per-cell nonlinear kinematics & tangent cache (setup-allocated) */
    double *d_cell_f_mat = nullptr;      /* 9 * n_cells */
    double *d_cell_s_tot_mat = nullptr;  /* 9 * n_cells */
    double *d_cell_d_mat = nullptr;      /* 36 * n_cells */
    double *d_cell_h_mat = nullptr;      /* 9 * n_cells */
    double *d_cell_pk1_mat = nullptr;    /* 9 * n_cells */
    double *d_cell_e_voigt = nullptr;    /* 6 * n_cells (engineering Voigt) */
    double *d_cell_s_el_voigt = nullptr; /* 6 * n_cells (elastic PK2 Voigt) */
    double *d_cell_psi = nullptr;        /* n_cells */
    double *d_cell_rot_stress = nullptr; /* 3 * n_cells */
    double *d_cell_omega_v22 = nullptr;  /* 3 * n_cells */

    /* Per-edge gradient & force scratch (setup-allocated) */
    double *d_edge_g1[3]{};
    double *d_edge_g2[3]{};
    double *d_edge_g1_dot[3]{};
    double *d_edge_g2_dot[3]{};
    double *d_edge_g1_force[3]{};
    double *d_edge_g2_force[3]{};

    /* Packed solver scratch vectors (length n_pack, ALL setup-allocated -> 0 step allocs!) */
    double *d_pack_u = nullptr;
    double *d_pack_v = nullptr;
    double *d_pack_u_trial = nullptr;
    double *d_pack_v_trial = nullptr;
    double *d_pack_res = nullptr;
    double *d_pack_rhs = nullptr;
    double *d_pack_du = nullptr;
    double *d_pack_r = nullptr;
    double *d_pack_z = nullptr;
    double *d_pack_p = nullptr;
    double *d_pack_ap = nullptr;
    double *d_pack_diag_inv = nullptr;
    double *d_pack_u_n = nullptr;
    double *d_pack_v_n = nullptr;
    double *d_pack_a_n = nullptr;
    double *d_pack_f0 = nullptr;
    double *d_pack_a_curr = nullptr;
    double *d_pack_a_pre = nullptr;
    double *d_pack_a_pred = nullptr;
    double *d_pack_tmp_dof = nullptr; /* n_dof for RBM projection */

    /* Reduction scalars & fail-closed flags (setup-allocated) */
    double *d_scalars = nullptr; /* 16 doubles */
    int *d_inversion_flag = nullptr;

    /* Host-cached v2.2 telemetry */
    uint32_t last_newton_iterations = 0u;
    uint32_t total_newton_iterations = 0u;
    double last_newton_rel_residual = 0.0;
    double last_interface_energy_j = 0.0;
    double min_deformation_jacobian = 1.0;
    double max_green_lagrange_strain = 0.0;
};

/* ── Track B1: Device Coupled Piezoelectricity & IDT Electrodes Workspace (`piezo_gpu.cu`) ── */
struct DevicePiezoMaterial {
    uint32_t active;
    uint32_t pad0;
    double e_voigt[18];
    double eps_s[3][3];
    double free_charge_density;
};

struct DevicePiezoCellData {
    uint64_t cell_idx;
    uint32_t phi_dof;
    uint16_t mat_id;
    uint8_t k_count;
    uint8_t oc_count;
    uint8_t slot_kind[6];
    uint8_t k_slots[6];
    uint8_t oc_slots[6];
    uint8_t pad0[6];
    int32_t slot_bc_idx[6];
    int32_t slot_d0[6];
    int32_t slot_d1[6];
    double slot_bc_weight[6];
    double slot_w0[6];
    double slot_w1[6];
    double slot_dir_scale[6];
    double e6[6][6];
    double e_tilde[6][6];
    double p_tilde[6][6];
    double c_oc[6][6];
    double oc_from_k[6][6];
    double oc_from_eps[6][6];
};

struct DevicePiezoWorkspace {
    bool active = false;
    bool has_any_shear_coupling = false;
    bool has_prescribed_charge = false;
    bool use_cudss = false;
    uint32_t n_pcell = 0;
    uint32_t n_float = 0;
    uint32_t n_dof = 0;
    uint32_t bc_count = 0;
    uint32_t gauss_solver_policy = FULLMAG_FDM_PIEZO_GAUSS_SOLVER_AUTO;
    double gauss_rel_tol = 1.0e-12;
    double gauss_abs_tol = 1.0e-15;
    uint64_t nnz_full = 0;
    uint64_t nnz_lower = 0;

    /* Host copies retained for coupled quasistatic cuDSS saddle-point assembly */
    std::vector<DevicePiezoMaterial> h_materials;
    std::vector<DevicePiezoCellData> h_cells;
    std::vector<uint8_t> h_is_gauge_pinned;
    std::vector<int32_t> h_full_row_ptr;
    std::vector<int32_t> h_full_col_idx;
    std::vector<double> h_full_vals;

    /* Device setup-resident tables (allocated via context_gpu_workspace_cuda_malloc!) */
    DevicePiezoMaterial *d_materials = nullptr;
    fullmag_fdm_electric_bc_desc_v1 *d_bcs = nullptr;
    double *d_env_times = nullptr;
    double *d_env_values = nullptr;
    double *d_floating_charges = nullptr;
    DevicePiezoCellData *d_cells = nullptr;
    uint8_t *d_is_gauge_pinned = nullptr;

    /* Device CSR of K_{phi,phi} (full for SpMV/residual/PCG; lower for cuDSS SPD) */
    int32_t *d_full_row_ptr = nullptr;
    int32_t *d_full_col_idx = nullptr;
    double *d_full_vals = nullptr;
    double *d_diag_inv = nullptr;

    /* Pre-factorized cuDSS SPD solver for K_{phi,phi} */
    int32_t *d_low_row_ptr = nullptr;
    int32_t *d_low_col_idx = nullptr;
    double *d_low_vals = nullptr;
    cudssHandle_t cudss_handle = nullptr;
    cudssConfig_t cudss_config = nullptr;
    cudssData_t cudss_data = nullptr;
    cudssMatrix_t cudss_mat_a = nullptr;
    cudssMatrix_t cudss_vec_b = nullptr;
    cudssMatrix_t cudss_vec_x = nullptr;
    cudaEvent_t ev_pre = nullptr;
    cudaEvent_t ev_post = nullptr;

    /* Pre-allocated zero-step-allocation hot-loop & observable buffers */
    double *d_bc_voltages = nullptr;       /* max(bc_count, 1) */
    double *d_rhs_phi = nullptr;           /* n_dof */
    double *d_phi_dofs = nullptr;          /* n_dof */
    double *d_phi_dofs_pre = nullptr;      /* n_dof rollback */
    double *d_phi_dofs_pred = nullptr;     /* n_dof predictor */
    double *d_pcg_r = nullptr;             /* n_dof */
    double *d_pcg_z = nullptr;             /* n_dof */
    double *d_pcg_p = nullptr;             /* n_dof */
    double *d_pcg_ap = nullptr;            /* n_dof */
    double *d_cell_phi_e = nullptr;        /* n_cells */
    double *d_cell_e_field = nullptr;      /* 3 * n_cells */
    double *d_cell_d_field = nullptr;      /* 3 * n_cells */
    double *d_cell_sigma_piezo = nullptr;  /* 6 * n_cells */
    double *d_cell_sigma_prev = nullptr;   /* 6 * n_cells (saddle matvec scratch) */
    double *d_pcell_e_elec = nullptr;      /* n_pcell */
    double *d_pcell_e_coup = nullptr;      /* n_pcell */
    double *d_piezo_reduce = nullptr;      /* 8 doubles: [e_elec, e_coup, max_phi, res2, rhs2, max_dg, max_g, tmp] */
    double *d_ghost_prev = nullptr;        /* max(n_ghost, 1) */

    /* Host-cached scalar observables (refreshed by elasto_get_piezo_scalars / elasto_get_scalars) */
    double last_e_elec_j = 0.0;
    double last_e_coup_j = 0.0;
    double last_h_piezo_j = 0.0;
    double last_gauss_residual_norm = 0.0;
    double last_max_abs_phi_e_v = 0.0;
};

/* ── Master GPU Elastodynamics Workspace owned by Context ── */
struct ElastodynamicsDeviceWorkspace {
    /* Core plan configuration */
    uint32_t mode = FULLMAG_FDM_MECH_MODE_PRESCRIBED_STRAIN;
    uint32_t scheme = FULLMAG_FDM_MECH_SCHEME_VERLET;
    uint32_t solver_requested = FULLMAG_FDM_MECH_SOLVER_AUTO;
    uint32_t solver_resolved = FULLMAG_FDM_MECH_SOLVER_DIRECT;
    uint32_t precision = FULLMAG_FDM_PRECISION_DOUBLE;
    bool plane_stress_2d = false;
    bool include_rotation = false;
    bool has_any_kv = false;
    bool has_any_aniso_coupling = false;
    bool has_omega_air = false;
    /* v2.1 magnetoelastic physics flags */
    bool use_mixed_up_incompressible = false;
    bool has_any_barnett = false;
    bool has_any_shape_rotation = false;
    bool cell_pressure_valid = false;
    bool cell_pressure_valid_pre = false;
    bool cell_pressure_valid_pred = false;
    bool has_dm_dt = false;
    bool has_dm_dt_end = false;
    bool thermal_bath_active = false;
    uint64_t thermal_seed = 0;
    double temperature_k = 0.0;
    double dt_mech_s = 1.0e-13;
    double elastic_rtol = 1.0e-11;
    uint32_t elastic_max_iter = 2000;
    /* 0.0 means unspecified -> precision-specific integrator fallback (FP64/FP32) remains active */
    double adaptive_u_atol_m = 0.0;
    double adaptive_u_rtol = 0.0;
    uint32_t subcycle_step_id = 0;
    uint32_t subcycle_step_id_pre = 0;
    uint32_t subcycle_step_id_pred = 0;

    /* Mechanical staggered grid geometry */
    uint32_t nx = 0, ny = 0, nz = 0;
    uint32_t fx_nx = 0, fy_ny = 0, fz_nz = 0;
    uint64_t n_cells = 0;
    uint64_t magnetic_sample_count = 0;
    uint32_t *d_magnetic_offsets = nullptr;
    fullmag_fdm_magnetic_sample_v1 *d_magnetic_samples = nullptr;
    MagneticQuadrature magnetic_quadrature() const { return {d_magnetic_offsets, d_magnetic_samples}; }

    uint64_t n_fx = 0, n_fy = 0, n_fz = 0;
    uint64_t n_edges[3]{};
    uint32_t edge_dims[3][3]{};
    uint32_t n_ghost = 0;
    uint32_t n_dof = 0;
    double dx = 0.0, dy = 0.0, dz = 0.0;
    double inv_dx = 0.0, inv_dy = 0.0, inv_dz = 0.0;
    double vc = 0.0;
    double origin[3]{};
    uint8_t periodic[3]{};
    uint32_t mag_subgrid_offset[3]{};

    /* Guard-band padded dimensions (03 §4.1) */
    uint32_t pad_x = kGuardAlignFp64;
    uint32_t pitch_x_fx = 0;
    uint32_t pitch_x_cell = 0;
    uint32_t pitch_y_cell = 0;
    uint32_t pitch_y_fy = 0;
    uint32_t nz_alloc_cell = 0;
    uint32_t nz_alloc_fz = 0;
    uint64_t padded_fx_count = 0;
    uint64_t padded_fy_count = 0;
    uint64_t padded_fz_count = 0;

    /* Materials (1-based: index 0 unused/air) */
    uint32_t material_count = 0;
    DeviceElasticMaterial *d_materials = nullptr;
    std::vector<DeviceElasticMaterial> h_materials;

    /* Cell arrays */
    uint16_t *d_material_id_mask = nullptr;
    double *d_theta_cell = nullptr;
    double *d_static_cell_stress_voigt = nullptr; /* 6 * n_cells */
    double *d_cell_vector_scratch = nullptr;      /* 3 * n_cells, transient shears or reconstructed snapshot */

    /* Staggered face & edge topology arrays */
    DeviceFaceInfo *d_faces_x = nullptr;
    DeviceFaceInfo *d_faces_y = nullptr;
    DeviceFaceInfo *d_faces_z = nullptr;
    DeviceEdgeInfo *d_edges[3]{};
    DeviceGhostEdgeRef *d_ghost_edges = nullptr;

    /* Active DOF -> (axis, face_idx) map for linear solvers */
    uint8_t *d_dof_axis = nullptr;
    int32_t *d_dof_face_idx = nullptr;

    /* Primary & Ping-Pong padded FP64 state buffers */
    PaddedFaceFieldFp64 u{};
    PaddedFaceFieldFp64 v{};
    PaddedFaceFieldFp64 u_next{};
    PaddedFaceFieldFp64 v_next{};
    /* Compact force buffers (n_fx, n_fy, n_fz) */
    double *d_fx = nullptr, *d_fy = nullptr, *d_fz = nullptr;
    bool forces_valid = false;
    bool forces_valid_pre = false;
    bool forces_valid_pred = false;
    double *d_fx_pre = nullptr, *d_fy_pre = nullptr, *d_fz_pre = nullptr;
    double *d_fx_pred = nullptr, *d_fy_pred = nullptr, *d_fz_pred = nullptr;

    /* Rollback & Hermite predictor state copies */
    PaddedFaceFieldFp64 u_pre_step{};
    PaddedFaceFieldFp64 v_pre_step{};
    PaddedFaceFieldFp64 u_pred{};
    PaddedFaceFieldFp64 v_pred{};
    /* Dedicated matrix-free matvec & ghost-operator scratch (never aliases u_next or u_pred!) */
    PaddedFaceFieldFp64 u_matvec_scratch{};
    PaddedFaceFieldFp64 u_zero_scratch{};

    /* FP32 incremental perturbation state (verlet_3p5d_fp32.cu) */
    PaddedFaceFieldFp64 u_ref_fp64{};
    PaddedFaceFieldFp32 du_fp32{};
    PaddedFaceFieldFp32 v_fp32{};
    PaddedFaceFieldFp32 du_next_fp32{};
    PaddedFaceFieldFp32 v_next_fp32{};
    PaddedFaceFieldFp32 du_pre_fp32{};
    PaddedFaceFieldFp32 v_pre_fp32{};
    PaddedFaceFieldFp32 du_pred_fp32{};
    PaddedFaceFieldFp32 v_pred_fp32{};

    /* Boundary ghost shear & BDF2 history buffers */
    double *d_bdy_ghost_gamma_buf = nullptr;      /* n_ghost */
    double *d_bdy_ghost_gamma_scratch = nullptr;  /* n_ghost (dedicated matvec / IMEX-z scratch!) */
    double *d_bdy_eps_hist_buf = nullptr;         /* 2 * n_ghost: [eps^n, eps^{n-1}] */
    uint32_t bdf2_valid_steps = 0;
    double bdf2_last_dt = 0.0;
    double *d_bdy_ghost_gamma_pre = nullptr;
    double *d_bdy_eps_hist_pre = nullptr;
    uint32_t bdf2_valid_steps_pre = 0;
    double bdf2_last_dt_pre = 0.0;
    double *d_bdy_ghost_gamma_pred = nullptr;
    double *d_bdy_eps_hist_pred = nullptr;
    uint32_t bdf2_valid_steps_pred = 0;
    double bdf2_last_dt_pred = 0.0;
    /* Dynamic tangential traction scratch [2 * n_ghost] = (t_p_on_q, t_q_on_p) */
    double *d_bdy_dyn_traction = nullptr;
    /* Pre-allocated coupled ghost closure (Variant A Jacobi + Variant B PCG) scratch */
    double *d_ghost_edot_buf = nullptr;           /* n_ghost */
    double *d_ghost_rhs = nullptr;                /* n_ghost */
    double *d_ghost_diag = nullptr;               /* n_ghost */
    double *d_ghost_r = nullptr;                  /* n_ghost */
    double *d_ghost_z = nullptr;                  /* n_ghost */
    double *d_ghost_p = nullptr;                  /* n_ghost */
    double *d_ghost_ap = nullptr;                 /* n_ghost */
    double *d_ghost_scalars = nullptr;            /* 8 doubles: [rhs2, res2, rz, rz_new, pap, alpha, beta, converged] */

    /* Scratch cell/edge stress & kinematics buffers (all pre-allocated!) */
    double *d_cell_eps_voigt = nullptr;    /* 6 * n_cells */
    double *d_cell_edot_voigt = nullptr;   /* 6 * n_cells */
    double *d_cell_omega = nullptr;        /* 3 * n_cells */
    double *d_cell_anis_shear = nullptr;   /* 3 * n_cells [yz, xz, xy] */
    double *d_cell_mel_rot = nullptr;      /* 3 * n_cells [yz, xz, xy] */
    double *d_cell_drive_stress = nullptr; /* 6 * n_cells */
    double *d_cell_sigma_norm = nullptr;   /* 3 * n_cells */
    double *d_cell_sigma_voigt = nullptr;  /* 6 * n_cells (observables / full stress) */
    /* Interleaved XYZ per magnetic overlap sample. RK stages remain immutable throughout
     * each mechanical subcycle; both the linear predictor and cubic corrector write only
     * to the subcycle pair. */
    double *d_cell_m_mech = nullptr;
    double *d_cell_m_stage_a = nullptr;
    double *d_cell_m_stage_b = nullptr;
    double *d_subcycle_m_a = nullptr;
    double *d_subcycle_m_b = nullptr;
    double *d_hermite_m0 = nullptr;
    double *d_hermite_h_dm0 = nullptr;
    double *d_hermite_m1 = nullptr;
    double *d_hermite_h_dm1 = nullptr;
    double *d_cell_h_mel_mech = nullptr;
    double *d_cell_eden_el = nullptr;      /* n_cells */
    double *d_cell_eden_mel = nullptr;     /* n_cells */
    double *d_cell_eden_kin = nullptr;     /* n_cells */
    double *d_edge_eps[3]{};
    double *d_edge_eps_rate[3]{};
    double *d_edge_omega[3]{};
    double *d_edge_sigma_sym[3]{};
    double *d_edge_sigma_rot[3]{};
    /* v2.1 pre-allocated device buffers (Barnett/EdH, mixed u-p pressure) */
    double *d_cell_omega_lat = nullptr;      /* 3 * n_cells: cell-avg 0.5*curl(v) [rad/s] */
    double *d_cell_sigma_edh = nullptr;      /* 3 * n_cells: cell-avg sigma_EdH [yz,xz,xy] [Pa] */
    double *d_cell_pressure = nullptr;       /* n_cells: mixed u-p pressure p_c [Pa] */
    double *d_cell_pressure_pre = nullptr;   /* n_cells: pre-step rollback copy */
    double *d_cell_pressure_pred = nullptr;  /* n_cells: Hermite predictor copy */
    double *d_cell_dm_dt = nullptr;          /* 3 * magnetic_sample_count: stage/start dm/dt */
    double *d_cell_dm_dt_end = nullptr;      /* 3 * magnetic_sample_count: substep end dm/dt */
    double *d_edge_omega_dot[3]{};           /* n_edges[fam]: velocity edge rotation rate */
    uint32_t *d_barnett_sample_mech_cell = nullptr; /* magnetic_sample_count: sample k -> mech cell c (multilayer Barnett pull) */

    /* Single-grid magnetic H_mel buffers (fused inside demag_fp64 / demag_fp32) */
    void *d_mag_h_mel_x = nullptr;
    void *d_mag_h_mel_y = nullptr;
    void *d_mag_h_mel_z = nullptr;
    /* Multilayer per-layer H_mel buffers (fused inside multilayer_effective_field) */
    std::vector<void *> d_layer_h_mel_x;
    std::vector<void *> d_layer_h_mel_y;
    std::vector<void *> d_layer_h_mel_z;
    std::vector<uint64_t> layer_cell_counts;

    /* Multilayer exact volume-weighted overlap maps */
    DeviceMultilayerPushMap push_map{};
    DeviceMultilayerPullMap pull_map{};

    /* Absorbers, drives, RBM nullspace, and sub-solvers */
    DeviceAdeCfsPmlState pml{};
    DeviceAcousticDrives drives{};
    DeviceRbmNullspace rbm{};
    FdmElasticCudssSolver cudss{};
    FdmGeometricMgSolver gmg{};
    FdmSpectralZThomasPcgSolver spectral_pcg{};
    FdmImexZWorkspace imex_z{};
    FdmImplicitHhtWorkspace hht{};
    DeviceV22State v22{};
    DevicePiezoWorkspace piezo{};

    /* Reduction scratch & latest scalar observables (host-cached) */
    // Entries 0..4 are energy and extrema. The quasistatic scalar pass
    // uses scratch 6 for load potential and 7 for electric enthalpy.
    double *d_energy_reduce = nullptr; /* 8 doubles */
    bool has_static_face_forces = false;
    bool has_static_tangential_loads = false;
    bool has_load_potential_sample = false;
    double last_load_potential_j = 0.0;
    double last_e_el = 0.0;
    double last_e_kin_el = 0.0;
    double last_e_mel = 0.0;
    double last_residual_norm = 0.0;
    double last_max_disp_m = 0.0;
    double last_max_strain = 0.0;
    double last_eta_u = 0.0;

    /* Host topology copies retained for CSR assembly / checkpoint size queries */
    std::vector<uint16_t> h_material_id_mask;
    std::vector<double> h_theta_cell;
    std::vector<DeviceFaceInfo> h_faces_x;
    std::vector<DeviceFaceInfo> h_faces_y;
    std::vector<DeviceFaceInfo> h_faces_z;
    std::vector<DeviceEdgeInfo> h_edges[3];
    std::vector<DeviceGhostEdgeRef> h_ghost_edges;
    std::vector<uint8_t> h_dof_axis;
    std::vector<int32_t> h_dof_face_idx;

    /* Coupled adaptive DP45 graph state (adaptive_graph.cu) */
    cudaGraph_t coupled_verlet_step_graph = nullptr;
    cudaGraphExec_t coupled_verlet_step_exec = nullptr;
    double *coupled_graph_bound_ux = nullptr;
    double *coupled_graph_bound_vx = nullptr;
    bool coupled_graph_valid = false;
    uint64_t coupled_graph_launch_count = 0;

    /* Inline padded index helpers */
    __host__ __device__ inline uint64_t idx_fx(uint32_t ix, uint32_t iy, uint32_t iz) const {
        return (static_cast<uint64_t>(iz) + 1u) * pitch_y_cell * pitch_x_fx +
               (static_cast<uint64_t>(iy) + 1u) * pitch_x_fx +
               (pad_x + ix);
    }
    __host__ __device__ inline uint64_t idx_fy(uint32_t ix, uint32_t iy, uint32_t iz) const {
        return (static_cast<uint64_t>(iz) + 1u) * pitch_y_fy * pitch_x_cell +
               (static_cast<uint64_t>(iy) + 1u) * pitch_x_cell +
               (pad_x + ix);
    }
    __host__ __device__ inline uint64_t idx_fz(uint32_t ix, uint32_t iy, uint32_t iz) const {
        return (static_cast<uint64_t>(iz) + 1u) * pitch_y_cell * pitch_x_cell +
               (static_cast<uint64_t>(iy) + 1u) * pitch_x_cell +
               (pad_x + ix);
    }
};

/* ── Extended host-side binding payload (passed via append-only C API helper) ── */
struct ElastodynamicsExtendedBinding {
    const fullmag_fdm_elastodynamics_magnetic_ext_v2 *magnetic_quadrature = nullptr;
    double mech_origin_m[3]{};
    uint32_t mag_subgrid_offset[3]{};
    double dt_mech_s = 0.0;
    uint32_t solver_override = 0; /* 0 = use desc.linear_solver, 4 = Iterative(auto GMG/Spectral) */
    uint8_t periodic_override[3]{};
    bool has_periodic_override = false;
    bool plane_stress_2d = false;
    bool include_rotation = false;
    bool thermal_bath = false;
    double temperature_k = 0.0;
    uint64_t thermal_seed = 0;
    /* Optional uint16_t per-cell material mask (>255 materials) */
    const uint16_t *material_id_u16 = nullptr;
    /* Optional per-cell theta_c overrides (length n_cells if non-null) */
    const double *theta_cell_override = nullptr;
    /* Optional per-material anisotropy/delta_kc1/alpha_z/alpha_kv_z/crystal_rot/ms/beta_k extensions */
    const double *mat_ms = nullptr;
    const double *mat_beta_k = nullptr;
    const double *mat_alpha_z = nullptr;
    const double *mat_alpha_kv_z = nullptr;
    const double *mat_delta_kc1_ms = nullptr;
    const double *mat_theta_c = nullptr;
    const double *mat_crystal_rot = nullptr; /* 9 * n_mat row-major 3x3 */
    const uint8_t *mat_mel_law_kind = nullptr;
    const double *mat_b3 = nullptr;
    const double *mat_b4 = nullptr;
    const double *mat_iso_b = nullptr;
    const uint8_t *mat_include_rotation = nullptr;
    const uint8_t *mat_is_ferromagnet = nullptr;
    const uint8_t *mat_aniso_ref_stress_free = nullptr;
    const uint8_t *mat_thermal_bath = nullptr;
    const double *mat_ku1 = nullptr;
    const double *mat_ku2 = nullptr;
    const double *mat_u_axis = nullptr; /* 3 * n_mat */
    const double *mat_kc1 = nullptr;
    const double *mat_kc2 = nullptr;
    const double *mat_kc3 = nullptr;
    const double *mat_c1 = nullptr; /* 3 * n_mat */
    const double *mat_c2 = nullptr; /* 3 * n_mat */
    const double *mat_c3 = nullptr; /* 3 * n_mat */
    const uint8_t *mat_has_uniaxial = nullptr;
    const uint8_t *mat_has_cubic = nullptr;
    /* Optional per-BC static traction [3 * n_bc] or target displacement [3 * n_bc] */
    const uint32_t *bc_kind_override = nullptr;
    const double *bc_pml_width_m = nullptr;
    const double *bc_vec_values = nullptr;
    const double *bc_impedance_vals = nullptr; /* 2 * n_bc: (Z_p, Z_s) */
    const uint8_t *bc_faces_mask = nullptr;    /* 6 * n_bc: [x-,x+,y-,y+,z-,z+] */
    /* Optional per-face ABL damping rates [s^-1] */
    const double *abl_face_x = nullptr;
    const double *abl_face_y = nullptr;
    const double *abl_face_z = nullptr;
    /* Optional static per-cell eigenstress (6 * n_cells), per-face forces, ghost tractions */
    const double *static_cell_stress_voigt = nullptr;
    const double *static_face_force_x = nullptr;
    const double *static_face_force_y = nullptr;
    const double *static_face_force_z = nullptr;
    /* Optional per-BC owner material id (0 = global) */
    const uint32_t *bc_owner_material_id = nullptr;
    /* Optional multilayer overlap table entries */
    uint32_t push_entry_count = 0;
    const uint32_t *push_offsets = nullptr;   /* n_cells + 1 */
    const uint32_t *push_layer_idx = nullptr;
    const uint32_t *push_mag_cell = nullptr;
    const double *push_weights = nullptr;
    uint32_t pull_layer_count = 0;
    const uint32_t *const *pull_offsets = nullptr;
    const uint32_t *const *pull_mech_cell = nullptr;
    const double *const *pull_weights = nullptr;
    const uint64_t *pull_layer_cell_counts = nullptr;
    /* Optional compiled acoustic drives */
    uint32_t drive_meta_count = 0;
    const DeviceAcousticDriveMeta *drive_meta = nullptr;
    uint32_t drive_table_count = 0;
    const double *drive_table_t = nullptr;
    const double *drive_table_v = nullptr;
    uint32_t drive_face_count = 0;
    const DeviceDriveFaceEntry *drive_face_entries = nullptr;
    uint32_t drive_ghost_count = 0;
    const DeviceDriveGhostEntry *drive_ghost_entries = nullptr;
    uint32_t drive_cell_count = 0;
    const DeviceDriveCellStressEntry *drive_cell_entries = nullptr;
};

/* ============================================================================
 * Module Entrypoints Across the 9 CUDA Translation Units
 * ============================================================================ */

/* 1. workspace.cu */
bool elasto_bind_workspace(
    Context &ctx,
    const fullmag_fdm_elastodynamics_desc_v1 &desc,
    const ElastodynamicsExtendedBinding *ext);
bool elasto_set_v21_physics_c(
    Context &ctx,
    const fullmag_fdm_elastodynamics_v21_physics_desc_v1 &desc);
bool elasto_set_v22_c(
    Context &ctx,
    const fullmag_fdm_elastodynamics_v22_desc_v1 &desc);
bool elasto_get_v22_telemetry_c(
    const Context &ctx,
    fullmag_fdm_elastodynamics_v22_telemetry_v1 &out_telemetry);
void elasto_v22_free(Context &ctx);
bool elasto_v22_solve_quasistatic_gpu(
    Context &ctx,
    const double *d_m_mech,
    double time_s,
    cudaStream_t stream);
bool elasto_v22_verlet_substep_gpu(
    Context &ctx,
    const double *d_m_start,
    const double *d_m_end,
    double t_start,
    double dt_sub,
    cudaStream_t stream);
bool elasto_v22_hht_substep_gpu(
    Context &ctx,
    const double *d_m_start,
    const double *d_m_end,
    double t_start,
    double dt_sub,
    cudaStream_t stream);
bool elasto_v22_eval_h_mel_and_energies_gpu(
    Context &ctx,
    double time_s,
    bool write_mag_h_mel,
    cudaStream_t stream);
bool elasto_v22_reconstruct_and_copy_field_f64(
    Context &ctx,
    uint32_t field_id,
    double *host_out,
    uint64_t host_len,
    cudaStream_t stream);
bool elasto_v22_snapshot_copy_async(
    Context &ctx,
    int dir, /* 0=primary->pre, 1=pre->primary, 2=primary->pred, 3=pred->primary */
    cudaStream_t stream);
bool elasto_v22_run_gpu_probe(
    const char *case_name,
    std::string &out_json,
    std::string &err_out);
void elasto_free_workspace(Context &ctx);
bool elasto_push_magnetization_to_mech(
    Context &ctx,
    const DeviceVectorField &m_single,
    double *d_m_mech_out,
    cudaStream_t stream);
bool elasto_push_multilayer_field_to_mech(
    Context &ctx,
    DeviceVectorField DeviceMultilayerLayer::*field,
    double *d_out,
    cudaStream_t stream);
bool elasto_push_multilayer_m_to_mech(
    Context &ctx,
    double *d_m_mech_out,
    cudaStream_t stream);
bool elasto_compute_h_mel_and_energies(
    Context &ctx,
    double time_s,
    bool write_mag_h_mel,
    cudaStream_t stream);
bool elasto_reconstruct_and_copy_field_f64(
    Context &ctx,
    uint32_t field_id,
    double *host_out,
    uint64_t host_len);
bool elasto_last_load_potential(const Context &ctx, double &potential_j);
bool elasto_get_scalars(
    Context &ctx,
    double &e_el,
    double &e_kin_el,
    double &e_mel,
    double &residual_norm,
    double &max_disp_m,
    double &max_strain);
bool elasto_snapshot_state_to_pre_step(Context &ctx, cudaStream_t stream);
bool elasto_restore_state_from_pre_step(Context &ctx, cudaStream_t stream);
bool elasto_snapshot_state_to_pred(Context &ctx, cudaStream_t stream);
bool elasto_restore_state_from_pred(Context &ctx, cudaStream_t stream);
uint64_t elasto_checkpoint_payload_bytes(const Context &ctx);
bool elasto_checkpoint_validate_raw(const Context &ctx, const std::byte *src, uint64_t bytes);
bool elasto_checkpoint_export_raw(Context &ctx, std::byte *dst, uint64_t capacity);
bool elasto_checkpoint_import_raw(Context &ctx, const std::byte *src, uint64_t bytes);
bool context_ensure_coupled_elasto_rollback_graph(Context &ctx);
bool context_launch_coupled_elasto_rollback_graph(Context &ctx, cudaStream_t stream);

/* 2. verlet_3p5d_fp64.cu */
bool elasto_compute_cell_omega_lat_fp64(
    Context &ctx,
    const double *vx,
    const double *vy,
    const double *vz,
    const double *ghost_edot,
    double *d_out_omega_lat,
    cudaStream_t stream);
bool elasto_compute_cell_sigma_edh_fp64(
    Context &ctx,
    const double *d_m_mech,
    const double *d_dm_dt,
    const double *d_omega_lat,
    double *d_out_sigma_edh,
    cudaStream_t stream);
bool elasto_add_barnett_torque_fp64(
    Context &ctx,
    const DeviceVectorField &m_field,
    DeviceVectorField &rhs_out,
    cudaStream_t stream);
bool elasto_add_barnett_torque_multilayer_layer_fp64(
    Context &ctx,
    size_t layer_idx,
    const DeviceVectorField &m_field,
    DeviceVectorField &rhs_out,
    bool recompute_omega_lat,
    cudaStream_t stream);
bool elasto_add_barnett_torque_multilayer_fp64(
    Context &ctx,
    DeviceVectorField DeviceMultilayerLayer::*stage,
    cudaStream_t stream);
bool elasto_evaluate_forces_fp64(
    Context &ctx,
    const double *d_m_mech,
    double time_s,
    double dt_step,
    bool update_bdf2_hist,
    bool advance_pml,
    cudaStream_t stream,
    ElasticStiffnessModeId stiff_mode = kStiffFull,
    const double *d_cell_p_shift = nullptr,
    const double *d_dm_dt_override = nullptr,
    bool freeze_zero_phi = false);
bool elasto_solve_boundary_ghost_shear_fp64(
    Context &ctx,
    const double *d_m_mech,
    double time_s,
    double dt_step,
    bool update_bdf2_hist,
    cudaStream_t stream,
    ElasticStiffnessModeId stiff_mode = kStiffFull,
    const double *d_cell_sigma_edh = nullptr,
    const double *d_cell_p_shift = nullptr,
    const double *d_extra_cell_stress = nullptr);
bool elasto_solve_boundary_ghost_closure_ex(
    Context &ctx,
    const double *ux,
    const double *uy,
    const double *uz,
    const double *vx,
    const double *vy,
    const double *vz,
    const double *d_m_mech,
    double dt_step,
    bool use_visc_bdf,
    bool viscous_only,
    bool linear_homogeneous_only,
    double linear_viscous_ratio,
    bool homogeneous_dirichlet,
    bool include_static_loads,
    bool has_dyn_traction,
    bool has_cell_drive,
    double *ghost_eps_out,
    cudaStream_t stream,
    ElasticStiffnessModeId stiff_mode = kStiffFull,
    const double *d_cell_sigma_edh = nullptr,
    const double *d_cell_p_shift = nullptr,
    const double *d_extra_cell_stress = nullptr);
bool elasto_snapshot_strain_rates(Context &ctx, cudaStream_t stream);
bool elasto_eval_pure_viscous_forces_fp64(
    Context &ctx,
    const double *vx,
    const double *vy,
    const double *vz,
    double *d_fx_out,
    double *d_fy_out,
    double *d_fz_out,
    cudaStream_t stream);
bool elasto_commit_bdf2_ghost_history_fp64(
    Context &ctx,
    double dt_step,
    cudaStream_t stream);
bool elasto_verlet_substep_fp64(
    Context &ctx,
    const double *d_m_start,
    const double *d_m_end,
    double t_start,
    double dt_sub,
    cudaStream_t stream);
bool elasto_advance_stage_subcycled(
    Context &ctx,
    double t_start,
    double dt_stage,
    const double *d_m_start,
    const double *d_m_end,
    cudaStream_t stream);
bool elasto_advance_hermite_corrector_on_stages(
    Context &ctx,
    double t_start,
    double h_step,
    const double *stage_c,
    uint32_t stage_count,
    const double *d_m0,
    const double *d_h_dm0,
    const double *d_m1,
    const double *d_h_dm1,
    double atol_u,
    double rtol_u,
    double &out_eta_u,
    cudaStream_t stream);
bool elasto_eval_cubic_hermite_m(
    Context &ctx,
    const double *d_m0,
    const double *d_h_dm0,
    const double *d_m1,
    const double *d_h_dm1,
    double theta,
    double *d_m_out,
    cudaStream_t stream);
bool elasto_eval_cubic_hermite_m_and_dm_dt(
    Context &ctx,
    const double *d_m0,
    const double *d_h_dm0,
    const double *d_m1,
    const double *d_h_dm1,
    double theta,
    double h_step,
    double *d_m_out,
    double *d_dm_dt_out,
    cudaStream_t stream);

/* 3. verlet_3p5d_fp32.cu */
bool elasto_sync_fp32_from_fp64(Context &ctx, cudaStream_t stream);
bool elasto_sync_fp64_from_fp32(Context &ctx, cudaStream_t stream);
bool elasto_verlet_substep_fp32(
    Context &ctx,
    const double *d_m_start,
    const double *d_m_end,
    double t_start,
    double dt_sub,
    cudaStream_t stream);

/* 4. imex_z_thomas.cu */
bool elasto_imex_z_init(Context &ctx);
void elasto_imex_z_free(Context &ctx);
bool elasto_imex_z_substep_fp64(
    Context &ctx,
    const double *d_m_start,
    const double *d_m_end,
    double t_start,
    double dt_sub,
    cudaStream_t stream);

/* 5. implicit_hht_gpu.cu */
bool elasto_hht_init(Context &ctx);
void elasto_hht_free(Context &ctx);
bool elasto_hht_substep_fp64(
    Context &ctx,
    const double *d_m_start,
    const double *d_m_end,
    double t_start,
    double dt_sub,
    cudaStream_t stream);

/* 6. absorbers_drives_fdt.cu */
bool elasto_absorbers_drives_init(
    Context &ctx,
    const fullmag_fdm_elastodynamics_desc_v1 &desc,
    const ElastodynamicsExtendedBinding *ext);
void elasto_absorbers_drives_free(Context &ctx);
bool elasto_eval_drives_at_time(
    Context &ctx,
    double time_s,
    cudaStream_t stream);
bool elasto_apply_drive_cell_stresses(
    Context &ctx,
    double *d_cell_sigma_norm,
    cudaStream_t stream);
bool elasto_apply_drive_cell_stresses_voigt(
    Context &ctx,
    double *d_cell_drive_stress_voigt,
    cudaStream_t stream);
bool elasto_apply_drive_face_forces(
    Context &ctx,
    double *d_fx,
    double *d_fy,
    double *d_fz,
    cudaStream_t stream);
bool elasto_apply_drive_ghost_tractions(
    Context &ctx,
    double *d_bdy_dyn_traction,
    cudaStream_t stream);
bool elasto_apply_pml_strain_stretch(
    Context &ctx,
    double *d_cell_eps_voigt,
    double dt_step,
    bool advance_memory,
    cudaStream_t stream);
bool elasto_apply_pml_edge_stretch(
    Context &ctx,
    double dt_step,
    bool advance_memory,
    cudaStream_t stream);
bool elasto_apply_pml_stress_divergence(
    Context &ctx,
    double *d_fx,
    double *d_fy,
    double *d_fz,
    double dt_step,
    bool advance_memory,
    cudaStream_t stream);
bool elasto_add_fdt_langevin_half_kick(
    Context &ctx,
    double dt_sub,
    uint32_t step_id,
    uint32_t half_kick_id,
    cudaStream_t stream);

/* 7. elastic_cudss_solver.cu */
bool elasto_rbm_build(Context &ctx);
bool elasto_rbm_update_curvature(Context &ctx, cudaStream_t stream);
bool elasto_rbm_check_load(Context &ctx, const double *d_rhs, cudaStream_t stream);
bool elasto_rbm_finish_preconditioner(Context &ctx, const double *d_rhs, double *d_x, cudaStream_t stream);
void elasto_rbm_free(Context &ctx);
bool elasto_rbm_project_dof_vector(
    Context &ctx,
    double *d_vec,
    cudaStream_t stream);
bool elasto_cudss_init(Context &ctx, bool &resource_limited);
void elasto_cudss_free(Context &ctx);
bool elasto_cudss_solve(
    Context &ctx,
    const double *d_m_mech,
    double time_s,
    cudaStream_t stream);

/* 8. geometric_mg_and_spectral_pcg.cu */
bool elasto_gmg_init(Context &ctx);
void elasto_gmg_free(Context &ctx);
bool elasto_gmg_solve(
    Context &ctx,
    const double *d_m_mech,
    double time_s,
    cudaStream_t stream);
bool elasto_spectral_pcg_init(Context &ctx);
void elasto_spectral_pcg_free(Context &ctx);
bool elasto_spectral_pcg_solve(
    Context &ctx,
    const double *d_m_mech,
    double time_s,
    cudaStream_t stream);

/* 9. piezo_gpu.cu (Track B1: Coupled 2D/3D Piezoelectricity & IDT Electrodes) */
bool elasto_set_piezo_v1(
    Context &ctx,
    const fullmag_fdm_piezo_desc_v1 &desc);
void elasto_free_piezo(Context &ctx);
bool elasto_piezo_solve_for_strain_fp64(
    Context &ctx,
    const double *d_cell_eps_voigt,
    double time_s,
    bool homogeneous,
    cudaStream_t stream);
bool elasto_piezo_eval_given_phi_fp64(
    Context &ctx,
    const double *d_cell_eps_voigt,
    const double *d_phi_dofs_in,
    double phi_scale,
    double time_s,
    bool homogeneous,
    double *d_out_sigma_piezo,
    double *d_out_gauss_res_scaled,
    double gauss_out_scale,
    cudaStream_t stream);
bool elasto_piezo_check_ghost_diff_fp64(
    Context &ctx,
    const double *d_cur,
    const double *d_prev,
    uint32_t n_ghost,
    double &out_max_diff,
    double &out_max_val,
    cudaStream_t stream);
bool elasto_piezo_check_vec_diff_fp64(
    Context &ctx,
    const double *d_cur,
    const double *d_prev,
    uint64_t n_len,
    double &out_max_diff,
    double &out_max_val,
    cudaStream_t stream);
bool elasto_get_piezo_scalars(
    Context &ctx,
    fullmag_fdm_piezo_scalars_v1 &out_scalars);

/* Unified quasistatic dispatcher (direct cuDSS / GeometricMG / SpectralZThomasPCG) */
bool elasto_solve_quasistatic(
    Context &ctx,
    double time_s,
    bool is_multilayer,
    cudaStream_t stream);

/* Matrix-free K_h * x (and (K_h + ratio * C_KV) * x) operator (shared by GMG, SpectralPCG, HHT, cuDSS PCG) */
bool elasto_apply_stiffness_matvec(
    Context &ctx,
    const double *d_x_dof,
    double *d_y_dof,
    cudaStream_t stream);
bool elasto_apply_stiffness_matvec_ex(
    Context &ctx,
    const double *d_x_dof,
    double *d_y_dof,
    double linear_viscous_ratio,
    cudaStream_t stream,
    bool with_rotation = true,
    ElasticStiffnessModeId stiff_mode = kStiffFull,
    const double *d_extra_cell_stress = nullptr,
    bool skip_internal_piezo = false);
bool elasto_assemble_quasistatic_rhs(
    Context &ctx,
    const double *d_m_mech,
    double time_s,
    double *d_rhs_dof,
    cudaStream_t stream,
    ElasticStiffnessModeId stiff_mode = kStiffFull,
    bool freeze_zero_phi = false);
bool elasto_scatter_dof_to_padded_u(
    Context &ctx,
    const double *d_x_dof,
    cudaStream_t stream);
bool elasto_gather_padded_u_to_dof(
    Context &ctx,
    double *d_x_dof,
    cudaStream_t stream);

/* ============================================================================
 * Shared Inline Host/Device Staggered Geometry & Physics Primitives
 * ============================================================================ */

struct PaddedGridDims {
    uint32_t nx, ny, nz;
    uint32_t fx_nx, fy_ny, fz_nz;
    uint32_t pad_x;
    uint32_t pitch_x_fx, pitch_x_cell;
    uint32_t pitch_y_cell, pitch_y_fy;
    uint8_t periodic[3];
    double inv_dx, inv_dy, inv_dz, vc;

    __host__ __device__ inline uint64_t idx_fx_xyz(uint32_t ix, uint32_t iy, uint32_t iz) const {
        return (static_cast<uint64_t>(iz) + 1u) * pitch_y_cell * pitch_x_fx +
               (static_cast<uint64_t>(iy) + 1u) * pitch_x_fx + (pad_x + ix);
    }
    __host__ __device__ inline uint64_t idx_fy_xyz(uint32_t ix, uint32_t iy, uint32_t iz) const {
        return (static_cast<uint64_t>(iz) + 1u) * pitch_y_fy * pitch_x_cell +
               (static_cast<uint64_t>(iy) + 1u) * pitch_x_cell + (pad_x + ix);
    }
    __host__ __device__ inline uint64_t idx_fz_xyz(uint32_t ix, uint32_t iy, uint32_t iz) const {
        return (static_cast<uint64_t>(iz) + 1u) * pitch_y_cell * pitch_x_cell +
               (static_cast<uint64_t>(iy) + 1u) * pitch_x_cell + (pad_x + ix);
    }
    __host__ __device__ inline uint64_t compact_fx_to_padded(int32_t f) const {
        uint32_t u = static_cast<uint32_t>(f);
        uint32_t ix = u % fx_nx;
        uint32_t rem = u / fx_nx;
        uint32_t iy = rem % ny;
        uint32_t iz = rem / ny;
        return idx_fx_xyz(ix, iy, iz);
    }
    __host__ __device__ inline uint64_t compact_fy_to_padded(int32_t f) const {
        uint32_t u = static_cast<uint32_t>(f);
        uint32_t ix = u % nx;
        uint32_t rem = u / nx;
        uint32_t iy = rem % fy_ny;
        uint32_t iz = rem / fy_ny;
        return idx_fy_xyz(ix, iy, iz);
    }
    __host__ __device__ inline uint64_t compact_fz_to_padded(int32_t f) const {
        uint32_t u = static_cast<uint32_t>(f);
        uint32_t ix = u % nx;
        uint32_t rem = u / nx;
        uint32_t iy = rem % ny;
        uint32_t iz = rem / ny;
        return idx_fz_xyz(ix, iy, iz);
    }
    __host__ __device__ inline double read_u(
        uint8_t axis, int32_t compact_f,
        const double *ux, const double *uy, const double *uz) const
    {
        if (axis == 0) return ux[compact_fx_to_padded(compact_f)];
        if (axis == 1) return uy[compact_fy_to_padded(compact_f)];
        return uz[compact_fz_to_padded(compact_f)];
    }
    __host__ __device__ inline double read_u_f32_plus_ref(
        uint8_t axis, int32_t compact_f,
        const double *u_ref_x, const double *u_ref_y, const double *u_ref_z,
        const float *du_x, const float *du_y, const float *du_z) const
    {
        if (axis == 0) {
            uint64_t p = compact_fx_to_padded(compact_f);
            return u_ref_x[p] + static_cast<double>(du_x[p]);
        }
        if (axis == 1) {
            uint64_t p = compact_fy_to_padded(compact_f);
            return u_ref_y[p] + static_cast<double>(du_y[p]);
        }
        uint64_t p = compact_fz_to_padded(compact_f);
        return u_ref_z[p] + static_cast<double>(du_z[p]);
    }
};

inline PaddedGridDims make_padded_dims(const ElastodynamicsDeviceWorkspace &ws) {
    PaddedGridDims d{};
    d.nx = ws.nx; d.ny = ws.ny; d.nz = ws.nz;
    d.fx_nx = ws.fx_nx; d.fy_ny = ws.fy_ny; d.fz_nz = ws.fz_nz;
    d.pad_x = ws.pad_x;
    d.pitch_x_fx = ws.pitch_x_fx;
    d.pitch_x_cell = ws.pitch_x_cell;
    d.pitch_y_cell = ws.pitch_y_cell;
    d.pitch_y_fy = ws.pitch_y_fy;
    d.periodic[0] = ws.periodic[0];
    d.periodic[1] = ws.periodic[1];
    d.periodic[2] = ws.periodic[2];
    d.inv_dx = ws.inv_dx; d.inv_dy = ws.inv_dy; d.inv_dz = ws.inv_dz; d.vc = ws.vc;
    return d;
}

__host__ __device__ inline bool solve_3x3_device(
    const double a_in[3][3],
    const double b_in[3],
    double x_out[3])
{
    double a[3][4];
    for (int i = 0; i < 3; ++i) {
        a[i][0] = a_in[i][0];
        a[i][1] = a_in[i][1];
        a[i][2] = a_in[i][2];
        a[i][3] = b_in[i];
    }
    for (int col = 0; col < 3; ++col) {
        int piv = col;
        double best = fabs(a[col][col]);
        for (int r = col + 1; r < 3; ++r) {
            double v = fabs(a[r][col]);
            if (v > best) { best = v; piv = r; }
        }
        if (best <= 1.0e-30) {
            x_out[0] = x_out[1] = x_out[2] = 0.0;
            return false;
        }
        if (piv != col) {
            for (int k = col; k < 4; ++k) {
                double tmp = a[col][k];
                a[col][k] = a[piv][k];
                a[piv][k] = tmp;
            }
        }
        double inv_p = 1.0 / a[col][col];
        for (int r = col + 1; r < 3; ++r) {
            double f = a[r][col] * inv_p;
            for (int k = col + 1; k < 4; ++k) {
                a[r][k] -= f * a[col][k];
            }
        }
    }
    for (int i = 2; i >= 0; --i) {
        double s = a[i][3];
        for (int j = i + 1; j < 3; ++j) s -= a[i][j] * x_out[j];
        x_out[i] = s / a[i][i];
    }
    return true;
}

/* Exact traceless v2 symmetric magnetoelastic stress + energy + de/dm in lab frame
 * (1-to-1 match with Task 7 ElasticMaterialRuntime::eval_symmetric_mel). */
__host__ __device__ inline void eval_symmetric_mel_device(
    const DeviceElasticMaterial &mat,
    const double m_lab[3],
    const double e_voigt_lab[6],
    double &e_mel_out,
    double sig_lab_out[6],
    double de_dm_lab_out[3])
{
    mel::symmetric_mel(mat, m_lab, e_voigt_lab, e_mel_out, sig_lab_out, de_dm_lab_out);
}

__host__ __device__ inline void eval_symmetric_mel_stress_only_device(
    const DeviceElasticMaterial &mat,
    const double m_lab[3],
    double sig_lab_out[6])
{
    double zero_e[6]{};
    double e_dummy = 0.0;
    double dm_dummy[3]{};
    eval_symmetric_mel_device(mat, m_lab, zero_e, e_dummy, sig_lab_out, dm_dummy);
}

/* Exact Melcher O(omega^2) rotational anisotropy energy, antisymmetric stress
 * sigma_rot = [sigma_rot_yz, sigma_rot_xz, sigma_rot_xy] and dE_rot/dm
 * matching Task 7 eval_cell_rotational_mel! */
__host__ __device__ inline void eval_rotational_mel_device(
    const DeviceElasticMaterial &mat,
    const double m_lab[3],
    const double omega_vec[3], /* [omega_yz, omega_xz, omega_xy] */
    double &e_rot_out,
    double sig_rot_out[3],
    double de_dm_out[3])
{
    if (!mat.include_rotation) {
        e_rot_out = 0.0;
        for (int j = 0; j < 3; ++j) sig_rot_out[j] = de_dm_out[j] = 0.0;
        return;
    }
    mel::rotational_mel(mat, m_lab, omega_vec, e_rot_out, sig_rot_out, de_dm_out);
}

/* Exact PR 2 (v2.1 Pillar 2) Nanson surface-tilt shape-anisotropy coupling
 * truncated consistently to O(||s||^2), using mel::vacuum_permeability (4*pi*1e-7)
 * for < 1e-14 4-lane parity with Rust reference, CPU HPC, and FEM.
 *
 * Outputs:
 *   e_shape_out: energy density [J/m^3]
 *   sig_sym_out: symmetric Voigt Cauchy stress [xx, yy, zz, yz, xz, xy] [Pa]
 *   sig_rot_out: antisymmetric Cauchy stress [yz, xz, xy] [Pa]
 *   h_shape_out: effective field contribution [A/m] (= -(de_shape/dm)/(mu0*ms))
 */
__host__ __device__ inline void eval_shape_rotation_sample_device(
    const DeviceElasticMaterial &mat,
    double ms,
    const double m_lab[3],
    const double e_voigt_lab[6], /* [exx, eyy, ezz, 2*eyz, 2*exz, 2*exy] */
    const double omega_vec[3],   /* [omega_yz, omega_xz, omega_xy] */
    bool linear_homogeneous_only,
    double &e_shape_out,
    double sig_sym_out[6],
    double sig_rot_out[3],
    double h_shape_out[3])
{
    e_shape_out = 0.0;
    for (int j = 0; j < 6; ++j) sig_sym_out[j] = 0.0;
    for (int j = 0; j < 3; ++j) sig_rot_out[j] = h_shape_out[j] = 0.0;
    if (!mat.include_shape_rotation || !mat.is_magnetic || ms <= 0.0) return;

    const double n0[3] = {mat.shape_normal[0], mat.shape_normal[1], mat.shape_normal[2]};
    /* Displacement gradient G_{ij} = du_i/dx_j = eps_{ij} + omega_{ij}
     * with omega_pq = 0.5*(d_q u_p - d_p u_q) => G_{pq} = eps_{pq} + omega_pq, G_{qp} = eps_{pq} - omega_pq. */
    const double g00 = e_voigt_lab[0];
    const double g11 = e_voigt_lab[1];
    const double g22 = e_voigt_lab[2];
    const double g12 = 0.5 * e_voigt_lab[3] + omega_vec[0];
    const double g21 = 0.5 * e_voigt_lab[3] - omega_vec[0];
    const double g02 = 0.5 * e_voigt_lab[4] + omega_vec[1];
    const double g20 = 0.5 * e_voigt_lab[4] - omega_vec[1];
    const double g01 = 0.5 * e_voigt_lab[5] + omega_vec[2];
    const double g10 = 0.5 * e_voigt_lab[5] - omega_vec[2];

    /* gtn_j = sum_i G_{ij} * n0_i */
    const double gtn[3] = {
        g00 * n0[0] + g10 * n0[1] + g20 * n0[2],
        g01 * n0[0] + g11 * n0[1] + g21 * n0[2],
        g02 * n0[0] + g12 * n0[1] + g22 * n0[2],
    };
    const double gtn_n = gtn[0] * n0[0] + gtn[1] * n0[1] + gtn[2] * n0[2];
    const double s[3] = {
        -(gtn[0] - gtn_n * n0[0]),
        -(gtn[1] - gtn_n * n0[1]),
        -(gtn[2] - gtn_n * n0[2]),
    };

    const double m_n = m_lab[0] * n0[0] + m_lab[1] * n0[1] + m_lab[2] * n0[2];
    const double m_s = m_lab[0] * s[0] + m_lab[1] * s[1] + m_lab[2] * s[2];
    const double s_sq = s[0] * s[0] + s[1] * s[1] + s[2] * s[2];
    const double m_perp[3] = {
        m_lab[0] - m_n * n0[0],
        m_lab[1] - m_n * n0[1],
        m_lab[2] - m_n * n0[2],
    };

    const double pref = mel::vacuum_permeability * ms * ms;
    const double mn_coeff = linear_homogeneous_only ? m_s : (m_n + m_s);
    const double p_shape[3] = {
        pref * (mn_coeff * m_perp[0] - m_n * m_n * s[0]),
        pref * (mn_coeff * m_perp[1] - m_n * m_n * s[1]),
        pref * (mn_coeff * m_perp[2] - m_n * m_n * s[2]),
    };

    /* Asymmetric Cauchy stress sigma_{ij} = -n0_i * p_shape_j decomposed into
     * symmetric Voigt [xx,yy,zz,yz,xz,xy] and antisymmetric [yz,xz,xy]. */
    sig_sym_out[0] = -n0[0] * p_shape[0];
    sig_sym_out[1] = -n0[1] * p_shape[1];
    sig_sym_out[2] = -n0[2] * p_shape[2];
    sig_sym_out[3] = -0.5 * (n0[1] * p_shape[2] + n0[2] * p_shape[1]);
    sig_sym_out[4] = -0.5 * (n0[0] * p_shape[2] + n0[2] * p_shape[0]);
    sig_sym_out[5] = -0.5 * (n0[0] * p_shape[1] + n0[1] * p_shape[0]);

    sig_rot_out[0] = -0.5 * (n0[1] * p_shape[2] - n0[2] * p_shape[1]); /* yz */
    sig_rot_out[1] = -0.5 * (n0[0] * p_shape[2] - n0[2] * p_shape[0]); /* xz */
    sig_rot_out[2] = -0.5 * (n0[0] * p_shape[1] - n0[1] * p_shape[0]); /* xy */

    if (!linear_homogeneous_only) {
        e_shape_out = pref * (m_n * m_s + 0.5 * (m_s * m_s - m_n * m_n * s_sq));
        const double c_n0 = m_s - m_n * s_sq;
        const double c_s = m_n + m_s;
        h_shape_out[0] = -ms * (c_n0 * n0[0] + c_s * s[0]);
        h_shape_out[1] = -ms * (c_n0 * n0[1] + c_s * s[1]);
        h_shape_out[2] = -ms * (c_n0 * n0[2] + c_s * s[2]);
    }
}

__host__ __device__ inline void eval_shape_rotation_cell_device(
    const DeviceElasticMaterial &mat,
    MagneticQuadrature q,
    uint64_t c,
    const double *spins,
    const double e_voigt_lab[6],
    const double omega_vec[3],
    bool linear_homogeneous_only,
    double &e_shape_out,
    double sig_sym_out[6],
    double sig_rot_out[3],
    double *sample_field_accum /* nullable; if non-null, adds h_shape into sample_field_accum[3*k+0..2] */)
{
    e_shape_out = 0.0;
    for (int j = 0; j < 6; ++j) sig_sym_out[j] = 0.0;
    for (int j = 0; j < 3; ++j) sig_rot_out[j] = 0.0;
    if (!spins || !mat.include_shape_rotation || !mat.is_magnetic) return;

    for (uint64_t k = q.begin(c); k < q.end(c); ++k) {
        const auto *sample = q.samples ? q.samples + k : nullptr;
        const double ms = sample ? sample->ms : mat.ms;
        if (ms <= 0.0) continue;
        const double w = sample ? sample->cell_weight : 1.0;
        double es = 0.0, ssym[6]{}, srot[3]{}, hs[3]{};
        eval_shape_rotation_sample_device(
            mat, ms, spins + 3u * k, e_voigt_lab, omega_vec, linear_homogeneous_only,
            es, ssym, srot, hs);
        e_shape_out += w * es;
        for (int j = 0; j < 6; ++j) sig_sym_out[j] += w * ssym[j];
        for (int j = 0; j < 3; ++j) sig_rot_out[j] += w * srot[j];
        if (sample_field_accum != nullptr && !linear_homogeneous_only) {
            for (int j = 0; j < 3; ++j) sample_field_accum[3u * k + j] += hs[j];
        }
    }
}

/* L-stable scalar BDF2 / BDF1 viscoelastic free-surface closure (03:483-484). */
__host__ __device__ inline double bdf_step_scalar_device(
    double c55, double eta55, double r_np1,
    double eps_n, double eps_nm1, double dt, bool use_bdf2)
{
    if (eta55 == 0.0 || dt <= 0.0) {
        return r_np1 / (2.0 * c55);
    }
    if (use_bdf2) {
        return (r_np1 + (eta55 / dt) * (4.0 * eps_n - eps_nm1))
               / (2.0 * c55 + 3.0 * eta55 / dt);
    }
    return (r_np1 + (2.0 * eta55 / dt) * eps_n)
           / (2.0 * c55 + 2.0 * eta55 / dt);
}

/* Exact known edge velocity/displacement gradients (g1 = d_q u_p, g2 = d_p u_q). */
__host__ __device__ inline void edge_known_gammas_device(
    const DeviceEdgeInfo &e,
    const PaddedGridDims &dims,
    const double *ux, const double *uy, const double *uz,
    bool homogeneous_dirichlet,
    double &g1_out, double &g2_out)
{
    const uint8_t p = (e.family == kEdgeYz) ? 1u : 0u;
    const uint8_t q = (e.family == kEdgeXy) ? 1u : 2u;
    const double inv_dq = (q == 0u) ? dims.inv_dx : ((q == 1u) ? dims.inv_dy : dims.inv_dz);
    const double inv_dp = (p == 0u) ? dims.inv_dx : ((p == 1u) ? dims.inv_dy : dims.inv_dz);
    const double ud_p = homogeneous_dirichlet ? 0.0 : e.u_dirichlet_p;
    const double ud_q = homogeneous_dirichlet ? 0.0 : e.u_dirichlet_q;

    g1_out = 0.0;
    g2_out = 0.0;
    if (e.kind == kEdgeInterior || e.kind == kEdgeDirichletP || e.kind == kEdgeGhostP) {
        if (e.f_p_m >= 0 && e.f_p_p >= 0) {
            g1_out = (dims.read_u(p, e.f_p_p, ux, uy, uz) - dims.read_u(p, e.f_p_m, ux, uy, uz)) * inv_dq;
        } else if (e.f_p_m >= 0) {
            g1_out = 2.0 * (ud_p - dims.read_u(p, e.f_p_m, ux, uy, uz)) * inv_dq;
        } else if (e.f_p_p >= 0) {
            g1_out = 2.0 * (dims.read_u(p, e.f_p_p, ux, uy, uz) - ud_p) * inv_dq;
        }
    } else if (e.kind == kEdgeDirichletQ || e.kind == kEdgeCornerBothDirichlet) {
        if (e.f_p_m >= 0) {
            g1_out = 2.0 * (ud_p - dims.read_u(p, e.f_p_m, ux, uy, uz)) * inv_dq;
        } else if (e.f_p_p >= 0) {
            g1_out = 2.0 * (dims.read_u(p, e.f_p_p, ux, uy, uz) - ud_p) * inv_dq;
        }
    }

    if (e.kind == kEdgeInterior || e.kind == kEdgeDirichletQ || e.kind == kEdgeGhostQ) {
        if (e.f_q_m >= 0 && e.f_q_p >= 0) {
            g2_out = (dims.read_u(q, e.f_q_p, ux, uy, uz) - dims.read_u(q, e.f_q_m, ux, uy, uz)) * inv_dp;
        } else if (e.f_q_m >= 0) {
            g2_out = 2.0 * (ud_q - dims.read_u(q, e.f_q_m, ux, uy, uz)) * inv_dp;
        } else if (e.f_q_p >= 0) {
            g2_out = 2.0 * (dims.read_u(q, e.f_q_p, ux, uy, uz) - ud_q) * inv_dp;
        }
    } else if (e.kind == kEdgeDirichletP || e.kind == kEdgeCornerBothDirichlet) {
        if (e.f_q_m >= 0) {
            g2_out = 2.0 * (ud_q - dims.read_u(q, e.f_q_m, ux, uy, uz)) * inv_dp;
        } else if (e.f_q_p >= 0) {
            g2_out = 2.0 * (dims.read_u(q, e.f_q_p, ux, uy, uz) - ud_q) * inv_dp;
        }
    }
}

} // namespace elastodynamics
} // namespace fdm
} // namespace fullmag

#endif /* FULLMAG_FDM_GPU_CUDA_ELASTODYNAMICS_HPP */
