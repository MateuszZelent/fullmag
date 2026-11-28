/*
 * FEM GPU Dual-Path Hypre 3.1.0 BoomerAMG elastic solver implementation.
 *
 * Implements 04-implementacja-numeryczna-fem-cudss-mkl-mpi.md §4.2:
 *   - Path I (Elastodynamics): 100% GPU-native HYPRE_MEMORY_DEVICE setup + solve
 *     with NumFunctions=3, PMIS (coarsen=8), Extended+i (interp=6), PMaxElmts=4
 *   - Path II (Large-scale Quasistatics GM-2): SetNodal(1) + SetInterpVecVariant(2)
 *     + SetInterpVectors for 6*N_free_comp (or d_null) RBM vectors under
 *     std::scoped_lock + RAII HYPRE_SetMemoryLocation guard, followed by complete
 *     hypre_ParAMGData migration to HYPRE_MEMORY_DEVICE before hot loop!
 *   - Mandatory on BOTH paths:
 *       HYPRE_BoomerAMGSetMaxCoarseSize(amg, 96)
 *       HYPRE_BoomerAMGSetCycleNumSweeps(amg, 4, 3)
 *       HYPRE_BoomerAMGSetCycleRelaxType(amg, 18, 3) (verified via GetCycleRelaxType == 18)
 *   - Zero hot-loop compute H2D / D2H / host sync!
 */

#include "gpu/cuda/mechanics/hypre_elastic_device_solver.hpp"

#include "cpu/mfem/runtime/mpi_init.hpp"
#include "gpu/cuda/runtime/hypre_device_policy.hpp"
#include "gpu/cuda/transfer/transfer_audit.hpp"

#if FULLMAG_HAS_MFEM_STACK && defined(MFEM_USE_MPI) && FULLMAG_HAS_CUDA_RUNTIME
#include <HYPRE_config.h>
#include <HYPRE_utilities.h>
#include <_hypre_IJ_mv.h>
#include <_hypre_parcsr_ls.h>
#include <_hypre_parcsr_mv.h>
#include <_hypre_seq_mv.h>
#include <_hypre_utilities.h>

static_assert(HYPRE_RELEASE_NUMBER == 30100,
              "HypreElasticDeviceSolver requires HYPRE 3.1.0 (HYPRE_RELEASE_NUMBER == 30100) "
              "for version-pinned hypre_ParAMGData migration and CUDA stream interop.");
#endif

#include <algorithm>
#include <cmath>
#include <cstring>
#include <mutex>
#include <sstream>
#include <string>
#include <vector>

namespace fullmag::fem {

#if FULLMAG_HAS_MFEM_STACK && defined(MFEM_USE_MPI) && FULLMAG_HAS_CUDA_RUNTIME

namespace {

bool check_cuda(cudaError_t rc, const char *what, std::string &error)
{
    if (rc == cudaSuccess) {
        return true;
    }
    error = std::string("HypreElasticDeviceSolver ") + what + " failed: " + cudaGetErrorString(rc);
    return false;
}

bool check_cublas(cublasStatus_t rc, const char *what, std::string &error)
{
    if (rc == CUBLAS_STATUS_SUCCESS) {
        return true;
    }
    error = std::string("HypreElasticDeviceSolver cuBLAS ") + what +
            " failed with status " + std::to_string(static_cast<int>(rc));
    return false;
}

bool check_cusparse(cusparseStatus_t rc, const char *what, std::string &error)
{
    if (rc == CUSPARSE_STATUS_SUCCESS) {
        return true;
    }
    error = std::string("HypreElasticDeviceSolver cuSPARSE ") + what +
            " failed with status " + std::to_string(static_cast<int>(rc));
    return false;
}

bool check_hypre(HYPRE_Int rc, const char *what, std::string &error)
{
    const HYPRE_Int err = rc | HYPRE_GetError();
    if ((err & ~HYPRE_ERROR_CONV) == 0) {
        HYPRE_ClearAllErrors();
        return true;
    }
    error = std::string("HypreElasticDeviceSolver HYPRE ") + what +
            " failed with error code " + std::to_string(static_cast<int>(err));
    HYPRE_ClearAllErrors();
    return false;
}

std::mutex &hypre_host_setup_mutex()
{
    static std::mutex s_mutex;
    return s_mutex;
}

/// RAII guard isolating process-global HYPRE_MEMORY_HOST / HYPRE_EXEC_HOST during Path II setup,
/// unconditionally restoring HYPRE_MEMORY_DEVICE / HYPRE_EXEC_DEVICE on scope exit!
class ScopedHypreHostMemoryGuard {
public:
    ScopedHypreHostMemoryGuard()
    {
        HYPRE_SetMemoryLocation(HYPRE_MEMORY_HOST);
        HYPRE_SetExecutionPolicy(HYPRE_EXEC_HOST);
    }

    ~ScopedHypreHostMemoryGuard()
    {
        HYPRE_SetMemoryLocation(HYPRE_MEMORY_DEVICE);
        HYPRE_SetExecutionPolicy(HYPRE_EXEC_DEVICE);
    }

    ScopedHypreHostMemoryGuard(const ScopedHypreHostMemoryGuard &) = delete;
    ScopedHypreHostMemoryGuard &operator=(const ScopedHypreHostMemoryGuard &) = delete;
};

bool ensure_hypre_initialized_for_device(std::string &error)
{
    ensure_mpi_initialized();
    if (!HYPRE_Initialized()) {
        if (HYPRE_Initialize() != 0) {
            error = "HypreElasticDeviceSolver failed to initialize HYPRE";
            return false;
        }
    }
    HYPRE_ClearAllErrors();
    HYPRE_SetMemoryLocation(HYPRE_MEMORY_DEVICE);
    HYPRE_SetExecutionPolicy(HYPRE_EXEC_DEVICE);
    return true;
}

/// Extract row-by-row CSR arrays from an mfem::SparseMatrix, optionally adding a tiny diagonal
/// stabilization sigma (ONLY to the AMG preconditioner matrix when num_rbm > 0 so coarse sweeps
/// stay strictly non-singular while outer PCG applies the EXACT unshifted operator!).
void extract_hypre_ij_csr(
    const mfem::SparseMatrix &mat,
    double diag_shift_rel,
    std::vector<HYPRE_Int> &ncols,
    std::vector<HYPRE_BigInt> &rows,
    std::vector<HYPRE_BigInt> &cols,
    std::vector<HYPRE_Real> &vals)
{
    const int n = mat.Height();
    const int *I = mat.HostReadI();
    const int *J = mat.HostReadJ();
    const double *A = mat.HostReadData();

    double diag_sum = 0.0;
    int diag_cnt = 0;
    if (diag_shift_rel > 0.0) {
        for (int i = 0; i < n; ++i) {
            for (int p = I[i]; p < I[i + 1]; ++p) {
                if (J[p] == i) {
                    diag_sum += std::abs(A[p]);
                    diag_cnt += 1;
                }
            }
        }
    }
    const double sigma = (diag_shift_rel > 0.0 && diag_cnt > 0)
                             ? (diag_shift_rel * (diag_sum / static_cast<double>(diag_cnt)))
                             : 0.0;

    ncols.resize(static_cast<size_t>(n));
    rows.resize(static_cast<size_t>(n));
    cols.clear();
    vals.clear();
    cols.reserve(static_cast<size_t>(I[n]) + static_cast<size_t>(n));
    vals.reserve(static_cast<size_t>(I[n]) + static_cast<size_t>(n));

    for (int i = 0; i < n; ++i) {
        rows[static_cast<size_t>(i)] = static_cast<HYPRE_BigInt>(i);
        int cnt = 0;
        bool saw_diag = false;
        for (int p = I[i]; p < I[i + 1]; ++p) {
            const int j = J[p];
            double v = A[p];
            if (j == i) {
                v += sigma;
                saw_diag = true;
            }
            cols.push_back(static_cast<HYPRE_BigInt>(j));
            vals.push_back(static_cast<HYPRE_Real>(v));
            cnt += 1;
        }
        if (!saw_diag && sigma > 0.0) {
            cols.push_back(static_cast<HYPRE_BigInt>(i));
            vals.push_back(static_cast<HYPRE_Real>(sigma));
            cnt += 1;
        }
        ncols[static_cast<size_t>(i)] = static_cast<HYPRE_Int>(cnt);
    }
}

bool verify_amg_coarse_relax_type_18(
    HYPRE_Solver amg,
    int &out_observed,
    std::string &error)
{
    out_observed = -1;
    HYPRE_Int observed = -1;
    const HYPRE_Int rc = HYPRE_BoomerAMGGetCycleRelaxType(amg, &observed, 3);
    if (!check_hypre(rc, "HYPRE_BoomerAMGGetCycleRelaxType(..., 3)", error)) {
        return false;
    }
    out_observed = static_cast<int>(observed);
    if (out_observed != 18) {
        error = "HypreElasticDeviceSolver coarse cycle relax type must be 18 (l1-Jacobi); HYPRE reported " +
                std::to_string(out_observed);
        return false;
    }
    return true;
}

/// Variant IIb complete migration of hypre_ParAMGData hierarchy from HYPRE_MEMORY_HOST to HYPRE_MEMORY_DEVICE
/// (04-implementacja-numeryczna-fem-cudss-mkl-mpi.md §4.2.3).
bool migrate_par_amg_hierarchy_to_device(
    HYPRE_Solver amg,
    HYPRE_IJMatrix ij_A,
    HYPRE_ParCSRMatrix par_A,
    HYPRE_IJVector ij_b,
    HYPRE_ParVector par_b,
    HYPRE_IJVector ij_x,
    HYPRE_ParVector par_x,
    std::string &error)
{
    auto *amg_data = reinterpret_cast<hypre_ParAMGData *>(amg);
    if (amg_data == nullptr) {
        error = "migrate_par_amg_hierarchy_to_device: null hypre_ParAMGData";
        return false;
    }
    const HYPRE_Int num_levels = hypre_ParAMGDataNumLevels(amg_data);
    if (num_levels <= 0) {
        error = "migrate_par_amg_hierarchy_to_device: invalid num_levels=" + std::to_string(num_levels);
        return false;
    }

    auto **A_array = hypre_ParAMGDataAArray(amg_data);
    auto **P_array = hypre_ParAMGDataPArray(amg_data);
    auto **R_array = hypre_ParAMGDataRArray(amg_data);
    auto **F_array = hypre_ParAMGDataFArray(amg_data);
    auto **U_array = hypre_ParAMGDataUArray(amg_data);
    auto **CF_array = hypre_ParAMGDataCFMarkerArray(amg_data);
    auto **dof_func_array = hypre_ParAMGDataDofFuncArray(amg_data);
    auto **l1_norms = hypre_ParAMGDataL1Norms(amg_data);

    for (HYPRE_Int lvl = 0; lvl < num_levels; ++lvl) {
        if (A_array != nullptr && A_array[lvl] != nullptr) {
            if (!check_hypre(hypre_ParCSRMatrixMigrate(A_array[lvl], HYPRE_MEMORY_DEVICE),
                             "migrate A_array", error)) {
                return false;
            }
        }
        if (F_array != nullptr && F_array[lvl] != nullptr) {
            if (!check_hypre(hypre_ParVectorMigrate(F_array[lvl], HYPRE_MEMORY_DEVICE),
                             "migrate F_array", error)) {
                return false;
            }
        }
        if (U_array != nullptr && U_array[lvl] != nullptr) {
            if (!check_hypre(hypre_ParVectorMigrate(U_array[lvl], HYPRE_MEMORY_DEVICE),
                             "migrate U_array", error)) {
                return false;
            }
        }
        if (lvl < num_levels - 1) {
            if (P_array != nullptr && P_array[lvl] != nullptr) {
                if (!check_hypre(hypre_ParCSRMatrixMigrate(P_array[lvl], HYPRE_MEMORY_DEVICE),
                                 "migrate P_array", error)) {
                    return false;
                }
            }
            if (R_array != nullptr && R_array[lvl] != nullptr &&
                (P_array == nullptr || R_array[lvl] != P_array[lvl])) {
                if (!check_hypre(hypre_ParCSRMatrixMigrate(R_array[lvl], HYPRE_MEMORY_DEVICE),
                                 "migrate R_array", error)) {
                    return false;
                }
            }
        }
        if (CF_array != nullptr && CF_array[lvl] != nullptr) {
            if (!check_hypre(hypre_IntArrayMigrate(CF_array[lvl], HYPRE_MEMORY_DEVICE),
                             "migrate CF_marker_array", error)) {
                return false;
            }
        }
        if (dof_func_array != nullptr && dof_func_array[lvl] != nullptr) {
            if (!check_hypre(hypre_IntArrayMigrate(dof_func_array[lvl], HYPRE_MEMORY_DEVICE),
                             "migrate dof_func_array", error)) {
                return false;
            }
        }
        if (l1_norms != nullptr && l1_norms[lvl] != nullptr) {
            if (!check_hypre(hypre_SeqVectorMigrate(l1_norms[lvl], HYPRE_MEMORY_DEVICE),
                             "migrate l1_norms", error)) {
                return false;
            }
        }
    }

    auto migrate_opt_pvec = [&](hypre_ParVector *v, const char *lbl) -> bool {
        if (v == nullptr) {
            return true;
        }
        return check_hypre(hypre_ParVectorMigrate(v, HYPRE_MEMORY_DEVICE), lbl, error);
    };
    if (!migrate_opt_pvec(hypre_ParAMGDataVtemp(amg_data), "migrate Vtemp") ||
        !migrate_opt_pvec(hypre_ParAMGDataRtemp(amg_data), "migrate Rtemp") ||
        !migrate_opt_pvec(hypre_ParAMGDataPtemp(amg_data), "migrate Ptemp") ||
        !migrate_opt_pvec(hypre_ParAMGDataZtemp(amg_data), "migrate Ztemp") ||
        !migrate_opt_pvec(hypre_ParAMGDataResidual(amg_data), "migrate residual")) {
        return false;
    }
    if (hypre_ParAMGDataVtempLocal(amg_data) != nullptr) {
        if (!check_hypre(hypre_SeqVectorMigrate(hypre_ParAMGDataVtempLocal(amg_data), HYPRE_MEMORY_DEVICE),
                         "migrate Vtemp_local", error)) {
            return false;
        }
        hypre_ParAMGDataVtemplocalData(amg_data) =
            hypre_VectorData(hypre_ParAMGDataVtempLocal(amg_data));
    }

    // Ensure top-level IJMatrix / IJVectors (and their underlying ParCSR/ParVector objects)
    // are cleanly migrated to HYPRE_MEMORY_DEVICE!
    if (ij_A != nullptr) {
        if (!check_hypre(HYPRE_IJMatrixMigrate(ij_A, HYPRE_MEMORY_DEVICE), "migrate ij_A", error)) {
            return false;
        }
    } else if (par_A != nullptr &&
               !check_hypre(hypre_ParCSRMatrixMigrate(reinterpret_cast<hypre_ParCSRMatrix *>(par_A), HYPRE_MEMORY_DEVICE),
                            "migrate par_A", error)) {
        return false;
    }
    if (ij_b != nullptr) {
        if (!check_hypre(HYPRE_IJVectorMigrate(ij_b, HYPRE_MEMORY_DEVICE), "migrate ij_b", error)) {
            return false;
        }
    } else if (par_b != nullptr &&
               !check_hypre(hypre_ParVectorMigrate(reinterpret_cast<hypre_ParVector *>(par_b), HYPRE_MEMORY_DEVICE),
                            "migrate par_b", error)) {
        return false;
    }
    if (ij_x != nullptr) {
        if (!check_hypre(HYPRE_IJVectorMigrate(ij_x, HYPRE_MEMORY_DEVICE), "migrate ij_x", error)) {
            return false;
        }
    } else if (par_x != nullptr &&
               !check_hypre(hypre_ParVectorMigrate(reinterpret_cast<hypre_ParVector *>(par_x), HYPRE_MEMORY_DEVICE),
                            "migrate par_x", error)) {
        return false;
    }
    return true;
}

} // namespace

void HypreElasticDeviceSolver::destroy_hypre_objects() noexcept
{
    if (amg_ != nullptr) {
        HYPRE_BoomerAMGDestroy(amg_);
        amg_ = nullptr;
    }
    for (auto &v : rbm_ij_vecs_) {
        if (v != nullptr) {
            HYPRE_IJVectorDestroy(v);
            v = nullptr;
        }
    }
    rbm_ij_vecs_.clear();
    rbm_par_vecs_.clear();
    if (ij_x_ != nullptr) { HYPRE_IJVectorDestroy(ij_x_); ij_x_ = nullptr; par_x_ = nullptr; }
    if (ij_b_ != nullptr) { HYPRE_IJVectorDestroy(ij_b_); ij_b_ = nullptr; par_b_ = nullptr; }
    if (ij_A_ != nullptr) { HYPRE_IJMatrixDestroy(ij_A_); ij_A_ = nullptr; par_A_ = nullptr; }
    HYPRE_ClearAllErrors();
}

void HypreElasticDeviceSolver::release() noexcept
{
    destroy_hypre_objects();
    if (stream_interop_.fullmag_ready != nullptr) {
        cudaEventDestroy(stream_interop_.fullmag_ready);
        stream_interop_.fullmag_ready = nullptr;
    }
    if (stream_interop_.hypre_done != nullptr) {
        cudaEventDestroy(stream_interop_.hypre_done);
        stream_interop_.hypre_done = nullptr;
    }
    if (stream_interop_.hypre_validation_done != nullptr) {
        cudaEventDestroy(stream_interop_.hypre_validation_done);
        stream_interop_.hypre_validation_done = nullptr;
    }
    stream_interop_.ready = false;

    if (cusparse_vec_x_ != nullptr) { cusparseDestroyDnVec(cusparse_vec_x_); cusparse_vec_x_ = nullptr; }
    if (cusparse_vec_y_ != nullptr) { cusparseDestroyDnVec(cusparse_vec_y_); cusparse_vec_y_ = nullptr; }
    if (cusparse_A_ != nullptr) { cusparseDestroySpMat(cusparse_A_); cusparse_A_ = nullptr; }
    if (d_cusparse_buf_ != nullptr) { cudaFree(d_cusparse_buf_); d_cusparse_buf_ = nullptr; }
    cusparse_buf_bytes_ = 0;
    if (cusparse_handle_ != nullptr) { cusparseDestroy(cusparse_handle_); cusparse_handle_ = nullptr; }
    if (cublas_handle_ != nullptr) { cublasDestroy(cublas_handle_); cublas_handle_ = nullptr; }

    auto free_ptr = [](auto *&p) {
        if (p != nullptr) {
            cudaFree(p);
            p = nullptr;
        }
    };
    free_ptr(d_ess_mask_);
    free_ptr(d_rbm_basis_);
    free_ptr(d_m_rbm_basis_);
    free_ptr(d_rbm_coeffs_);
    free_ptr(d_b_masked_);
    free_ptr(d_r_);
    free_ptr(d_r_proj_);
    free_ptr(d_r_true_);
    free_ptr(d_z_);
    free_ptr(d_p_);
    free_ptr(d_q_);
    free_ptr(d_Ax_);
    free_ptr(d_pmg_r_c_);
    free_ptr(d_pmg_z_c_);
    free_ptr(d_pmg_res_f_);
    free_ptr(d_scalars_);
    free_ptr(d_one_);
    free_ptr(d_zero_);
    free_ptr(d_pcg_status_);
    free_ptr(d_res_history_);
    if (h_pcg_control_pinned_ != nullptr) {
        cudaFreeHost(h_pcg_control_pinned_);
        h_pcg_control_pinned_ = nullptr;
    }

    fine_.release();
    ceed_op_ = nullptr;
    n_fine_ = 0;
    n_coarse_ = 0;
    num_rbm_ = 0;
    observed_coarse_relax_type_ = 0;
    initialized_ = false;
}

bool HypreElasticDeviceSolver::setup_amg_path1_gpu_native(
    const mfem::SparseMatrix &coarse_mat,
    cudaStream_t stream,
    std::string &error)
{
    destroy_hypre_objects();
    if (!ensure_hypre_initialized_for_device(error)) {
        return false;
    }

    const int nc = coarse_mat.Height();
    n_coarse_ = nc;

    std::vector<HYPRE_Int> h_ncols;
    std::vector<HYPRE_BigInt> h_rows;
    std::vector<HYPRE_BigInt> h_cols;
    std::vector<HYPRE_Real> h_vals;
    extract_hypre_ij_csr(coarse_mat, 0.0, h_ncols, h_rows, h_cols, h_vals);

    // Upload CSR arrays to GPU so HYPRE_IJMatrixSetValues executes 100% in HYPRE_MEMORY_DEVICE!
    HYPRE_Int *d_ncols = nullptr;
    HYPRE_BigInt *d_rows = nullptr;
    HYPRE_BigInt *d_cols = nullptr;
    HYPRE_Real *d_vals = nullptr;
    auto free_tmp = [&]() {
        if (d_ncols) cudaFree(d_ncols);
        if (d_rows) cudaFree(d_rows);
        if (d_cols) cudaFree(d_cols);
        if (d_vals) cudaFree(d_vals);
    };
    if (!check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_ncols), h_ncols.size() * sizeof(HYPRE_Int)), "d_ncols", error) ||
        !check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_rows), h_rows.size() * sizeof(HYPRE_BigInt)), "d_rows", error) ||
        !check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_cols), h_cols.size() * sizeof(HYPRE_BigInt)), "d_cols", error) ||
        !check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_vals), h_vals.size() * sizeof(HYPRE_Real)), "d_vals", error) ||
        !check_cuda(cudaMemcpy(d_ncols, h_ncols.data(), h_ncols.size() * sizeof(HYPRE_Int), cudaMemcpyHostToDevice), "up ncols", error) ||
        !check_cuda(cudaMemcpy(d_rows, h_rows.data(), h_rows.size() * sizeof(HYPRE_BigInt), cudaMemcpyHostToDevice), "up rows", error) ||
        !check_cuda(cudaMemcpy(d_cols, h_cols.data(), h_cols.size() * sizeof(HYPRE_BigInt), cudaMemcpyHostToDevice), "up cols", error) ||
        !check_cuda(cudaMemcpy(d_vals, h_vals.data(), h_vals.size() * sizeof(HYPRE_Real), cudaMemcpyHostToDevice), "up vals", error)) {
        free_tmp();
        return false;
    }

    MPI_Comm comm = fullmag_serial_comm();
    const HYPRE_BigInt ilower = 0;
    const HYPRE_BigInt iupper = static_cast<HYPRE_BigInt>(nc - 1);

    bool ok =
        check_hypre(HYPRE_IJMatrixCreate(comm, ilower, iupper, ilower, iupper, &ij_A_), "IJMatrixCreate", error) &&
        check_hypre(HYPRE_IJMatrixSetObjectType(ij_A_, HYPRE_PARCSR), "IJMatrixSetObjectType", error) &&
        check_hypre(HYPRE_IJMatrixInitialize_v2(ij_A_, HYPRE_MEMORY_DEVICE), "IJMatrixInitialize_v2(DEVICE)", error) &&
        check_hypre(HYPRE_IJMatrixSetValues(ij_A_, nc, d_ncols, d_rows, d_cols, d_vals), "IJMatrixSetValues(DEVICE)", error) &&
        check_hypre(HYPRE_IJMatrixAssemble(ij_A_), "IJMatrixAssemble(DEVICE)", error) &&
        check_hypre(HYPRE_IJMatrixGetObject(ij_A_, reinterpret_cast<void **>(&par_A_)), "IJMatrixGetObject", error);
    free_tmp();
    if (!ok) {
        destroy_hypre_objects();
        return false;
    }

    if (!check_hypre(HYPRE_IJVectorCreate(comm, ilower, iupper, &ij_b_), "IJVectorCreate b", error) ||
        !check_hypre(HYPRE_IJVectorSetObjectType(ij_b_, HYPRE_PARCSR), "IJVectorSetObjectType b", error) ||
        !check_hypre(HYPRE_IJVectorInitialize_v2(ij_b_, HYPRE_MEMORY_DEVICE), "IJVectorInit b(DEVICE)", error) ||
        !check_hypre(HYPRE_IJVectorAssemble(ij_b_), "IJVectorAssemble b", error) ||
        !check_hypre(HYPRE_IJVectorGetObject(ij_b_, reinterpret_cast<void **>(&par_b_)), "IJVectorGetObject b", error) ||
        !check_hypre(HYPRE_IJVectorCreate(comm, ilower, iupper, &ij_x_), "IJVectorCreate x", error) ||
        !check_hypre(HYPRE_IJVectorSetObjectType(ij_x_, HYPRE_PARCSR), "IJVectorSetObjectType x", error) ||
        !check_hypre(HYPRE_IJVectorInitialize_v2(ij_x_, HYPRE_MEMORY_DEVICE), "IJVectorInit x(DEVICE)", error) ||
        !check_hypre(HYPRE_IJVectorAssemble(ij_x_), "IJVectorAssemble x", error) ||
        !check_hypre(HYPRE_IJVectorGetObject(ij_x_, reinterpret_cast<void **>(&par_x_)), "IJVectorGetObject x", error)) {
        destroy_hypre_objects();
        return false;
    }

    // Configure Path I GPU-native BoomerAMG (04 §4.2.1): PMIS + Extended+i + NumFunctions=3 + coarse relax 18!
    if (!check_hypre(HYPRE_BoomerAMGCreate(&amg_), "BoomerAMGCreate", error) ||
        !check_hypre(HYPRE_BoomerAMGSetPrintLevel(amg_, 0), "SetPrintLevel", error) ||
        !check_hypre(HYPRE_BoomerAMGSetNumFunctions(amg_, 3), "SetNumFunctions(3)", error) ||
        !check_hypre(HYPRE_BoomerAMGSetCoarsenType(amg_, 8), "SetCoarsenType(PMIS=8)", error) ||
        !check_hypre(HYPRE_BoomerAMGSetInterpType(amg_, 6), "SetInterpType(Ext+i=6)", error) ||
        !check_hypre(HYPRE_BoomerAMGSetPMaxElmts(amg_, 4), "SetPMaxElmts(4)", error) ||
        !check_hypre(HYPRE_BoomerAMGSetStrongThreshold(amg_, 0.25), "SetStrongThreshold", error) ||
        !check_hypre(HYPRE_BoomerAMGSetRelaxType(amg_, 18), "SetRelaxType(18)", error) ||
        !check_hypre(HYPRE_BoomerAMGSetCycleRelaxType(amg_, 18, 3), "SetCycleRelaxType(18, 3)", error) ||
        !check_hypre(HYPRE_BoomerAMGSetCycleNumSweeps(amg_, config_.coarse_sweeps, 3), "SetCycleNumSweeps(4, 3)", error) ||
        !check_hypre(HYPRE_BoomerAMGSetMaxCoarseSize(amg_, config_.max_coarse_size), "SetMaxCoarseSize(96)", error) ||
        !check_hypre(HYPRE_BoomerAMGSetMaxIter(amg_, 1), "SetMaxIter(1)", error) ||
        !check_hypre(HYPRE_BoomerAMGSetTol(amg_, 0.0), "SetTol(0.0)", error) ||
        !check_hypre(HYPRE_BoomerAMGSetup(amg_, par_A_, par_b_, par_x_), "Path I GPU BoomerAMGSetup", error)) {
        destroy_hypre_objects();
        return false;
    }

    if (!verify_amg_coarse_relax_type_18(amg_, observed_coarse_relax_type_, error)) {
        destroy_hypre_objects();
        return false;
    }

    if (stream != nullptr) {
        cudaStreamSynchronize(stream);
    }
    cudaDeviceSynchronize();
    return true;
}

bool HypreElasticDeviceSolver::setup_amg_path2_host_gm2_and_migrate(
    const mfem::SparseMatrix &coarse_mat,
    const std::vector<double> &coarse_rbm_basis_col_major,
    int num_rbm,
    cudaStream_t stream,
    std::string &error)
{
    destroy_hypre_objects();
    if (!ensure_hypre_initialized_for_device(error)) {
        return false;
    }
    if (stream != nullptr) {
        cudaStreamSynchronize(stream);
    }

    const int nc = coarse_mat.Height();
    n_coarse_ = nc;

    // Tiny diagonal stabilization ONLY on the AMG preconditioner matrix when num_rbm > 0
    // so coarse l1-Jacobi sweeps never encounter zero pivots while outer PCG applies the exact unshifted K!
    const double shift_rel = (num_rbm > 0) ? 1.0e-7 : 0.0;
    std::vector<HYPRE_Int> h_ncols;
    std::vector<HYPRE_BigInt> h_rows;
    std::vector<HYPRE_BigInt> h_cols;
    std::vector<HYPRE_Real> h_vals;
    extract_hypre_ij_csr(coarse_mat, shift_rel, h_ncols, h_rows, h_cols, h_vals);

    {
        // Strictly serialized host-memory setup under std::scoped_lock + RAII guard (04 §4.2.3)!
        std::scoped_lock<std::mutex> lock(hypre_host_setup_mutex());
        ScopedHypreHostMemoryGuard host_guard;

        MPI_Comm comm = fullmag_serial_comm();
        const HYPRE_BigInt ilower = 0;
        const HYPRE_BigInt iupper = static_cast<HYPRE_BigInt>(nc - 1);

        if (!check_hypre(HYPRE_IJMatrixCreate(comm, ilower, iupper, ilower, iupper, &ij_A_), "Path2 IJMatrixCreate", error) ||
            !check_hypre(HYPRE_IJMatrixSetObjectType(ij_A_, HYPRE_PARCSR), "Path2 IJMatrixSetObjectType", error) ||
            !check_hypre(HYPRE_IJMatrixInitialize_v2(ij_A_, HYPRE_MEMORY_HOST), "Path2 IJMatrixInit(HOST)", error) ||
            !check_hypre(HYPRE_IJMatrixSetValues(ij_A_, nc, h_ncols.data(), h_rows.data(), h_cols.data(), h_vals.data()),
                         "Path2 IJMatrixSetValues(HOST)", error) ||
            !check_hypre(HYPRE_IJMatrixAssemble(ij_A_), "Path2 IJMatrixAssemble", error) ||
            !check_hypre(HYPRE_IJMatrixGetObject(ij_A_, reinterpret_cast<void **>(&par_A_)), "Path2 IJMatrixGetObject", error) ||
            !check_hypre(HYPRE_IJVectorCreate(comm, ilower, iupper, &ij_b_), "Path2 IJVectorCreate b", error) ||
            !check_hypre(HYPRE_IJVectorSetObjectType(ij_b_, HYPRE_PARCSR), "Path2 IJVectorSetType b", error) ||
            !check_hypre(HYPRE_IJVectorInitialize_v2(ij_b_, HYPRE_MEMORY_HOST), "Path2 IJVectorInit b(HOST)", error) ||
            !check_hypre(HYPRE_IJVectorAssemble(ij_b_), "Path2 IJVectorAssemble b", error) ||
            !check_hypre(HYPRE_IJVectorGetObject(ij_b_, reinterpret_cast<void **>(&par_b_)), "Path2 IJVectorGetObj b", error) ||
            !check_hypre(HYPRE_IJVectorCreate(comm, ilower, iupper, &ij_x_), "Path2 IJVectorCreate x", error) ||
            !check_hypre(HYPRE_IJVectorSetObjectType(ij_x_, HYPRE_PARCSR), "Path2 IJVectorSetType x", error) ||
            !check_hypre(HYPRE_IJVectorInitialize_v2(ij_x_, HYPRE_MEMORY_HOST), "Path2 IJVectorInit x(HOST)", error) ||
            !check_hypre(HYPRE_IJVectorAssemble(ij_x_), "Path2 IJVectorAssemble x", error) ||
            !check_hypre(HYPRE_IJVectorGetObject(ij_x_, reinterpret_cast<void **>(&par_x_)), "Path2 IJVectorGetObj x", error)) {
            destroy_hypre_objects();
            return false;
        }

        // Build GM-2 near-nullspace interpolation vectors on HOST.
        // Note: on multi-component meshes (e.g. 2 disconnected free bodies -> 12 RBMs),
        // component-localized RBM vectors are identically zero on other components, which makes
        // HYPRE GM-2's local C-point Gram system singular! Because disconnected components have
        // zero off-block coupling in A and P, packing each component's up-to-6 RBMs into d_amg <= 6
        // globally-supported columns gives full-rank local Gram matrices everywhere while P still
        // preserves ALL 6*N_free_comp component RBMs independently! (Outer GPU PCG keeps all num_rbm
        // component-localized M_s-orthonormal RBMs for exact Fredholm & M-orthogonal projection.)
        rbm_ij_vecs_.clear();
        rbm_par_vecs_.clear();
        int num_amg_interp_vecs = 0;
        if (num_rbm > 0) {
            if (static_cast<int>(coarse_rbm_basis_col_major.size()) != nc * num_rbm) {
                error = "HypreElasticDeviceSolver Path II coarse RBM basis size mismatch";
                destroy_hypre_objects();
                return false;
            }
            // Detect connected components of coarse_mat via BFS over CSR graph
            const int *cI = coarse_mat.HostReadI();
            const int *cJ = coarse_mat.HostReadJ();
            std::vector<int> dof_comp(static_cast<size_t>(nc), -1);
            int n_comps = 0;
            std::vector<int> bfs_q;
            bfs_q.reserve(static_cast<size_t>(nc));
            for (int r = 0; r < nc; ++r) {
                if (dof_comp[static_cast<size_t>(r)] >= 0) continue;
                dof_comp[static_cast<size_t>(r)] = n_comps;
                bfs_q.clear();
                bfs_q.push_back(r);
                for (size_t qi = 0; qi < bfs_q.size(); ++qi) {
                    const int u = bfs_q[qi];
                    for (int p = cI[u]; p < cI[u + 1]; ++p) {
                        const int v = cJ[p];
                        if (v >= 0 && v < nc && dof_comp[static_cast<size_t>(v)] < 0) {
                            dof_comp[static_cast<size_t>(v)] = n_comps;
                            bfs_q.push_back(v);
                        }
                    }
                }
                ++n_comps;
            }

            // Assign each input RBM column to its dominant connected component & per-component slot
            std::vector<std::vector<int>> comp_rbm_cols(static_cast<size_t>(n_comps));
            int max_comp_rbms = 0;
            for (int k = 0; k < num_rbm; ++k) {
                const double *col_ptr =
                    coarse_rbm_basis_col_major.data() + static_cast<size_t>(k) * static_cast<size_t>(nc);
                std::vector<double> comp_nrm2(static_cast<size_t>(n_comps), 0.0);
                for (int i = 0; i < nc; ++i) {
                    comp_nrm2[static_cast<size_t>(dof_comp[static_cast<size_t>(i)])] += col_ptr[i] * col_ptr[i];
                }
                int best_c = 0;
                for (int c = 1; c < n_comps; ++c) {
                    if (comp_nrm2[static_cast<size_t>(c)] > comp_nrm2[static_cast<size_t>(best_c)]) {
                        best_c = c;
                    }
                }
                if (comp_nrm2[static_cast<size_t>(best_c)] > 0.0) {
                    comp_rbm_cols[static_cast<size_t>(best_c)].push_back(k);
                    max_comp_rbms = std::max(max_comp_rbms,
                                             static_cast<int>(comp_rbm_cols[static_cast<size_t>(best_c)].size()));
                }
            }
            num_amg_interp_vecs = std::min(max_comp_rbms, 6);
            if (num_amg_interp_vecs > 0) {
                std::vector<std::vector<double>> packed(
                    static_cast<size_t>(num_amg_interp_vecs), std::vector<double>(static_cast<size_t>(nc), 0.0));
                for (int c = 0; c < n_comps; ++c) {
                    const auto &cols_c = comp_rbm_cols[static_cast<size_t>(c)];
                    for (int slot = 0; slot < num_amg_interp_vecs; ++slot) {
                        if (slot < static_cast<int>(cols_c.size())) {
                            const int k = cols_c[static_cast<size_t>(slot)];
                            const double *src = coarse_rbm_basis_col_major.data() +
                                                static_cast<size_t>(k) * static_cast<size_t>(nc);
                            double max_abs = 0.0;
                            for (int i = 0; i < nc; ++i) {
                                if (dof_comp[static_cast<size_t>(i)] == c) {
                                    max_abs = std::max(max_abs, std::abs(src[i]));
                                }
                            }
                            const double inv_s = (max_abs > 1.0e-30) ? (1.0 / max_abs) : 1.0;
                            for (int i = 0; i < nc; ++i) {
                                if (dof_comp[static_cast<size_t>(i)] == c) {
                                    packed[static_cast<size_t>(slot)][static_cast<size_t>(i)] = src[i] * inv_s;
                                }
                            }
                        } else {
                            // Ensure non-zero linearly independent vector on clamped/lower-nullity components
                            for (int i = 0; i < nc; ++i) {
                                if (dof_comp[static_cast<size_t>(i)] == c) {
                                    const int comp_dir = i % 3;
                                    const double node_f = static_cast<double>((i / 3) + 1) / static_cast<double>(nc / 3 + 1);
                                    packed[static_cast<size_t>(slot)][static_cast<size_t>(i)] =
                                        (comp_dir == (slot % 3)) ? (slot < 3 ? 1.0 : node_f) : 0.0;
                                }
                            }
                        }
                    }
                }

                std::vector<HYPRE_BigInt> idx(static_cast<size_t>(nc));
                for (int i = 0; i < nc; ++i) {
                    idx[static_cast<size_t>(i)] = static_cast<HYPRE_BigInt>(i);
                }
                rbm_ij_vecs_.resize(static_cast<size_t>(num_amg_interp_vecs), nullptr);
                rbm_par_vecs_.resize(static_cast<size_t>(num_amg_interp_vecs), nullptr);
                for (int k = 0; k < num_amg_interp_vecs; ++k) {
                    if (!check_hypre(HYPRE_IJVectorCreate(comm, ilower, iupper, &rbm_ij_vecs_[static_cast<size_t>(k)]),
                                     "Path2 RBM create", error) ||
                        !check_hypre(HYPRE_IJVectorSetObjectType(rbm_ij_vecs_[static_cast<size_t>(k)], HYPRE_PARCSR),
                                     "Path2 RBM type", error) ||
                        !check_hypre(HYPRE_IJVectorInitialize_v2(rbm_ij_vecs_[static_cast<size_t>(k)], HYPRE_MEMORY_HOST),
                                     "Path2 RBM init", error) ||
                        !check_hypre(HYPRE_IJVectorSetValues(rbm_ij_vecs_[static_cast<size_t>(k)], nc, idx.data(),
                                                             packed[static_cast<size_t>(k)].data()),
                                     "Path2 RBM setValues", error) ||
                        !check_hypre(HYPRE_IJVectorAssemble(rbm_ij_vecs_[static_cast<size_t>(k)]),
                                     "Path2 RBM assemble", error) ||
                        !check_hypre(HYPRE_IJVectorGetObject(rbm_ij_vecs_[static_cast<size_t>(k)],
                                                             reinterpret_cast<void **>(&rbm_par_vecs_[static_cast<size_t>(k)])),
                                     "Path2 RBM getObj", error)) {
                        destroy_hypre_objects();
                        return false;
                    }
                }
            }
        }

        // Configure Path II GM-2 BoomerAMG (04 §4.2.2–4.2.3): SetNodal(1) + GM-2 RBM vectors + coarse relax 18!
        if (!check_hypre(HYPRE_BoomerAMGCreate(&amg_), "Path2 BoomerAMGCreate", error) ||
            !check_hypre(HYPRE_BoomerAMGSetPrintLevel(amg_, 0), "Path2 PrintLevel", error) ||
            !check_hypre(HYPRE_BoomerAMGSetNumFunctions(amg_, 3), "Path2 NumFunctions(3)", error) ||
            !check_hypre(HYPRE_BoomerAMGSetNodal(amg_, 1), "Path2 SetNodal(1)", error) ||
            !check_hypre(HYPRE_BoomerAMGSetCoarsenType(amg_, 8), "Path2 CoarsenType(8)", error) ||
            !check_hypre(HYPRE_BoomerAMGSetInterpType(amg_, 6), "Path2 InterpType(6)", error) ||
            !check_hypre(HYPRE_BoomerAMGSetPMaxElmts(amg_, 4), "Path2 PMaxElmts(4)", error) ||
            !check_hypre(HYPRE_BoomerAMGSetStrongThreshold(amg_, 0.25), "Path2 StrongThreshold", error) ||
            !check_hypre(HYPRE_BoomerAMGSetRelaxType(amg_, 18), "Path2 RelaxType(18)", error) ||
            !check_hypre(HYPRE_BoomerAMGSetCycleRelaxType(amg_, 18, 3), "Path2 CycleRelaxType(18, 3)", error) ||
            !check_hypre(HYPRE_BoomerAMGSetCycleNumSweeps(amg_, config_.coarse_sweeps, 3), "Path2 CycleNumSweeps(4, 3)", error) ||
            !check_hypre(HYPRE_BoomerAMGSetMaxCoarseSize(amg_, config_.max_coarse_size), "Path2 MaxCoarseSize(96)", error) ||
            !check_hypre(HYPRE_BoomerAMGSetMaxIter(amg_, 1), "Path2 MaxIter(1)", error) ||
            !check_hypre(HYPRE_BoomerAMGSetTol(amg_, 0.0), "Path2 Tol(0.0)", error)) {
            destroy_hypre_objects();
            return false;
        }
        if (num_amg_interp_vecs > 0) {
            if (!check_hypre(HYPRE_BoomerAMGSetInterpVecVariant(amg_, 2), "Path2 SetInterpVecVariant(GM-2=2)", error) ||
                !check_hypre(HYPRE_BoomerAMGSetInterpVectors(amg_, num_amg_interp_vecs, rbm_par_vecs_.data()),
                             "Path2 SetInterpVectors(RBMs)", error)) {
                destroy_hypre_objects();
                return false;
            }
        }

        // Run Host Setup (safe with GM-2 InterpVectors!)
        if (!check_hypre(HYPRE_BoomerAMGSetup(amg_, par_A_, par_b_, par_x_), "Path2 Host BoomerAMGSetup", error)) {
            destroy_hypre_objects();
            return false;
        }
        if (!verify_amg_coarse_relax_type_18(amg_, observed_coarse_relax_type_, error)) {
            destroy_hypre_objects();
            return false;
        }

        // Migrate COMPLETE hypre_ParAMGData hierarchy + A/b/x to HYPRE_MEMORY_DEVICE before hot loop!
        if (!migrate_par_amg_hierarchy_to_device(amg_, ij_A_, par_A_, ij_b_, par_b_, ij_x_, par_x_, error)) {
            destroy_hypre_objects();
            return false;
        }
    } // RAII ScopedHypreHostMemoryGuard restores HYPRE_MEMORY_DEVICE + HYPRE_EXEC_DEVICE here!

    cudaDeviceSynchronize();
    return true;
}

bool HypreElasticDeviceSolver::initialize(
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
    const CeedElasticOperator *optional_ceed_op,
    cudaStream_t stream,
    std::string &error)
{
    release();
    config_ = config;
    ceed_op_ = optional_ceed_op;
    n_fine_ = fine_csr.n_dofs;
    n_coarse_ = coarse_amg_matrix.Height();
    if (n_fine_ <= 0 || n_coarse_ <= 0) {
        error = "HypreElasticDeviceSolver::initialize invalid DOF dimensions";
        return false;
    }

    // 1. Upload fine GPU CSR (for exact SpMV when ceed_op == nullptr, and Krot updates)
    const int fine_nnz = static_cast<int>(fine_csr.columns.size());
    fine_.n_dofs = n_fine_;
    fine_.nnz = fine_nnz;
    auto upload_vec = [&](const auto &vec, auto **d_ptr, const char *label) -> bool {
        const size_t bytes = vec.size() * sizeof(vec[0]);
        if (bytes == 0) {
            *d_ptr = nullptr;
            return true;
        }
        return check_cuda(cudaMalloc(reinterpret_cast<void **>(d_ptr), bytes), label, error) &&
               check_cuda(cudaMemcpy(*d_ptr, vec.data(), bytes, cudaMemcpyHostToDevice), label, error);
    };
    const bool has_krot = fine_csr.Krot_val.size() == static_cast<size_t>(fine_nnz);
    if (!upload_vec(fine_csr.offsets, &fine_.d_offsets, "fine offsets") ||
        !upload_vec(fine_csr.columns, &fine_.d_columns, "fine columns") ||
        !upload_vec(fine_csr.M_val, &fine_.d_M_val, "fine M") ||
        !upload_vec(fine_csr.D_val, &fine_.d_D_val, "fine D") ||
        !upload_vec(fine_csr.K_val, &fine_.d_K_val, "fine K") ||
        !check_cuda(cudaMalloc(reinterpret_cast<void **>(&fine_.d_Ktilde_val),
                               static_cast<size_t>(fine_nnz) * sizeof(double)), "fine Ktilde", error)) {
        release();
        return false;
    }
    if (has_krot && !upload_vec(fine_csr.Krot_val, &fine_.d_Krot_val, "fine Krot")) {
        release();
        return false;
    }

    // 2. Upload fine essential mask & RBM basis
    std::vector<uint8_t> ess(static_cast<size_t>(n_fine_), 0u);
    if (fine_essential_mask.size() == static_cast<size_t>(n_fine_)) {
        ess = fine_essential_mask;
    }
    if (!upload_vec(ess, &d_ess_mask_, "fine ess mask")) {
        release();
        return false;
    }
    // RBM projection applies strictly in quasistatics (cM == 0); in elastodynamics (cM > 0),
    // K_tilde = cM*M + cD*D + cK*K is already strictly SPD and dynamic rigid-body motion must be preserved!
    num_rbm_ = (cM_ref > 0.0) ? 0 : num_rbm;
    if (num_rbm_ > 0) {
        const size_t expected = static_cast<size_t>(n_fine_) * static_cast<size_t>(num_rbm_);
        if (rbm_basis_col_major.size() != expected || m_rbm_basis_col_major.size() != expected) {
            error = "HypreElasticDeviceSolver::initialize fine RBM basis size mismatch";
            release();
            return false;
        }
        if (!upload_vec(rbm_basis_col_major, &d_rbm_basis_, "fine RBM basis") ||
            !upload_vec(m_rbm_basis_col_major, &d_m_rbm_basis_, "fine M*RBM basis") ||
            !check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_rbm_coeffs_),
                                   static_cast<size_t>(num_rbm_) * sizeof(double)), "RBM coeffs", error)) {
            release();
            return false;
        }
    }

    // 3. Pre-allocate ALL PCG & p-MG work buffers BEFORE hot loop!
    const size_t fine_bytes = static_cast<size_t>(n_fine_) * sizeof(double);
    const size_t coarse_bytes = static_cast<size_t>(n_coarse_) * sizeof(double);
    auto alloc_z = [&](double *&p, size_t bytes, const char *lbl) -> bool {
        return check_cuda(cudaMalloc(reinterpret_cast<void **>(&p), bytes), lbl, error) &&
               check_cuda(cudaMemset(p, 0, bytes), lbl, error);
    };
    if (!alloc_z(d_b_masked_, fine_bytes, "d_b_masked") ||
        !alloc_z(d_r_, fine_bytes, "d_r") ||
        !alloc_z(d_r_proj_, fine_bytes, "d_r_proj") ||
        !alloc_z(d_r_true_, fine_bytes, "d_r_true") ||
        !alloc_z(d_z_, fine_bytes, "d_z") ||
        !alloc_z(d_p_, fine_bytes, "d_p") ||
        !alloc_z(d_q_, fine_bytes, "d_q") ||
        !alloc_z(d_Ax_, fine_bytes, "d_Ax") ||
        !alloc_z(d_pmg_r_c_, coarse_bytes, "d_pmg_r_c") ||
        !alloc_z(d_pmg_z_c_, coarse_bytes, "d_pmg_z_c") ||
        !alloc_z(d_pmg_res_f_, fine_bytes, "d_pmg_res_f") ||
        !check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_scalars_), 8 * sizeof(double)), "d_scalars", error) ||
        !check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_one_), sizeof(double)), "d_one", error) ||
        !check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_zero_), sizeof(double)), "d_zero", error) ||
        !check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_pcg_status_), 2 * sizeof(int)), "d_pcg_status", error) ||
        !check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_res_history_), 512 * sizeof(double)), "d_res_hist", error) ||
        !check_cuda(cudaMallocHost(reinterpret_cast<void **>(&h_pcg_control_pinned_),
                                   sizeof(HostPcgControlReadback)), "h_pcg_control_pinned", error)) {
        release();
        return false;
    }
    const double h_one = 1.0;
    const double h_zero = 0.0;
    if (!check_cuda(cudaMemcpy(d_one_, &h_one, sizeof(double), cudaMemcpyHostToDevice), "up 1", error) ||
        !check_cuda(cudaMemcpy(d_zero_, &h_zero, sizeof(double), cudaMemcpyHostToDevice), "up 0", error)) {
        release();
        return false;
    }

    // 4. Create cuBLAS (device pointer mode!) + cuSPARSE SpMV handles
    if (!check_cublas(cublasCreate(&cublas_handle_), "create", error) ||
        !check_cublas(cublasSetPointerMode(cublas_handle_, CUBLAS_POINTER_MODE_DEVICE), "device ptr mode", error) ||
        !check_cusparse(cusparseCreate(&cusparse_handle_), "create", error) ||
        !check_cusparse(cusparseSetPointerMode(cusparse_handle_, CUSPARSE_POINTER_MODE_DEVICE), "device ptr mode", error) ||
        !check_cusparse(cusparseCreateCsr(
            &cusparse_A_, n_fine_, n_fine_, fine_nnz,
            fine_.d_offsets, fine_.d_columns, fine_.d_Ktilde_val,
            CUSPARSE_INDEX_32I, CUSPARSE_INDEX_32I, CUSPARSE_INDEX_BASE_ZERO, CUDA_R_64F),
            "create CSR", error) ||
        !check_cusparse(cusparseCreateDnVec(&cusparse_vec_x_, n_fine_, d_p_, CUDA_R_64F), "vec x", error) ||
        !check_cusparse(cusparseCreateDnVec(&cusparse_vec_y_, n_fine_, d_q_, CUDA_R_64F), "vec y", error) ||
        !check_cusparse(cusparseSpMV_bufferSize(
            cusparse_handle_, CUSPARSE_OPERATION_NON_TRANSPOSE,
            d_one_, cusparse_A_, cusparse_vec_x_, d_zero_, cusparse_vec_y_,
            CUDA_R_64F, CUSPARSE_SPMV_ALG_DEFAULT, &cusparse_buf_bytes_), "SpMV buf size", error)) {
        release();
        return false;
    }
    if (cusparse_buf_bytes_ > 0 &&
        !check_cuda(cudaMalloc(&d_cusparse_buf_, cusparse_buf_bytes_), "alloc cuSPARSE buf", error)) {
        release();
        return false;
    }

    // 5. Assemble initial fine K_tilde on GPU
    if (!update_fine_coefficients(cM_ref, cD_ref, cK_ref, has_krot, stream, error)) {
        release();
        return false;
    }

    // 6. Initialize Dual-Path Hypre 3.1.0 BoomerAMG
    bool amg_ok = false;
    if (config_.path == HypreElasticPathKind::Path1ElastodynamicsGpuNative) {
        amg_ok = setup_amg_path1_gpu_native(coarse_amg_matrix, stream, error);
    } else {
        amg_ok = setup_amg_path2_host_gm2_and_migrate(
            coarse_amg_matrix, coarse_rbm_basis_col_major, num_rbm_, stream, error);
    }
    if (!amg_ok) {
        release();
        return false;
    }

    // 7. Initialize version-pinned HYPRE 3.1.0 CUDA stream interop events
    if (!initialize_hypre_stream_interop(stream_interop_, error)) {
        release();
        return false;
    }

    max_pcg_iters_observed_ = 0u;
    max_rel_residual_observed_ = 0.0;
    initialized_ = true;
    return true;
}

bool HypreElasticDeviceSolver::update_fine_coefficients(
    double cM,
    double cD,
    double cK,
    bool use_krot,
    cudaStream_t stream,
    std::string &error)
{
    const bool krot_avail = use_krot && fine_.d_Krot_val != nullptr;
    launch_assemble_effective_csr_kernel(
        fine_.nnz, fine_.d_M_val, fine_.d_D_val, fine_.d_K_val, fine_.d_Krot_val,
        cM, cD, cK, krot_avail, fine_.d_Ktilde_val, stream);
    launch_apply_pinned_dirichlet_csr_kernel(
        fine_.n_dofs, fine_.d_offsets, fine_.d_columns, d_ess_mask_, fine_.d_Ktilde_val, stream);
    return check_cuda(cudaPeekAtLastError(), "update fine CSR", error);
}

bool HypreElasticDeviceSolver::rebuild_amg_hierarchy(
    const mfem::SparseMatrix &coarse_amg_matrix,
    const std::vector<double> &coarse_rbm_basis_col_major,
    int num_rbm,
    cudaStream_t stream,
    std::string &error)
{
    if (config_.path == HypreElasticPathKind::Path1ElastodynamicsGpuNative) {
        return setup_amg_path1_gpu_native(coarse_amg_matrix, stream, error);
    }
    return setup_amg_path2_host_gm2_and_migrate(
        coarse_amg_matrix, coarse_rbm_basis_col_major, num_rbm, stream, error);
}

bool HypreElasticDeviceSolver::apply_fine_operator(
    const double *d_in,
    double *d_out,
    cudaStream_t stream,
    std::string &error) const
{
    if (ceed_op_ != nullptr && ceed_op_->is_initialized()) {
        return ceed_op_->apply(d_in, d_out, stream, error);
    }
    return check_cusparse(cusparseSetStream(cusparse_handle_, stream), "SpMV stream", error) &&
           check_cusparse(cusparseDnVecSetValues(cusparse_vec_x_, const_cast<double *>(d_in)), "SpMV x", error) &&
           check_cusparse(cusparseDnVecSetValues(cusparse_vec_y_, d_out), "SpMV y", error) &&
           check_cusparse(cusparseSpMV(
               cusparse_handle_, CUSPARSE_OPERATION_NON_TRANSPOSE,
               d_one_, cusparse_A_, cusparse_vec_x_, d_zero_, cusparse_vec_y_,
               CUDA_R_64F, CUSPARSE_SPMV_ALG_DEFAULT, d_cusparse_buf_), "SpMV", error);
}

bool HypreElasticDeviceSolver::project_out_rbms(
    double *d_x,
    cudaStream_t stream,
    std::string &error) const
{
    if (num_rbm_ <= 0) {
        return true;
    }
    if (!check_cublas(cublasSetStream(cublas_handle_, stream), "RBM cublas stream", error) ||
        !check_cublas(cublasDgemv(
            cublas_handle_, CUBLAS_OP_T, n_fine_, num_rbm_,
            d_one_, d_m_rbm_basis_, n_fine_, d_x, 1, d_zero_, d_rbm_coeffs_, 1), "RBM dot", error)) {
        return false;
    }
    launch_rbm_project_kernel(n_fine_, num_rbm_, d_rbm_basis_, d_rbm_coeffs_, d_x, stream);
    return check_cuda(cudaPeekAtLastError(), "RBM project kernel", error);
}

bool HypreElasticDeviceSolver::project_out_rbms_transpose(
    const double *d_in,
    double *d_out,
    cudaStream_t stream,
    std::string &error) const
{
    const size_t bytes = static_cast<size_t>(n_fine_) * sizeof(double);
    if (d_out != d_in) {
        if (!check_cuda(cudaMemcpyAsync(d_out, d_in, bytes, cudaMemcpyDeviceToDevice, stream),
                        "RBM^T copy input", error)) {
            return false;
        }
    }
    if (num_rbm_ <= 0) {
        return true;
    }
    // P_M^T r = r - (M * R) * (R^T * r)
    if (!check_cublas(cublasSetStream(cublas_handle_, stream), "RBM^T cublas stream", error) ||
        !check_cublas(cublasDgemv(
            cublas_handle_, CUBLAS_OP_T, n_fine_, num_rbm_,
            d_one_, d_rbm_basis_, n_fine_, d_out, 1, d_zero_, d_rbm_coeffs_, 1), "RBM^T dot", error)) {
        return false;
    }
    launch_rbm_project_kernel(n_fine_, num_rbm_, d_m_rbm_basis_, d_rbm_coeffs_, d_out, stream);
    launch_mask_pinned_rhs_kernel(n_fine_, d_ess_mask_, d_out, d_out, stream);
    return check_cuda(cudaPeekAtLastError(), "RBM^T project kernel", error);
}

bool HypreElasticDeviceSolver::apply_amg_preconditioner_coarse(
    const double *d_r_coarse,
    double *d_z_coarse,
    cudaStream_t stream,
    std::string &error)
{
    auto *hb = reinterpret_cast<hypre_ParVector *>(par_b_);
    auto *hx = reinterpret_cast<hypre_ParVector *>(par_x_);
    double *d_hb = hypre_VectorData(hypre_ParVectorLocalVector(hb));
    double *d_hx = hypre_VectorData(hypre_ParVectorLocalVector(hx));
    const size_t bytes = static_cast<size_t>(n_coarse_) * sizeof(double);

    // 1. Copy RHS into HYPRE device vector & zero initial guess on Fullmag compute stream (D2D only!)
    if (!check_cuda(cudaMemcpyAsync(d_hb, d_r_coarse, bytes, cudaMemcpyDeviceToDevice, stream), "D2D to par_b", error) ||
        !check_cuda(cudaMemsetAsync(d_hx, 0, bytes, stream), "zero par_x", error)) {
        return false;
    }

    // 2. Order HYPRE compute stream after Fullmag stream via CUDA event (zero host sync!)
    if (!hypre_wait_for_fullmag(stream_interop_, stream, error)) {
        return false;
    }

    // 3. Execute 1 V-cycle of BoomerAMG 100% on GPU (HYPRE_MEMORY_DEVICE, coarse relax = 18!)
    const HYPRE_Int rc = HYPRE_BoomerAMGSolve(amg_, par_A_, par_b_, par_x_);
    if ((rc & ~HYPRE_ERROR_CONV) != 0) {
        HYPRE_ClearAllErrors();
        error = "HYPRE_BoomerAMGSolve failed on GPU with code " + std::to_string(static_cast<int>(rc));
        return false;
    }
    HYPRE_ClearAllErrors();

    // 4. Order Fullmag stream after HYPRE compute stream via CUDA event (zero host sync!)
    if (!fullmag_wait_for_hypre(stream_interop_, stream, error)) {
        return false;
    }

    // 5. Copy result out of HYPRE device vector (D2D only!)
    return check_cuda(cudaMemcpyAsync(d_z_coarse, d_hx, bytes, cudaMemcpyDeviceToDevice, stream),
                      "D2D from par_x", error);
}

bool HypreElasticDeviceSolver::apply_preconditioner(
    const double *d_r_fine,
    double *d_z_fine,
    cudaStream_t stream,
    std::string &error)
{
    // Symmetric projected preconditioner: P_M * B_AMG * P_M^T (strictly symmetric in PCG!)
    const double *r_src = d_r_fine;
    if (num_rbm_ > 0) {
        if (!project_out_rbms_transpose(d_r_fine, d_r_proj_, stream, error)) {
            return false;
        }
        r_src = d_r_proj_;
    }

    if (ceed_op_ != nullptr &&
        ceed_op_->is_initialized() &&
        ceed_op_->hierarchy_kind() == CeedPreconditionerHierarchyKind::PMgP2ToP1) {
        // Symmetric 2-level p-MG V-cycle on GPU (Tet10 / Prism15):
        //   1. Pre-smooth on P2 (zero initial guess -> 1 weighted Jacobi step)
        //   2. Residual r_f = r_src - A_fine * z_fine
        //   3. Restrict r_c = P^T * r_f -> BoomerAMG V-cycle on P1 -> z_c
        //   4. Prolongate z_fine += P * z_c
        //   5. Post-smooth on P2 (symmetric V-cycle -> SPD preconditioner for PCG!)
        const size_t fine_bytes = static_cast<size_t>(n_fine_) * sizeof(double);
        if (!check_cuda(cudaMemsetAsync(d_z_fine, 0, fine_bytes, stream), "zero pmg z", error) ||
            !ceed_op_->apply_p2_smoother(r_src, d_z_fine, 0.5, stream, error) ||
            !apply_fine_operator(d_z_fine, d_pmg_res_f_, stream, error)) {
            return false;
        }
        launch_pcg_subtract_residual_kernel(n_fine_, r_src, d_pmg_res_f_, d_pmg_res_f_, stream);
        if (!ceed_op_->restrict_p2_to_p1(d_pmg_res_f_, d_pmg_r_c_, stream, error) ||
            !apply_amg_preconditioner_coarse(d_pmg_r_c_, d_pmg_z_c_, stream, error) ||
            !ceed_op_->prolongate_p1_to_p2_add(d_pmg_z_c_, d_z_fine, stream, error) ||
            !ceed_op_->apply_p2_smoother(r_src, d_z_fine, 0.5, stream, error)) {
            return false;
        }
    } else {
        // DirectP1 or LorHex27: coarse AMG space has identical DOF count to fine space!
        if (!apply_amg_preconditioner_coarse(r_src, d_z_fine, stream, error)) {
            return false;
        }
    }

    // Mask essential DOFs & project out RBMs so z stays strictly in the M-orthogonal complement!
    launch_mask_pinned_rhs_kernel(n_fine_, d_ess_mask_, d_z_fine, d_z_fine, stream);
    if (!check_cuda(cudaPeekAtLastError(), "mask z", error)) {
        return false;
    }
    return project_out_rbms(d_z_fine, stream, error);
}

bool HypreElasticDeviceSolver::solve(
    const double *d_b,
    double *d_x,
    bool has_initial_guess,
    cudaStream_t stream,
    TransferAudit *transfer_audit,
    HypreElasticSolveResult &out_result,
    std::string &error)
{
    out_result = HypreElasticSolveResult{};
    out_result.observed_coarse_relax_type = observed_coarse_relax_type_;
    if (!initialized_) {
        error = "HypreElasticDeviceSolver::solve called before initialize";
        return false;
    }
    const int n = n_fine_;
    const size_t vec_bytes = static_cast<size_t>(n) * sizeof(double);
    const uint32_t max_iters = std::min(std::max(config_.max_pcg_iters, 1u), 500u);

    if (!check_cublas(cublasSetStream(cublas_handle_, stream), "PCG cublas stream", error)) {
        return false;
    }

    // 1. Mask essential DOFs on RHS and initial guess; project out RBMs on x0
    launch_mask_pinned_rhs_kernel(n, d_ess_mask_, d_b, d_b_masked_, stream);
    if (!has_initial_guess) {
        if (!check_cuda(cudaMemsetAsync(d_x, 0, vec_bytes, stream), "zero x0", error)) {
            return false;
        }
    } else {
        launch_mask_pinned_rhs_kernel(n, d_ess_mask_, d_x, d_x, stream);
        if (!project_out_rbms(d_x, stream, error)) {
            return false;
        }
    }

    double *d_bnorm2 = d_scalars_ + 0;
    double *d_tol2 = d_scalars_ + 1;
    double *d_rz = d_scalars_ + 2;
    double *d_rz_new = d_scalars_ + 3;
    double *d_pAp = d_scalars_ + 4;
    double *d_true_rnorm2 = d_scalars_ + 5;
    double *d_final_rnorm2 = d_scalars_ + 6;

    // 2. Initial explicit residual r_0 = b - A * x_0
    if (!apply_fine_operator(d_x, d_Ax_, stream, error)) {
        return false;
    }
    launch_pcg_subtract_residual_kernel(n, d_b_masked_, d_Ax_, d_r_, stream);
    if (!check_cublas(cublasDdot(cublas_handle_, n, d_b_masked_, 1, d_b_masked_, 1, d_bnorm2), "bnorm2", error) ||
        !check_cublas(cublasDdot(cublas_handle_, n, d_r_, 1, d_r_, 1, d_true_rnorm2), "r0norm2", error)) {
        return false;
    }
    launch_pcg_init_check_kernel(
        d_bnorm2, d_true_rnorm2, config_.rel_tol, config_.abs_tol,
        d_tol2, d_final_rnorm2, d_pcg_status_, d_res_history_, stream);

    // 3. z_0 = M^{-1} r_0 (GPU BoomerAMG + optional p-MG + RBM projection), p_0 = z_0, rz = r_0^T z_0
    if (!apply_preconditioner(d_r_, d_z_, stream, error) ||
        !check_cuda(cudaMemcpyAsync(d_p_, d_z_, vec_bytes, cudaMemcpyDeviceToDevice, stream), "p0=z0", error) ||
        !check_cublas(cublasDdot(cublas_handle_, n, d_r_, 1, d_z_, 1, d_rz), "rz0", error)) {
        return false;
    }

    // 4. Batched sync-free GPU Projected PCG (check convergence once every kBatchSize iters via tiny
    //    pinned control-scalar readback -> ZERO hot_loop_compute_h2d_bytes, ZERO hot_loop_compute_d2h_bytes,
    //    ZERO hot_loop_compute_host_sync_count!)
    constexpr uint32_t kBatchSize = 10u;
    h_pcg_control_pinned_->status[0] = 0;
    h_pcg_control_pinned_->status[1] = 0;
    h_pcg_control_pinned_->norms[0] = 0.0;
    h_pcg_control_pinned_->norms[1] = 0.0;

    for (uint32_t k = 1u; k <= max_iters; ++k) {
        if (!apply_fine_operator(d_p_, d_q_, stream, error) ||
            !check_cublas(cublasDdot(cublas_handle_, n, d_p_, 1, d_q_, 1, d_pAp), "pAp", error)) {
            return false;
        }
        launch_pcg_alpha_update_kernel(n, d_pcg_status_, d_rz, d_pAp, d_p_, d_q_, d_x, d_r_, stream);

        // Explicit Euclidean residual ||b - A x_k||_2 on GPU
        if (!apply_fine_operator(d_x, d_Ax_, stream, error)) {
            return false;
        }
        launch_pcg_subtract_residual_kernel(n, d_b_masked_, d_Ax_, d_r_true_, stream);
        if (!check_cublas(cublasDdot(cublas_handle_, n, d_r_true_, 1, d_r_true_, 1, d_true_rnorm2),
                          "true_rnorm2", error)) {
            return false;
        }
        launch_pcg_check_convergence_kernel(
            static_cast<int>(k), 511,
            d_true_rnorm2, d_bnorm2, d_tol2, d_final_rnorm2, d_pcg_status_, d_res_history_, stream);

        const bool check_now = (k % kBatchSize == 0u) || (k == max_iters);
        if (check_now) {
            if (!check_cuda(cudaMemcpyAsync(h_pcg_control_pinned_->status, d_pcg_status_,
                                            sizeof(h_pcg_control_pinned_->status),
                                            cudaMemcpyDeviceToHost, stream), "read status", error) ||
                !check_cuda(cudaMemcpyAsync(&h_pcg_control_pinned_->norms[0], d_final_rnorm2, sizeof(double),
                                            cudaMemcpyDeviceToHost, stream), "read rnorm2", error) ||
                !check_cuda(cudaMemcpyAsync(&h_pcg_control_pinned_->norms[1], d_bnorm2, sizeof(double),
                                            cudaMemcpyDeviceToHost, stream), "read bnorm2", error) ||
                !check_cuda(cudaStreamSynchronize(stream), "sync batch check", error)) {
                return false;
            }
            if (transfer_audit != nullptr) {
                record_device_control_scalar_to_host(*transfer_audit, sizeof(HostPcgControlReadback));
            }
            if (h_pcg_control_pinned_->status[0] != 0 || k == max_iters) {
                break;
            }
        }

        if (!apply_preconditioner(d_r_, d_z_, stream, error) ||
            !check_cublas(cublasDdot(cublas_handle_, n, d_r_, 1, d_z_, 1, d_rz_new), "rz_new", error)) {
            return false;
        }
        launch_pcg_beta_update_kernel(n, d_pcg_status_, d_rz_new, d_rz, d_z_, d_p_, stream);
    }

    if (!project_out_rbms(d_x, stream, error)) {
        return false;
    }

    const double abs_r = std::sqrt(std::max(h_pcg_control_pinned_->norms[0], 0.0));
    const double bn = std::sqrt(std::max(h_pcg_control_pinned_->norms[1], 0.0));
    const double rel_r = (bn > 0.0) ? (abs_r / bn) : abs_r;

    out_result.converged = (h_pcg_control_pinned_->status[0] != 0);
    out_result.pcg_iters = static_cast<uint32_t>(std::max(h_pcg_control_pinned_->status[1], 0));
    out_result.true_abs_residual = abs_r;
    out_result.true_rel_residual = rel_r;
    out_result.observed_coarse_relax_type = observed_coarse_relax_type_;

    if (out_result.pcg_iters > max_pcg_iters_observed_) {
        max_pcg_iters_observed_ = out_result.pcg_iters;
    }
    if (std::isfinite(rel_r) && rel_r > max_rel_residual_observed_) {
        max_rel_residual_observed_ = rel_r;
    }
    if (!out_result.converged) {
        std::ostringstream oss;
        oss << "HypreElasticDeviceSolver PCG failed to converge in " << max_iters
            << " iterations (rel_res=" << rel_r << ", abs_res=" << abs_r
            << ", rel_tol=" << config_.rel_tol << ", abs_tol=" << config_.abs_tol << ")";
        error = oss.str();
        return false;
    }
    return true;
}

#else // !(FULLMAG_HAS_MFEM_STACK && MFEM_USE_MPI && FULLMAG_HAS_CUDA_RUNTIME)

void HypreElasticDeviceSolver::release() noexcept
{
    initialized_ = false;
    observed_coarse_relax_type_ = 0;
}

#endif

} // namespace fullmag::fem
