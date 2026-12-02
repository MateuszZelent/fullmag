#ifndef FULLMAG_FDM_CPU_ELASTODYNAMICS_HPP
#define FULLMAG_FDM_CPU_ELASTODYNAMICS_HPP

/*
 * elastodynamics_cpu.hpp — Explicit ADR-0032 Native CPU HPC Elastodynamics Engine
 * (`fdm_cpu_native_hpc`).
 *
 * Implements the HPC CPU architecture from:
 *   - 03-implementacja-numeryczna-fdm-i-optymalizacja-gpu-cpu.md (§§5.1–5.3)
 *   - docs/adr/0032-fdm-cpu-authority-and-runtime-selection.md
 *   - docs/physics/0710-fdm-magnetoelastic-small-strain.md
 *
 * Key HPC invariants:
 *   1. 64-byte aligned SoA buffers (`std::aligned_alloc(64, bytes)` + `MADV_HUGEPAGE`)
 *      with left alignment margin `pad_x = 8` (64 B), row pitch multiple of 8 doubles,
 *      and `+8` double (`+64 B`) tail safety padding so vector lookahead `i + 8`
 *      never reads out of bounds.
 *   2. Pure AVX-512F/DQ/VL/BW/FMA kernels in `staggered_operators_avx512.cpp` and
 *      `imex_z_thomas_avx512.cpp` using `_mm512_castpd_si512` / `_mm512_alignr_epi64` /
 *      `_mm512_castsi512_pd` / `_mm512_fmadd_pd` / `_mm512_mask_store_pd` guarded by
 *      runtime CPUID dispatch with an algebraically identical portable fallback
 *      (zero SIGILL on non-AVX-512 x86_64 CPUs!).
 *   3. L2-resident spatial brick tiling (64x8x8 = 918 KiB with r=2 halo & ping-pong,
 *      or 64x8x6 = 765 KiB) + OpenMP NUMA First-Touch parallel initialization.
 *   4. Deterministic Kahan-Babuska block-tree reductions (4096-cell blocks combined
 *      in fixed binary tree order) guaranteeing OMP_NUM_THREADS=1 vs 4 parity < 1e-15.
 *   5. Intel oneMKL PARDISO (`Fullmag::MklGnuThread`, strictly GNU `libgomp.so`,
 *      ZERO `libiomp5.so`) with exact `iparm[64]` contracts for `mtype=2`, `-2/6/-4`,
 *      `11/13`, and NVMe OOC (`iparm[59] in {1, 2}` with `iparm[23]=iparm[24]=0`).
 *   6. 2D column OpenMPI decomposition (Px x Py x 1) with halo width g in {1, 2}
 *      and simultaneous 8-neighbor non-blocking exchange overlapped 100% with
 *      interior `[2g, n_loc - 2g)` computation.
 */

#include "fullmag_fdm.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <memory>
#include <string>
#include <vector>

#if defined(__linux__)
#include <sys/mman.h>
#endif

namespace fullmag {
namespace fdm {
namespace cpu {

/* ── Physical & HPC Constants ── */
static constexpr double kMu0 = 1.25663706212e-6;
static constexpr double kPi = 3.14159265358979323846;
static constexpr double kBoltzmann = 1.380649e-23;

static constexpr uint32_t kCacheAlignBytes = 64u;
static constexpr uint32_t kSimdLanesFp64 = 8u;      /* 512-bit / 64-bit */
static constexpr uint32_t kPadXFp64 = 8u;           /* 64 B left margin */
static constexpr uint32_t kTailPadFp64 = 8u;        /* +64 B tail safety padding */
static constexpr uint32_t kBrickX = 64u;            /* 64x8x8 L2 brick (918 KiB w/ halo+ping-pong) */
static constexpr uint32_t kBrickY = 8u;
static constexpr uint32_t kBrickZ = 8u;
static constexpr uint32_t kBrickZCompact = 6u;      /* 64x8x6 L2 brick (765 KiB) */
static constexpr uint64_t kReductionBlockSize = 4096u;

static constexpr uint32_t kBcKindLysmerKuhlemeyer = 7u;
static constexpr uint32_t kBcKindPrescribedDisp = 8u;

enum EdgeFamilyId : uint8_t {
    kEdgeYz = 0,
    kEdgeXz = 1,
    kEdgeXy = 2,
};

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

enum MelLawKindId : uint8_t {
    kMelNone = 0,
    kMelCubic = 1,
    kMelIsotropic = 2,
    kMelHexagonal = 3,
};

/* ── Runtime CPUID SIMD Dispatch (implemented in non-AVX-512 TU!) ── */
bool cpu_supports_avx512();
const char *cpu_active_simd_isa_name();

/* ── 64-byte Aligned Padded Buffer with +64 B Tail Safety & NUMA First-Touch ── */
struct AlignedPaddedF64Buffer {
    double *ptr = nullptr;
    size_t count = 0;       /* logical count excluding tail pad */
    size_t alloc_count = 0; /* total allocated doubles incl. +8 tail pad & 64B rounding */

    AlignedPaddedF64Buffer() = default;
    ~AlignedPaddedF64Buffer() { release(); }

    AlignedPaddedF64Buffer(const AlignedPaddedF64Buffer &other) {
        if (other.count > 0) {
            allocate_uninitialized(other.count);
            std::memcpy(ptr, other.ptr, alloc_count * sizeof(double));
        }
    }
    AlignedPaddedF64Buffer &operator=(const AlignedPaddedF64Buffer &other) {
        if (this == &other) return *this;
        if (other.count == 0) {
            release();
            return *this;
        }
        if (alloc_count < other.alloc_count) {
            allocate_uninitialized(other.count);
        } else {
            count = other.count;
        }
        std::memcpy(ptr, other.ptr, other.alloc_count * sizeof(double));
        return *this;
    }
    AlignedPaddedF64Buffer(AlignedPaddedF64Buffer &&other) noexcept
        : ptr(other.ptr), count(other.count), alloc_count(other.alloc_count) {
        other.ptr = nullptr;
        other.count = 0;
        other.alloc_count = 0;
    }
    AlignedPaddedF64Buffer &operator=(AlignedPaddedF64Buffer &&other) noexcept {
        if (this == &other) return *this;
        release();
        ptr = other.ptr;
        count = other.count;
        alloc_count = other.alloc_count;
        other.ptr = nullptr;
        other.count = 0;
        other.alloc_count = 0;
        return *this;
    }

    void release() {
        if (ptr != nullptr) {
            std::free(ptr);
            ptr = nullptr;
        }
        count = 0;
        alloc_count = 0;
    }

    bool allocate_uninitialized(size_t logical_count) {
        release();
        if (logical_count == 0) return true;
        /* Add +8 doubles (+64 B) tail padding and round up to 64 B multiple */
        const size_t raw_elems = logical_count + static_cast<size_t>(kTailPadFp64);
        const size_t aligned_elems = ((raw_elems + 7u) / 8u) * 8u;
        const size_t bytes = aligned_elems * sizeof(double);
        void *mem = std::aligned_alloc(kCacheAlignBytes, bytes);
        if (mem == nullptr) return false;
#if defined(__linux__) && defined(MADV_HUGEPAGE)
        if (bytes >= (2u * 1024u * 1024u)) {
            (void)madvise(mem, bytes, MADV_HUGEPAGE);
        }
#endif
        ptr = static_cast<double *>(mem);
        count = logical_count;
        alloc_count = aligned_elems;
        return true;
    }

    inline double *data() { return ptr; }
    inline const double *data() const { return ptr; }
    inline double &operator[](size_t i) { return ptr[i]; }
    inline const double &operator[](size_t i) const { return ptr[i]; }
};

/* NUMA First-Touch parallel zero matching brick tiling decomposition */
void numa_first_touch_zero_3d(
    AlignedPaddedF64Buffer &buf,
    uint32_t pitch_x,
    uint32_t pitch_y,
    uint32_t nz_alloc);

void numa_first_touch_zero_1d(AlignedPaddedF64Buffer &buf);

/* Deterministic Kahan-Babuska block-tree summation (independent of OMP thread count!) */
struct KahanSum {
    double sum = 0.0;
    double comp = 0.0;

    inline void add(double x) {
        const double t = sum + x;
        if (std::fabs(sum) >= std::fabs(x)) {
            comp += (sum - t) + x;
        } else {
            comp += (x - t) + sum;
        }
        sum = t;
    }
    inline double value() const { return sum + comp; }
};

double deterministic_tree_sum_f64(const double *data, uint64_t n);
double deterministic_tree_dot_f64(const double *a, const double *b, uint64_t n);
double deterministic_tree_max_abs_f64(const double *data, uint64_t n);
double deterministic_reduce_blocks_kahan(const std::vector<double> &block_sums);

/* ── Padded Face Field Triple (64B-aligned, +64B tail-padded) ── */
struct PaddedFaceFieldCpu {
    AlignedPaddedF64Buffer x;
    AlignedPaddedF64Buffer y;
    AlignedPaddedF64Buffer z;
};

struct CpuPaddedDims {
    uint32_t nx = 0, ny = 0, nz = 0;
    uint32_t fx_nx = 0, fy_ny = 0, fz_nz = 0;
    uint32_t pad_x = kPadXFp64;
    uint32_t pitch_x_fx = 0;
    uint32_t pitch_x_cell = 0;
    uint32_t pitch_y_cell = 0;
    uint32_t pitch_y_fy = 0;
    uint32_t nz_alloc_cell = 0;
    uint32_t nz_alloc_fz = 0;
    uint8_t periodic[3]{};
    double inv_dx = 0.0, inv_dy = 0.0, inv_dz = 0.0, vc = 0.0;

    inline uint64_t idx_fx_xyz(uint32_t ix, uint32_t iy, uint32_t iz) const {
        return (static_cast<uint64_t>(iz) + 1u) * pitch_y_cell * pitch_x_fx +
               (static_cast<uint64_t>(iy) + 1u) * pitch_x_fx +
               (pad_x + ix);
    }
    inline uint64_t idx_fy_xyz(uint32_t ix, uint32_t iy, uint32_t iz) const {
        return (static_cast<uint64_t>(iz) + 1u) * pitch_y_fy * pitch_x_cell +
               (static_cast<uint64_t>(iy) + 1u) * pitch_x_cell +
               (pad_x + ix);
    }
    inline uint64_t idx_fz_xyz(uint32_t ix, uint32_t iy, uint32_t iz) const {
        return (static_cast<uint64_t>(iz) + 1u) * pitch_y_cell * pitch_x_cell +
               (static_cast<uint64_t>(iy) + 1u) * pitch_x_cell +
               (pad_x + ix);
    }
    inline uint64_t compact_fx_to_padded(int32_t f) const {
        const uint32_t u = static_cast<uint32_t>(f);
        const uint32_t ix = u % fx_nx;
        const uint32_t rem = u / fx_nx;
        const uint32_t iy = rem % ny;
        const uint32_t iz = rem / ny;
        return idx_fx_xyz(ix, iy, iz);
    }
    inline uint64_t compact_fy_to_padded(int32_t f) const {
        const uint32_t u = static_cast<uint32_t>(f);
        const uint32_t ix = u % nx;
        const uint32_t rem = u / nx;
        const uint32_t iy = rem % fy_ny;
        const uint32_t iz = rem / fy_ny;
        return idx_fy_xyz(ix, iy, iz);
    }
    inline uint64_t compact_fz_to_padded(int32_t f) const {
        const uint32_t u = static_cast<uint32_t>(f);
        const uint32_t ix = u % nx;
        const uint32_t rem = u / nx;
        const uint32_t iy = rem % ny;
        const uint32_t iz = rem / ny;
        return idx_fz_xyz(ix, iy, iz);
    }
    inline double read_u(
        uint8_t axis, int32_t compact_f,
        const double *ux, const double *uy, const double *uz) const
    {
        if (axis == 0u) return ux[compact_fx_to_padded(compact_f)];
        if (axis == 1u) return uy[compact_fy_to_padded(compact_f)];
        return uz[compact_fz_to_padded(compact_f)];
    }
};

/* ── Elastic Material Runtime Entry (1-based; 0 = air/void) ── */
struct CpuElasticMaterial {
    double c_voigt[6][6]{};
    double delta_c_anis[6][6]{};
    double eta_voigt[6][6]{};
    double delta_eta_anis[6][6]{};
    double crystal_rot[3][3]{};
    double bond_m_sigma[6][6]{};
    double ps2d_c_oo_inv[3][3]{};
    double ps2d_c_in_eff[3][3]{};
    double ps2d_eta_in_eff[3][3]{};
    double ps2d_c_io[3][3]{};
    double rho = 0.0;
    double alpha_m = 0.0;
    double beta_k = 0.0;
    double b1 = 0.0;
    double b2 = 0.0;
    double b3 = 0.0;
    double b4 = 0.0;
    double iso_b_pa = 0.0;
    double ms = 0.0;
    double v_max = 0.0;
    double theta_c_plan = 1.0;
    double alpha_z = 1.0;
    double alpha_kv_z = 2.0;
    double delta_kc1_ms = 0.0;
    double ku1 = 0.0;
    double ku2 = 0.0;
    double u_axis[3]{0.0, 0.0, 1.0};
    double kc1 = 0.0;
    double kc2 = 0.0;
    double kc3 = 0.0;
    double c1[3]{1.0, 0.0, 0.0};
    double c2[3]{0.0, 1.0, 0.0};
    double c3[3]{0.0, 0.0, 1.0};
    uint32_t material_id = 0;
    uint8_t mel_law_kind = kMelNone;
    uint8_t has_kv = 0;
    uint8_t has_aniso_kv = 0;
    uint8_t is_magnetic = 0;
    uint8_t include_rotation = 0;
    uint8_t anisotropy_reference_stress_free = 0;
    uint8_t has_uniaxial = 0;
    uint8_t has_cubic = 0;
    uint8_t thermal_bath = 0;
    uint8_t has_aniso_coupling = 0;
};

struct CpuFaceInfo {
    int32_t c_minus = -1;
    int32_t c_plus = -1;
    int32_t dof_idx = -1;
    int32_t comp_id = -1;
    double mass = 0.0;
    double control_volume = 0.0;
    double rayleigh_damping = 0.0;
    double abl_damping = 0.0;
    double impedance_normal = 0.0;
    double dirichlet_value = 0.0;
    double static_force_n = 0.0;
    uint8_t active = 0;
    uint8_t is_dirichlet = 0;
    int8_t outward_sign = 0;
};

struct CpuEdgeInfo {
    int32_t cells[4]{-1, -1, -1, -1};
    int32_t opp_corner_cells[4]{-1, -1, -1, -1};
    int32_t f_p_m = -1;
    int32_t f_p_p = -1;
    int32_t f_q_m = -1;
    int32_t f_q_p = -1;
    int32_t ghost_idx = -1;
    int32_t opp_edge_idx = -1;
    double volume = 0.0;
    double c_eff = 0.0;
    double eta_eff = 0.0;
    double u_dirichlet_p = 0.0;
    double u_dirichlet_q = 0.0;
    double static_t_p_on_q = 0.0;
    double static_t_q_on_p = 0.0;
    double impedance_p = 0.0;
    double impedance_q = 0.0;
    uint8_t family = 0;
    uint8_t kind = kEdgeAir;
    uint8_t n_mech = 0;
    uint8_t opp_corner_count = 0;
    int8_t sign_q = 0;
    int8_t sign_p = 0;
};

struct CpuGhostEdgeRef {
    uint8_t family = 0;
    int32_t edge_idx = -1;
    int32_t primary_cell = -1;
    int32_t primary_mat = 0;
    double static_t_p_on_q = 0.0;
    double static_t_q_on_p = 0.0;
};

struct CpuFaceEdgeLink {
    uint8_t family = 0;
    uint8_t is_q_axis = 0; /* 0 -> p-axis (s_pq), 1 -> q-axis (s_qp) */
    int8_t sign = 0;       /* +1 for f_m, -1 for f_p */
    uint8_t is_traction = 0; /* 0 -> shear stress coeff, 1 -> ghost traction coeff */
    int32_t edge_idx = -1;
    double coeff = 0.0;
};

/* ── ADE-CFS-PML State ── */
struct CpuPmlAxis {
    uint8_t active_minus = 0;
    uint8_t active_plus = 0;
    double width_m = 0.0;
    double d_max = 0.0;
    double kappa_max = 1.0;
    double alpha_max = 0.0;
    double poly_order = 3.0;
    double axis_min_m = 0.0;
    double axis_max_m = 0.0;
};

struct CpuAdeCfsPmlState {
    bool enabled = false;
    CpuPmlAxis axes[3]{};
    std::vector<double> psi_cell_eps;    /* 3 * n_cells */
    std::vector<double> psi_edge_gamma[3]; /* 2 * n_edges[fam] */
    std::vector<double> psi_face_x;      /* 3 * n_fx */
    std::vector<double> psi_face_y;      /* 3 * n_fy */
    std::vector<double> psi_face_z;      /* 3 * n_fz */
};

/* ── Acoustic Drives ── */
struct CpuAcousticDrives {
    std::vector<fullmag_fdm_drive_meta_v1> meta;
    std::vector<double> table_t;
    std::vector<double> table_v;
    std::vector<fullmag_fdm_drive_face_entry_v1> face_entries;
    std::vector<fullmag_fdm_drive_ghost_entry_v1> ghost_entries;
    std::vector<fullmag_fdm_drive_cell_entry_v1> cell_entries;
    std::vector<double> drive_factors; /* 2 * n_drives */
    bool has_any = false;
};

/* ── Multi-component RBM Nullspace ── */
struct CpuRbmNullspace {
    uint32_t total_modes = 0;
    std::vector<std::vector<double>> basis; /* [mode][n_dof] orthonormal */
    std::vector<int32_t> pinned_dofs;       /* 3-2-1 isostatic pins */
    bool has_any = false;
};

/* ── IMEX-z Precomputed Column Tridiagonal Operators ── */
struct CpuImexZData {
    bool initialized = false;
    bool periodic_z = false;
    bool has_u_prev = false;
    double cached_dt = -1.0;
    /* Column-major along x,y: [col * col_len + iz] */
    std::vector<double> kx_d, kx_o, cx_d, cx_o;
    std::vector<double> ky_d, ky_o, cy_d, cy_o;
    std::vector<double> kz_d, kz_o, cz_d, cz_o;
    std::vector<double> u_prev_x, u_prev_y, u_prev_z;
    /* Work buffers */
    std::vector<double> f_el0_x, f_el0_y, f_el0_z;
    std::vector<double> f_rem0_x, f_rem0_y, f_rem0_z;
    std::vector<double> v_stage_x, v_stage_y, v_stage_z;
    std::vector<double> rhs_x, rhs_y, rhs_z;
    std::vector<double> sol_x, sol_y, sol_z;
    std::vector<double> vert_x, vert_y, vert_z;
    /* Pre-allocated per-thread scratch for zero-allocation OpenMP Thomas / cyclic-Thomas column solves */
    int col_scratch_threads = 1;
    size_t col_scratch_stride = 0;
    std::vector<double> col_scratch;
};

/* ── Live /proc/self/maps OpenMP Hygiene Report ── */
struct OmpRuntimeMapsReport {
    bool has_libgomp = false;
    bool has_libiomp5 = false;
    bool has_mkl_gnu_thread = false;
    bool has_mkl_intel_thread = false;
    std::string libgomp_path;
};

OmpRuntimeMapsReport inspect_proc_self_maps_omp_hygiene();

/* ── Forward declarations ── */
struct CpuHpcWorkspace;
class MklPardisoElasticSolver;
class MpiCartesianColumnHalo;

/* ── Rollback / Hermite Snapshot ── */
struct CpuMechanicalSnapshot {
    PaddedFaceFieldCpu u;
    PaddedFaceFieldCpu v;
    std::vector<double> fx, fy, fz;
    bool forces_valid = false;
    std::vector<double> ghost_eps;
    std::vector<double> bdf2_hist;
    uint32_t bdf2_valid_steps = 0;
    double bdf2_last_dt = 0.0;
    uint32_t subcycle_step_id = 0;
    bool imex_has_u_prev = false;
    double imex_cached_dt = -1.0;
    std::vector<double> imex_u_prev_x, imex_u_prev_y, imex_u_prev_z;
    CpuAdeCfsPmlState pml;
};

/* ── Intel oneMKL PARDISO Elastic & General Sparse Direct Solver ── */
class MklPardisoElasticSolver {
public:
    enum class CsrStorageKind : uint8_t {
        UpperTriangleWithDiagonal = 1,
        FullWithDiagonal = 2,
    };

    MklPardisoElasticSolver();
    ~MklPardisoElasticSolver();

    MklPardisoElasticSolver(const MklPardisoElasticSolver &) = delete;
    MklPardisoElasticSolver &operator=(const MklPardisoElasticSolver &) = delete;

    /* General-purpose CSR solve supporting:
     *   - mtype =  2: Real SPD (upper_triangle_csr_with_diagonal, iparm[23]=1, iparm[24]=2)
     *   - mtype = -2, 6, -4: Symmetric indefinite (upper_triangle_csr_with_diagonal, iparm[23]=0, iparm[10]=iparm[12]=1)
     *   - mtype = 11, 13: Real/complex non-symmetric (full_csr_with_diagonal, iparm[23]=10)
     *   - ooc_mode in {1, 2}: NVMe OOC -> iparm[59]=ooc_mode AND iparm[23]=0, iparm[24]=0!
     * For real mtype: values/rhs/sol hold `double`.
     * For complex mtype (6, -4, 13): values/rhs/sol hold interleaved `(re, im)` `double` pairs.
     */
    /* Run symbolic analysis (Phase 11) ONCE on fixed CSR sparsity pattern; reuse across
     * subsequent numerical factorizations via `refactorize_values_csr` (Phase 22 only)! */
    bool analyze_csr(
        int64_t n,
        int64_t mtype,
        int64_t ooc_mode,
        const std::vector<int64_t> &ia,
        const std::vector<int64_t> &ja,
        const std::vector<double> &values,
        std::string &err_out);

    /* Update CSR values on the already-analyzed pattern and run Phase 22 ONLY (reusing Phase 11). */
    bool refactorize_values_csr(
        const std::vector<double> &values,
        std::string &err_out);

    bool factorize_csr(
        int64_t n,
        int64_t mtype,
        int64_t ooc_mode,
        const std::vector<int64_t> &ia,
        const std::vector<int64_t> &ja,
        const std::vector<double> &values,
        std::string &err_out);

    bool solve_csr(
        const double *rhs,
        double *sol,
        std::string &err_out);

    void release();

    /* Elastic Virieux quasistatic lifecycle: builds exact RBM nullspace + 3-2-1 SPD pins +
     * caches MKL PARDISO factorization of K_base once per topology/stiffness! */
    bool init_elastic(CpuHpcWorkspace &ws, int64_t ooc_mode, std::string &err_out);

    /* Solves K_h * u = f_mel(m, t_s) with RBM projection + MKL PARDISO preconditioned
     * projected PCG refinement so isotropic, cubic, rotated/anisotropic, PlaneStress2D,
     * and multi-body RBM systems match fdm_cpu_reference and cuDSS to < 1e-12! */
    bool solve_elastic(
        CpuHpcWorkspace &ws,
        const double *m_mech,
        double time_s,
        double &out_rel_residual,
        std::string &err_out);

    bool is_initialized() const { return factorized_; }
    int64_t mtype() const { return mtype_; }
    int64_t ooc_mode() const { return ooc_mode_; }
    CsrStorageKind csr_storage_kind() const { return storage_kind_; }
    const char *csr_storage_name() const {
        return storage_kind_ == CsrStorageKind::UpperTriangleWithDiagonal
            ? "upper_triangle_csr_with_diagonal"
            : "full_csr_with_diagonal";
    }
    const char *resolved_linear_solver_name() const {
        return (ooc_mode_ == 1 || ooc_mode_ == 2)
            ? "mkl_pardiso_ooc"
            : "mkl_pardiso_incore";
    }
    int64_t iparm(size_t idx) const { return (idx < 64u) ? iparm_[idx] : 0; }
    uint64_t nnz() const { return static_cast<uint64_t>(ja_.size()); }
    uint32_t n_dof() const { return static_cast<uint32_t>(n_); }
    uint64_t phase11_count() const { return phase11_count_; }
    uint64_t phase22_count() const { return phase22_count_; }

private:
    bool configure_ooc_scratch(int64_t ooc_mode, std::string &err_out);
    void cleanup_ooc_scratch();

    void *pt_[64]{};
    int64_t iparm_[64]{};
    int64_t mtype_ = 2;
    int64_t ooc_mode_ = 0;
    int64_t n_ = 0;
    bool is_complex_ = false;
    bool analyzed_ = false;
    bool factorized_ = false;
    uint64_t phase11_count_ = 0;
    uint64_t phase22_count_ = 0;
    CsrStorageKind storage_kind_ = CsrStorageKind::UpperTriangleWithDiagonal;

    std::vector<int64_t> ia_;
    std::vector<int64_t> ja_;
    std::vector<long long int> ia_mkl_;
    std::vector<long long int> ja_mkl_;
    std::vector<double> values_;
    std::vector<double> rhs_scratch_;
    std::vector<int32_t> pinned_flags_;
    std::vector<double> work_rhs_;
    std::vector<double> work_sol_;

    std::string ooc_temp_dir_;
    std::string ooc_cfg_path_;
    std::string ooc_data_prefix_;
};

/* ── 2D Column OpenMPI Decomposition (Px x Py x 1) with Halo g in {1, 2} ── */
struct MpiHaloParityMetrics {
    int mpi_ranks = 1;
    int mpi_grid[3]{1, 1, 1};
    int halo_width = 1;
    uint64_t global_n_dof = 0;
    uint64_t sum_owned_dofs = 0;
    uint64_t global_active_cells = 0;
    uint64_t sum_owned_cells = 0;
    uint64_t min_interior_cells_per_rank = 0;
    double min_theta_c_interface = 1.0;
    double rel_u_diff = 0.0;
    double rel_v_diff = 0.0;
    double rel_e_el_diff = 0.0;
    double rel_e_kin_diff = 0.0;
    double rel_e_mel_diff = 0.0;
    double rel_residual_diff = 0.0;
    double rel_force_balance_diff = 0.0;
};

class MpiCartesianColumnHalo {
public:
    MpiCartesianColumnHalo();
    ~MpiCartesianColumnHalo();

    MpiCartesianColumnHalo(const MpiCartesianColumnHalo &) = delete;
    MpiCartesianColumnHalo &operator=(const MpiCartesianColumnHalo &) = delete;

    /* Ensure MPI is initialized (MPI_THREAD_FUNNELED) and return world size/rank. */
    static void query_world(int &out_size, int &out_rank);

    /* Initialize 2D column topology (Px x Py x 1) for global grid (nx, ny, nz). */
    bool init(
        uint32_t nx, uint32_t ny, uint32_t nz,
        const uint8_t periodic[3],
        int halo_width,
        std::string &err_out);

    void release();

    bool active() const { return active_; }
    int world_size() const { return world_size_; }
    int cart_rank() const { return cart_rank_; }
    const int *dims() const { return dims_; }
    const int *coords() const { return coords_; }
    int halo_width() const { return halo_width_; }

    /* Owned global cell range [x0, x0 + nx_loc) x [y0, y0 + ny_loc) x [0, nz) */
    uint32_t x0() const { return x0_; }
    uint32_t y0() const { return y0_; }
    uint32_t nx_loc() const { return nx_loc_; }
    uint32_t ny_loc() const { return ny_loc_; }
    uint32_t nz() const { return nz_; }
    uint64_t last_interior_cells() const { return last_interior_cells_; }

    /* Precompute owned + 8-neighbor ghost edge exchange lists (O(perimeter) slabs) */
    void build_ghost_exchange_maps(const CpuHpcWorkspace &ws);

    /* True distributed Verlet substep executed directly by `cpu_hpc_verlet_substep` when
     * `mpi_world_size > 1`: strictly owned updates, 8-neighbor g-slab non-blocking MPI
     * exchange overlapped with interior `[x0 + 2g, x1 - 2g) x [y0 + 2g, y1 - 2g)`, collar-only
     * post-wait pass, and distributed 8-neighbor-slab ghost closure (ZERO full-grid clones!). */
    bool distributed_verlet_substep(
        CpuHpcWorkspace &ws,
        const double *m_start_global,
        const double *m_end_global,
        double t_start,
        double dt_sub,
        uint64_t &out_interior_cells,
        std::string &err_out);

    /* Non-blocking simultaneous 8-neighbor halo exchange on a padded local face array
     * (W, E, S, N walls of width g + SW, SE, NW, NE corner pillars of g x g x nz)
     * overlapped 100% with caller's interior `[x0 + 2g, x1 - 2g) x [y0 + 2g, y1 - 2g)`! */
    bool exchange_and_overlap_verlet_step(
        CpuHpcWorkspace &global_ref_ws,
        CpuHpcWorkspace &local_ws,
        const double *m_start_global,
        const double *m_end_global,
        double t_start,
        double dt_sub,
        uint64_t &out_interior_cells,
        std::string &err_out);

    /* Deterministic rank-ordered global scalar sum (Kahan across ranks 0..P-1) & global max */
    bool deterministic_allreduce_sum(double local_val, double &global_val) const;
    bool allreduce_max(double local_val, double &global_val) const;

    /* Exchange owned cell-centered array slices `[x0, x1) x [y0, y1) x [0, nz)` across ranks */
    bool allgather_owned_cells_f64(
        const CpuHpcWorkspace &ws,
        uint32_t comps,
        const double *local_owned_grid,
        double *global_out) const;

    /* Ownership predicate for staggered faces (x, y, z) under this rank's 2D column subdomain */
    bool owns_face(const CpuHpcWorkspace &ws, uint8_t axis, int32_t face_idx) const;

    /* Non-blocking 8-neighbor g-slab halo refresh of (u, v) */
    bool sync_uv_halo(CpuHpcWorkspace &ws) const;

    /* Non-mutating static/elastic (dt = 0) distributed 8-neighbor-slab ghost closure for H_mel & energies */
    bool solve_ghost_closure_static_mpi(
        CpuHpcWorkspace &ws,
        const double *m_mech_global,
        double time_s,
        std::vector<double> &out_ghost,
        std::string &err_out) const;

    /* Run full distributed multi-step Verlet evolution on (Px x Py x 1) with g=2
     * and verify parity against 1-rank global oracle (< 1e-13). */
    static bool run_distributed_parity_check(
        const CpuHpcWorkspace &reference_template,
        const std::vector<double> &m_mech,
        int n_steps,
        double dt_sub,
        MpiHaloParityMetrics &out_metrics,
        std::string &err_out);

private:
    bool active_ = false;
    int world_size_ = 1;
    int cart_rank_ = 0;
    int dims_[3]{1, 1, 1};
    int coords_[3]{0, 0, 0};
    int neighbors_[8]{-1, -1, -1, -1, -1, -1, -1, -1}; /* W, E, S, N, SW, SE, NW, NE */
    int halo_width_ = 1;
    uint32_t nx_global_ = 0, ny_global_ = 0, nz_ = 0;
    uint8_t periodic_[3]{};
    uint32_t x0_ = 0, y0_ = 0;
    uint32_t nx_loc_ = 0, ny_loc_ = 0;
    uint64_t last_interior_cells_ = 0;
    bool ghost_maps_built_ = false;
    bool has_any_lk_ghost_ = false;
    /* Precomputed clean ghost-free overlapped interior box (zero per-step scans/allocs!) */
    uint32_t clean_x0_ = 0, clean_x1_ = 0, clean_y0_ = 0, clean_y1_ = 0;
    uint32_t clean_fx_x1_ = 0, clean_fy_y1_ = 0;
    uint32_t clean_z0_ = 0, clean_z1_ = 0, clean_fz_z1_ = 0;
    std::vector<uint32_t> owned_ghost_indices_;
    std::vector<uint8_t> ghost_is_owned_;
    std::vector<uint32_t> send_ghost_indices_[8];
    std::vector<uint32_t> recv_ghost_indices_[8];
    /* Precomputed coupled-ghost touched cell table (ZERO unordered_map / allocs in hot loop!) */
    std::vector<int32_t> ghost_touch_cells_;
    std::vector<int32_t> owned_ghost_cell_local_idx_; /* 4 * owned_ghost_indices_.size() */
    std::vector<int32_t> owned_ghost_opp_local_idx_;  /* 4 * owned_ghost_indices_.size() */
    /* Precomputed Cartesian rank subdomain bounds [r*4 + {x0,x1,y0,y1}] */
    std::vector<uint32_t> rank_box_bounds_;
    /* Persistent zero-allocation hot-loop scratch buffers */
    mutable std::vector<double> loc_sigma_norm_;
    mutable std::vector<double> loc_anis_shear_;
    mutable std::vector<double> loc_mel_rot_;
    mutable std::vector<double> uv_send_bufs_[8];
    mutable std::vector<double> uv_recv_bufs_[8];
    mutable std::vector<double> ghost_send_bufs_[8];
    mutable std::vector<double> ghost_recv_bufs_[8];
    mutable std::vector<double> g_edot_scratch_;
    mutable std::vector<double> g_edot_tmp_scratch_;
    mutable std::vector<double> g_work_scratch_;
    mutable std::vector<double> p_full_scratch_;
    mutable std::vector<double> tc_anis_;
    mutable std::vector<double> tc_rot_;
    mutable std::vector<double> rhs_own_;
    mutable std::vector<double> diag_own_;
    mutable std::vector<double> ap_own_;
    mutable std::vector<double> r_own_;
    mutable std::vector<double> z_own_;
    mutable std::vector<double> p_own_;
    mutable std::vector<double> allgather_vals_;
    mutable std::vector<double> allgather_send_pack_;
    mutable std::vector<double> allgather_recv_all_;
    mutable std::vector<int> allgather_recv_counts_;
    mutable std::vector<int> allgather_displs_;
    /* Opaque MPI_Comm handle stored as void-pointer to keep header MPI-free when MPI disabled */
    void *comm_cart_opaque_ = nullptr;
};

/* ── Master Native CPU HPC Elastodynamics Workspace ── */
struct CpuHpcWorkspace {
    /* Plan & solver configuration */
    uint32_t mode = FULLMAG_FDM_MECH_MODE_QUASISTATIC;
    uint32_t layout = FULLMAG_FDM_MECH_LAYOUT_VIRIEUX_SPLIT_ANIS;
    uint32_t solver_requested = FULLMAG_FDM_LINEAR_SOLVER_AUTO;
    bool plane_stress_2d = false;
    bool include_rotation = false;
    bool has_any_kv = false;
    bool has_any_aniso_coupling = false;
    bool has_omega_air = false;
    bool thermal_bath_active = false;
    double temperature_k = 0.0;
    uint64_t thermal_seed = 0;
    double dt_mech_s = 1.0e-13;
    double cfl_safety = 0.85;
    double elastic_rtol = 1.0e-12;
    double adaptive_u_atol_m = 1.0e-18;
    double adaptive_u_rtol = 1.0e-6;
    uint32_t elastic_max_iter = 2000;
    uint32_t subcycle_step_id = 0;

    /* Grid geometry */
    uint32_t nx = 0, ny = 0, nz = 0;
    uint32_t fx_nx = 0, fy_ny = 0, fz_nz = 0;
    uint64_t n_cells = 0;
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
    CpuPaddedDims dims{};

    /* Materials (1-based; 0 = air) */
    std::vector<CpuElasticMaterial> materials;
    std::vector<uint16_t> material_id_mask;
    std::vector<double> theta_cell;
    std::vector<double> static_cell_stress_voigt; /* empty or 6 * n_cells */

    /* Staggered topology */
    std::vector<CpuFaceInfo> faces_x;
    std::vector<CpuFaceInfo> faces_y;
    std::vector<CpuFaceInfo> faces_z;
    std::vector<CpuEdgeInfo> edges[3];
    std::vector<CpuGhostEdgeRef> ghost_edges;
    std::vector<uint32_t> face_edge_off[3];
    std::vector<CpuFaceEdgeLink> face_edge_links[3];
    std::vector<uint8_t> dof_axis;
    std::vector<int32_t> dof_face_idx;

    /* 64B-aligned padded ping-pong displacement & velocity fields */
    PaddedFaceFieldCpu u;
    PaddedFaceFieldCpu v;
    PaddedFaceFieldCpu u_next;
    PaddedFaceFieldCpu v_next;

    /* Compact face forces */
    std::vector<double> fx, fy, fz;
    bool forces_valid = false;

    /* Ghost shear & BDF2 history */
    std::vector<double> ghost_eps;
    std::vector<double> bdf2_hist; /* 2 * n_ghost: [eps^n, eps^{n-1}] */
    uint32_t bdf2_valid_steps = 0;
    double bdf2_last_dt = 0.0;

    /* Scratch cell/edge arrays */
    std::vector<double> cell_eps_voigt;
    std::vector<double> cell_edot_voigt;
    std::vector<double> cell_omega;
    std::vector<double> cell_anis_shear;
    std::vector<double> cell_mel_rot;
    std::vector<double> cell_drive_stress;
    std::vector<double> cell_sigma_norm;
    std::vector<double> cell_sigma_voigt;
    std::vector<double> cell_h_mel_mech;
    std::vector<double> cell_eden_el;
    std::vector<double> cell_eden_mel;
    std::vector<double> cell_eden_kin;
    std::vector<double> edge_eps[3];
    std::vector<double> edge_edot[3];
    std::vector<double> edge_omega[3];
    std::vector<double> edge_sigma_sym[3];
    std::vector<double> edge_sigma_rot[3];
    std::vector<double> dyn_ghost_traction;
    std::vector<double> m_mech_work;
    std::vector<double> m_mech_stage_a;
    std::vector<double> m_mech_stage_b;

    /* Pre-allocated zero-heap-allocation hot-loop scratch buffers */
    AlignedPaddedF64Buffer scratch_zero_x;
    AlignedPaddedF64Buffer scratch_zero_y;
    AlignedPaddedF64Buffer scratch_zero_z;
    AlignedPaddedF64Buffer scratch_work_x;
    AlignedPaddedF64Buffer scratch_work_y;
    AlignedPaddedF64Buffer scratch_work_z;
    std::vector<double> scratch_exx;
    std::vector<double> scratch_eyy;
    std::vector<double> scratch_ezz;
    std::vector<double> scratch_cell_max_u;
    std::vector<double> scratch_cell_max_e;
    std::vector<double> scratch_local_ghost;
    std::vector<double> ghost_g_edot;
    std::vector<double> ghost_e_eps[3];
    std::vector<double> ghost_e_omg[3];
    std::vector<double> ghost_e_edot[3];
    std::vector<double> ghost_c_eps;
    std::vector<double> ghost_c_edot;
    std::vector<double> ghost_c_omg;
    std::vector<double> ghost_c_anis;
    std::vector<double> ghost_c_rot;
    std::vector<double> ghost_rhs;
    std::vector<double> ghost_diag;
    std::vector<double> ghost_ap;
    std::vector<double> ghost_r;
    std::vector<double> ghost_z;
    std::vector<double> ghost_p;
    std::vector<double> visc_g;
    std::vector<double> visc_ee[3];
    std::vector<double> visc_ce;
    std::vector<double> visc_csn;
    std::vector<double> visc_cas;
    std::vector<double> visc_esym[3];
    std::vector<double> visc_erot[3];
    std::vector<double> matvec_fx;
    std::vector<double> matvec_fy;
    std::vector<double> matvec_fz;
    std::vector<double> matvec_g_lin;
    /* Persistent Hermite / MPI / C ABI stage scratch buffers (zero per-step heap allocs) */
    std::vector<double> scratch_u_pred_dof;
    std::vector<double> scratch_u_ref_dof;
    std::vector<double> scratch_u_corr_dof;
    std::vector<double> scratch_mpi_cell_3;
    mutable std::vector<double> scratch_mpi_copy_buf;
    std::vector<double> c_api_m0;
    std::vector<double> c_api_m1;
    std::vector<double> c_api_h_dm0;
    std::vector<double> c_api_h_dm1;
    std::vector<double> c_api_u_aos;

    /* Subsystems */
    CpuAdeCfsPmlState pml;
    CpuAcousticDrives drives;
    CpuRbmNullspace rbm;
    CpuImexZData imex_z;
    std::unique_ptr<MklPardisoElasticSolver> mkl_solver;
    std::unique_ptr<MpiCartesianColumnHalo> mpi_halo;
    CpuMechanicalSnapshot snapshot_slot;
    bool has_snapshot = false;

    /* Cached scalar observables */
    double last_e_el = 0.0;
    double last_e_kin_el = 0.0;
    double last_e_mel = 0.0;
    double last_residual_norm = 0.0;
    double last_max_disp_m = 0.0;
    double last_max_strain = 0.0;
    double last_eta_u = 0.0;

    /* Runtime provenance */
    std::string resolved_linear_solver = "mkl_pardiso_incore";
    int64_t mkl_ooc_mode = 0;
    MpiHaloParityMetrics last_mpi_metrics{};
    std::string last_error;
};

/* ============================================================================
 * Pure AVX-512 Kernels (staggered_operators_avx512.cpp & imex_z_thomas_avx512.cpp)
 * STRICTLY called only behind `if (cpu_supports_avx512())` runtime guard!
 * ============================================================================ */

void verlet_half_kick1_drift_brick_avx512(
    uint32_t nx, uint32_t ny, uint32_t nz,
    uint32_t pitch_x, uint32_t pitch_y, uint32_t pad_x,
    const CpuFaceInfo *faces,
    const double *u_in, const double *v_in, const double *f_in,
    double *u_out, double *v_out,
    double dt_sub);

void verlet_half_kick2_brick_avx512(
    uint32_t nx, uint32_t ny, uint32_t nz,
    uint32_t pitch_x, uint32_t pitch_y, uint32_t pad_x,
    const CpuFaceInfo *faces,
    const double *f_in,
    double *v_io,
    double dt_sub);

/* Computes normal cell strains exx, eyy, ezz using `_mm512_castpd_si512` /
 * `_mm512_alignr_epi64` with +64B tail padding and 64x8x8 brick tiling! */
void compute_normal_strains_brick_avx512(
    const CpuPaddedDims &dims,
    const uint16_t *mat_mask,
    const double *ux, const double *uy, const double *uz,
    bool plane_stress_2d,
    double *out_exx, double *out_eyy, double *out_ezz);

/* Computes 8-column vectorized scalar Thomas solve along z (non-periodic, zero heap allocs) */
void imex_z_solve_tridiag_8cols_avx512(
    uint32_t dim_x, uint32_t dim_y, uint32_t col_len,
    const CpuFaceInfo *faces,
    const double *k_diag, const double *k_off,
    const double *c_diag, const double *c_off,
    double dt,
    const double *rhs_compact,
    double *sol_compact,
    double *thread_scratch,
    size_t thread_stride);

/* Computes 8-column vectorized Sherman-Morrison cyclic Thomas solve along z (periodic_z, zero heap allocs) */
void imex_z_solve_cyclic_tridiag_8cols_avx512(
    uint32_t dim_x, uint32_t dim_y, uint32_t col_len,
    const CpuFaceInfo *faces,
    const double *k_diag, const double *k_off,
    const double *c_diag, const double *c_off,
    double dt,
    const double *rhs_compact,
    double *sol_compact,
    double *thread_scratch,
    size_t thread_stride);

/* ============================================================================
 * Core CPU HPC Engine Functions (cpu_hpc_workspace.cpp)
 * ============================================================================ */

bool cpu_hpc_workspace_init(
    CpuHpcWorkspace &ws,
    const fullmag_fdm_elastodynamics_desc_v1 &desc,
    const fullmag_fdm_elastodynamics_ext_desc_v1 *ext,
    std::string &err_out);

void cpu_hpc_build_rbm_nullspace(CpuHpcWorkspace &ws);
void cpu_hpc_rbm_project(const CpuHpcWorkspace &ws, std::vector<double> &vec);
bool cpu_hpc_assemble_quasistatic_rhs(
    CpuHpcWorkspace &ws,
    const double *m_mech,
    double time_s,
    std::vector<double> &rhs_dof);
bool cpu_hpc_apply_stiffness_matvec(
    CpuHpcWorkspace &ws,
    const std::vector<double> &x_dof,
    std::vector<double> &y_dof,
    const double *m_mech = nullptr,
    double linear_viscous_ratio = 0.0);
void cpu_hpc_scatter_dof_to_u(CpuHpcWorkspace &ws, const std::vector<double> &x_dof);
void cpu_hpc_gather_u_to_dof(const CpuHpcWorkspace &ws, std::vector<double> &x_dof);
void cpu_hpc_eval_drives_at_time(CpuHpcWorkspace &ws, double time_s);

bool cpu_hpc_evaluate_forces(
    CpuHpcWorkspace &ws,
    const double *m_mech,
    double time_s,
    double dt_step,
    bool update_bdf2_hist,
    bool advance_pml);

bool cpu_hpc_verlet_substep(
    CpuHpcWorkspace &ws,
    const double *m_start,
    const double *m_end,
    double t_start,
    double dt_sub);

void cpu_hpc_imex_z_init(CpuHpcWorkspace &ws);
bool cpu_hpc_imex_z_substep(
    CpuHpcWorkspace &ws,
    const double *m_start,
    const double *m_end,
    double t_start,
    double dt_sub);

bool cpu_hpc_advance_stage_subcycled(
    CpuHpcWorkspace &ws,
    double t_start,
    double dt_stage,
    const double *m_start,
    const double *m_end);

bool cpu_hpc_advance_hermite_corrector_on_stages(
    CpuHpcWorkspace &ws,
    double t_start,
    double h_step,
    const double *stage_nodes,
    uint32_t stage_node_count,
    const double *m0,
    const double *h_dm0,
    const double *m1,
    const double *h_dm1,
    double atol_u,
    double rtol_u,
    double &out_eta_u);

bool cpu_hpc_advance_hermite_corrector(
    CpuHpcWorkspace &ws,
    double t_start,
    double h_step,
    const double *m0,
    const double *h_dm0,
    const double *m1,
    const double *h_dm1,
    double atol_u,
    double rtol_u,
    double &out_eta_u);

bool cpu_hpc_eval_h_mel_and_energies(
    CpuHpcWorkspace &ws,
    const double *m_mech,
    double time_s,
    double *out_h_mel_soa,
    bool solve_ghost_if_needed);

bool cpu_hpc_reconstruct_and_copy_field_f64(
    const CpuHpcWorkspace &ws,
    uint32_t field_id,
    double *out_host,
    uint64_t out_len);

void cpu_hpc_snapshot_save(const CpuHpcWorkspace &ws, CpuMechanicalSnapshot &snap);
void cpu_hpc_snapshot_restore(CpuHpcWorkspace &ws, const CpuMechanicalSnapshot &snap);

std::string cpu_hpc_format_runtime_info_json(const CpuHpcWorkspace &ws);

bool cpu_hpc_run_probe(
    const char *case_name,
    std::string &out_json,
    std::string &err_out);

/* Inline math primitives shared across non-AVX-512 C++ TUs */
inline bool solve_3x3_cpu(const double a_in[3][3], const double b_in[3], double x_out[3]) {
    double a[3][4];
    for (int i = 0; i < 3; ++i) {
        a[i][0] = a_in[i][0];
        a[i][1] = a_in[i][1];
        a[i][2] = a_in[i][2];
        a[i][3] = b_in[i];
    }
    for (int col = 0; col < 3; ++col) {
        int piv = col;
        double best = std::fabs(a[col][col]);
        for (int r = col + 1; r < 3; ++r) {
            const double v = std::fabs(a[r][col]);
            if (v > best) { best = v; piv = r; }
        }
        if (best <= 1.0e-30) {
            x_out[0] = x_out[1] = x_out[2] = 0.0;
            return false;
        }
        if (piv != col) {
            for (int k = col; k < 4; ++k) {
                const double tmp = a[col][k];
                a[col][k] = a[piv][k];
                a[piv][k] = tmp;
            }
        }
        const double inv_p = 1.0 / a[col][col];
        for (int r = col + 1; r < 3; ++r) {
            const double f = a[r][col] * inv_p;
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

inline void eval_symmetric_mel_cpu(
    const CpuElasticMaterial &mat,
    const double m_lab[3],
    const double e_voigt_lab[6],
    double &e_mel_out,
    double sig_lab_out[6],
    double de_dm_lab_out[3])
{
    e_mel_out = 0.0;
    for (int i = 0; i < 6; ++i) sig_lab_out[i] = 0.0;
    de_dm_lab_out[0] = de_dm_lab_out[1] = de_dm_lab_out[2] = 0.0;
    if (mat.mel_law_kind == kMelNone) return;

    const double m_c[3] = {
        mat.crystal_rot[0][0] * m_lab[0] + mat.crystal_rot[1][0] * m_lab[1] + mat.crystal_rot[2][0] * m_lab[2],
        mat.crystal_rot[0][1] * m_lab[0] + mat.crystal_rot[1][1] * m_lab[1] + mat.crystal_rot[2][1] * m_lab[2],
        mat.crystal_rot[0][2] * m_lab[0] + mat.crystal_rot[1][2] * m_lab[1] + mat.crystal_rot[2][2] * m_lab[2],
    };
    double e_c[6]{};
    for (int j = 0; j < 6; ++j) {
        double s = 0.0;
        for (int i = 0; i < 6; ++i) s += mat.bond_m_sigma[i][j] * e_voigt_lab[i];
        e_c[j] = s;
    }
    const double e11 = e_c[0], e22 = e_c[1], e33 = e_c[2];
    const double eps23 = 0.5 * e_c[3], eps13 = 0.5 * e_c[4], eps12 = 0.5 * e_c[5];
    const double m1 = m_c[0], m2 = m_c[1], m3 = m_c[2];
    constexpr double kThird = 1.0 / 3.0;

    double sig_c[6]{};
    double dm_c[3]{};
    if (mat.mel_law_kind == kMelCubic) {
        const double b1 = mat.b1, b2 = mat.b2;
        sig_c[0] = b1 * (m1 * m1 - kThird);
        sig_c[1] = b1 * (m2 * m2 - kThird);
        sig_c[2] = b1 * (m3 * m3 - kThird);
        sig_c[3] = b2 * m2 * m3;
        sig_c[4] = b2 * m1 * m3;
        sig_c[5] = b2 * m1 * m2;
        dm_c[0] = 2.0 * b1 * e11 * m1 + 2.0 * b2 * (eps12 * m2 + eps13 * m3);
        dm_c[1] = 2.0 * b1 * e22 * m2 + 2.0 * b2 * (eps12 * m1 + eps23 * m3);
        dm_c[2] = 2.0 * b1 * e33 * m3 + 2.0 * b2 * (eps13 * m1 + eps23 * m2);
    } else if (mat.mel_law_kind == kMelIsotropic) {
        const double b = mat.iso_b_pa;
        sig_c[0] = b * (m1 * m1 - kThird);
        sig_c[1] = b * (m2 * m2 - kThird);
        sig_c[2] = b * (m3 * m3 - kThird);
        sig_c[3] = b * m2 * m3;
        sig_c[4] = b * m1 * m3;
        sig_c[5] = b * m1 * m2;
        dm_c[0] = 2.0 * b * (e11 * m1 + eps12 * m2 + eps13 * m3);
        dm_c[1] = 2.0 * b * (e22 * m2 + eps12 * m1 + eps23 * m3);
        dm_c[2] = 2.0 * b * (e33 * m3 + eps13 * m1 + eps23 * m2);
    } else if (mat.mel_law_kind == kMelHexagonal) {
        const double b1 = mat.b1, b2 = mat.b2, b3 = mat.b3, b4 = mat.b4;
        sig_c[0] = b1 * (m1 * m1 - kThird) + b2 * (m3 * m3 - kThird);
        sig_c[1] = b1 * (m2 * m2 - kThird) + b2 * (m3 * m3 - kThird);
        sig_c[2] = b3 * (m3 * m3 - kThird);
        sig_c[3] = b4 * m2 * m3;
        sig_c[4] = b4 * m1 * m3;
        sig_c[5] = b1 * m1 * m2;
        dm_c[0] = 2.0 * b1 * (e11 * m1 + eps12 * m2) + 2.0 * b4 * eps13 * m3;
        dm_c[1] = 2.0 * b1 * (e22 * m2 + eps12 * m1) + 2.0 * b4 * eps23 * m3;
        dm_c[2] = 2.0 * b2 * (e11 + e22) * m3 + 2.0 * b3 * e33 * m3
                  + 2.0 * b4 * (eps13 * m1 + eps23 * m2);
    }

    e_mel_out = sig_c[0] * e_c[0] + sig_c[1] * e_c[1] + sig_c[2] * e_c[2]
              + sig_c[3] * e_c[3] + sig_c[4] * e_c[4] + sig_c[5] * e_c[5];

    for (int i = 0; i < 6; ++i) {
        double s = 0.0;
        for (int j = 0; j < 6; ++j) s += mat.bond_m_sigma[i][j] * sig_c[j];
        sig_lab_out[i] = s;
    }
    for (int i = 0; i < 3; ++i) {
        de_dm_lab_out[i] = mat.crystal_rot[i][0] * dm_c[0]
                         + mat.crystal_rot[i][1] * dm_c[1]
                         + mat.crystal_rot[i][2] * dm_c[2];
    }
}

inline void eval_symmetric_mel_stress_only_cpu(
    const CpuElasticMaterial &mat,
    const double m_lab[3],
    double sig_lab_out[6])
{
    const double zero_e[6]{};
    double e_dummy = 0.0;
    double dm_dummy[3]{};
    eval_symmetric_mel_cpu(mat, m_lab, zero_e, e_dummy, sig_lab_out, dm_dummy);
}

inline void eval_rotational_mel_cpu(
    const CpuElasticMaterial &mat,
    const double m_lab[3],
    const double omega_vec[3],
    double &e_rot_out,
    double sig_rot_out[3],
    double de_dm_out[3])
{
    /* Exact Melcher-Bonsall O(omega^2) rotational coupling matching
     * `staggered_grid.rs::eval_melcher_rotational_o2` (`03:257-290`, `0700:171-188`).
     * Stress `sig_rot_out` is strictly affine in `omega_vec` so `sig_rot(w) - sig_rot(0) = K_rot(m) w`! */
    e_rot_out = 0.0;
    sig_rot_out[0] = sig_rot_out[1] = sig_rot_out[2] = 0.0;
    de_dm_out[0] = de_dm_out[1] = de_dm_out[2] = 0.0;
    if (!mat.include_rotation || (!mat.has_uniaxial && !mat.has_cubic)) return;

    const double wyz = omega_vec[0];
    const double wxz = omega_vec[1];
    const double wxy = omega_vec[2];

    auto mul_w = [&](const double v[3], double out[3]) {
        out[0] =  wxy * v[1] + wxz * v[2];
        out[1] = -wxy * v[0] + wyz * v[2];
        out[2] = -wxz * v[0] - wyz * v[1];
    };

    /* 1. Uniaxial K_u1 exact O(omega^2) expansion */
    if (mat.has_uniaxial && mat.ku1 != 0.0) {
        const double ku = mat.ku1;
        const double nu[3] = {mat.u_axis[0], mat.u_axis[1], mat.u_axis[2]};
        const double d0 = m_lab[0] * nu[0] + m_lab[1] * nu[1] + m_lab[2] * nu[2];
        double v1[3]{}, v2[3]{}, wm[3]{};
        mul_w(nu, v1);
        mul_w(v1, v2);
        mul_w(m_lab, wm);
        const double s1 = m_lab[0] * v1[0] + m_lab[1] * v1[1] + m_lab[2] * v1[2];
        const double s2 = m_lab[0] * v2[0] + m_lab[1] * v2[1] + m_lab[2] * v2[2];

        e_rot_out += -2.0 * ku * d0 * s1 - ku * (s1 * s1 + d0 * s2);
        for (int a = 0; a < 3; ++a) {
            de_dm_out[a] += -2.0 * ku * (nu[a] * s1 + d0 * v1[a])
                            - ku * (2.0 * s1 * v1[a] + nu[a] * s2 + d0 * v2[a]);
        }
        static constexpr int kPairs[3][2] = {{1, 2}, {0, 2}, {0, 1}};
        for (int idx = 0; idx < 3; ++idx) {
            const int a = kPairs[idx][0];
            const int b = kPairs[idx][1];
            sig_rot_out[idx] +=
                -ku * (d0 + s1) * (m_lab[a] * nu[b] - m_lab[b] * nu[a])
                - 0.5 * ku * d0 * (m_lab[a] * v1[b] - m_lab[b] * v1[a] - wm[a] * nu[b] + wm[b] * nu[a]);
        }
    }

    /* 2. Cubic K_c1 exact O(omega^2) expansion */
    if (mat.has_cubic && mat.kc1 != 0.0) {
        const double kc = mat.kc1;
        /* Columns of R are mat.c1, mat.c2, mat.c3 (matching `cubic_rot` in staggered_grid.rs!) */
        const double r[3][3] = {
            {mat.c1[0], mat.c2[0], mat.c3[0]},
            {mat.c1[1], mat.c2[1], mat.c3[1]},
            {mat.c1[2], mat.c2[2], mat.c3[2]},
        };
        const double mc[3] = {
            r[0][0] * m_lab[0] + r[1][0] * m_lab[1] + r[2][0] * m_lab[2],
            r[0][1] * m_lab[0] + r[1][1] * m_lab[1] + r[2][1] * m_lab[2],
            r[0][2] * m_lab[0] + r[1][2] * m_lab[1] + r[2][2] * m_lab[2],
        };
        const double w_mat[3][3] = {
            {0.0, wxy, wxz},
            {-wxy, 0.0, wyz},
            {-wxz, -wyz, 0.0},
        };
        double wr[3][3]{}, wc[3][3]{};
        for (int i = 0; i < 3; ++i)
            for (int j = 0; j < 3; ++j)
                wr[i][j] = w_mat[i][0] * r[0][j] + w_mat[i][1] * r[1][j] + w_mat[i][2] * r[2][j];
        for (int i = 0; i < 3; ++i)
            for (int j = 0; j < 3; ++j)
                wc[i][j] = r[0][i] * wr[0][j] + r[1][i] * wr[1][j] + r[2][i] * wr[2][j];

        const double wc_yz = 0.5 * (wc[1][2] - wc[2][1]);
        const double wc_xz = 0.5 * (wc[0][2] - wc[2][0]);
        const double wc_xy = 0.5 * (wc[0][1] - wc[1][0]);
        auto mul_wc = [&](const double v[3], double out[3]) {
            out[0] =  wc_xy * v[1] + wc_xz * v[2];
            out[1] = -wc_xy * v[0] + wc_yz * v[2];
            out[2] = -wc_xz * v[0] - wc_yz * v[1];
        };

        const double m1 = mc[0], m2 = mc[1], m3 = mc[2];
        const double g[3] = {
            2.0 * kc * m1 * (m2 * m2 + m3 * m3),
            2.0 * kc * m2 * (m1 * m1 + m3 * m3),
            2.0 * kc * m3 * (m1 * m1 + m2 * m2),
        };
        const double h[3][3] = {
            {2.0 * kc * (m2 * m2 + m3 * m3), 4.0 * kc * m1 * m2, 4.0 * kc * m1 * m3},
            {4.0 * kc * m1 * m2, 2.0 * kc * (m1 * m1 + m3 * m3), 4.0 * kc * m2 * m3},
            {4.0 * kc * m1 * m3, 4.0 * kc * m2 * m3, 2.0 * kc * (m1 * m1 + m2 * m2)},
        };
        double a_vec[3]{}, b_vec[3]{}, wg[3]{}, w2g[3]{}, ha[3]{}, hb[3]{}, wha[3]{};
        mul_wc(mc, a_vec);
        mul_wc(a_vec, b_vec);
        for (int i = 0; i < 3; ++i) {
            ha[i] = h[i][0] * a_vec[0] + h[i][1] * a_vec[1] + h[i][2] * a_vec[2];
            hb[i] = h[i][0] * b_vec[0] + h[i][1] * b_vec[1] + h[i][2] * b_vec[2];
        }
        mul_wc(g, wg);
        mul_wc(wg, w2g);
        mul_wc(ha, wha);

        e_rot_out += -(g[0] * a_vec[0] + g[1] * a_vec[1] + g[2] * a_vec[2])
                     + 0.5 * (g[0] * b_vec[0] + g[1] * b_vec[1] + g[2] * b_vec[2])
                     + 0.5 * (a_vec[0] * ha[0] + a_vec[1] * ha[1] + a_vec[2] * ha[2]);

        double de_dmc[3]{};
        for (int k = 0; k < 3; ++k) {
            double sum_a2_other = 0.0, sum_ma_other = 0.0;
            for (int i = 0; i < 3; ++i) {
                if (i != k) {
                    sum_a2_other += a_vec[i] * a_vec[i];
                    sum_ma_other += mc[i] * a_vec[i];
                }
            }
            const double d_quad_h = 2.0 * kc * (mc[k] * sum_a2_other + 2.0 * a_vec[k] * sum_ma_other);
            de_dmc[k] = -ha[k] + wg[k] + 0.5 * hb[k] + 0.5 * w2g[k] - wha[k] + d_quad_h;
        }
        for (int i = 0; i < 3; ++i) {
            de_dm_out[i] += r[i][0] * de_dmc[0] + r[i][1] * de_dmc[1] + r[i][2] * de_dmc[2];
        }

        const double p[3] = {
            -g[0] + ha[0] - 0.5 * wg[0],
            -g[1] + ha[1] - 0.5 * wg[1],
            -g[2] + ha[2] - 0.5 * wg[2],
        };
        double sc_mat[3][3]{};
        static constexpr int kPairs[3][2] = {{1, 2}, {0, 2}, {0, 1}};
        for (int idx = 0; idx < 3; ++idx) {
            const int a = kPairs[idx][0];
            const int b = kPairs[idx][1];
            const double val = 0.5 * (p[a] * mc[b] - p[b] * mc[a] + 0.5 * (g[a] * a_vec[b] - g[b] * a_vec[a]));
            sc_mat[a][b] = val;
            sc_mat[b][a] = -val;
        }
        double sr[3][3]{}, s_lab[3][3]{};
        for (int i = 0; i < 3; ++i)
            for (int j = 0; j < 3; ++j)
                sr[i][j] = sc_mat[i][0] * r[j][0] + sc_mat[i][1] * r[j][1] + sc_mat[i][2] * r[j][2];
        for (int i = 0; i < 3; ++i)
            for (int j = 0; j < 3; ++j)
                s_lab[i][j] = r[i][0] * sr[0][j] + r[i][1] * sr[1][j] + r[i][2] * sr[2][j];
        sig_rot_out[0] += 0.5 * (s_lab[1][2] - s_lab[2][1]);
        sig_rot_out[1] += 0.5 * (s_lab[0][2] - s_lab[2][0]);
        sig_rot_out[2] += 0.5 * (s_lab[0][1] - s_lab[1][0]);
    }
}

inline double bdf_step_scalar_cpu(
    double c55, double eta55, double r_np1,
    double eps_n, double eps_nm1, double dt, bool use_bdf2)
{
    if (eta55 == 0.0 || dt <= 0.0) {
        return (c55 > 0.0) ? (r_np1 / (2.0 * c55)) : 0.0;
    }
    if (use_bdf2) {
        return (r_np1 + (eta55 / dt) * (4.0 * eps_n - eps_nm1))
               / (2.0 * c55 + 3.0 * eta55 / dt);
    }
    return (r_np1 + (2.0 * eta55 / dt) * eps_n)
           / (2.0 * c55 + 2.0 * eta55 / dt);
}

inline void edge_known_gammas_cpu(
    const CpuEdgeInfo &e,
    const CpuPaddedDims &dims,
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

} // namespace cpu
} // namespace fdm
} // namespace fullmag

#endif /* FULLMAG_FDM_CPU_ELASTODYNAMICS_HPP */
