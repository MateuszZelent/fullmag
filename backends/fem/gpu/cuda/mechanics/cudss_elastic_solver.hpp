#pragma once

/*
 * FEM GPU cuDSS direct & Frozen-Factor PCG elastic solver.
 *
 * Implements 04-implementacja-numeryczna-fem-cudss-mkl-mpi.md §2.3 & §4.2 and
 * 06-audyt-fizyczny-i-numeryczny.md §3.1 + Appendix B:
 *   - UnionLowerCsrDevice (CUDSS_MTYPE_SPD, CUDSS_MVIEW_LOWER) + UnionFullCsrDevice
 *   - VRAM preflight (C_3D ~ 20-30 heuristic + CUDSS_DATA_MEMORY_ESTIMATES[0..1],
 *     fail-closed when forced direct exceeds budget, clean fallback flag for auto)
 *   - Custom cudssDeviceMemHandler_t with WorkspacePhase::{Factorization, WarmSolve, ReusedSolve}
 *   - CudssElasticDeviceGraph (rewriting <= 64 B cuDSS control H2D copies to D2D)
 *   - Sync-free Frozen-Factor PCG on CUBLAS_POINTER_MODE_DEVICE whose ONLY acceptance
 *     criterion is the explicitly recomputed Euclidean residual:
 *         ||b - K_tilde * x_k||_2 <= rel_tol * ||b||_2 + abs_tol
 *     with automatic refactorization (dt_refactor_count++) upon budget exhaustion
 *   - Multi-component 3-2-1 pinning + M-orthogonal RBM projection & oblique RollerSymmetry
 */

#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

#if FULLMAG_HAS_CUDA_RUNTIME
#include <cublas_v2.h>
#include <cuda_runtime.h>
#include <cusparse.h>
#include <cudss.h>
#include "gpu/cuda/mechanics/rigid_body_projector.hpp"
#endif

namespace fullmag::fem {

struct TransferAudit;

/// Lower-triangular union-pattern CSR on GPU (for CUDSS_MVIEW_LOWER / CUDSS_MTYPE_SPD).
struct UnionLowerCsrDevice {
    int n_dofs = 0;
    int nnz = 0;
    int *d_offsets = nullptr;
    int *d_columns = nullptr;
    double *d_M_val = nullptr;
    double *d_D_val = nullptr;
    double *d_K_val = nullptr;
    double *d_Krot_val = nullptr;
    double *d_Ktilde_val = nullptr;

    void release() noexcept;
    ~UnionLowerCsrDevice() { release(); }
    UnionLowerCsrDevice() = default;
    UnionLowerCsrDevice(const UnionLowerCsrDevice &) = delete;
    UnionLowerCsrDevice &operator=(const UnionLowerCsrDevice &) = delete;
};

/// Full symmetric union-pattern CSR on GPU (for SpMV in Frozen-Factor PCG & Hypre).
struct UnionFullCsrDevice {
    int n_dofs = 0;
    int nnz = 0;
    int *d_offsets = nullptr;
    int *d_columns = nullptr;
    double *d_M_val = nullptr;
    double *d_D_val = nullptr;
    double *d_K_val = nullptr;
    double *d_Krot_val = nullptr;
    double *d_Ktilde_val = nullptr;

    void release() noexcept;
    ~UnionFullCsrDevice() { release(); }
    UnionFullCsrDevice() = default;
    UnionFullCsrDevice(const UnionFullCsrDevice &) = delete;
    UnionFullCsrDevice &operator=(const UnionFullCsrDevice &) = delete;
};

/// Host-side CSR triple used ONCE at setup time to initialize GPU CSR structures.
struct HostUnionCsrData {
    int n_dofs = 0;
    std::vector<int> offsets;
    std::vector<int> columns;
    std::vector<double> M_val;
    std::vector<double> D_val;
    std::vector<double> K_val;
    std::vector<double> Krot_val; // empty or size == columns.size()
};

/// Configuration for GpuElasticCudssSolver.
struct GpuElasticCudssConfig {
    double rel_tol = 1.0e-11;
    double abs_tol = 1.0e-18;
    double dt_refactor_min_ratio = 0.80;
    double dt_refactor_max_ratio = 1.25;
    uint32_t max_frozen_pcg_iters = 12u;
    bool force_direct_policy = false;
    bool symmetric_indefinite = false; // default SPD (CUDSS_MTYPE_SPD); true => CUDSS_MTYPE_SYMMETRIC
    double pinned_diag_scale = 1.0;    // diagonal value for pinned/essential rows when symmetric_indefinite == true
    uint64_t vram_budget_override_bytes = 0ull; // 0 => query cudaMemGetInfo with max(512 MiB, 5%) margin
};

/// Telemetry returned by a single GpuElasticCudssSolver solve.
struct GpuElasticCudssSolveResult {
    bool converged = false;
    bool used_frozen_pcg = false;
    bool triggered_refactor = false;
    uint32_t pcg_iters = 0u;
    double true_rel_residual = 0.0;
    double true_abs_residual = 0.0;
    std::vector<double> iter_rel_residual_history; // populated only when record_history=true (probe)
};

#if FULLMAG_HAS_CUDA_RUNTIME

/// Real-double cuDSS solve CUDA graph capturing CUDSS_PHASE_SOLVE and rewriting
/// any small (<= 64 B) internal H2D control copies into persistent D2D copies.
class CudssElasticDeviceGraph {
public:
    CudssElasticDeviceGraph() = default;
    ~CudssElasticDeviceGraph() { reset(); }
    CudssElasticDeviceGraph(const CudssElasticDeviceGraph &) = delete;
    CudssElasticDeviceGraph &operator=(const CudssElasticDeviceGraph &) = delete;

    bool capture(
        cudssHandle_t handle,
        cudssConfig_t config,
        cudssData_t data,
        cudssMatrix_t matrix,
        cudssMatrix_t x_mat,
        cudssMatrix_t b_mat,
        double *d_rhs,
        double *d_sol,
        int n_dofs,
        cudaStream_t stream,
        std::string &error);

    bool launch(cudaStream_t stream, std::string &error) const;
    bool ready() const noexcept { return active_ && graph_exec_ != nullptr; }
    /// Hot-loop-safe invalidation: marks graph inactive without calling synchronous
    /// cudaGraphExecDestroy / cudaFree (destruction deferred to reset() / release()).
    void deactivate() noexcept { active_ = false; }
    void reset() noexcept;

private:
    cudaGraphExec_t graph_exec_ = nullptr;
    void *d_control_bytes_ = nullptr;
    size_t control_bytes_size_ = 0;
    bool active_ = false;
};

class GpuElasticCudssSolver {
public:
    enum class WorkspacePhase {
        Factorization = 0,
        WarmSolve = 1,
        ReusedSolve = 2,
        Releasing = 3,
    };

    GpuElasticCudssSolver() = default;
    ~GpuElasticCudssSolver() { release(); }
    GpuElasticCudssSolver(const GpuElasticCudssSolver &) = delete;
    GpuElasticCudssSolver &operator=(const GpuElasticCudssSolver &) = delete;

    /// Build lower & full GPU CSR matrices, perform VRAM preflight, run symbolic analysis,
    /// and perform initial numerical Cholesky factorization at (cM_ref, cD_ref, cK_ref, dt_ref).
    /// On VRAM preflight failure:
    ///   - Sets out_vram_fallback_recommended = true when !config.force_direct_policy
    ///   - Returns false with descriptive error when config.force_direct_policy == true
    bool initialize(
        const HostUnionCsrData &lower_csr,
        const HostUnionCsrData &full_csr,
        const std::vector<uint8_t> &essential_mask,
        const std::vector<int> &pin_dofs,
        const std::vector<double> &rbm_basis_col_major,    // n_dofs * num_rbm (M-orthonormalized)
        const std::vector<double> &m_rbm_basis_col_major,  // n_dofs * num_rbm (M * R)
        int num_rbm,
        const GpuElasticCudssConfig &config,
        double cM_ref,
        double cD_ref,
        double cK_ref,
        double dt_ref,
        cudaStream_t stream,
        bool &out_vram_fallback_recommended,
        std::string &error);
    bool initialize(
        const HostUnionCsrData &lower_csr,
        const HostUnionCsrData &full_csr,
        const std::vector<uint8_t> &essential_mask,
        const std::vector<int> &pin_dofs,
        const HostRigidBodyBasis &basis,
        const GpuElasticCudssConfig &config,
        double cM_ref,
        double cD_ref,
        double cK_ref,
        double dt_ref,
        cudaStream_t stream,
        bool &out_vram_fallback_recommended,
        std::string &error);

    /// Assemble K_tilde = cM*M + cD*D + cK*(K + use_krot*Krot) in-place on GPU (zero H2D!).
    bool assemble_effective_matrix(
        double cM,
        double cD,
        double cK,
        bool use_krot,
        cudaStream_t stream,
        std::string &error);

    /// Update d_Krot_val or d_K_val in-place on GPU (for K_rot(m) or Green-Lagrange tangent K_T(u)).
    double *lower_krot_values() noexcept { return lower_.d_Krot_val; }
    double *full_krot_values() noexcept { return full_.d_Krot_val; }
    double *lower_k_values() noexcept { return lower_.d_K_val; }
    double *full_k_values() noexcept { return full_.d_K_val; }
    void mark_krot_dirty() noexcept { krot_dirty_ = true; }
    void mark_k_dirty() noexcept { k_dirty_ = true; }
    const UnionFullCsrDevice &full_csr() const noexcept { return full_; }
    const UnionLowerCsrDevice &lower_csr() const noexcept { return lower_; }

    /// Perform full numerical refactorization of current d_Ktilde_val + recompile CUDA graph
    /// (or skip host-staged graph verification during hot-loop auto-refactorization for zero H2D/D2H!).
    bool refactorize(
        double new_dt_ref,
        double cM,
        double cD,
        double cK,
        cudaStream_t stream,
        std::string &error,
        TransferAudit *transfer_audit = nullptr,
        bool force_full_factorization = false);

    /// Solve K_tilde * d_x = d_b on GPU:
    ///   - If dt_s matches dt_ref_ (within 1e-12 relative) and !force_pcg: direct CudssElasticDeviceGraph solve
    ///   - Otherwise: sync-free Frozen-Factor PCG on CUBLAS_POINTER_MODE_DEVICE with explicit
    ///     Euclidean residual check; automatically refactorizes if budget is exhausted!
    ///   - If num_rbm_ > 0: applies exact M-orthogonal RBM projection on GPU after solve.
    ///   - If transfer_audit != nullptr: records ONLY tiny control scalar readback (zero compute D2H!).
    bool solve(
        const double *d_b,
        double *d_x,
        bool has_initial_guess,
        double dt_s,
        double cM,
        double cD,
        double cK,
        bool use_krot,
        bool force_pcg,
        bool record_history,
        cudaStream_t stream,
        TransferAudit *transfer_audit,
        GpuElasticCudssSolveResult &out_result,
        std::string &error);

    /// Apply GPU SpMV y = K_tilde * x (full symmetric matrix) on stream.
    bool apply_k_tilde(
        const double *d_x,
        double *d_y,
        cudaStream_t stream,
        std::string &error) const;

    /// Apply GPU M-orthogonal RBM projection: x <- x - R * (M_R^T * x).
    bool project_out_rbms(
        double *d_x,
        cudaStream_t stream,
        std::string &error) const;

    void release() noexcept;

    bool is_initialized() const noexcept { return initialized_; }
    bool graph_captured() const noexcept { return device_graph_.ready(); }
    int n_dofs() const noexcept { return lower_.n_dofs; }
    double dt_ref() const noexcept { return dt_ref_; }
    uint32_t max_pcg_iters_observed() const noexcept { return max_pcg_iters_observed_; }
    uint32_t dt_refactor_count() const noexcept { return dt_refactor_count_; }
    double max_rel_residual_observed() const noexcept { return max_rel_residual_observed_; }
    uint64_t estimated_peak_bytes() const noexcept { return estimated_peak_bytes_; }
    uint64_t vram_budget_bytes() const noexcept { return vram_budget_bytes_; }

    /// Set cuDSS workspace allocation phase (used by static mem handler callbacks).
    void *allocate_workspace_bytes(size_t bytes, cudaStream_t stream);
    void free_workspace_bytes(void *ptr, size_t bytes, cudaStream_t stream);

private:
    bool apply_preconditioner_on_stream(
        const double *d_in,
        double *d_out,
        cudaStream_t stream,
        std::string &error);

    bool run_frozen_pcg_device(
        const double *d_b,
        double *d_x,
        bool has_initial_guess,
        uint32_t max_iters,
        bool record_history,
        cudaStream_t stream,
        TransferAudit *transfer_audit,
        GpuElasticCudssSolveResult &out_result,
        std::string &error);

    bool run_direct_solve_device(
        const double *d_b,
        double *d_x,
        cudaStream_t stream,
        std::string &error);

    bool initialized_ = false;
    GpuElasticCudssConfig config_{};
    UnionLowerCsrDevice lower_{};
    UnionFullCsrDevice full_{};

    // Essential + 3-2-1 pinned DOF mask on device (1 = pinned/essential, 0 = free)
    uint8_t *d_pinned_mask_ = nullptr;
    int num_rbm_ = 0;
    uint8_t *d_essential_mask_ = nullptr;
    RigidBodyProjector rigid_bodies_;
    bool certify_solution(const double *b, const double *x, double cM, double cD, double cK,
                          bool use_krot, cudaStream_t stream, TransferAudit *audit,
                          GpuElasticCudssSolveResult &result, std::string &error);

    // Reference factorization parameters
    double dt_ref_ = 0.0;
    bool reference_has_krot_ = false;
    bool krot_dirty_ = false;
    bool k_dirty_ = false;
    double cM_ref_ = 0.0;
    double cD_ref_ = 0.0;
    double cK_ref_ = 0.0;
    uint64_t estimated_peak_bytes_ = 0ull;
    uint64_t vram_budget_bytes_ = 0ull;

    // Telemetry
    uint32_t max_pcg_iters_observed_ = 0u;
    uint32_t dt_refactor_count_ = 0u;
    double max_rel_residual_observed_ = 0.0;

    // cuDSS handles
    cudssHandle_t cudss_handle_ = nullptr;
    cudssConfig_t cudss_config_ = nullptr;
    cudssData_t cudss_data_ = nullptr;
    cudssMatrix_t cudss_A_ = nullptr;
    cudssMatrix_t cudss_x_ = nullptr;
    cudssMatrix_t cudss_b_ = nullptr;
    CudssElasticDeviceGraph device_graph_{};

    // Custom cuDSS workspace pool (pre-allocated during Factorization/WarmSolve, reused zero-alloc in ReusedSolve)
    struct PoolBlock {
        void *ptr = nullptr;
        size_t bytes = 0;
        bool in_use = false;
    };
    WorkspacePhase workspace_phase_ = WorkspacePhase::Factorization;
    std::vector<PoolBlock> workspace_pool_;
    cudssDeviceMemHandler_t mem_handler_{};

    // cuBLAS (device pointer mode!) + cuSPARSE SpMV handles
    cublasHandle_t cublas_handle_ = nullptr;
    cusparseHandle_t cusparse_handle_ = nullptr;
    cusparseSpMatDescr_t cusparse_A_ = nullptr;
    cusparseDnVecDescr_t cusparse_vec_x_ = nullptr;
    cusparseDnVecDescr_t cusparse_vec_y_ = nullptr;
    void *d_cusparse_buf_ = nullptr;
    size_t cusparse_buf_bytes_ = 0;

    // Pre-allocated PCG work vectors (ALL allocated ONCE at initialize(), ZERO hot-loop malloc!)
    double *d_graph_b_ = nullptr; // fixed address for CudssElasticDeviceGraph input
    double *d_graph_x_ = nullptr; // fixed address for CudssElasticDeviceGraph output
    double *d_b_masked_ = nullptr;
    double *d_r_rec_ = nullptr;
    double *d_r_true_ = nullptr;
    double *d_z_ = nullptr;
    double *d_p_ = nullptr;
    double *d_q_ = nullptr;
    double *d_Ax_ = nullptr;

    // Pre-allocated device scalar control block (for sync-free CUBLAS_POINTER_MODE_DEVICE PCG)
    // Layout of d_scalars_ (8 doubles):
    //   [0] bnorm2, [1] tol2, [2] rz, [3] rz_new, [4] pAp, [5] true_rnorm2, [6] final_rnorm2, [7] alpha_or_beta
    double *d_scalars_ = nullptr;
    double *d_one_ = nullptr;
    double *d_zero_ = nullptr;
    double *d_neg_one_ = nullptr;
    int *d_pcg_status_ = nullptr; // [0] = converged (0/1), [1] = iters_converged
    double *d_res_history_ = nullptr; // up to kMaxHistoryIters+1 doubles
    static constexpr uint32_t kMaxHistoryIters = 128u;
    // Pinned host control readback buffer (32 bytes)
    struct HostPcgControlReadback {
        int converged = 0;
        int iters = 0;
        double final_rnorm2 = 0.0;
        double bnorm2 = 0.0;
    };
    HostPcgControlReadback *h_pcg_control_pinned_ = nullptr;
};

// CUDA kernel launch helpers implemented in mechanics_kernels.cu (shared with mechanical_state & cudss_elastic_solver)
void launch_assemble_effective_csr_kernel(
    int nnz,
    const double *d_M,
    const double *d_D,
    const double *d_K,
    const double *d_Krot,
    double cM,
    double cD,
    double cK,
    bool use_krot,
    double *d_Ktilde,
    cudaStream_t stream);

void launch_physical_residual(const UnionFullCsrDevice &matrix, const uint8_t *essential,
    const double *b, const double *x, double cM, double cD, double cK, bool use_krot,
    double *rhs_free, double *residual, cudaStream_t stream);

void launch_apply_pinned_dirichlet_csr_kernel(
    int n_dofs,
    const int *d_offsets,
    const int *d_columns,
    const uint8_t *d_pinned_mask,
    double *d_val,
    cudaStream_t stream,
    double diag_val = 1.0);

void launch_mask_pinned_rhs_kernel(
    int n_dofs,
    const uint8_t *d_pinned_mask,
    const double *d_b_in,
    double *d_b_out,
    cudaStream_t stream);

void launch_pcg_init_check_kernel(
    const double *d_bnorm2,
    const double *d_rnorm2,
    double rel_tol,
    double abs_tol,
    double *d_tol2,
    double *d_final_rnorm2,
    int *d_pcg_status,
    double *d_res_history,
    cudaStream_t stream);

void launch_pcg_alpha_update_kernel(
    int n_dofs,
    const int *d_pcg_status,
    const double *d_rz,
    const double *d_pAp,
    const double *d_p,
    const double *d_q,
    double *d_x,
    double *d_r_rec,
    cudaStream_t stream);

void launch_pcg_subtract_residual_kernel(
    int n_dofs,
    const double *d_b,
    const double *d_Ax,
    double *d_r_true,
    cudaStream_t stream);

void launch_pcg_check_convergence_kernel(
    int iter,
    int max_hist,
    const double *d_true_rnorm2,
    const double *d_bnorm2,
    const double *d_tol2,
    double *d_final_rnorm2,
    int *d_pcg_status,
    double *d_res_history,
    cudaStream_t stream);

void launch_pcg_beta_update_kernel(
    int n_dofs,
    const int *d_pcg_status,
    const double *d_rz_new,
    double *d_rz,
    const double *d_z,
    double *d_p,
    cudaStream_t stream);

void launch_rbm_project_kernel(
    int n_dofs,
    int num_rbm,
    const double *d_rbm_basis,
    const double *d_coeffs,
    double *d_x,
    cudaStream_t stream);

#endif // FULLMAG_HAS_CUDA_RUNTIME

} // namespace fullmag::fem
