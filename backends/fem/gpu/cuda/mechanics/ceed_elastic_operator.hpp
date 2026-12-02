#pragma once

/*
 * FEM GPU libCEED Partial Assembly (PA) elastic operator + LOR (Hex27 only)
 * and 2-level p-MG (P2 -> P1 for Tet10/Prism15) coarse-hierarchy builder.
 *
 * Implements 04-implementacja-numeryczna-fem-cudss-mkl-mpi.md §4.1:
 *   - Real libCEED (/gpu/cuda/gen -> /gpu/cuda/shared -> /gpu/cuda/ref) matrix-free
 *     anisotropic 3D elasticity + mass + Kelvin-Voigt/Rayleigh PA operator on GPU
 *   - mfem::LORDiscretization strictly for tensor-product Hex27 (never Tet10/Prism15!)
 *   - 2-level p-MG (P2 -> P1 prolongation P & restriction P^T on GPU + P2 diagonal
 *     smoother + P1 coarse sparse matrix) for Tet10 and Prism15
 *   - Zero hot-loop H2D/D2H/host sync during apply(d_x, d_y, stream)
 */

#include "core/fem_elastic_material_bond.hpp"

#include <cstdint>
#include <memory>
#include <string>
#include <unordered_map>
#include <vector>

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

#if FULLMAG_HAS_CUDA_RUNTIME
#include <cuda_runtime.h>
#include <cusparse.h>
#endif

#if FULLMAG_HAS_LIBCEED
#include <ceed.h>
#endif

namespace fullmag::fem {

enum class CeedPreconditionerHierarchyKind : uint32_t {
    DirectP1 = 0u,   // p_u = 1 (direct coarse matrix for BoomerAMG)
    LorHex27 = 1u,   // p_u >= 2 Hex only (mfem::LORDiscretization)
    PMgP2ToP1 = 2u,  // p_u >= 2 Tet10 / Prism15 (2-level p-MG P2 -> P1)
};

class CeedElasticOperator {
public:
    CeedElasticOperator() = default;
    ~CeedElasticOperator() { release(); }
    CeedElasticOperator(const CeedElasticOperator &) = delete;
    CeedElasticOperator &operator=(const CeedElasticOperator &) = delete;

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_HAS_CUDA_RUNTIME
    /// Initialize libCEED PA operator from MFEM mechanical mesh/space, per-marker materials,
    /// and essential DOF mask. Builds LOR (strictly for Hex27) or 2-level p-MG P2->P1
    /// (for Tet10/Prism15) coarse hierarchy when p_u >= 2.
    bool initialize(
        mfem::Mesh &mech_mesh,
        mfem::FiniteElementSpace &u_fespace,
        const std::unordered_map<uint32_t, ElasticRegionMaterial> &materials_by_marker,
        const std::vector<uint8_t> &essential_mask,
        double cM,
        double cD,
        double cK,
        cudaStream_t stream,
        std::string &error);

    /// Update (cM, cD, cK) directly on GPU qdata buffers (zero H2D!).
    bool update_coefficients(
        double cM,
        double cD,
        double cK,
        cudaStream_t stream,
        std::string &error, bool assembled_damping = false);

    /// Apply matrix-free PA operator on GPU: d_y = K_tilde_ess * d_x (zero H2D/D2H/sync!).
    bool apply(
        const double *d_x,
        double *d_y,
        cudaStream_t stream,
        std::string &error) const;

    /// Restrict fine P2 residual to coarse P1 vector on GPU: d_r_c = P^T * d_r_f.
    bool restrict_p2_to_p1(
        const double *d_fine,
        double *d_coarse,
        cudaStream_t stream,
        std::string &error) const;

    /// Prolongate coarse P1 correction to fine P2 vector on GPU: d_x_f += P * d_x_c.
    bool prolongate_p1_to_p2_add(
        const double *d_coarse,
        double *d_fine,
        cudaStream_t stream,
        std::string &error) const;

    /// Apply 1 step of weighted Jacobi / l1-diagonal smoother on P2 GPU vector:
    ///   d_x <- d_x + omega * D^{-1} * (d_b - A * d_x)
    bool apply_p2_smoother(
        const double *d_b,
        double *d_x,
        double omega,
        cudaStream_t stream,
        std::string &error) const;

    /// Build coarse sparse matrix for HypreElasticDeviceSolver:
    ///   - LorHex27: LOR Q1 matrix (same DOF count as Hex27, spectrally equivalent!)
    ///   - PMgP2ToP1: P1 coarse matrix (n_coarse_dofs = 3 * n_vertices)
    ///   - DirectP1: standard assembled matrix on u_fespace
    bool build_coarse_sparse_matrix(
        mfem::Mesh &mech_mesh,
        mfem::FiniteElementSpace &u_fespace,
        const std::unordered_map<uint32_t, ElasticRegionMaterial> &materials_by_marker,
        const std::vector<uint8_t> &essential_mask,
        double cM,
        double cD,
        double cK,
        std::unique_ptr<mfem::SparseMatrix> &out_coarse_mat,
        std::vector<uint8_t> &out_coarse_ess_mask,
        std::string &error) const;
#endif

    void release() noexcept;

    bool is_initialized() const noexcept { return initialized_; }
    bool uses_libceed_backend() const noexcept { return uses_libceed_; }
    const std::string &ceed_resource() const noexcept { return ceed_resource_; }
    CeedPreconditionerHierarchyKind hierarchy_kind() const noexcept { return hierarchy_kind_; }
    int n_dofs() const noexcept { return n_dofs_; }
    int n_coarse_dofs() const noexcept { return n_coarse_dofs_; }

private:
    bool initialized_ = false;
    bool uses_libceed_ = false;
    std::string ceed_resource_;
    std::string qf_temp_path_;
    CeedPreconditionerHierarchyKind hierarchy_kind_ = CeedPreconditionerHierarchyKind::DirectP1;
    int n_dofs_ = 0;
    int n_coarse_dofs_ = 0;

#if FULLMAG_HAS_CUDA_RUNTIME
    uint8_t *d_ess_mask_ = nullptr;
    double *d_work_in_ = nullptr;
    double *d_work_out_ = nullptr;
    double *d_diag_M_ = nullptr;
    double *d_diag_D_ = nullptr;
    double *d_diag_K_ = nullptr;
    double *d_inv_diag_ = nullptr;
    double *d_smooth_tmp_ = nullptr;

    // 2-level p-MG prolongation P (n_dofs x n_coarse_dofs) & restriction P^T (n_coarse_dofs x n_dofs)
    cusparseHandle_t cusparse_handle_ = nullptr;
    int *d_P_offsets_ = nullptr;
    int *d_P_columns_ = nullptr;
    double *d_P_values_ = nullptr;
    int *d_PT_offsets_ = nullptr;
    int *d_PT_columns_ = nullptr;
    double *d_PT_values_ = nullptr;
    cusparseSpMatDescr_t cusparse_P_ = nullptr;
    cusparseSpMatDescr_t cusparse_PT_ = nullptr;
    cusparseDnVecDescr_t cusparse_fine_vec_ = nullptr;
    cusparseDnVecDescr_t cusparse_coarse_vec_ = nullptr;
    void *d_pmg_buf_ = nullptr;
    size_t pmg_buf_bytes_ = 0;
    double *d_one_ = nullptr;
    double *d_zero_ = nullptr;
    // Pre-allocated GPU events to order non-blocking caller stream <-> libCEED default stream (zero host sync!)
    cudaEvent_t ev_in_ = nullptr;
    cudaEvent_t ev_out_ = nullptr;

    struct GeomGroupCeed {
        int num_elem = 0;
        int nqpts = 0;
        // Static base geometric + material qdata on GPU (for fast GPU update_coefficients):
        //   d_base_geom: [num_elem * nqpts * 10] (9 Jinv + 1 w_detJ)
        //   d_base_C21:  [num_elem * 21] (symmetric upper-triangle lab stiffness C_lab)
        //   d_base_E21:  [num_elem * 21] (symmetric upper-triangle lab Kelvin-Voigt eta_lab + beta_R * C_lab)
        //   d_base_rho:  [num_elem]      (density rho)
        //   d_base_etam: [num_elem]      (mass damping eta_m)
        double *d_base_geom = nullptr;
        double *d_base_C21 = nullptr;
        double *d_base_E21 = nullptr;
        double *d_base_rho = nullptr;
        double *d_base_etam = nullptr;
        double *d_qdata = nullptr; // [num_elem * 32 * nqpts] layout: [e][comp][q]
#if FULLMAG_HAS_LIBCEED
        CeedElemRestriction u_rstr = nullptr;
        CeedElemRestriction qdata_rstr = nullptr;
        CeedBasis u_basis = nullptr;
        CeedVector qdata_vec = nullptr;
        CeedOperator sub_op = nullptr;
#endif
    };
    std::vector<GeomGroupCeed> groups_;

#if FULLMAG_HAS_LIBCEED
    Ceed ceed_ = nullptr;
    CeedQFunction qf_apply_ = nullptr;
    CeedOperator comp_op_ = nullptr;
    mutable CeedVector x_vec_ = nullptr;
    mutable CeedVector y_vec_ = nullptr;
#endif
#endif // FULLMAG_HAS_CUDA_RUNTIME
};

} // namespace fullmag::fem
