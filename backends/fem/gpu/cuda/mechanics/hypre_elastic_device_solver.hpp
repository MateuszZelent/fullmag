#pragma once

/*
 * FEM GPU Dual-Path Hypre 3.1.0 BoomerAMG elastic solver.
 *
 * Implements 04-implementacja-numeryczna-fem-cudss-mkl-mpi.md §4.2:
 *   - Path I (Elastodynamics): 100% GPU-native HYPRE_MEMORY_DEVICE setup + solve
 *     with NumFunctions=3, PMIS (coarsen=8), Extended+i (interp=6), PMaxElmts=4
 *   - Path II (Large-scale Quasistatics GM-2): SetNodal(1) + SetInterpVecVariant(2) +
 *     SetInterpVectors for up to six component-packed coarse columns under
 *     std::scoped_lock + RAII HYPRE_SetMemoryLocation guard, followed by full
 *     hypre_ParAMGData migration to HYPRE_MEMORY_DEVICE before hot loop!
 *   - MANDATORY on BOTH paths:
 *       HYPRE_BoomerAMGSetMaxCoarseSize(amg, 96)
 *       HYPRE_BoomerAMGSetCycleNumSweeps(amg, 4, 3)
 *       HYPRE_BoomerAMGSetCycleRelaxType(amg, 18, 3)  (verified via GetCycleRelaxType == 18!)
 *   - Outer GPU Projected PCG on CUBLAS_POINTER_MODE_DEVICE supporting:
 *       (a) Assembled UnionFullCsrDevice operator, OR
 *       (b) Matrix-free CeedElasticOperator PA operator (including Hex27 LOR & Tet10/Prism15 p-MG!)
 *     with M-orthogonal RBM projection and ZERO hot-loop compute H2D/D2H/host sync!
 */

#include "gpu/cuda/mechanics/ceed_elastic_operator.hpp"
#include "gpu/cuda/mechanics/cudss_elastic_solver.hpp"

#include <cstdint>
#include <string>
#include <vector>

#if FULLMAG_HAS_CUDA_RUNTIME
#include "gpu/cuda/demag_poisson/hypre_stream_interop.hpp"
#include <cublas_v2.h>
#include <cuda_runtime.h>
#include <cusparse.h>
#endif

#if FULLMAG_HAS_MFEM_STACK && defined(MFEM_USE_MPI)
#include <HYPRE.h>
#include <HYPRE_IJ_mv.h>
#include <HYPRE_parcsr_ls.h>
#include <HYPRE_parcsr_mv.h>
#endif

namespace fullmag::fem {

struct TransferAudit;

enum class HypreElasticPathKind : uint32_t {
    Path1ElastodynamicsGpuNative = 1u,
    Path2QuasistaticsGm2Migrated = 2u,
};

struct HypreElasticConfig {
    HypreElasticPathKind path = HypreElasticPathKind::Path1ElastodynamicsGpuNative;
    double rel_tol = 1.0e-11;
    double abs_tol = 1.0e-18;
    uint32_t max_pcg_iters = 300u;
    int max_coarse_size = 96;
    int coarse_sweeps = 4;
    int coarse_relax_type = 18; // MANDATORY l1-Jacobi (never GE 9!)
};

struct HypreElasticSolveResult {
    bool converged = false;
    uint32_t pcg_iters = 0u;
    double true_rel_residual = 0.0;
    double true_abs_residual = 0.0;
    int observed_coarse_relax_type = 0;
};

class HypreElasticDeviceSolver {
public:
    HypreElasticDeviceSolver() = default;
    ~HypreElasticDeviceSolver() { release(); }
    HypreElasticDeviceSolver(const HypreElasticDeviceSolver &) = delete;
    HypreElasticDeviceSolver &operator=(const HypreElasticDeviceSolver &) = delete;

#if FULLMAG_HAS_MFEM_STACK && defined(MFEM_USE_MPI) && FULLMAG_HAS_CUDA_RUNTIME
    /// Initialize HypreElasticDeviceSolver on GPU.
    /// - fine_csr: full symmetric CSR for the fine operator (used for SpMV when ceed_op == nullptr).
    /// - coarse_csr: CSR matrix passed to BoomerAMG (same as fine_csr for DirectP1/LorHex27, or P1 coarse for PMgP2ToP1).
    /// - rbm_basis_col_major & m_rbm_basis_col_major: fine-space M-orthonormal RBM basis [n_fine * num_rbm].
    /// - coarse_rbm_basis_col_major: coarse-space RBM vectors [n_coarse * num_rbm] for GM-2 SetInterpVectors (Path II).
    /// - optional_ceed_op: non-owning pointer to initialized CeedElasticOperator (if non-null, outer PCG uses matrix-free PA!).
    bool initialize(
        const HostUnionCsrData &fine_csr,
        const mfem::SparseMatrix &coarse_amg_matrix,
        const std::vector<uint8_t> &fine_essential_mask,
        const std::vector<double> &rbm_basis_col_major,
        const std::vector<double> &m_rbm_basis_col_major,
        const std::vector<double> &coarse_rbm_basis_col_major,
        int num_rbm,
        const HypreElasticConfig &config,
        double cM_ref,
        double cD_ref,
        double cK_ref,
        CeedElasticOperator *optional_ceed_op,
        cudaStream_t stream,
        std::string &error);
    bool initialize(
        const HostUnionCsrData &fine_csr,
        const mfem::SparseMatrix &coarse_amg_matrix,
        const std::vector<uint8_t> &fine_essential_mask,
        const HostRigidBodyBasis &basis,
        const std::vector<double> &packed_coarse_basis,
        const HypreElasticConfig &config,
        double cM_ref,
        double cD_ref,
        double cK_ref,
        CeedElasticOperator *optional_ceed_op,
        cudaStream_t stream,
        std::string &error);

    /// Update fine GPU CSR (and optional CeedElasticOperator) coefficients in-place on GPU (zero H2D!).
    bool update_fine_coefficients(
        double cM,
        double cD,
        double cK,
        bool use_krot,
        cudaStream_t stream,
        std::string &error, TransferAudit *audit = nullptr);

    /// Rebuild BoomerAMG hierarchy if matrix coefficients drifted significantly (called outside hot loop or on refactor).
    bool rebuild_amg_hierarchy(
        const mfem::SparseMatrix &coarse_amg_matrix,
        const std::vector<double> &coarse_rbm_basis_col_major,
        int num_rbm,
        cudaStream_t stream,
        std::string &error);

    /// Solve K_tilde * d_x = d_b on GPU via Projected PCG + GPU BoomerAMG (zero hot-loop compute H2D/D2H/sync!).
    bool solve(
        const double *d_b,
        double *d_x,
        bool has_initial_guess,
        cudaStream_t stream,
        TransferAudit *transfer_audit,
        HypreElasticSolveResult &out_result,
        std::string &error);

    /// Apply GPU M-orthogonal RBM projection: d_x <- d_x - R * (M_R^T * d_x).
    bool project_out_rbms(
        double *d_x,
        cudaStream_t stream,
        std::string &error) const;

    /// Apply transpose RBM projection P_M^T: d_out = d_in - (M * R) * (R^T * d_in)
    /// so the preconditioner P_M * B_AMG * P_M^T is strictly symmetric in PCG!
    bool project_out_rbms_transpose(
        const double *d_in,
        double *d_out,
        cudaStream_t stream,
        std::string &error) const;

    double *fine_krot_values() noexcept { return fine_.d_Krot_val; }
    double *fine_k_values() noexcept { return fine_.d_K_val; }
    int fine_nnz() const noexcept { return fine_.nnz; }
#endif

    void release() noexcept;

    bool is_initialized() const noexcept { return initialized_; }
    HypreElasticPathKind path_kind() const noexcept { return config_.path; }
    int coarse_relax_type() const noexcept { return observed_coarse_relax_type_; }
    int num_rbm() const noexcept { return num_rbm_; }
    uint32_t max_pcg_iters_observed() const noexcept { return max_pcg_iters_observed_; }
    double max_rel_residual_observed() const noexcept { return max_rel_residual_observed_; }

private:
#if FULLMAG_HAS_MFEM_STACK && defined(MFEM_USE_MPI) && FULLMAG_HAS_CUDA_RUNTIME
    bool setup_amg_path1_gpu_native(
        const mfem::SparseMatrix &coarse_mat,
        cudaStream_t stream,
        std::string &error);

    bool setup_amg_path2_host_gm2_and_migrate(
        const mfem::SparseMatrix &coarse_mat,
        const std::vector<double> &packed_coarse_basis,
        int num_amg_interp_vecs,
        cudaStream_t stream,
        std::string &error);

    bool apply_fine_operator(
        const double *d_in,
        double *d_out,
        cudaStream_t stream,
        std::string &error) const;

    bool apply_amg_preconditioner_coarse(
        const double *d_r_coarse,
        double *d_z_coarse,
        cudaStream_t stream,
        std::string &error);

    bool apply_preconditioner(
        const double *d_r_fine,
        double *d_z_fine,
        cudaStream_t stream,
        std::string &error);

    void destroy_hypre_objects() noexcept;
#endif

    bool initialized_ = false;
    HypreElasticConfig config_{};
    int n_fine_ = 0;
    int n_coarse_ = 0;
    int num_rbm_ = 0;
    int observed_coarse_relax_type_ = 0;
    uint32_t max_pcg_iters_observed_ = 0u;
    double max_rel_residual_observed_ = 0.0;

#if FULLMAG_HAS_MFEM_STACK && defined(MFEM_USE_MPI) && FULLMAG_HAS_CUDA_RUNTIME
    bool has_assembled_damping_ = false;
    double fine_damping_factor_ = 0.0;
    double fine_rotation_factor_ = 0.0;
    CeedElasticOperator *ceed_op_ = nullptr;
    UnionFullCsrDevice fine_{};
    uint8_t *d_ess_mask_ = nullptr;
    RigidBodyProjector rigid_bodies_;

    // HYPRE 3.1.0 objects (100% HYPRE_MEMORY_DEVICE after initialize())
    HYPRE_IJMatrix ij_A_ = nullptr;
    HYPRE_ParCSRMatrix par_A_ = nullptr;
    HYPRE_IJVector ij_b_ = nullptr;
    HYPRE_ParVector par_b_ = nullptr;
    HYPRE_IJVector ij_x_ = nullptr;
    HYPRE_ParVector par_x_ = nullptr;
    HYPRE_Solver amg_ = nullptr;
    std::vector<HYPRE_IJVector> rbm_ij_vecs_;
    std::vector<HYPRE_ParVector> rbm_par_vecs_;
    HypreStreamInterop stream_interop_{};

    // cuBLAS (device pointer mode!) + cuSPARSE SpMV handles
    cublasHandle_t cublas_handle_ = nullptr;
    cusparseHandle_t cusparse_handle_ = nullptr;
    cusparseSpMatDescr_t cusparse_A_ = nullptr;
    cusparseDnVecDescr_t cusparse_vec_x_ = nullptr;
    cusparseDnVecDescr_t cusparse_vec_y_ = nullptr;
    void *d_cusparse_buf_ = nullptr;
    size_t cusparse_buf_bytes_ = 0;

    // Pre-allocated GPU PCG & p-MG scratch buffers (ZERO hot-loop malloc!)
    double *d_b_masked_ = nullptr;
    double *d_r_ = nullptr;
    double *d_r_proj_ = nullptr;
    double *d_r_true_ = nullptr;
    double *d_z_ = nullptr;
    double *d_p_ = nullptr;
    double *d_q_ = nullptr;
    double *d_Ax_ = nullptr;
    double *d_pmg_r_c_ = nullptr;
    double *d_pmg_z_c_ = nullptr;
    double *d_pmg_res_f_ = nullptr;
    double *d_scalars_ = nullptr;
    double *d_one_ = nullptr;
    double *d_zero_ = nullptr;
    int *d_pcg_status_ = nullptr;
    double *d_res_history_ = nullptr;
    struct HostPcgControlReadback {
        int status[2]{0, 0};
        double norms[2]{0.0, 0.0};
    };
    HostPcgControlReadback *h_pcg_control_pinned_ = nullptr;
#endif
};

#if FULLMAG_HAS_CUDA_RUNTIME
void launch_add_constrained_damping_and_rotation(int n, const int *offsets, const int *columns,
    const double *damping, const double *rotation, double damping_factor, double rotation_factor,
    const uint8_t *essential, const double *input, double *output, cudaStream_t stream);
#endif

} // namespace fullmag::fem
