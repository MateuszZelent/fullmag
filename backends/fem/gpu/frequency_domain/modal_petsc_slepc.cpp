#include "frequency_domain/modal_gpu_krylov.hpp"
#include "frequency_domain/cudss_memory_observation.hpp"
#include "fullmag_fem_mtj_eigen.h"
#if FULLMAG_FEM_CUDSS_SHIFT_ENABLED
#include "gpu/frequency_domain/modal_augmented_pencil.hpp"
#include "gpu/frequency_domain/modal_augmented_trace.hpp"
#include "gpu/frequency_domain/modal_augmented_window.hpp"
#include "gpu/frequency_domain/modal_cudss_shift.hpp"
#include <cudss.h>
#include <iomanip>
#include <locale>
#include <sstream>
#include <thread>
#endif
#include "frequency_domain/modal_gpu_attestation_runtime_identity.hpp"
#include "frequency_domain/modal_frequency_window_shift_bounds.hpp"
#include "cpu/mfem/runtime/runtime_build_info.hpp"
#include "frequency_domain/canonical_digest.hpp"
#include "gpu/cuda/runtime/cuda_activity_trace.hpp"
#include "core/petsc_slepc_runtime.hpp"
#include "frequency_domain/nonfinite_json_sanitizer.hpp"

#include "frequency_domain/mode_kinematics.hpp"
#include "gpu/cuda/runtime/hypre_device_policy.hpp"

#include <petscksp.h>
#include <slepceps.h>
#if PETSC_VERSION_LT(3, 13, 0)
// PETSc 3.12 keeps PetscObjectGetId() in its private compatibility header,
// although the symbol is still exported by the runtime.  Declare that stable
// C entry point locally instead of including PETSc internals in this backend.
extern "C" PetscErrorCode PetscObjectGetId(PetscObject, PetscObjectId *);
#endif
#if !PETSC_VERSION_LT(3, 16, 0)
#include <petscdevice.h>
#endif
#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif
#if FULLMAG_HAS_CUDA_RUNTIME
#include <cuda_runtime_api.h>
#endif

// Keep the managed PETSc 3.15 runtime and current development PETSc on one
// source contract. PETSc 3.24 changed KSP destroy callbacks to pointer-to-
// pointer contexts; the compatibility helpers below select the exact ABI.
#ifndef PETSC_SUCCESS
#define PETSC_SUCCESS 0
#endif
#ifndef PetscCall
#define PetscCall(expression) \
    do { \
        const PetscErrorCode fullmag_petsc_error_ = (expression); \
        CHKERRQ(fullmag_petsc_error_); \
    } while (0)
#endif
#ifndef PetscCheck
#define PetscCheck(condition, communicator, error_code, ...) \
    do { \
        if (!(condition)) { \
            SETERRQ(communicator, error_code, __VA_ARGS__); \
        } \
    } while (0)
#endif
#ifndef KSP_DIVERGED_USER
#define KSP_DIVERGED_USER KSP_DIVERGED_BREAKDOWN
#endif

#include <algorithm>
#include <array>
#include <atomic>
#include <chrono>
#include <cstdlib>
#include <cmath>
#include <complex>
#include <cstdio>
#include <cstring>
#include <limits>
#include <memory>
#include <mutex>
#include <new>
#include <optional>
#include <string>
#include <vector>

namespace fullmag::fem::frequency_domain {

namespace detail {
namespace {
std::atomic<bool> g_gpu_modal_test_eps_solve_error_once{false};
} // namespace

void set_gpu_modal_test_eps_solve_error_once(bool enabled) noexcept
{
    g_gpu_modal_test_eps_solve_error_once.store(enabled, std::memory_order_relaxed);
}
} // namespace detail

namespace {

using Complex = std::complex<double>;

double gpu_csr_max_abs(const CsrMatrixView &matrix) noexcept
{
    double max_val = 0.0;
    for (std::uint64_t i = 0; i < matrix.values_len; ++i) {
        max_val = std::max(max_val, std::abs(matrix.values[i]));
    }
    return max_val;
}

double gpu_csr_row_inf_norm(const CsrMatrixView &matrix) noexcept
{
    double max_row_sum = 0.0;
    for (std::uint64_t row = 0; row < matrix.row_count; ++row) {
        double sum = 0.0;
        for (std::uint32_t idx = matrix.row_offsets[row];
             idx < matrix.row_offsets[row + 1]; ++idx) {
            sum += std::abs(matrix.values[idx]);
        }
        max_row_sum = std::max(max_row_sum, sum);
    }
    return max_row_sum;
}

bool is_non_hermitian_gpu_problem(
    const PoissonAirboxEigenBlockProblem &problem) noexcept
{
    return !problem.alpha_zero_required || problem.require_cudss_general;
}

bool destroy_cached_gpu_context_locked() noexcept;
#if FULLMAG_FEM_CUDSS_SHIFT_ENABLED
// A serial KPath lends its cache to its per-sample native scopes. Concurrent
// paths run on different threads and never borrow each other's GPU resources.
thread_local std::optional<std::unique_ptr<gpu::AugmentedModalGpuSession>> path_cudss_session;

std::unique_ptr<gpu::AugmentedModalGpuSession> &cached_cudss_modal_session() noexcept
{
    static std::unique_ptr<gpu::AugmentedModalGpuSession> unscoped_session;
    return path_cudss_session ? *path_cudss_session : unscoped_session;
}

void release_cached_cudss_modal_session_locked() noexcept
{
    cached_cudss_modal_session().reset();
}
#endif
#if PETSC_VERSION_LT(3, 13, 0)
PetscErrorCode set_mat_shell_vec_type_compat(Mat, VecType)
{
    // MatShellSetVecType() was introduced in PETSc 3.13.  The old managed
    // runtime cannot safely promise CUDA-vector creation for MATSHELL, so the
    // GPU modal lane must fail closed rather than silently use host vectors.
    return PETSC_ERR_SUP;
}
#else
PetscErrorCode set_mat_shell_vec_type_compat(Mat matrix, VecType type)
{
    return MatShellSetVecType(matrix, type);
}
#endif

#if defined(SLEPC_VERSION_MAJOR) && \
    (SLEPC_VERSION_MAJOR > 3 || \
     (SLEPC_VERSION_MAJOR == 3 && SLEPC_VERSION_MINOR >= 15))
PetscErrorCode set_st_preconditioner_mat_compat(ST st, Mat matrix)
{
    return STSetPreconditionerMat(st, matrix);
}
#else
PetscErrorCode set_st_preconditioner_mat_compat(ST st, Mat matrix)
{
    return STPrecondSetMatForPC(st, matrix);
}
#endif


void copy_message(char *destination, std::size_t size, const char *message) noexcept
{
    if (destination == nullptr || size == 0) {
        return;
    }
    std::strncpy(destination, message != nullptr ? message : "", size - 1);
    destination[size - 1] = '\0';
}

// Caller holds the shared PETSc/SLEPc process mutex. A destroy error leaves the
// original owner slot intact and quarantines the process so the handle cannot
// be retried or finalized under an uncertain object graph.
template <typename Handle, typename Destroy>
bool destroy_petsc_handle_checked(Handle &owned, Destroy destroy) noexcept
{
    if (owned == nullptr) {
        return true;
    }
    Handle attempted = owned;
    const PetscErrorCode status = destroy(&attempted);
    if (status != PETSC_SUCCESS || attempted != nullptr) {
        fullmag::fem::runtime::mark_petsc_slepc_process_unsafe_locked();
        return false;
    }
    owned = nullptr;
    return true;
}

bool string_equals(const char *actual, const char *expected) noexcept
{
    return actual != nullptr && expected != nullptr && std::strcmp(actual, expected) == 0;
}

void publish_hypre_device_policy(
    const HypreDevicePolicySnapshot &snapshot,
    PoissonAirboxModalEigenResult *result) noexcept
{
    if (result == nullptr) {
        return;
    }
    result->hypre_device_policy_observed = true;
    result->hypre_device_policy_configured = snapshot.configured;
    result->hypre_memory_location_device = snapshot.memory_location_device;
    result->hypre_execution_policy_device = snapshot.execution_policy_device;
    result->hypre_vendor_sptrans_enabled = snapshot.vendor_sptrans_enabled;
    result->hypre_vendor_spmv_enabled = snapshot.vendor_spmv_enabled;
    result->hypre_vendor_spgemm_enabled = snapshot.vendor_spgemm_enabled;
    result->hypre_first_error_code = snapshot.first_error_code;
    copy_message(
        result->hypre_failure_reason,
        sizeof(result->hypre_failure_reason),
        snapshot.failure_reason.c_str());
}

bool valid_csr(
    const CsrMatrixView &matrix,
    std::uint64_t rows,
    std::uint64_t columns) noexcept
{
    if (matrix.row_count != rows || matrix.column_count != columns ||
        matrix.row_offsets == nullptr || matrix.row_offsets_len != rows + 1u ||
        matrix.column_indices == nullptr || matrix.values == nullptr ||
        matrix.column_indices_len != matrix.values_len ||
        matrix.row_offsets[0] != 0u || matrix.row_offsets[rows] != matrix.values_len) {
        return false;
    }
    for (std::uint64_t row = 0; row < rows; ++row) {
        if (matrix.row_offsets[row] > matrix.row_offsets[row + 1u]) {
            return false;
        }
    }
    for (std::uint64_t entry = 0; entry < matrix.values_len; ++entry) {
        if (matrix.column_indices[entry] >= columns || !std::isfinite(matrix.values[entry])) {
            return false;
        }
    }
    return true;
}

double csr_infinity_norm(const CsrMatrixView &matrix) noexcept
{
    double norm = 0.0;
    for (std::uint64_t row = 0; row < matrix.row_count; ++row) {
        double row_sum = 0.0;
        for (std::uint32_t entry = matrix.row_offsets[row];
             entry < matrix.row_offsets[row + 1u]; ++entry) {
            row_sum += std::abs(matrix.values[entry]);
        }
        norm = std::max(norm, row_sum);
    }
    return norm;
}

double transformed_eigensolver_tolerance(double certified_residual_tolerance) noexcept
{
    // The nondimensional pencil makes the EPS residual comparable to the
    // public full-descriptor residual. Reserve one decade of the public
    // certification budget for the transformed eigensolve; the independent
    // physical residual gate below remains authoritative.
    return std::max(
        1.0e-12,
        std::min(1.0e-6, 1.0e-1 * certified_residual_tolerance));
}

double inner_linear_tolerance(double certified_residual_tolerance) noexcept
{
    // Reserve a further decade for each shift-and-invert linear solve. A
    // relative tolerance is sufficient after nondimensionalization; an
    // absolute tolerance in the original SI scale caused false convergence.
    return std::max(
        1.0e-12,
        std::min(
            1.0e-7,
            1.0e-1 * transformed_eigensolver_tolerance(certified_residual_tolerance)));
}

double poisson_inner_linear_tolerance(double certified_residual_tolerance) noexcept
{
    // Tighten the inner Poisson CG solve by 1e-2 relative to the outer FGMRES
    // tolerance so the matrix-free Schur complement action remains accurate
    // even for tightly clustered thin-film eigenmodes (R-5).
    return std::max(
        1.0e-13,
        1.0e-2 * inner_linear_tolerance(certified_residual_tolerance));
}

bool configure_gpu_boomeramg_options(PC pc) noexcept
{
    if (pc == nullptr) {
        return false;
    }
    constexpr const char *kPrefix = "fullmag_gpu_boomeramg_";
    const auto set_opt = [](const char *name, const char *value) noexcept {
        return PetscOptionsSetValue(nullptr, name, value) == PETSC_SUCCESS;
    };
    // Configure GPU-native HYPRE BoomerAMG (R-5): PMIS coarsening, extended+i
    // interpolation capped at P_max=4, l1-scaled Jacobi smoother on all levels
    // including the coarse grid (relax type 18 on cycle 3, avoiding host
    // Gaussian elimination D2H transfers on the coarse level).
    if (!set_opt("-fullmag_gpu_boomeramg_pc_hypre_boomeramg_coarsen_type", "PMIS") ||
        !set_opt("-fullmag_gpu_boomeramg_pc_hypre_boomeramg_interp_type", "ext+i") ||
        !set_opt("-fullmag_gpu_boomeramg_pc_hypre_boomeramg_P_max", "4") ||
        !set_opt("-fullmag_gpu_boomeramg_pc_hypre_boomeramg_strong_threshold", "0.25") ||
        !set_opt("-fullmag_gpu_boomeramg_pc_hypre_boomeramg_max_coarse_size", "96") ||
        !set_opt("-fullmag_gpu_boomeramg_pc_hypre_boomeramg_relax_type_all", "l1scaled-Jacobi") ||
        !set_opt("-fullmag_gpu_boomeramg_pc_hypre_boomeramg_relax_type_coarse", "l1scaled-Jacobi")) {
        return false;
    }
    const char *prev_prefix = nullptr;
    if (PCGetOptionsPrefix(pc, &prev_prefix) != PETSC_SUCCESS) {
        return false;
    }
    const std::string saved_prefix = prev_prefix != nullptr ? prev_prefix : "";
    const bool applied =
        PCSetOptionsPrefix(pc, kPrefix) == PETSC_SUCCESS &&
        PCSetFromOptions(pc) == PETSC_SUCCESS;
    const bool restored =
        PCSetOptionsPrefix(pc, saved_prefix.empty() ? nullptr : saved_prefix.c_str()) == PETSC_SUCCESS;
    return applied && restored;
}

bool &owns_slepc_initialization()
{
    static bool owns_initialization = false;
    return owns_initialization;
}

FrequencyDomainStatus finalize_owned_slepc_locked() noexcept
{
    if (fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked()) {
        return FrequencyDomainStatus::operator_error;
    }
    PetscBool finalized = PETSC_FALSE;
    if (PetscFinalized(&finalized) != PETSC_SUCCESS || finalized == PETSC_TRUE) {
        return FrequencyDomainStatus::operator_error;
    }
    if (!owns_slepc_initialization()) {
        return FrequencyDomainStatus::ok;
    }
    // Destroying the independent GPU cache is safe under this lock, but the
    // process runtime must remain active until every borrowed CPU graph leaves.
    if (!destroy_cached_gpu_context_locked() ||
        !fullmag::fem::runtime::petsc_slepc_global_finalization_allowed_locked()) {
        return FrequencyDomainStatus::operator_error;
    }
    if (SlepcFinalize() != PETSC_SUCCESS) {
        return FrequencyDomainStatus::operator_error;
    }
    owns_slepc_initialization() = false;
    return FrequencyDomainStatus::ok;
}

bool ensure_slepc_initialized(char error_message[256]) noexcept
{
    if (fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked()) {
        copy_message(error_message, 256,
                     "petsc_runtime_unsafe: PETSc/SLEPc graph is quarantined");
        return false;
    }

    PetscBool finalized = PETSC_FALSE;
    if (PetscFinalized(&finalized) != PETSC_SUCCESS) {
        copy_message(error_message, 256, "GPU K0 could not query PETSc finalization state");
        return false;
    }
    if (finalized == PETSC_TRUE) {
        copy_message(
            error_message,
            256,
            "GPU K0 PETSc/SLEPc runtime is finalized and cannot be reinitialized");
        return false;
    }

    PetscBool initialized = PETSC_FALSE;
    if (SlepcInitialized(&initialized) != PETSC_SUCCESS) {
        copy_message(error_message, 256, "GPU K0 could not query SLEPc initialization state");
        return false;
    }
    if (initialized == PETSC_TRUE) {
#if !PETSC_VERSION_LT(3, 17, 0)
        if (PetscDeviceInitialize(PETSC_DEVICE_CUDA) != PETSC_SUCCESS) {
            copy_message(error_message, 256, "GPU K0 CUDA device initialization failed");
            return false;
        }
#endif
        return true;
    }
    int argc = 3;
    char program[] = "fullmag-fem-gpu-k0";
    char option[] = "-use_gpu_aware_mpi";
    char value[] = "0";
    char *arguments[] = {program, option, value, nullptr};
    char **argv = arguments;
    if (SlepcInitialize(&argc, &argv, nullptr, nullptr) != PETSC_SUCCESS) {
        copy_message(error_message, 256, "GPU K0 SLEPc initialization failed");
        return false;
    }
    // The host calls the explicit finalizer before C++ process teardown. A
    // late atexit callback can run after PETSc has destroyed its lazy pools.
    owns_slepc_initialization() = true;
#if !PETSC_VERSION_LT(3, 17, 0)
    if (PetscDeviceInitialize(PETSC_DEVICE_CUDA) != PETSC_SUCCESS) {
        copy_message(error_message, 256, "GPU K0 CUDA device initialization failed");
        return false;
    }
#endif
    return true;
}

PetscErrorCode create_cuda_vector(PetscInt size, Vec *vector)
{
    PetscFunctionBeginUser;
    PetscCall(VecCreate(PETSC_COMM_SELF, vector));
    PetscCall(VecSetSizes(*vector, PETSC_DECIDE, size));
    PetscCall(VecSetType(*vector, VECCUDA));
    PetscFunctionReturn(PETSC_SUCCESS);
}

bool create_cuda_csr_matrix(
    const CsrMatrixView &csr,
    Mat *matrix,
    std::uint64_t *setup_h2d_transfer_count = nullptr)
{
    if (matrix == nullptr ||
        csr.row_count > static_cast<std::uint64_t>(std::numeric_limits<PetscInt>::max()) ||
        csr.column_count > static_cast<std::uint64_t>(std::numeric_limits<PetscInt>::max())) {
        return false;
    }
    const PetscInt rows = static_cast<PetscInt>(csr.row_count);
    const PetscInt columns = static_cast<PetscInt>(csr.column_count);
    std::vector<PetscInt> row_nonzeros(static_cast<std::size_t>(rows), 0);
    for (PetscInt row = 0; row < rows; ++row) {
        const std::uint64_t count = csr.row_offsets[row + 1] - csr.row_offsets[row];
        if (count > static_cast<std::uint64_t>(std::numeric_limits<PetscInt>::max())) {
            return false;
        }
        row_nonzeros[static_cast<std::size_t>(row)] = static_cast<PetscInt>(count);
    }
    if (MatCreate(PETSC_COMM_SELF, matrix) != PETSC_SUCCESS ||
        MatSetSizes(*matrix, PETSC_DECIDE, PETSC_DECIDE, rows, columns) != PETSC_SUCCESS ||
        MatSetType(*matrix, MATSEQAIJCUSPARSE) != PETSC_SUCCESS ||
        MatSeqAIJSetPreallocation(*matrix, 0, row_nonzeros.data()) != PETSC_SUCCESS ||
        MatSetOption(*matrix, MAT_NEW_NONZERO_ALLOCATION_ERR, PETSC_FALSE) != PETSC_SUCCESS) {
        return false;
    }
    for (PetscInt row = 0; row < rows; ++row) {
        for (std::uint32_t entry = csr.row_offsets[row]; entry < csr.row_offsets[row + 1]; ++entry) {
            if (MatSetValue(
                    *matrix,
                    row,
                    static_cast<PetscInt>(csr.column_indices[entry]),
                    static_cast<PetscScalar>(csr.values[entry]),
                    INSERT_VALUES) != PETSC_SUCCESS) {
                return false;
            }
        }
    }
    const bool assembled =
        MatAssemblyBegin(*matrix, MAT_FINAL_ASSEMBLY) == PETSC_SUCCESS &&
        MatAssemblyEnd(*matrix, MAT_FINAL_ASSEMBLY) == PETSC_SUCCESS;
    if (assembled && setup_h2d_transfer_count != nullptr) {
        ++*setup_h2d_transfer_count;
    }
    return assembled;
}

bool create_split_mass_cuda(
    const CsrMatrixView &mass,
    double scale,
    Mat *matrix,
    std::uint64_t *setup_h2d_transfer_count = nullptr)
{
    if (matrix == nullptr || !std::isfinite(scale) || scale <= 0.0 ||
        mass.row_count > static_cast<std::uint64_t>(std::numeric_limits<PetscInt>::max()) / 2u) {
        return false;
    }
    const PetscInt base = static_cast<PetscInt>(mass.row_count);
    const PetscInt dimension = 2 * base;
    std::vector<PetscInt> row_nonzeros(static_cast<std::size_t>(dimension), 1);
    for (PetscInt row = 0; row < base; ++row) {
        const PetscInt count = static_cast<PetscInt>(
            mass.row_offsets[row + 1] - mass.row_offsets[row]);
        row_nonzeros[static_cast<std::size_t>(row)] = count + 1;
        row_nonzeros[static_cast<std::size_t>(row + base)] = count + 1;
    }
    if (MatCreate(PETSC_COMM_SELF, matrix) != PETSC_SUCCESS ||
        MatSetSizes(*matrix, PETSC_DECIDE, PETSC_DECIDE, dimension, dimension) != PETSC_SUCCESS ||
        MatSetType(*matrix, MATSEQAIJCUSPARSE) != PETSC_SUCCESS ||
        MatSeqAIJSetPreallocation(*matrix, 0, row_nonzeros.data()) != PETSC_SUCCESS ||
        MatSetOption(*matrix, MAT_NEW_NONZERO_ALLOCATION_ERR, PETSC_FALSE) != PETSC_SUCCESS) {
        return false;
    }
    for (PetscInt row = 0; row < base; ++row) {
        for (std::uint32_t entry = mass.row_offsets[row]; entry < mass.row_offsets[row + 1]; ++entry) {
            const PetscInt column = static_cast<PetscInt>(mass.column_indices[entry]);
            const PetscScalar value = static_cast<PetscScalar>(scale * mass.values[entry]);
            if (MatSetValue(*matrix, row, column + base, -value, INSERT_VALUES) != PETSC_SUCCESS ||
                MatSetValue(*matrix, row + base, column, value, INSERT_VALUES) != PETSC_SUCCESS) {
                return false;
            }
        }
        if (MatSetValue(*matrix, row, row, 0.0, INSERT_VALUES) != PETSC_SUCCESS ||
            MatSetValue(*matrix, row + base, row + base, 0.0, INSERT_VALUES) != PETSC_SUCCESS) {
            return false;
        }
    }
    const bool assembled =
        MatAssemblyBegin(*matrix, MAT_FINAL_ASSEMBLY) == PETSC_SUCCESS &&
        MatAssemblyEnd(*matrix, MAT_FINAL_ASSEMBLY) == PETSC_SUCCESS;
    if (assembled && setup_h2d_transfer_count != nullptr) {
        ++*setup_h2d_transfer_count;
    }
    return assembled;
}

bool create_hypre_shift_preconditioner_cuda(
    const CsrMatrixView &a_qq,
    const CsrMatrixView &mass,
    double shift,
    double scale,
    Mat *matrix)
{
    if (matrix == nullptr || !std::isfinite(shift) ||
        !std::isfinite(scale) || scale <= 0.0 ||
        a_qq.row_count > static_cast<std::uint64_t>(std::numeric_limits<PetscInt>::max()) / 2u) {
        return false;
    }
    const PetscInt base = static_cast<PetscInt>(a_qq.row_count);
    const PetscInt dimension = 2 * base;
    std::vector<PetscInt> row_nonzeros(static_cast<std::size_t>(dimension), 0);
    for (PetscInt row = 0; row < base; ++row) {
        const PetscInt a_count = static_cast<PetscInt>(
            a_qq.row_offsets[row + 1] - a_qq.row_offsets[row]);
        const PetscInt b_count = static_cast<PetscInt>(
            mass.row_offsets[row + 1] - mass.row_offsets[row]);
        row_nonzeros[static_cast<std::size_t>(row)] = a_count + b_count + 1;
        row_nonzeros[static_cast<std::size_t>(row + base)] = a_count + b_count + 1;
    }
    if (MatCreate(PETSC_COMM_SELF, matrix) != PETSC_SUCCESS ||
        MatSetSizes(*matrix, PETSC_DECIDE, PETSC_DECIDE, dimension, dimension) != PETSC_SUCCESS ||
        MatSetType(*matrix, MATSEQAIJCUSPARSE) != PETSC_SUCCESS ||
        MatSeqAIJSetPreallocation(*matrix, 0, row_nonzeros.data()) != PETSC_SUCCESS ||
        MatSetOption(*matrix, MAT_NEW_NONZERO_ALLOCATION_ERR, PETSC_FALSE) != PETSC_SUCCESS) {
        return false;
    }
    for (PetscInt row = 0; row < base; ++row) {
        for (std::uint32_t entry = a_qq.row_offsets[row]; entry < a_qq.row_offsets[row + 1]; ++entry) {
            const PetscInt column = static_cast<PetscInt>(a_qq.column_indices[entry]);
            const PetscScalar value = static_cast<PetscScalar>(scale * a_qq.values[entry]);
            if (MatSetValue(*matrix, row, column, value, ADD_VALUES) != PETSC_SUCCESS ||
                MatSetValue(*matrix, row + base, column + base, value, ADD_VALUES) != PETSC_SUCCESS) {
                return false;
            }
        }
        for (std::uint32_t entry = mass.row_offsets[row]; entry < mass.row_offsets[row + 1]; ++entry) {
            const PetscInt column = static_cast<PetscInt>(mass.column_indices[entry]);
            const PetscScalar value =
                static_cast<PetscScalar>(scale * shift * mass.values[entry]);
            if (MatSetValue(*matrix, row, column + base, value, ADD_VALUES) != PETSC_SUCCESS ||
                MatSetValue(*matrix, row + base, column, -value, ADD_VALUES) != PETSC_SUCCESS) {
                return false;
            }
        }
        if (MatSetValue(*matrix, row, row, 0.0, ADD_VALUES) != PETSC_SUCCESS ||
            MatSetValue(*matrix, row + base, row + base, 0.0, ADD_VALUES) != PETSC_SUCCESS) {
            return false;
        }
    }
    return MatAssemblyBegin(*matrix, MAT_FINAL_ASSEMBLY) == PETSC_SUCCESS &&
        MatAssemblyEnd(*matrix, MAT_FINAL_ASSEMBLY) == PETSC_SUCCESS;
}

bool update_hypre_shift_preconditioner_cuda(
    const CsrMatrixView &a_qq,
    const CsrMatrixView &mass,
    double shift,
    double scale,
    Mat matrix)
{
    if (matrix == nullptr || !std::isfinite(shift) ||
        !std::isfinite(scale) || scale <= 0.0 ||
        a_qq.row_count > static_cast<std::uint64_t>(std::numeric_limits<PetscInt>::max()) / 2u) {
        return false;
    }
    if (MatZeroEntries(matrix) != PETSC_SUCCESS) {
        return false;
    }
    const PetscInt base = static_cast<PetscInt>(a_qq.row_count);
    for (PetscInt row = 0; row < base; ++row) {
        for (std::uint32_t entry = a_qq.row_offsets[row]; entry < a_qq.row_offsets[row + 1]; ++entry) {
            const PetscInt column = static_cast<PetscInt>(a_qq.column_indices[entry]);
            const PetscScalar value = static_cast<PetscScalar>(scale * a_qq.values[entry]);
            if (MatSetValue(matrix, row, column, value, ADD_VALUES) != PETSC_SUCCESS ||
                MatSetValue(matrix, row + base, column + base, value, ADD_VALUES) != PETSC_SUCCESS) {
                return false;
            }
        }
        for (std::uint32_t entry = mass.row_offsets[row]; entry < mass.row_offsets[row + 1]; ++entry) {
            const PetscInt column = static_cast<PetscInt>(mass.column_indices[entry]);
            const PetscScalar value =
                static_cast<PetscScalar>(scale * shift * mass.values[entry]);
            if (MatSetValue(matrix, row, column + base, value, ADD_VALUES) != PETSC_SUCCESS ||
                MatSetValue(matrix, row + base, column, -value, ADD_VALUES) != PETSC_SUCCESS) {
                return false;
            }
        }
        if (MatSetValue(matrix, row, row, 0.0, ADD_VALUES) != PETSC_SUCCESS ||
            MatSetValue(matrix, row + base, row + base, 0.0, ADD_VALUES) != PETSC_SUCCESS) {
            return false;
        }
    }
    return MatAssemblyBegin(matrix, MAT_FINAL_ASSEMBLY) == PETSC_SUCCESS &&
        MatAssemblyEnd(matrix, MAT_FINAL_ASSEMBLY) == PETSC_SUCCESS;
}

struct GpuSchurContext {
    Mat a_qq = nullptr;
    Mat b_qq = nullptr;
    Mat a_qphi = nullptr;
    Mat a_phiq = nullptr;
    Mat poisson = nullptr;
    KSP poisson_ksp = nullptr;
    Vec phi_rhs = nullptr;
    Vec phi_solution = nullptr;
    Vec feedback = nullptr;
    PetscInt q_count = 0;
    PetscInt phi_count = 0;
    // All A-blocks used by the device Schur action are kept in the same
    // nondimensional scale as the outer PETSc operator, except for the
    // Poisson equation, which uses the mass scale so its scalar KSP is not
    // asked to resolve SI coefficients near 1e-18.  The raw B block is
    // retained separately for the independent physical residual check.
    double operator_matrix_scale = 1.0;
    double mass_matrix_scale = 1.0;
    std::uint64_t setup_h2d_transfer_count = 0;
    std::uint64_t operator_apply_count = 0;
    std::uint64_t poisson_solve_count = 0;
    std::uint64_t poisson_iteration_count = 0;
    HypreDevicePolicySnapshot hypre_device_policy{};
    bool convergence_callback_installed = false;
    char error_message[256]{};
};

struct GpuSplitContext {
    GpuSchurContext *schur = nullptr;
    Vec shell_template = nullptr;
    Vec q_real = nullptr;
    Vec q_imag = nullptr;
    Vec y_real = nullptr;
    Vec y_imag = nullptr;
    Vec phi_real = nullptr;
    Vec phi_imag = nullptr;
    IS real_is = nullptr;
    IS imag_is = nullptr;
    VecScatter real_scatter = nullptr;
    VecScatter imag_scatter = nullptr;
    double operator_scale = 1.0;
};

std::uint64_t next_solve_control_generation() noexcept
{
    static std::uint64_t generation = 0u;
    return ++generation;
}

std::uint32_t gpu_progress_count(PetscInt value) noexcept
{
    return static_cast<std::uint32_t>(std::min<std::uint64_t>(
        static_cast<std::uint64_t>(std::max<PetscInt>(0, value)),
        std::numeric_limits<std::uint32_t>::max()));
}

struct GpuSolveControl {
    // PETSc/SLEPc keep this address in persistent callback registrations.  The
    // current request's callable state is copied in only while the synchronous
    // solve is active and is cleared before the request returns.
    PoissonAirboxEigenBlockProblem callback_problem{};
    std::uint64_t generation = 0u;
    std::uint32_t monitor_iteration_count = 0;
    std::uint32_t last_converged_count = 0;
    double last_error_estimate = 0.0;
    std::chrono::steady_clock::time_point callback_started_at{};
    bool armed = false;
    bool cancel_poll_enabled = false;
    bool progress_enabled = false;
    bool cancellation_observed = false;

    void arm(const PoissonAirboxEigenBlockProblem &problem) noexcept
    {
        callback_problem = PoissonAirboxEigenBlockProblem{};
        callback_problem.residual_tolerance = problem.residual_tolerance;
        callback_problem.max_outer_iterations = problem.max_outer_iterations;
        callback_problem.max_linear_iterations = problem.max_linear_iterations;
        callback_problem.cancel_user_data = problem.cancel_user_data;
        callback_problem.cancel_requested = problem.cancel_requested;
        callback_problem.progress_user_data = problem.progress_user_data;
        callback_problem.progress_callback = problem.progress_callback;
        callback_problem.progress_window_phase = problem.progress_window_phase;
        callback_problem.progress_current_subwindow = problem.progress_current_subwindow;
        callback_problem.progress_total_subwindows = problem.progress_total_subwindows;
        callback_problem.progress_subwindow_elapsed_seconds = problem.progress_subwindow_elapsed_seconds;
        callback_problem.progress_window_elapsed_seconds = problem.progress_window_elapsed_seconds;
        callback_started_at = std::chrono::steady_clock::now();
        generation = next_solve_control_generation();
        monitor_iteration_count = 0u;
        last_converged_count = 0u;
        last_error_estimate = 0.0;
        cancellation_observed = false;
        cancel_poll_enabled = problem.cancel_requested != nullptr;
        progress_enabled = problem.progress_callback != nullptr;
        armed = true;
    }

    void disarm() noexcept
    {
        armed = false;
        cancel_poll_enabled = false;
        progress_enabled = false;
        callback_problem = PoissonAirboxEigenBlockProblem{};
    }
};

struct GpuSolveControlArm {
    GpuSolveControl *control = nullptr;

    ~GpuSolveControlArm()
    {
        if (control != nullptr) {
            control->disarm();
        }
    }
};

struct GpuKspConvergenceContext {
    GpuSolveControl *solve_control = nullptr;
    PoissonAirboxModalLinearSolverRole role = PoissonAirboxModalLinearSolverRole::unknown;
    void *default_context = nullptr;
    PoissonAirboxModalProgressThrottle progress_throttle{};
};

PetscErrorCode gpu_modal_ksp_convergence_test(
    KSP,
    PetscInt,
    PetscReal,
    KSPConvergedReason *,
    void *);

PetscErrorCode destroy_gpu_modal_ksp_convergence_context_value(
    GpuKspConvergenceContext *context)
{
    PetscFunctionBeginUser;
    if (context == nullptr) {
        PetscFunctionReturn(PETSC_SUCCESS);
    }
    PetscCall(KSPConvergedDefaultDestroy(&context->default_context));
    delete context;
    PetscFunctionReturn(PETSC_SUCCESS);
}

#if PETSC_VERSION_LT(3, 24, 0)
PetscErrorCode destroy_gpu_modal_ksp_convergence_context(void *raw_context)
{
    return destroy_gpu_modal_ksp_convergence_context_value(
        static_cast<GpuKspConvergenceContext *>(raw_context));
}
#else
PetscErrorCode destroy_gpu_modal_ksp_convergence_context(void **raw_context)
{
    if (raw_context == nullptr) {
        return PETSC_SUCCESS;
    }
    const PetscErrorCode status =
        destroy_gpu_modal_ksp_convergence_context_value(
            static_cast<GpuKspConvergenceContext *>(*raw_context));
    *raw_context = nullptr;
    return status;
}
#endif

PetscErrorCode install_gpu_modal_ksp_convergence_test(
    KSP ksp,
    GpuSolveControl *solve_control,
    PoissonAirboxModalLinearSolverRole role)
{
    PetscFunctionBeginUser;
    PetscCheck(ksp != nullptr && solve_control != nullptr,
               PETSC_COMM_SELF,
               PETSC_ERR_ARG_NULL,
               "missing GPU modal KSP convergence installation input");
    auto *context = new (std::nothrow) GpuKspConvergenceContext{};
    PetscCheck(context != nullptr,
               PETSC_COMM_SELF,
               PETSC_ERR_MEM,
               "failed to allocate GPU modal KSP convergence context");
    context->solve_control = solve_control;
    context->role = role;
    PetscErrorCode status = KSPConvergedDefaultCreate(&context->default_context);
    if (status == PETSC_SUCCESS) {
        status = KSPSetConvergenceTest(
            ksp,
            gpu_modal_ksp_convergence_test,
            context,
            destroy_gpu_modal_ksp_convergence_context);
    }
    if (status != PETSC_SUCCESS) {
        const PetscErrorCode destroy_status =
            destroy_gpu_modal_ksp_convergence_context_value(context);
        PetscFunctionReturn(
            status != PETSC_SUCCESS ? status : destroy_status);
    }
    PetscFunctionReturn(PETSC_SUCCESS);
}

bool gpu_modal_cancel_requested(const GpuSolveControl &control) noexcept
{
    return control.armed && control.cancel_poll_enabled &&
        poisson_airbox_modal_cancel_requested(control.callback_problem);
}

void gpu_modal_emit_progress(
    const GpuSolveControl &control,
    const char *solver_phase,
    std::uint32_t outer_iteration,
    std::uint32_t candidate_mode_count,
    std::uint32_t linear_iteration,
    double residual_relative,
    const char *stop_reason = nullptr,
    const PoissonAirboxModalLinearProgress *linear_progress = nullptr,
    std::uint32_t max_linear_iterations = 0u) noexcept
{
    if (!control.armed || !control.progress_enabled) {
        return;
    }
    auto progress = poisson_airbox_modal_progress_with_elapsed(
        control.callback_problem,
        std::chrono::duration<double>(
            std::chrono::steady_clock::now() - control.callback_started_at).count());
    if (linear_progress != nullptr) {
        progress.max_linear_iterations = max_linear_iterations;
    }
    poisson_airbox_modal_emit_progress(
        progress,
        solver_phase,
        "production_gpu",
        outer_iteration,
        candidate_mode_count,
        0,
        linear_iteration,
        residual_relative,
        stop_reason,
        linear_progress);
}

PetscErrorCode gpu_modal_ksp_convergence_test(
    KSP ksp,
    PetscInt iteration,
    PetscReal residual_norm,
    KSPConvergedReason *reason,
    void *raw_control)
{
    PetscFunctionBeginUser;
    auto *context = static_cast<GpuKspConvergenceContext *>(raw_control);
    PetscCheck(context != nullptr && context->solve_control != nullptr &&
                   context->default_context != nullptr,
               PETSC_COMM_SELF, PETSC_ERR_ARG_NULL,
               "missing GPU modal solve control");
    GpuSolveControl *control = context->solve_control;
    const auto emit_linear_progress = [&](const char *phase, const char *stop_reason) noexcept {
        if (!control->armed || !control->progress_enabled) {
            return;
        }
        const char *ksp_type = nullptr;
        if (KSPGetType(ksp, &ksp_type) != PETSC_SUCCESS) {
            ksp_type = nullptr;
        }
        PetscInt max_iterations = 0;
        if (KSPGetTolerances(ksp, nullptr, nullptr, nullptr, &max_iterations) != PETSC_SUCCESS) {
            max_iterations = 0;
        }
        const PoissonAirboxModalLinearProgress linear{
            context->role, ksp_type, gpu_progress_count(iteration),
            static_cast<double>(residual_norm)};
        gpu_modal_emit_progress(
            *control, phase, control->monitor_iteration_count,
            control->last_converged_count, linear.linear_iteration, 0.0,
            stop_reason, &linear, gpu_progress_count(max_iterations));
    };
    if (gpu_modal_cancel_requested(*control)) {
        if (reason != nullptr) {
            *reason = KSP_DIVERGED_USER;
        }
        emit_linear_progress("cancelling_shift_invert", "cancel_requested");
        PetscFunctionReturn(PETSC_SUCCESS);
    }
    PetscCall(KSPConvergedDefault(
        ksp, iteration, residual_norm, reason, context->default_context));
    if (!control->armed || !control->progress_enabled || (iteration & 7) != 0) {
        PetscFunctionReturn(PETSC_SUCCESS);
    }
    if (!context->progress_throttle.should_emit()) {
        PetscFunctionReturn(PETSC_SUCCESS);
    }
    emit_linear_progress("solving_shift_invert", nullptr);
    PetscFunctionReturn(PETSC_SUCCESS);
}

PetscErrorCode gpu_modal_eps_monitor(
    EPS,
    PetscInt iteration,
    PetscInt converged,
    PetscScalar[],
    PetscScalar[],
    PetscReal error_estimates[],
    PetscInt estimate_count,
    void *raw_control)
{
    PetscFunctionBeginUser;
    auto *control = static_cast<GpuSolveControl *>(raw_control);
    PetscCheck(control != nullptr,
               PETSC_COMM_SELF,
               PETSC_ERR_ARG_NULL,
               "missing GPU modal EPS monitor context");
    if (!control->armed) {
        PetscFunctionReturn(PETSC_SUCCESS);
    }
    control->monitor_iteration_count = gpu_progress_count(iteration);
    control->last_converged_count = gpu_progress_count(converged);
    if (error_estimates != nullptr && estimate_count > 0 &&
        std::isfinite(static_cast<double>(error_estimates[0]))) {
        control->last_error_estimate = static_cast<double>(error_estimates[0]);
    }
    gpu_modal_emit_progress(
        *control,
        "solving_eigensystem",
        control->monitor_iteration_count,
        control->last_converged_count,
        0,
        control->last_error_estimate);
    PetscFunctionReturn(PETSC_SUCCESS);
}

PetscErrorCode gpu_modal_eps_stopping_test(
    EPS eps,
    PetscInt iteration,
    PetscInt max_iterations,
    PetscInt converged,
    PetscInt requested,
    EPSConvergedReason *reason,
    void *raw_control)
{
    PetscFunctionBeginUser;
    auto *control = static_cast<GpuSolveControl *>(raw_control);
    PetscCheck(control != nullptr && reason != nullptr,
               PETSC_COMM_SELF,
               PETSC_ERR_ARG_NULL,
               "missing GPU modal EPS stopping context");
    PetscCall(EPSStoppingBasic(
        eps,
        iteration,
        max_iterations,
        converged,
        requested,
        reason,
        nullptr));
    if (gpu_modal_cancel_requested(*control)) {
        control->cancellation_observed = true;
        *reason = EPS_CONVERGED_USER;
        gpu_modal_emit_progress(
            *control,
            "cancelling_eigensystem",
            gpu_progress_count(iteration),
            gpu_progress_count(converged),
            0,
            control->last_error_estimate,
            "cancel_requested");
    }
    PetscFunctionReturn(PETSC_SUCCESS);
}

const char *gpu_eps_reason_name(EPSConvergedReason reason, bool cancelled) noexcept
{
    if (cancelled) {
        return "cancel_requested";
    }
    switch (reason) {
    case EPS_CONVERGED_TOL:
        return "converged_tolerance";
    case EPS_CONVERGED_USER:
        return "converged_user";
    case EPS_DIVERGED_ITS:
        return "diverged_max_iterations";
    case EPS_DIVERGED_BREAKDOWN:
        return "diverged_breakdown";
    case EPS_DIVERGED_SYMMETRY_LOST:
        return "diverged_symmetry_lost";
    case EPS_CONVERGED_ITERATING:
    default:
        return "unknown";
    }
}

bool destroy_schur_context(GpuSchurContext *context) noexcept
{
    if (context == nullptr) {
        return true;
    }
    if (!destroy_petsc_handle_checked(context->feedback, VecDestroy) ||
        !destroy_petsc_handle_checked(context->phi_solution, VecDestroy) ||
        !destroy_petsc_handle_checked(context->phi_rhs, VecDestroy) ||
        !destroy_petsc_handle_checked(context->poisson_ksp, KSPDestroy)) {
        return false;
    }
    context->convergence_callback_installed = false;
    return destroy_petsc_handle_checked(context->poisson, MatDestroy) &&
        destroy_petsc_handle_checked(context->a_phiq, MatDestroy) &&
        destroy_petsc_handle_checked(context->a_qphi, MatDestroy) &&
        destroy_petsc_handle_checked(context->b_qq, MatDestroy) &&
        destroy_petsc_handle_checked(context->a_qq, MatDestroy);
}

bool destroy_split_context(GpuSplitContext *context) noexcept
{
    if (context == nullptr) {
        return true;
    }
    return destroy_petsc_handle_checked(context->imag_scatter, VecScatterDestroy) &&
        destroy_petsc_handle_checked(context->real_scatter, VecScatterDestroy) &&
        destroy_petsc_handle_checked(context->imag_is, ISDestroy) &&
        destroy_petsc_handle_checked(context->real_is, ISDestroy) &&
        destroy_petsc_handle_checked(context->phi_imag, VecDestroy) &&
        destroy_petsc_handle_checked(context->phi_real, VecDestroy) &&
        destroy_petsc_handle_checked(context->y_imag, VecDestroy) &&
        destroy_petsc_handle_checked(context->y_real, VecDestroy) &&
        destroy_petsc_handle_checked(context->q_imag, VecDestroy) &&
        destroy_petsc_handle_checked(context->q_real, VecDestroy) &&
        destroy_petsc_handle_checked(context->shell_template, VecDestroy);
}

bool configure_schur_context(
    const PoissonAirboxEigenBlockProblem &problem,
    GpuSchurContext *context,
    double operator_matrix_scale,
    double mass_matrix_scale)
{
    if (context == nullptr || !std::isfinite(operator_matrix_scale) ||
        operator_matrix_scale <= 0.0 || !std::isfinite(mass_matrix_scale) ||
        mass_matrix_scale <= 0.0) {
        return false;
    }
    context->q_count = static_cast<PetscInt>(problem.q_dof_count);
    context->phi_count = static_cast<PetscInt>(problem.phi_dof_count);
    context->operator_matrix_scale = operator_matrix_scale;
    context->mass_matrix_scale = mass_matrix_scale;
    if (!problem.validation_only_adapter) {
        context->hypre_device_policy = configure_hypre_cuda_device_policy();
        if (!hypre_cuda_device_policy_is_available(context->hypre_device_policy)) {
            copy_message(
                context->error_message,
                sizeof(context->error_message),
                context->hypre_device_policy.failure_reason.empty()
                    ? kHypreCudaDevicePolicyUnavailable
                    : context->hypre_device_policy.failure_reason.c_str());
            return false;
        }
    }
    if (!create_cuda_csr_matrix(
            problem.A_qq,
            &context->a_qq,
            &context->setup_h2d_transfer_count) ||
        !create_cuda_csr_matrix(
            problem.B_qq,
            &context->b_qq,
            &context->setup_h2d_transfer_count) ||
        !create_cuda_csr_matrix(
            problem.A_qphi,
            &context->a_qphi,
            &context->setup_h2d_transfer_count) ||
        !create_cuda_csr_matrix(
            problem.A_phiq,
            &context->a_phiq,
            &context->setup_h2d_transfer_count) ||
        !create_cuda_csr_matrix(
            problem.A_phiphi,
            &context->poisson,
            &context->setup_h2d_transfer_count)) {
        return false;
    }
    // HYPRE's device preconditioner and the scalar Poisson solve are much
    // better conditioned in the same nondimensional scale as the outer
    // descriptor.  Keep B_qq raw for the independent physical residual.  The
    // q-side blocks use operator_matrix_scale while the scalar Poisson pair
    // uses mass_matrix_scale; their Schur product still has the operator
    // scale because (operator * mass / mass) = operator.  The split shell
    // therefore must not apply a second operator scale after apply_schur().
    if (MatScale(context->a_qq, operator_matrix_scale) != PETSC_SUCCESS ||
        MatScale(context->a_qphi, operator_matrix_scale) != PETSC_SUCCESS ||
        MatScale(context->a_phiq, mass_matrix_scale) != PETSC_SUCCESS ||
        MatScale(context->poisson, mass_matrix_scale) != PETSC_SUCCESS) {
        return false;
    }
    PC pc = nullptr;
    if (KSPCreate(PETSC_COMM_SELF, &context->poisson_ksp) != PETSC_SUCCESS ||
        KSPSetOperators(context->poisson_ksp, context->poisson, context->poisson) != PETSC_SUCCESS ||
        KSPSetType(
            context->poisson_ksp,
            problem.validation_only_adapter ? KSPPREONLY : KSPCG) != PETSC_SUCCESS ||
        KSPGetPC(context->poisson_ksp, &pc) != PETSC_SUCCESS ||
        (problem.validation_only_adapter
             ? PCSetType(pc, PCILU) != PETSC_SUCCESS ||
                 PCFactorSetMatSolverType(pc, MATSOLVERCUSPARSE) != PETSC_SUCCESS
             : context->phi_count == 1
                 ? PCSetType(pc, PCJACOBI) != PETSC_SUCCESS
                 : PCSetType(pc, PCHYPRE) != PETSC_SUCCESS ||
                     PCHYPRESetType(pc, "boomeramg") != PETSC_SUCCESS ||
                     !configure_gpu_boomeramg_options(pc)) ||
        KSPSetTolerances(
            context->poisson_ksp,
            poisson_inner_linear_tolerance(problem.residual_tolerance),
            1.0e-50,
            PETSC_DEFAULT,
            std::max<PetscInt>(256, static_cast<PetscInt>(problem.max_linear_iterations))) != PETSC_SUCCESS ||
        KSPSetUp(context->poisson_ksp) != PETSC_SUCCESS ||
        create_cuda_vector(context->phi_count, &context->phi_rhs) != PETSC_SUCCESS ||
        create_cuda_vector(context->phi_count, &context->phi_solution) != PETSC_SUCCESS ||
        create_cuda_vector(context->q_count, &context->feedback) != PETSC_SUCCESS) {
        return false;
    }
    return true;
}

// apply_schur runs twice per shell matvec; read the debug switch once per
// process instead of scanning the environment on every Poisson solve.
bool gpu_k0_petsc_debug_enabled() noexcept
{
    static const bool enabled =
        std::getenv("FULLMAG_FEM_GPU_K0_PETSC_DEBUG") != nullptr;
    return enabled;
}

PetscErrorCode apply_schur(GpuSchurContext *context, Vec q, Vec y, Vec phi_output = nullptr)
{
    PetscFunctionBeginUser;
    PetscCheck(context != nullptr, PETSC_COMM_SELF, PETSC_ERR_ARG_NULL,
               "missing GPU Schur context");
    ++context->operator_apply_count;
    PetscCall(MatMult(context->a_qq, q, y));
    PetscCall(MatMult(context->a_phiq, q, context->phi_rhs));
    PetscCall(VecScale(context->phi_rhs, -1.0));
    if (gpu_k0_petsc_debug_enabled()) {
        PetscReal rhs_norm = 0.0;
        (void)VecNorm(context->phi_rhs, NORM_2, &rhs_norm);
        std::fprintf(
            stderr,
            "GPU K0 Poisson RHS norm before solve: %.17g\n",
            static_cast<double>(rhs_norm));
    }
    // KSPSolve may converge immediately for a zero or tiny right-hand side.
    // Never let that path expose phi from the preceding persistent solve.
    PetscCall(VecSet(context->phi_solution, 0.0));
    PetscCall(KSPSolve(context->poisson_ksp, context->phi_rhs, context->phi_solution));
    if (gpu_k0_petsc_debug_enabled()) {
        PetscReal solution_norm = 0.0;
        (void)VecNorm(context->phi_solution, NORM_2, &solution_norm);
        std::fprintf(
            stderr,
            "GPU K0 Poisson solution norm after solve: %.17g\n",
            static_cast<double>(solution_norm));
    }
    ++context->poisson_solve_count;
    PetscInt poisson_iterations = 0;
    PetscCall(KSPGetIterationNumber(context->poisson_ksp, &poisson_iterations));
    if (poisson_iterations > 0) {
        context->poisson_iteration_count += static_cast<std::uint64_t>(poisson_iterations);
    }
    KSPConvergedReason reason = KSP_CONVERGED_ITERATING;
    PetscCall(KSPGetConvergedReason(context->poisson_ksp, &reason));
    if (gpu_k0_petsc_debug_enabled()) {
        PetscInt poisson_iterations_debug = 0;
        PetscReal poisson_residual_debug = 0.0;
        (void)KSPGetIterationNumber(context->poisson_ksp, &poisson_iterations_debug);
        (void)KSPGetResidualNorm(context->poisson_ksp, &poisson_residual_debug);
        std::fprintf(
            stderr,
            "GPU K0 Poisson KSP state: reason=%d iterations=%d residual=%.17g\n",
            static_cast<int>(reason),
            static_cast<int>(poisson_iterations_debug),
            static_cast<double>(poisson_residual_debug));
    }
    PetscCheck(reason > 0, PETSC_COMM_SELF, PETSC_ERR_NOT_CONVERGED,
               "GPU K0 Poisson solve did not converge");
    PetscCall(MatMult(context->a_qphi, context->phi_solution, context->feedback));
    PetscCall(VecAXPY(y, 1.0, context->feedback));
    if (phi_output != nullptr) {
        PetscCall(VecCopy(context->phi_solution, phi_output));
    }
    PetscFunctionReturn(PETSC_SUCCESS);
}

// The accepted-mode residual must be evaluated in the same device-resident
// block algebra as the eigensolver.  Keeping this workspace separate from the
// Schur context makes its lifetime explicit and lets every candidate reuse the
// same PETSc CUDA vectors without a host reconstruction.
struct DeviceModalResidualWorkspace {
    Vec a_qq_real = nullptr;
    Vec a_qq_imag = nullptr;
    Vec a_qphi_real = nullptr;
    Vec a_qphi_imag = nullptr;
    Vec b_qq_real = nullptr;
    Vec b_qq_imag = nullptr;
    Vec q_residual_real = nullptr;
    Vec q_residual_imag = nullptr;
    Vec a_phiq_real = nullptr;
    Vec a_phiq_imag = nullptr;
    Vec a_phiphi_real = nullptr;
    Vec a_phiphi_imag = nullptr;
    Vec phi_residual_real = nullptr;
    Vec phi_residual_imag = nullptr;
};

bool destroy_device_modal_residual_workspace(DeviceModalResidualWorkspace *workspace) noexcept
{
    if (workspace == nullptr) {
        return true;
    }
    return destroy_petsc_handle_checked(workspace->phi_residual_imag, VecDestroy) &&
        destroy_petsc_handle_checked(workspace->phi_residual_real, VecDestroy) &&
        destroy_petsc_handle_checked(workspace->a_phiphi_imag, VecDestroy) &&
        destroy_petsc_handle_checked(workspace->a_phiphi_real, VecDestroy) &&
        destroy_petsc_handle_checked(workspace->a_phiq_imag, VecDestroy) &&
        destroy_petsc_handle_checked(workspace->a_phiq_real, VecDestroy) &&
        destroy_petsc_handle_checked(workspace->q_residual_imag, VecDestroy) &&
        destroy_petsc_handle_checked(workspace->q_residual_real, VecDestroy) &&
        destroy_petsc_handle_checked(workspace->b_qq_imag, VecDestroy) &&
        destroy_petsc_handle_checked(workspace->b_qq_real, VecDestroy) &&
        destroy_petsc_handle_checked(workspace->a_qphi_imag, VecDestroy) &&
        destroy_petsc_handle_checked(workspace->a_qphi_real, VecDestroy) &&
        destroy_petsc_handle_checked(workspace->a_qq_imag, VecDestroy) &&
        destroy_petsc_handle_checked(workspace->a_qq_real, VecDestroy);
}

bool create_device_modal_residual_workspace(
    const GpuSplitContext *split,
    DeviceModalResidualWorkspace *workspace)
{
    if (split == nullptr || workspace == nullptr) {
        return false;
    }
    const PetscInt q_count = split->schur->q_count;
    const PetscInt phi_count = split->schur->phi_count;
    const bool created =
        create_cuda_vector(q_count, &workspace->a_qq_real) == PETSC_SUCCESS &&
        create_cuda_vector(q_count, &workspace->a_qq_imag) == PETSC_SUCCESS &&
        create_cuda_vector(q_count, &workspace->a_qphi_real) == PETSC_SUCCESS &&
        create_cuda_vector(q_count, &workspace->a_qphi_imag) == PETSC_SUCCESS &&
        create_cuda_vector(q_count, &workspace->b_qq_real) == PETSC_SUCCESS &&
        create_cuda_vector(q_count, &workspace->b_qq_imag) == PETSC_SUCCESS &&
        create_cuda_vector(q_count, &workspace->q_residual_real) == PETSC_SUCCESS &&
        create_cuda_vector(q_count, &workspace->q_residual_imag) == PETSC_SUCCESS &&
        create_cuda_vector(phi_count, &workspace->a_phiq_real) == PETSC_SUCCESS &&
        create_cuda_vector(phi_count, &workspace->a_phiq_imag) == PETSC_SUCCESS &&
        create_cuda_vector(phi_count, &workspace->a_phiphi_real) == PETSC_SUCCESS &&
        create_cuda_vector(phi_count, &workspace->a_phiphi_imag) == PETSC_SUCCESS &&
        create_cuda_vector(phi_count, &workspace->phi_residual_real) == PETSC_SUCCESS &&
        create_cuda_vector(phi_count, &workspace->phi_residual_imag) == PETSC_SUCCESS;
    if (!created) {
        if (!destroy_device_modal_residual_workspace(workspace)) {
            return false;
        }
    }
    return created;
}

PetscErrorCode complex_device_l2_norm(Vec real, Vec imag, double *out_norm)
{
    PetscReal real_norm = 0.0;
    PetscReal imag_norm = 0.0;
    PetscFunctionBeginUser;
    PetscCheck(out_norm != nullptr, PETSC_COMM_SELF, PETSC_ERR_ARG_NULL,
               "missing device complex norm output");
    PetscCall(VecNorm(real, NORM_2, &real_norm));
    PetscCall(VecNorm(imag, NORM_2, &imag_norm));
    *out_norm = std::hypot(static_cast<double>(real_norm), static_cast<double>(imag_norm));
    PetscFunctionReturn(PETSC_SUCCESS);
}

PetscErrorCode device_modal_residual_metrics(
    const PoissonAirboxEigenBlockProblem &problem,
    GpuSchurContext *schur,
    GpuSplitContext *split,
    DeviceModalResidualWorkspace *workspace,
    double omega,
    double slepc_reported_backward_error,
    PoissonAirboxModalResidualMetrics *out_metrics,
    double lambda_real = 0.0)
{
    PetscFunctionBeginUser;
    PetscCheck(schur != nullptr && split != nullptr && workspace != nullptr &&
                   out_metrics != nullptr,
               PETSC_COMM_SELF,
               PETSC_ERR_ARG_NULL,
               "missing device modal residual context");
    PetscCheck(string_equals(problem.gauge_policy, "none"), PETSC_COMM_SELF,
               PETSC_ERR_SUP, "device modal residual currently requires gauge_policy=none");
    const bool backward_unavailable = std::isnan(slepc_reported_backward_error);
    PetscCheck(std::isfinite(lambda_real) && std::isfinite(omega) &&
                   (backward_unavailable ||
                    (std::isfinite(slepc_reported_backward_error) &&
                     slepc_reported_backward_error >= 0.0)),
               PETSC_COMM_SELF,
               PETSC_ERR_ARG_OUTOFRANGE,
               "invalid device modal residual scalar");

    PetscCall(MatMult(schur->a_qq, split->q_real, workspace->a_qq_real));
    PetscCall(MatMult(schur->a_qq, split->q_imag, workspace->a_qq_imag));
    PetscCall(MatMult(schur->a_qphi, split->phi_real, workspace->a_qphi_real));
    PetscCall(MatMult(schur->a_qphi, split->phi_imag, workspace->a_qphi_imag));
    PetscCall(MatMult(schur->b_qq, split->q_real, workspace->b_qq_real));
    PetscCall(MatMult(schur->b_qq, split->q_imag, workspace->b_qq_imag));
    PetscCall(MatMult(schur->a_phiq, split->q_real, workspace->a_phiq_real));
    PetscCall(MatMult(schur->a_phiq, split->q_imag, workspace->a_phiq_imag));
    PetscCall(MatMult(schur->poisson, split->phi_real, workspace->a_phiphi_real));
    PetscCall(MatMult(schur->poisson, split->phi_imag, workspace->a_phiphi_imag));

    // The device Schur context stores all A blocks in the nondimensional
    // solver scale so HYPRE sees well-conditioned coefficients.  Convert the
    // A-side products back to physical units before combining them with the
    // raw B_qq products for the independent original-descriptor residual.
    PetscCheck(std::isfinite(schur->operator_matrix_scale) &&
                   schur->operator_matrix_scale > 0.0 &&
                   std::isfinite(schur->mass_matrix_scale) &&
                   schur->mass_matrix_scale > 0.0,
               PETSC_COMM_SELF,
               PETSC_ERR_ARG_OUTOFRANGE,
               "invalid GPU Schur matrix scales");
    const PetscScalar inverse_operator_scale = static_cast<PetscScalar>(
        1.0 / schur->operator_matrix_scale);
    const PetscScalar inverse_mass_scale = static_cast<PetscScalar>(
        1.0 / schur->mass_matrix_scale);
    PetscCall(VecScale(workspace->a_qq_real, inverse_operator_scale));
    PetscCall(VecScale(workspace->a_qq_imag, inverse_operator_scale));
    PetscCall(VecScale(workspace->a_qphi_real, inverse_operator_scale));
    PetscCall(VecScale(workspace->a_qphi_imag, inverse_operator_scale));
    PetscCall(VecScale(workspace->a_phiq_real, inverse_mass_scale));
    PetscCall(VecScale(workspace->a_phiq_imag, inverse_mass_scale));
    PetscCall(VecScale(workspace->a_phiphi_real, inverse_mass_scale));
    PetscCall(VecScale(workspace->a_phiphi_imag, inverse_mass_scale));

    // lambda = lambda_real + i*omega for the public exp(+i omega t) convention:
    // -lambda B(qr+i qi) = (-lambda_real B qr + omega B qi) + i*(-lambda_real B qi - omega B qr).
    PetscCall(VecCopy(workspace->a_qq_real, workspace->q_residual_real));
    PetscCall(VecAXPY(workspace->q_residual_real, 1.0, workspace->a_qphi_real));
    if (lambda_real != 0.0) {
        PetscCall(VecAXPY(workspace->q_residual_real, -lambda_real, workspace->b_qq_real));
    }
    PetscCall(VecAXPY(workspace->q_residual_real, omega, workspace->b_qq_imag));
    PetscCall(VecCopy(workspace->a_qq_imag, workspace->q_residual_imag));
    PetscCall(VecAXPY(workspace->q_residual_imag, 1.0, workspace->a_qphi_imag));
    if (lambda_real != 0.0) {
        PetscCall(VecAXPY(workspace->q_residual_imag, -lambda_real, workspace->b_qq_imag));
    }
    PetscCall(VecAXPY(workspace->q_residual_imag, -omega, workspace->b_qq_real));

    PetscCall(VecCopy(workspace->a_phiq_real, workspace->phi_residual_real));
    PetscCall(VecAXPY(workspace->phi_residual_real, 1.0, workspace->a_phiphi_real));
    PetscCall(VecCopy(workspace->a_phiq_imag, workspace->phi_residual_imag));
    PetscCall(VecAXPY(workspace->phi_residual_imag, 1.0, workspace->a_phiphi_imag));

    double a_qq_norm = 0.0;
    double a_qphi_norm = 0.0;
    double b_qq_norm = 0.0;
    double q_residual_norm = 0.0;
    double phi_residual_norm = 0.0;
    double a_phiq_norm = 0.0;
    double a_phiphi_norm = 0.0;
    PetscCall(complex_device_l2_norm(
        workspace->a_qq_real, workspace->a_qq_imag, &a_qq_norm));
    PetscCall(complex_device_l2_norm(
        workspace->a_qphi_real, workspace->a_qphi_imag, &a_qphi_norm));
    PetscCall(complex_device_l2_norm(
        workspace->b_qq_real, workspace->b_qq_imag, &b_qq_norm));
    PetscCall(complex_device_l2_norm(
        workspace->q_residual_real, workspace->q_residual_imag, &q_residual_norm));
    PetscCall(complex_device_l2_norm(
        workspace->phi_residual_real, workspace->phi_residual_imag, &phi_residual_norm));
    PetscCall(complex_device_l2_norm(
        workspace->a_phiq_real, workspace->a_phiq_imag, &a_phiq_norm));
    PetscCall(complex_device_l2_norm(
        workspace->a_phiphi_real, workspace->a_phiphi_imag, &a_phiphi_norm));

    const double lambda_abs = std::hypot(lambda_real, omega);
    const double q_relative = q_residual_norm /
        (a_qq_norm + a_qphi_norm + lambda_abs * b_qq_norm + 1.0e-30);
    const double phi_relative = phi_residual_norm /
        (a_phiq_norm + a_phiphi_norm + 1.0e-30);
    out_metrics->slepc_reported_backward_error = slepc_reported_backward_error;
    out_metrics->reconstructed_full_descriptor_backward_error =
        std::max(q_relative, phi_relative);
    out_metrics->magnetic_block_backward_error = q_relative;
    out_metrics->poisson_block_backward_error = phi_relative;
    out_metrics->gauge_constraint_backward_error = 0.0;
    out_metrics->gauge_mean_abs = 0.0;
    if (std::isnan(slepc_reported_backward_error)) {
        out_metrics->reconstruction_vs_slepc_ratio =
            std::numeric_limits<double>::quiet_NaN();
    } else if (slepc_reported_backward_error > 0.0) {
        out_metrics->reconstruction_vs_slepc_ratio = std::min(
            out_metrics->reconstructed_full_descriptor_backward_error /
                slepc_reported_backward_error,
            std::numeric_limits<double>::max());
    } else {
        out_metrics->reconstruction_vs_slepc_ratio =
            out_metrics->reconstructed_full_descriptor_backward_error == 0.0
                ? 1.0
                : std::numeric_limits<double>::max();
    }
    PetscCheck(std::isfinite(out_metrics->reconstructed_full_descriptor_backward_error) &&
                   (std::isnan(slepc_reported_backward_error) ||
                    std::isfinite(out_metrics->reconstruction_vs_slepc_ratio)) &&
                   std::isfinite(out_metrics->magnetic_block_backward_error) &&
                   std::isfinite(out_metrics->poisson_block_backward_error),
               PETSC_COMM_SELF,
               PETSC_ERR_FP,
               "device modal residual is non-finite");
    PetscFunctionReturn(PETSC_SUCCESS);
}

bool configure_split_context(GpuSchurContext *schur, GpuSplitContext *context)
{
    context->schur = schur;
    const PetscInt n = schur->q_count;
    if (create_cuda_vector(2 * n, &context->shell_template) != PETSC_SUCCESS ||
        create_cuda_vector(n, &context->q_real) != PETSC_SUCCESS ||
        create_cuda_vector(n, &context->q_imag) != PETSC_SUCCESS ||
        create_cuda_vector(n, &context->y_real) != PETSC_SUCCESS ||
        create_cuda_vector(n, &context->y_imag) != PETSC_SUCCESS ||
        create_cuda_vector(schur->phi_count, &context->phi_real) != PETSC_SUCCESS ||
        create_cuda_vector(schur->phi_count, &context->phi_imag) != PETSC_SUCCESS ||
        ISCreateStride(PETSC_COMM_SELF, n, 0, 1, &context->real_is) != PETSC_SUCCESS ||
        ISCreateStride(PETSC_COMM_SELF, n, n, 1, &context->imag_is) != PETSC_SUCCESS ||
        VecScatterCreate(
            context->shell_template,
            context->real_is,
            context->q_real,
            nullptr,
            &context->real_scatter) != PETSC_SUCCESS ||
        VecScatterCreate(
            context->shell_template,
            context->imag_is,
            context->q_imag,
            nullptr,
            &context->imag_scatter) != PETSC_SUCCESS) {
        return false;
    }
    return true;
}

struct GpuOperatorIdentity {
    std::string mesh_generation_identity;
    std::string equilibrium_digest;
    std::string bias_field_sample_signature;
    std::string boundary_gauge_digest;
    std::string operator_input_digest;
    std::uint64_t validation_content_signature = 0u;
    std::uint64_t aggregate = 0u;
    bool canonical_shared_domain_identity = false;
};

GpuOperatorIdentity modal_operator_identity(
    const PoissonAirboxEigenBlockProblem &problem);

struct GpuSolverObjectIds {
    PetscObjectId shell = 0;
    PetscObjectId mass = 0;
    PetscObjectId preconditioner = 0;
    PetscObjectId eps = 0;
    PetscObjectId st = 0;
    PetscObjectId ksp = 0;
    PetscObjectId pc = 0;
    PetscObjectId basis = 0;
    PetscObjectId xr = 0;
    PetscObjectId xi = 0;
    PetscObjectId residual_workspace = 0;
    bool valid = false;
};

struct GpuSolverState {
    Mat shell = nullptr;
    Mat mass = nullptr;
    Mat preconditioner = nullptr;
    Mat materialized_operator = nullptr;
    EPS eps = nullptr;
    ST st = nullptr;
    KSP st_ksp = nullptr;
    PC st_pc = nullptr;
    BV basis = nullptr;
    Vec xr = nullptr;
    Vec xi = nullptr;
    PetscInt dimension = 0;
    PetscInt nev_capacity = 0;
    PetscInt ncv_capacity = 0;
    double mass_scale = 1.0;
    double angular_frequency_scale = 1.0;
    double operator_scale = 1.0;
    double target_eigenvalue = 0.0;
    double target_omega = 0.0;
    std::array<std::uint8_t, 32> target_key_sha256{};
    std::uint64_t generation = 0u;
    GpuSolverObjectIds last_successful_object_ids{};
    bool exact_shifted_preconditioner = false;
    bool materialized_eigensolver_operator = false;
    bool convergence_callbacks_installed = false;
    bool is_non_hermitian = false;
    bool used_cudss_mtype_general = false;
    std::uint32_t cudss_matrix_type_code = FULLMAG_FEM_CUDSS_MTYPE_NONE;
    std::uint32_t cudss_matrix_view_code = FULLMAG_FEM_CUDSS_MVIEW_NONE;
#if FULLMAG_FEM_CUDSS_SHIFT_ENABLED
    cudaStream_t non_hermitian_stream = nullptr;
    std::unique_ptr<gpu::CudssModalShift> non_hermitian_cudss_shift{};
    std::uint64_t non_hermitian_q_dof_count = 0u;
    std::uint64_t non_hermitian_phi_dof_count = 0u;
#endif
    bool ready = false;
};

struct GpuPersistenceSnapshot {
    std::uint64_t operator_context_generation = 0u;
    std::uint64_t solver_context_generation = 0u;
    std::uint64_t solve_control_generation = 0u;
    std::uint32_t reuse_mask = 0u;
    const char *invalidation_reason = "not_started";
    bool operator_context_reused = false;
    bool solver_context_reused = false;
    bool public_petsc_object_ids_reused = false;
    bool persistence_verified = false;
};

constexpr std::uint32_t kReuseShell = 1u << 0u;
constexpr std::uint32_t kReuseMass = 1u << 1u;
constexpr std::uint32_t kReusePreconditioner = 1u << 2u;
constexpr std::uint32_t kReuseEps = 1u << 3u;
constexpr std::uint32_t kReuseSt = 1u << 4u;
constexpr std::uint32_t kReuseKsp = 1u << 5u;
constexpr std::uint32_t kReusePc = 1u << 6u;
constexpr std::uint32_t kReuseBasis = 1u << 7u;
constexpr std::uint32_t kReuseSolutionVectors = 1u << 8u;
constexpr std::uint32_t kReuseResidualWorkspace = 1u << 9u;

GpuPersistenceSnapshot &latest_persistence_snapshot() noexcept
{
    static GpuPersistenceSnapshot snapshot{};
    return snapshot;
}

std::uint64_t next_operator_context_generation() noexcept
{
    static std::uint64_t generation = 0u;
    return ++generation;
}

std::uint64_t next_solver_context_generation() noexcept
{
    static std::uint64_t generation = 0u;
    return ++generation;
}

bool destroy_gpu_solver_state(GpuSolverState *state) noexcept
{
    if (state == nullptr) {
        return true;
    }
    if (!destroy_petsc_handle_checked(state->xi, VecDestroy) ||
        !destroy_petsc_handle_checked(state->xr, VecDestroy) ||
        !destroy_petsc_handle_checked(state->eps, EPSDestroy)) {
        return false;
    }
    // These are borrowed handles owned by EPS. Clear them only after EPS has
    // been destroyed successfully; on failure retain the whole owner graph.
    state->basis = nullptr;
    state->st_pc = nullptr;
    state->st_ksp = nullptr;
    state->st = nullptr;
    if (!destroy_petsc_handle_checked(state->materialized_operator, MatDestroy) ||
        !destroy_petsc_handle_checked(state->preconditioner, MatDestroy) ||
        !destroy_petsc_handle_checked(state->mass, MatDestroy) ||
        !destroy_petsc_handle_checked(state->shell, MatDestroy)) {
        return false;
    }
#if FULLMAG_FEM_CUDSS_SHIFT_ENABLED
    if (state->non_hermitian_cudss_shift != nullptr) {
        state->non_hermitian_cudss_shift.reset();
    }
    if (state->non_hermitian_stream != nullptr) {
        (void)cudaStreamDestroy(state->non_hermitian_stream);
        state->non_hermitian_stream = nullptr;
    }
#endif
    *state = GpuSolverState{};
    return true;
}

struct GpuPersistentContext {
    GpuSolveControl solve_control{};
    GpuSchurContext schur{};
    GpuSplitContext split{};
    // Modal candidate extraction and full descriptor residual checks run after
    // SLEPc returns a batch of vectors.  Keep their CUDA vectors attached to
    // the exact operator context so repeated solves/window sub-solves do not
    // allocate device storage in the extraction loop.
    DeviceModalResidualWorkspace residual_workspace{};
    Vec action_probe = nullptr;
    Vec mass_action_probe = nullptr;
    Vec residual_probe = nullptr;
    GpuSolverState solver{};
    GpuOperatorIdentity identity{};
    std::uint64_t operator_signature = 0;
    std::uint64_t operator_generation = 0u;
    std::array<std::uint8_t, 32> operator_key_sha256{};
    std::array<std::uint8_t, 32> stage_session_sha256{};
    std::uint64_t stage_owner_token = 0u;
};

struct ModalGpuNativeScopeState {
    std::uint64_t token = 0u;
    std::array<std::uint8_t, 32> session_context_sha256{};
    std::array<std::uint8_t, 32> operator_key_sha256{};
    std::uint64_t operator_state_generation = 0u;
    std::uint64_t target_state_generation = 0u;
    std::uint64_t operator_reuse_count = 0u;
    std::uint64_t target_rebuild_count = 0u;
    std::uint64_t subsolve_count = 0u;
    bool gpu_context_acquired = false;
    bool operator_key_seen = false;
    bool operator_identity_consistent = true;
    bool target_schedule_valid = true;
    CanonicalDigestBuilder target_schedule_digest{"modal_gpu_native_target_schedule.v1"};
};

thread_local std::unique_ptr<ModalGpuNativeScopeState> active_modal_gpu_native_scope{};
std::atomic<std::uint64_t> g_modal_gpu_native_scope_token{1u};

bool destroy_gpu_persistent_context_resources_locked(GpuPersistentContext *context) noexcept
{
    if (context == nullptr) {
        return true;
    }
    context->solve_control.disarm();
    return destroy_gpu_solver_state(&context->solver) &&
        destroy_petsc_handle_checked(context->residual_probe, VecDestroy) &&
        destroy_petsc_handle_checked(context->mass_action_probe, VecDestroy) &&
        destroy_petsc_handle_checked(context->action_probe, VecDestroy) &&
        destroy_device_modal_residual_workspace(&context->residual_workspace) &&
        destroy_split_context(&context->split) &&
        destroy_schur_context(&context->schur);
}

bool capture_gpu_solver_object_ids(
    const GpuPersistentContext &persistent,
    GpuSolverObjectIds *ids) noexcept
{
    const GpuSolverState &state = persistent.solver;
    if (ids == nullptr || state.shell == nullptr || state.mass == nullptr ||
        (!state.is_non_hermitian && state.preconditioner == nullptr) ||
        state.eps == nullptr ||
        state.st == nullptr || state.st_ksp == nullptr || state.st_pc == nullptr ||
        state.basis == nullptr || state.xr == nullptr || state.xi == nullptr ||
        persistent.residual_workspace.a_qq_real == nullptr) {
        return false;
    }
    GpuSolverObjectIds captured{};
    const bool pc_mat_ok = state.preconditioner == nullptr
        ? (captured.preconditioner = 0, true)
        : (PetscObjectGetId(
               reinterpret_cast<PetscObject>(state.preconditioner),
               &captured.preconditioner) == PETSC_SUCCESS);
    const bool ok =
        PetscObjectGetId(
            reinterpret_cast<PetscObject>(state.shell), &captured.shell) == PETSC_SUCCESS &&
        PetscObjectGetId(
            reinterpret_cast<PetscObject>(state.mass), &captured.mass) == PETSC_SUCCESS &&
        pc_mat_ok &&
        PetscObjectGetId(
            reinterpret_cast<PetscObject>(state.eps), &captured.eps) == PETSC_SUCCESS &&
        PetscObjectGetId(
            reinterpret_cast<PetscObject>(state.st), &captured.st) == PETSC_SUCCESS &&
        PetscObjectGetId(
            reinterpret_cast<PetscObject>(state.st_ksp), &captured.ksp) == PETSC_SUCCESS &&
        PetscObjectGetId(
            reinterpret_cast<PetscObject>(state.st_pc), &captured.pc) == PETSC_SUCCESS &&
        PetscObjectGetId(
            reinterpret_cast<PetscObject>(state.basis), &captured.basis) == PETSC_SUCCESS &&
        PetscObjectGetId(
            reinterpret_cast<PetscObject>(state.xr), &captured.xr) == PETSC_SUCCESS &&
        PetscObjectGetId(
            reinterpret_cast<PetscObject>(state.xi), &captured.xi) == PETSC_SUCCESS &&
        PetscObjectGetId(
            reinterpret_cast<PetscObject>(
                persistent.residual_workspace.a_qq_real),
            &captured.residual_workspace) == PETSC_SUCCESS;
    if (!ok) {
        return false;
    }
    captured.valid = true;
    *ids = captured;
    return true;
}

std::uint32_t gpu_solver_object_reuse_mask(
    const GpuSolverObjectIds &previous,
    const GpuSolverObjectIds &current) noexcept
{
    if (!previous.valid || !current.valid) {
        return 0u;
    }
    std::uint32_t mask = 0u;
    if (previous.shell == current.shell) mask |= kReuseShell;
    if (previous.mass == current.mass) mask |= kReuseMass;
    if (previous.preconditioner == current.preconditioner) {
        mask |= kReusePreconditioner;
    }
    if (previous.eps == current.eps) mask |= kReuseEps;
    if (previous.st == current.st) mask |= kReuseSt;
    if (previous.ksp == current.ksp) mask |= kReuseKsp;
    if (previous.pc == current.pc) mask |= kReusePc;
    if (previous.basis == current.basis) mask |= kReuseBasis;
    if (previous.xr == current.xr && previous.xi == current.xi) {
        mask |= kReuseSolutionVectors;
    }
    if (previous.residual_workspace == current.residual_workspace) {
        mask |= kReuseResidualWorkspace;
    }
    return mask;
}

bool same_gpu_solver_object_graph(
    const GpuSolverObjectIds &previous,
    const GpuSolverObjectIds &current) noexcept
{
    return previous.valid && current.valid &&
        previous.shell == current.shell &&
        previous.mass == current.mass &&
        previous.preconditioner == current.preconditioner &&
        previous.eps == current.eps &&
        previous.st == current.st &&
        previous.ksp == current.ksp &&
        previous.pc == current.pc &&
        previous.basis == current.basis &&
        previous.xr == current.xr &&
        previous.xi == current.xi &&
        previous.residual_workspace == current.residual_workspace;
}

bool decode_sha256_hex(
    const char *hex,
    std::array<std::uint8_t, 32> *out) noexcept
{
    if (hex == nullptr || out == nullptr || std::strlen(hex) != 64u) {
        return false;
    }
    const auto nibble = [](char value) noexcept -> int {
        if (value >= '0' && value <= '9') return value - '0';
        if (value >= 'a' && value <= 'f') return value - 'a' + 10;
        if (value >= 'A' && value <= 'F') return value - 'A' + 10;
        return -1;
    };
    for (std::size_t index = 0u; index < out->size(); ++index) {
        const int high = nibble(hex[2u * index]);
        const int low = nibble(hex[2u * index + 1u]);
        if (high < 0 || low < 0) {
            *out = {};
            return false;
        }
        (*out)[index] = static_cast<std::uint8_t>((high << 4) | low);
    }
    return true;
}

bool gpu_object_graph_digest(
    const GpuSolverObjectIds &ids,
    std::uint64_t dimension,
    const char *shell_type,
    const char *matrix_type,
    const char *vector_type,
    const char *shell_vector_type,
    const char *basis_vector_type,
    const char *slepc_bv_type,
    const char *eps_type,
    const char *st_type,
    const char *ksp_type,
    const char *poisson_pc_type,
    const char *shift_pc_type,
    std::array<std::uint8_t, 32> *out) noexcept
{
    if (!ids.valid || dimension == 0u || shell_type == nullptr ||
        matrix_type == nullptr || vector_type == nullptr ||
        shell_vector_type == nullptr || basis_vector_type == nullptr ||
        slepc_bv_type == nullptr ||
        eps_type == nullptr || st_type == nullptr || ksp_type == nullptr ||
        poisson_pc_type == nullptr || shift_pc_type == nullptr || out == nullptr) {
        return false;
    }
    try {
        CanonicalDigestBuilder digest("petsc_slepc_gpu_modal_object_graph.v1");
        digest.add_u64("dimension", dimension);
        digest.add_u64("shell_id", static_cast<std::uint64_t>(ids.shell));
        digest.add_u64("mass_id", static_cast<std::uint64_t>(ids.mass));
        digest.add_u64("preconditioner_id", static_cast<std::uint64_t>(ids.preconditioner));
        digest.add_u64("eps_id", static_cast<std::uint64_t>(ids.eps));
        digest.add_u64("st_id", static_cast<std::uint64_t>(ids.st));
        digest.add_u64("ksp_id", static_cast<std::uint64_t>(ids.ksp));
        digest.add_u64("pc_id", static_cast<std::uint64_t>(ids.pc));
        digest.add_u64("basis_id", static_cast<std::uint64_t>(ids.basis));
        digest.add_u64("xr_id", static_cast<std::uint64_t>(ids.xr));
        digest.add_u64("xi_id", static_cast<std::uint64_t>(ids.xi));
        digest.add_u64(
            "residual_workspace_id",
            static_cast<std::uint64_t>(ids.residual_workspace));
        digest.add_string("shell_type", shell_type);
        digest.add_string("matrix_type", matrix_type);
        digest.add_string("vector_type", vector_type);
        digest.add_string("shell_vector_type", shell_vector_type);
        digest.add_string("basis_vector_type", basis_vector_type);
        digest.add_string("slepc_bv_type", slepc_bv_type);
        digest.add_string("eps_type", eps_type);
        digest.add_string("st_type", st_type);
        digest.add_string("ksp_type", ksp_type);
        digest.add_string("poisson_pc_type", poisson_pc_type);
        digest.add_string("shift_pc_type", shift_pc_type);
        const std::string hash = digest.sha256_hex();
        return hash.size() == 64u && decode_sha256_hex(hash.c_str(), out);
    } catch (...) {
        *out = {};
        return false;
    }
}

bool digest_builder_to_sha256(
    const CanonicalDigestBuilder &digest,
    std::array<std::uint8_t, 32> *out) noexcept
{
    if (out == nullptr) return false;
    try {
        const std::string hash = digest.sha256_hex();
        return hash.size() == 64u && decode_sha256_hex(hash.c_str(), out);
    } catch (...) {
        *out = {};
        return false;
    }
}

void add_csr_shape(
    CanonicalDigestBuilder *digest,
    std::string_view name,
    const CsrMatrixView &matrix)
{
    if (digest == nullptr) return;
    std::string field(name.data(), name.size());
    field += ".rows";
    digest->add_u64(field, matrix.row_count);
    field.assign(name.data(), name.size());
    field += ".columns";
    digest->add_u64(field, matrix.column_count);
    field.assign(name.data(), name.size());
    field += ".row_offsets_len";
    digest->add_u64(field, matrix.row_offsets_len);
    field.assign(name.data(), name.size());
    field += ".column_indices_len";
    digest->add_u64(field, matrix.column_indices_len);
    field.assign(name.data(), name.size());
    field += ".values_len";
    digest->add_u64(field, matrix.values_len);
}

bool modal_gpu_operator_key_sha256(
    const PoissonAirboxEigenBlockProblem &problem,
    std::array<std::uint8_t, 32> *out) noexcept
{
    if (out == nullptr) return false;
    *out = {};
    try {
        const GpuOperatorIdentity identity = modal_operator_identity(problem);
        if (!identity.canonical_shared_domain_identity &&
            identity.validation_content_signature == 0u) {
            return false;
        }
        CanonicalDigestBuilder digest("modal_gpu_operator_key.v1");
        digest.add_u64("q_dof_count", problem.q_dof_count);
        digest.add_u64("phi_dof_count", problem.phi_dof_count);
        if (problem.potential_order > 1u || problem.magnetization_order > 1u) {
            digest.add_u64("magnetization_order", problem.magnetization_order);
            digest.add_u64("potential_order", problem.potential_order);
        }
        digest.add_string(
            "mesh_generation_identity",
            identity.mesh_generation_identity);
        digest.add_string("equilibrium_digest", identity.equilibrium_digest);
        digest.add_string(
            "bias_field_sample_signature",
            identity.bias_field_sample_signature);
        digest.add_string("boundary_gauge_digest", identity.boundary_gauge_digest);
        digest.add_string("operator_input_digest", identity.operator_input_digest);
        digest.add_u64(
            "validation_content_signature",
            identity.validation_content_signature);
        digest.add_string("demag_kind", problem.demag_kind != nullptr
            ? problem.demag_kind
            : "");
        digest.add_string("assembly_kind", problem.assembly_kind != nullptr
            ? problem.assembly_kind
            : "");
        digest.add_string("outer_boundary_kind", problem.outer_boundary_kind != nullptr
            ? problem.outer_boundary_kind
            : "");
        digest.add_double("robin_beta", problem.robin_beta);
        digest.add_string("gauge_policy", problem.gauge_policy != nullptr
            ? problem.gauge_policy
            : "");
        digest.add_string("gauge_reason", problem.gauge_reason != nullptr
            ? problem.gauge_reason
            : "");
        digest.add_u64("magnetic_pair_count", problem.magnetic_pair_count);
        digest.add_u64("airbox_pair_count", problem.airbox_pair_count);
        digest.add_string(
            "periodic_mesh_certificate_schema",
            problem.periodic_mesh_certificate_schema != nullptr
                ? problem.periodic_mesh_certificate_schema
                : "");
        digest.add_u64("k0_only", problem.k0_only);
        digest.add_u64("alpha_zero_required", problem.alpha_zero_required);
        digest.add_u64("non_hermitian", is_non_hermitian_gpu_problem(problem) ? 1u : 0u);
        digest.add_u64(
            "symmetric_mesh_certificate_required",
            problem.symmetric_mesh_certificate_required);
        digest.add_u64(
            "periodic_mesh_certificate_required",
            problem.periodic_mesh_certificate_required);
        digest.add_u64("real_fem_blocks", problem.real_fem_blocks);
        digest.add_u64("production_shared_domain", problem.production_shared_domain);
        digest.add_u64("validation_only_adapter", problem.validation_only_adapter);
        add_csr_shape(&digest, "A_qq", problem.A_qq);
        add_csr_shape(&digest, "A_qphi", problem.A_qphi);
        add_csr_shape(&digest, "A_phiq", problem.A_phiq);
        add_csr_shape(&digest, "A_phiphi", problem.A_phiphi);
        add_csr_shape(&digest, "B_qq", problem.B_qq);
        digest.add_u64("phi_mean_weights_count", problem.phi_mean_weights_count);
        digest.add_u64("petsc_scalar_size", sizeof(PetscScalar));
        digest.add_u64("petsc_real_size", sizeof(PetscReal));
        return digest_builder_to_sha256(digest, out);
    } catch (...) {
        *out = {};
        return false;
    }
}

bool modal_gpu_target_key_sha256(
    const PoissonAirboxEigenBlockProblem &problem,
    std::array<std::uint8_t, 32> *out) noexcept
{
    if (out == nullptr) return false;
    *out = {};
    try {
        CanonicalDigestBuilder digest("modal_gpu_actual_target_key.v1");
        digest.add_string("target_kind", problem.target_kind != nullptr
            ? problem.target_kind
            : "");
        digest.add_double("target_frequency_hz", problem.target_frequency_hz);
        digest.add_double("frequency_min_hz", problem.frequency_min_hz);
        digest.add_double("frequency_max_hz", problem.frequency_max_hz);
        digest.add_double(
            "expected_reference_frequency_hz",
            problem.expected_reference_frequency_hz);
        digest.add_double("residual_tolerance", problem.residual_tolerance);
        digest.add_u64("requested_mode_count", problem.requested_mode_count);
        digest.add_u64("max_outer_iterations", problem.max_outer_iterations);
        digest.add_u64("max_linear_iterations", problem.max_linear_iterations);
        digest.add_string("solver_adapter", problem.solver_adapter != nullptr
            ? problem.solver_adapter
            : "");
        digest.add_u64(
            "retain_window_discovery_pool",
            problem.retain_window_discovery_pool);
        digest.add_string("eigenvalue_convention", problem.eigenvalue_convention != nullptr
            ? problem.eigenvalue_convention
            : "");
        digest.add_string("phasor_convention", problem.phasor_convention != nullptr
            ? problem.phasor_convention
            : "");
        return digest_builder_to_sha256(digest, out);
    } catch (...) {
        *out = {};
        return false;
    }
}

void observe_modal_gpu_native_subsolve(
    const PoissonAirboxEigenBlockProblem &problem,
    const GpuPersistentContext &persistent,
    const std::array<std::uint8_t, 32> &target_key_sha256,
    std::uint64_t target_generation,
    bool operator_context_reused) noexcept
{
    ModalGpuNativeScopeState *scope = active_modal_gpu_native_scope.get();
    if (scope == nullptr) return;
    if (scope->token == 0u || persistent.stage_owner_token != scope->token ||
        persistent.stage_session_sha256 != scope->session_context_sha256) {
        scope->operator_identity_consistent = false;
        scope->target_schedule_valid = false;
        return;
    }
    std::array<std::uint8_t, 32> actual_operator_key{};
    if (!modal_gpu_operator_key_sha256(problem, &actual_operator_key) ||
        actual_operator_key != persistent.operator_key_sha256) {
        scope->operator_identity_consistent = false;
    } else if (!scope->operator_key_seen) {
        scope->operator_key_sha256 = actual_operator_key;
        scope->operator_state_generation = persistent.operator_generation;
        scope->operator_key_seen = true;
    } else if (scope->operator_key_sha256 != actual_operator_key) {
        scope->operator_identity_consistent = false;
    }
    if (target_generation == 0u || scope->subsolve_count >= 65536u ||
        std::all_of(
            target_key_sha256.begin(),
            target_key_sha256.end(),
            [](std::uint8_t byte) { return byte == 0u; })) {
        scope->target_schedule_valid = false;
        return;
    }
    try {
        scope->target_schedule_digest.add_u64("subsolve_index", scope->subsolve_count);
        scope->target_schedule_digest.add_bytes(
            "target_key_sha256",
            target_key_sha256.data(),
            target_key_sha256.size());
        scope->target_schedule_digest.add_u64(
            "target_state_generation",
            target_generation);
        if (scope->target_state_generation != target_generation) {
            ++scope->target_rebuild_count;
        }
        scope->target_state_generation = target_generation;
        scope->operator_reuse_count += operator_context_reused ? 1u : 0u;
        ++scope->subsolve_count;
    } catch (...) {
        scope->target_schedule_valid = false;
    }
}

void capture_gpu_device_identity(
    ModalGpuExecutionAttestation *attestation) noexcept
{
    if (attestation == nullptr) {
        return;
    }
#if FULLMAG_HAS_CUDA_RUNTIME
    int device = -1;
    cudaDeviceProp properties{};
    int driver_version = 0;
    int runtime_version = 0;
    if (cudaGetDevice(&device) != cudaSuccess || device < 0 ||
        cudaGetDeviceProperties(&properties, device) != cudaSuccess ||
        cudaDriverGetVersion(&driver_version) != cudaSuccess ||
        cudaRuntimeGetVersion(&runtime_version) != cudaSuccess) {
        return;
    }
    attestation->device_name = properties.name;
    static_assert(sizeof(properties.uuid.bytes) ==
        std::tuple_size_v<decltype(attestation->device_uuid)>);
    std::memcpy(attestation->device_uuid.data(), properties.uuid.bytes, sizeof(properties.uuid.bytes));
    attestation->compute_capability_major =
        static_cast<std::uint32_t>(std::max(properties.major, 0));
    attestation->compute_capability_minor =
        static_cast<std::uint32_t>(std::max(properties.minor, 0));
    attestation->cuda_driver_version =
        static_cast<std::uint32_t>(std::max(driver_version, 0));
    attestation->cuda_runtime_version =
        static_cast<std::uint32_t>(std::max(runtime_version, 0));
#endif
}

void capture_gpu_library_versions(
    ModalGpuExecutionAttestation *attestation) noexcept
{
    if (attestation == nullptr) {
        return;
    }
    try {
        fullmag_fem_runtime_build_info_v2 runtime_info{};
        if (fullmag::fem::runtime_build_info_v2(runtime_info)) {
            attestation->mfem_version = runtime_info.mfem_version;
            attestation->hypre_version = runtime_info.hypre_version;
        }
        char petsc_version[128]{};
        if (PetscGetVersion(petsc_version, sizeof(petsc_version)) == PETSC_SUCCESS &&
            petsc_version[0] != '\0') {
            attestation->petsc_version = petsc_version;
        }
        char slepc_version[128]{};
        if (SlepcGetVersion(slepc_version, sizeof(slepc_version)) == PETSC_SUCCESS &&
            slepc_version[0] != '\0') {
            attestation->slepc_version = slepc_version;
        }
    } catch (...) {
        // Runtime evidence stays empty if allocation or version lookup fails.
    }
}

GpuPersistentContext *&cached_gpu_context() noexcept
{
    static GpuPersistentContext *context = nullptr;
    return context;
}

std::uint64_t fnv1a_update(
    std::uint64_t hash,
    const void *data,
    std::size_t size) noexcept
{
    constexpr std::uint64_t kFnvPrime = 1099511628211ull;
    const auto *bytes = static_cast<const unsigned char *>(data);
    for (std::size_t index = 0; index < size; ++index) {
        hash ^= static_cast<std::uint64_t>(bytes[index]);
        hash *= kFnvPrime;
    }
    return hash;
}

template <typename T>
std::uint64_t fnv1a_value(std::uint64_t hash, const T &value) noexcept
{
    return fnv1a_update(hash, &value, sizeof(value));
}

std::uint64_t fnv1a_string(std::uint64_t hash, const char *value) noexcept
{
    const bool present = value != nullptr;
    hash = fnv1a_value(hash, present);
    return present ? fnv1a_update(hash, value, std::strlen(value)) : hash;
}

std::uint64_t fnv1a_csr_structure(
    std::uint64_t hash,
    const CsrMatrixView &matrix) noexcept
{
    hash = fnv1a_value(hash, matrix.row_count);
    hash = fnv1a_value(hash, matrix.column_count);
    hash = fnv1a_update(
        hash,
        matrix.row_offsets,
        static_cast<std::size_t>(matrix.row_offsets_len) * sizeof(matrix.row_offsets[0]));
    return fnv1a_update(
        hash,
        matrix.column_indices,
        static_cast<std::size_t>(matrix.column_indices_len) * sizeof(matrix.column_indices[0]));
}

std::uint64_t fnv1a_csr_values(
    std::uint64_t hash,
    const CsrMatrixView &matrix) noexcept
{
    return fnv1a_update(
        hash,
        matrix.values,
        static_cast<std::size_t>(matrix.values_len) * sizeof(matrix.values[0]));
}

GpuOperatorIdentity modal_operator_identity(
    const PoissonAirboxEigenBlockProblem &problem)
{
    constexpr std::uint64_t kFnvOffset = 1469598103934665603ull;
    GpuOperatorIdentity identity{};
    const auto present = [](const char *value) noexcept {
        return value != nullptr && value[0] != '\0';
    };
    identity.canonical_shared_domain_identity =
        present(problem.mesh_generation_identity) &&
        present(problem.equilibrium_digest) &&
        present(problem.bias_field_sample_signature) &&
        present(problem.boundary_gauge_digest) &&
        present(problem.operator_input_digest);
    if (identity.canonical_shared_domain_identity) {
        identity.mesh_generation_identity = problem.mesh_generation_identity;
        identity.equilibrium_digest = problem.equilibrium_digest;
        identity.bias_field_sample_signature = problem.bias_field_sample_signature;
        identity.boundary_gauge_digest = problem.boundary_gauge_digest;
        identity.operator_input_digest = problem.operator_input_digest;
        identity.aggregate = fnv1a_string(
            kFnvOffset, identity.mesh_generation_identity.c_str());
        identity.aggregate = fnv1a_string(
            identity.aggregate, identity.equilibrium_digest.c_str());
        identity.aggregate = fnv1a_string(
            identity.aggregate, identity.bias_field_sample_signature.c_str());
        identity.aggregate = fnv1a_string(
            identity.aggregate, identity.boundary_gauge_digest.c_str());
        identity.aggregate = fnv1a_string(
            identity.aggregate, identity.operator_input_digest.c_str());
        return identity;
    }

    const bool validation_content_identity =
        problem.validation_only_adapter &&
        string_equals(problem.assembly_kind, "synthetic_algebraic_oracle");
    if (!validation_content_identity) {
        return identity;
    }

    std::uint64_t signature = fnv1a_value(kFnvOffset, problem.q_dof_count);
    signature = fnv1a_value(signature, problem.phi_dof_count);
    if (problem.potential_order > 1u || problem.magnetization_order > 1u) {
        signature = fnv1a_value(signature, problem.magnetization_order);
        signature = fnv1a_value(signature, problem.potential_order);
    }
    const CsrMatrixView blocks[] = {
        problem.A_qq,
        problem.A_qphi,
        problem.A_phiq,
        problem.A_phiphi,
        problem.B_qq,
    };
    for (const CsrMatrixView &block : blocks) {
        signature = fnv1a_csr_structure(signature, block);
        signature = fnv1a_csr_values(signature, block);
    }
    signature = fnv1a_value(signature, problem.phi_mean_weights_count);
    const bool phi_mean_weights_present = problem.phi_mean_weights != nullptr;
    signature = fnv1a_value(signature, phi_mean_weights_present);
    if (phi_mean_weights_present) {
        signature = fnv1a_update(
            signature,
            problem.phi_mean_weights,
            static_cast<std::size_t>(problem.phi_mean_weights_count) * sizeof(double));
    }
    signature = fnv1a_string(signature, problem.outer_boundary_kind);
    signature = fnv1a_value(signature, problem.robin_beta);
    signature = fnv1a_string(signature, problem.gauge_policy);
    signature = fnv1a_string(signature, problem.gauge_reason);
    signature = fnv1a_string(signature, problem.assembly_kind);
    signature = fnv1a_string(signature, problem.demag_kind);
    signature = fnv1a_string(signature, problem.phasor_convention);
    signature = fnv1a_string(signature, problem.eigenvalue_convention);
    signature = fnv1a_string(
        signature, problem.periodic_mesh_certificate_schema);
    signature = fnv1a_value(signature, problem.magnetic_pair_count);
    signature = fnv1a_value(signature, problem.airbox_pair_count);
    signature = fnv1a_value(signature, problem.production_shared_domain);
    signature = fnv1a_value(signature, problem.validation_only_adapter);
    const std::size_t scalar_size = sizeof(PetscScalar);
    const std::size_t real_size = sizeof(PetscReal);
    const int real_digits = std::numeric_limits<PetscReal>::digits;
#if defined(PETSC_USE_COMPLEX)
    constexpr bool complex_scalar = true;
#else
    constexpr bool complex_scalar = false;
#endif
    signature = fnv1a_value(signature, scalar_size);
    signature = fnv1a_value(signature, real_size);
    signature = fnv1a_value(signature, real_digits);
    signature = fnv1a_value(signature, complex_scalar);
    identity.validation_content_signature = signature;
    identity.aggregate = signature;
    return identity;
}

bool same_operator_identity(
    const GpuOperatorIdentity &left,
    const GpuOperatorIdentity &right) noexcept
{
    if (left.canonical_shared_domain_identity !=
        right.canonical_shared_domain_identity) {
        return false;
    }
    if (!left.canonical_shared_domain_identity) {
        return left.validation_content_signature ==
            right.validation_content_signature;
    }
    return left.mesh_generation_identity == right.mesh_generation_identity &&
        left.equilibrium_digest == right.equilibrium_digest &&
        left.bias_field_sample_signature == right.bias_field_sample_signature &&
        left.boundary_gauge_digest == right.boundary_gauge_digest &&
        left.operator_input_digest == right.operator_input_digest;
}

const char *operator_invalidation_reason(
    const GpuOperatorIdentity &cached,
    const GpuOperatorIdentity &requested) noexcept
{
    if (cached.canonical_shared_domain_identity !=
        requested.canonical_shared_domain_identity) {
        return "canonical_operator_identity_binding_changed";
    }
    if (!cached.canonical_shared_domain_identity) {
        return "validation_operator_content_changed";
    }
    if (cached.mesh_generation_identity != requested.mesh_generation_identity) {
        return "mesh_generation_identity_changed";
    }
    if (cached.equilibrium_digest != requested.equilibrium_digest) {
        return "equilibrium_identity_changed";
    }
    if (cached.bias_field_sample_signature !=
        requested.bias_field_sample_signature) {
        return "bias_identity_changed";
    }
    if (cached.boundary_gauge_digest != requested.boundary_gauge_digest) {
        return "boundary_gauge_identity_changed";
    }
    if (cached.operator_input_digest != requested.operator_input_digest) {
        return "operator_input_identity_changed";
    }
    return "canonical_operator_identity_changed";
}

std::uint64_t modal_operator_signature(
    const PoissonAirboxEigenBlockProblem &problem) noexcept
{
    return modal_operator_identity(problem).aggregate;
}

bool gpu_operator_scaling_from_norms(
    double computed_mass_norm, double computed_operator_norm,
    double *mass_norm,
    double *operator_norm,
    double *angular_frequency_scale,
    double *mass_scale,
    double *operator_scale) noexcept
{
    if (mass_norm == nullptr || operator_norm == nullptr ||
        angular_frequency_scale == nullptr || mass_scale == nullptr ||
        operator_scale == nullptr) {
        return false;
    }
    const double computed_angular_frequency_scale = std::max(
        1.0,
        computed_operator_norm / std::max(computed_mass_norm, 1.0e-300));
    if (!std::isfinite(computed_mass_norm) || computed_mass_norm <= 0.0 ||
        !std::isfinite(computed_operator_norm) ||
        !std::isfinite(computed_angular_frequency_scale) ||
        !std::isfinite(computed_angular_frequency_scale * computed_mass_norm) ||
        computed_angular_frequency_scale * computed_mass_norm <= 0.0) {
        return false;
    }
    const double computed_mass_scale = 1.0 / computed_mass_norm;
    const double computed_operator_scale =
        computed_mass_scale / computed_angular_frequency_scale;
    if (!std::isfinite(computed_mass_scale) ||
        !std::isfinite(computed_operator_scale) ||
        computed_operator_scale <= 0.0) {
        return false;
    }
    *mass_norm = computed_mass_norm;
    *operator_norm = computed_operator_norm;
    *angular_frequency_scale = computed_angular_frequency_scale;
    *mass_scale = computed_mass_scale;
    *operator_scale = computed_operator_scale;
    return true;
}

bool gpu_operator_scaling(
    const PoissonAirboxEigenBlockProblem &problem,
    double *mass_norm, double *operator_norm, double *angular_frequency_scale,
    double *mass_scale, double *operator_scale) noexcept
{
    return gpu_operator_scaling_from_norms(
        csr_infinity_norm(problem.B_qq), csr_infinity_norm(problem.A_qq),
        mass_norm, operator_norm, angular_frequency_scale, mass_scale, operator_scale);
}

// Caller holds the shared PETSc/SLEPc process mutex.
bool destroy_cached_gpu_context_locked() noexcept
{
    if (fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked()) {
        return false;
    }
    PetscBool finalized = PETSC_FALSE;
    if (PetscFinalized(&finalized) != PETSC_SUCCESS || finalized == PETSC_TRUE) {
        return false;
    }
    auto *context = cached_gpu_context();
    if (context == nullptr) {
        return true;
    }
    if (!destroy_gpu_persistent_context_resources_locked(context)) {
        return false;
    }
    delete context;
    cached_gpu_context() = nullptr;
    return true;
}

GpuPersistentContext *acquire_cached_gpu_context(
    const PoissonAirboxEigenBlockProblem &problem,
    bool *reused,
    const char **invalidation_reason) noexcept
{
    if (reused != nullptr) {
        *reused = false;
    }
    if (invalidation_reason != nullptr) {
        *invalidation_reason = "cold_start";
    }
    const GpuOperatorIdentity identity = modal_operator_identity(problem);
    const std::uint64_t signature = identity.aggregate;
    std::array<std::uint8_t, 32> operator_key_sha256{};
    const bool operator_key_available =
        modal_gpu_operator_key_sha256(problem, &operator_key_sha256);
    ModalGpuNativeScopeState *active_scope = active_modal_gpu_native_scope.get();
    if (active_scope != nullptr && !operator_key_available) {
        if (invalidation_reason != nullptr) {
            *invalidation_reason = "native_gpu_operator_key_unavailable";
        }
        return nullptr;
    }
    auto *cached = cached_gpu_context();
    const bool cached_owner_matches = cached != nullptr &&
        (active_scope == nullptr
            ? cached->stage_owner_token == 0u
            : cached->stage_owner_token == active_scope->token &&
                cached->stage_session_sha256 == active_scope->session_context_sha256);
    const bool cached_operator_key_matches = cached != nullptr &&
        (operator_key_available
            ? cached->operator_key_sha256 == operator_key_sha256
            : active_scope == nullptr);
    if (cached != nullptr && cached_owner_matches &&
        cached_operator_key_matches &&
        same_operator_identity(cached->identity, identity)) {
        if (reused != nullptr) {
            *reused = true;
        }
        if (invalidation_reason != nullptr) {
            *invalidation_reason = "none";
        }
        if (active_scope != nullptr) {
            active_scope->gpu_context_acquired = true;
        }
        return cached;
    }
    if (cached != nullptr) {
        if (invalidation_reason != nullptr) {
            *invalidation_reason = !cached_owner_matches
                ? "native_gpu_stage_scope_changed"
                : !same_operator_identity(cached->identity, identity)
                    ? operator_invalidation_reason(cached->identity, identity)
                    : "native_gpu_operator_key_changed";
        }
        if (!destroy_cached_gpu_context_locked()) {
            return nullptr;
        }
    }
    double unused_mass_norm = 0.0;
    double unused_operator_norm = 0.0;
    double unused_angular_frequency_scale = 0.0;
    double mass_matrix_scale = 0.0;
    double operator_matrix_scale = 0.0;
    if (!gpu_operator_scaling(
            problem,
            &unused_mass_norm,
            &unused_operator_norm,
            &unused_angular_frequency_scale,
            &mass_matrix_scale,
            &operator_matrix_scale)) {
        return nullptr;
    }
    auto *created = new (std::nothrow) GpuPersistentContext{};
    if (created != nullptr) {
        created->identity = identity;
        created->operator_signature = signature;
        created->operator_key_sha256 = operator_key_sha256;
        if (active_scope != nullptr) {
            created->stage_owner_token = active_scope->token;
            created->stage_session_sha256 = active_scope->session_context_sha256;
        }
    }
    if (created == nullptr ||
        !configure_schur_context(
            problem,
            &created->schur,
            operator_matrix_scale,
            mass_matrix_scale) ||
        !configure_split_context(&created->schur, &created->split) ||
        !create_device_modal_residual_workspace(
            &created->split, &created->residual_workspace) ||
        VecDuplicate(created->split.shell_template, &created->action_probe) != PETSC_SUCCESS ||
        VecDuplicate(created->split.shell_template, &created->mass_action_probe) != PETSC_SUCCESS ||
        VecDuplicate(created->split.shell_template, &created->residual_probe) != PETSC_SUCCESS) {
        if (created != nullptr) {
            if (fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked() ||
                !destroy_gpu_persistent_context_resources_locked(created)) {
                // Keep the partially built owner reachable.  A failed
                // destroy quarantines the process instead of losing handles.
                cached_gpu_context() = created;
            } else {
                delete created;
            }
        }
        return nullptr;
    }
    created->operator_generation = next_operator_context_generation();
    cached_gpu_context() = created;
    if (active_scope != nullptr) {
        active_scope->gpu_context_acquired = true;
    }
    return created;
}

PetscErrorCode scatter_split_input(GpuSplitContext *context, Vec x)
{
    PetscFunctionBeginUser;
    PetscCall(VecScatterBegin(
        context->real_scatter, x, context->q_real, INSERT_VALUES, SCATTER_FORWARD));
    PetscCall(VecScatterEnd(
        context->real_scatter, x, context->q_real, INSERT_VALUES, SCATTER_FORWARD));
    PetscCall(VecScatterBegin(
        context->imag_scatter, x, context->q_imag, INSERT_VALUES, SCATTER_FORWARD));
    PetscCall(VecScatterEnd(
        context->imag_scatter, x, context->q_imag, INSERT_VALUES, SCATTER_FORWARD));
    PetscFunctionReturn(PETSC_SUCCESS);
}

PetscErrorCode assemble_split_output(GpuSplitContext *context, Vec y)
{
    PetscFunctionBeginUser;
    PetscCall(VecSet(y, 0.0));
    PetscCall(VecScatterBegin(
        context->real_scatter, context->y_real, y, INSERT_VALUES, SCATTER_REVERSE));
    PetscCall(VecScatterEnd(
        context->real_scatter, context->y_real, y, INSERT_VALUES, SCATTER_REVERSE));
    PetscCall(VecScatterBegin(
        context->imag_scatter, context->y_imag, y, INSERT_VALUES, SCATTER_REVERSE));
    PetscCall(VecScatterEnd(
        context->imag_scatter, context->y_imag, y, INSERT_VALUES, SCATTER_REVERSE));
    PetscCall(VecScale(y, context->operator_scale));
    PetscFunctionReturn(PETSC_SUCCESS);
}

PetscErrorCode split_schur_matmult(Mat matrix, Vec x, Vec y)
{
    void *raw = nullptr;
    PetscFunctionBeginUser;
    PetscCall(MatShellGetContext(matrix, &raw));
    PetscCheck(raw != nullptr, PETSC_COMM_SELF, PETSC_ERR_ARG_NULL, "missing GPU K0 shell context");
    auto *context = static_cast<GpuSplitContext *>(raw);
    PetscCall(scatter_split_input(context, x));
    PetscCall(apply_schur(context->schur, context->q_real, context->y_real));
    PetscCall(apply_schur(context->schur, context->q_imag, context->y_imag));
    PetscCall(assemble_split_output(context, y));
    PetscFunctionReturn(PETSC_SUCCESS);
}

struct GpuShiftedContext {
    Mat operator_matrix = nullptr;
    Mat mass_matrix = nullptr;
    Vec mass_action = nullptr;
    double shift = 0.0;
};

PetscErrorCode shifted_split_schur_matmult(Mat matrix, Vec x, Vec y)
{
    void *raw = nullptr;
    PetscFunctionBeginUser;
    PetscCall(MatShellGetContext(matrix, &raw));
    PetscCheck(raw != nullptr, PETSC_COMM_SELF, PETSC_ERR_ARG_NULL,
               "missing GPU K0 shifted-shell context");
    auto *context = static_cast<GpuShiftedContext *>(raw);
    PetscCall(MatMult(context->operator_matrix, x, y));
    PetscCall(MatMult(context->mass_matrix, x, context->mass_action));
    PetscCall(VecAXPY(y, -context->shift, context->mass_action));
    PetscFunctionReturn(PETSC_SUCCESS);
}

bool create_materialized_shifted_operator_cuda(
    Mat operator_matrix,
    Mat mass_matrix,
    PetscInt dimension,
    double shift,
    Mat *shifted_matrix,
    Mat *unshifted_matrix,
    bool *cleanup_failure_was_first)
{
    if (cleanup_failure_was_first != nullptr) {
        *cleanup_failure_was_first = false;
    }
    constexpr PetscInt kMaximumMaterializedDimension = 1024;
    if (shifted_matrix == nullptr || unshifted_matrix == nullptr ||
        operator_matrix == nullptr || mass_matrix == nullptr ||
        dimension <= 0 || dimension > kMaximumMaterializedDimension ||
        !std::isfinite(shift)) {
        return false;
    }
    GpuShiftedContext context{};
    context.operator_matrix = operator_matrix;
    context.mass_matrix = mass_matrix;
    context.shift = shift;
    Mat shifted_shell = nullptr;
    bool ok =
        create_cuda_vector(dimension, &context.mass_action) == PETSC_SUCCESS &&
        MatCreateShell(
            PETSC_COMM_SELF,
            dimension,
            dimension,
            dimension,
            dimension,
            &context,
            &shifted_shell) == PETSC_SUCCESS &&
        set_mat_shell_vec_type_compat(shifted_shell, VECCUDA) == PETSC_SUCCESS &&
        MatShellSetOperation(
            shifted_shell,
            MATOP_MULT,
            reinterpret_cast<void (*)(void)>(shifted_split_schur_matmult)) == PETSC_SUCCESS &&
        MatSetUp(shifted_shell) == PETSC_SUCCESS &&
        MatComputeOperator(
            shifted_shell,
            MATSEQAIJCUSPARSE,
            shifted_matrix) == PETSC_SUCCESS &&
        MatDuplicate(*shifted_matrix, MAT_COPY_VALUES, unshifted_matrix) == PETSC_SUCCESS &&
        MatAXPY(*unshifted_matrix, shift, mass_matrix, DIFFERENT_NONZERO_PATTERN) == PETSC_SUCCESS;
    if (!destroy_petsc_handle_checked(shifted_shell, MatDestroy)) {
        if (ok && cleanup_failure_was_first != nullptr) {
            *cleanup_failure_was_first = true;
        }
        return false;
    }
    if (!destroy_petsc_handle_checked(context.mass_action, VecDestroy)) {
        if (ok && cleanup_failure_was_first != nullptr) {
            *cleanup_failure_was_first = true;
        }
        return false;
    }
    if (!ok) {
        if (!destroy_petsc_handle_checked(*unshifted_matrix, MatDestroy) ||
            !destroy_petsc_handle_checked(*shifted_matrix, MatDestroy)) {
            return false;
        }
    }
    return ok;
}

PetscErrorCode scatter_complex_split_input(
    GpuSplitContext *context,
    Vec xr,
    Vec xi,
    double imag_sign)
{
    PetscFunctionBeginUser;
    PetscCall(scatter_split_input(context, xr));
    if (imag_sign != 0.0 && xi != nullptr) {
        PetscCall(VecScatterBegin(
            context->real_scatter, xi, context->y_real, INSERT_VALUES, SCATTER_FORWARD));
        PetscCall(VecScatterEnd(
            context->real_scatter, xi, context->y_real, INSERT_VALUES, SCATTER_FORWARD));
        PetscCall(VecScatterBegin(
            context->imag_scatter, xi, context->y_imag, INSERT_VALUES, SCATTER_FORWARD));
        PetscCall(VecScatterEnd(
            context->imag_scatter, xi, context->y_imag, INSERT_VALUES, SCATTER_FORWARD));
        PetscCall(VecAXPY(context->q_real, -imag_sign, context->y_imag));
        PetscCall(VecAXPY(context->q_imag, imag_sign, context->y_real));
    }
    PetscFunctionReturn(PETSC_SUCCESS);
}

#if FULLMAG_FEM_CUDSS_SHIFT_ENABLED
std::optional<gpu::OpenAirboxAugmentedPencil> assemble_non_hermitian_augmented_pencil(
    const PoissonAirboxEigenBlockProblem &problem,
    double operator_scale,
    double target_omega)
{
    constexpr auto kLimit = static_cast<std::uint64_t>(std::numeric_limits<std::int32_t>::max());
    const auto q = problem.q_dof_count;
    const auto phi = problem.phi_dof_count;
    if (q == 0 || phi == 0 || phi > kLimit || q > kLimit - phi ||
        !std::isfinite(operator_scale) || operator_scale <= 0.0 ||
        !std::isfinite(target_omega)) {
        return std::nullopt;
    }
    const double op_norm = std::max(1.0e-300, gpu_csr_row_inf_norm(problem.A_qq));
    const double phi_norm = std::max(1.0e-300, gpu_csr_row_inf_norm(problem.A_phiphi));
    const double qphi_norm = std::max(1.0e-300, gpu_csr_max_abs(problem.A_qphi));
    const double phiq_norm = std::max(1.0e-300, gpu_csr_max_abs(problem.A_phiq));
    const double coupling_ratio = std::max(1.0e-12, qphi_norm / phiq_norm);
    const double col_phi_scale = std::sqrt(op_norm / (coupling_ratio * phi_norm));
    const double phi_row_scale = -std::sqrt(coupling_ratio / (op_norm * phi_norm));
    const double shifted_mass_coefficient = target_omega * operator_scale;
    if (!std::isfinite(col_phi_scale) || !std::isfinite(phi_row_scale) ||
        !std::isfinite(shifted_mass_coefficient)) {
        return std::nullopt;
    }

    gpu::OpenAirboxAugmentedPencil result;
    result.potential_row_scale = phi_row_scale;
    auto &matrix = result.complex_csr;
    matrix.row_count = matrix.column_count = q + phi;
    matrix.row_offsets.reserve(static_cast<std::size_t>(q + phi + 1u));
    matrix.row_offsets.push_back(0u);
    matrix.column_indices.reserve(
        problem.A_qq.values_len + problem.B_qq.values_len +
        problem.A_qphi.values_len + problem.A_phiq.values_len +
        problem.A_phiphi.values_len);
    matrix.values.reserve(matrix.column_indices.capacity());

    const auto append_real_row = [&](const CsrMatrixView &block, std::uint64_t row,
                                     std::uint64_t col_offset, double scale) {
        for (std::uint32_t entry = block.row_offsets[row];
             entry < block.row_offsets[row + 1u]; ++entry) {
            const auto col = static_cast<std::uint64_t>(block.column_indices[entry]) + col_offset;
            const double val = scale * block.values[entry];
            if (col <= kLimit && val != 0.0) {
                matrix.column_indices.push_back(static_cast<std::uint32_t>(col));
                matrix.values.push_back(std::complex<double>{val, 0.0});
            }
        }
    };

    for (std::uint64_t row = 0; row < q; ++row) {
        std::uint32_t ai = problem.A_qq.row_offsets[row];
        const std::uint32_t a_end = problem.A_qq.row_offsets[row + 1u];
        std::uint32_t bi = problem.B_qq.row_offsets[row];
        const std::uint32_t b_end = problem.B_qq.row_offsets[row + 1u];
        while (ai < a_end || bi < b_end) {
            const std::uint32_t ac = ai < a_end ? problem.A_qq.column_indices[ai] : ~0u;
            const std::uint32_t bc = bi < b_end ? problem.B_qq.column_indices[bi] : ~0u;
            const std::uint32_t col = std::min(ac, bc);
            const double a_raw = ac == col ? problem.A_qq.values[ai++] : 0.0;
            const double b_raw = bc == col ? problem.B_qq.values[bi++] : 0.0;
            if (a_raw != 0.0 || b_raw != 0.0) {
                matrix.column_indices.push_back(col);
                matrix.values.push_back(std::complex<double>{
                    operator_scale * a_raw,
                    -shifted_mass_coefficient * b_raw});
            }
        }
        append_real_row(problem.A_qphi, row, q, operator_scale * col_phi_scale);
        if (matrix.values.size() > static_cast<std::size_t>(kLimit)) {
            return std::nullopt;
        }
        matrix.row_offsets.push_back(static_cast<std::uint32_t>(matrix.values.size()));
    }
    for (std::uint64_t row = 0; row < phi; ++row) {
        append_real_row(problem.A_phiq, row, 0u, phi_row_scale);
        append_real_row(problem.A_phiphi, row, q, phi_row_scale * col_phi_scale);
        if (matrix.values.size() > static_cast<std::size_t>(kLimit)) {
            return std::nullopt;
        }
        matrix.row_offsets.push_back(static_cast<std::uint32_t>(matrix.values.size()));
    }
    return result;
}

PetscErrorCode non_hermitian_cudss_pc_apply(PC pc, Vec x, Vec y)
{
    void *raw = nullptr;
    PetscFunctionBeginUser;
    PetscCall(PCShellGetContext(pc, &raw));
    auto *state = static_cast<GpuSolverState *>(raw);
    PetscCheck(state != nullptr && state->non_hermitian_cudss_shift != nullptr &&
                   state->non_hermitian_stream != nullptr,
               PETSC_COMM_SELF, PETSC_ERR_ARG_NULL,
               "missing cuDSS CUDSS_MTYPE_GENERAL shift state");
    const std::size_t nq = static_cast<std::size_t>(state->non_hermitian_q_dof_count);
    const std::size_t nphi = static_cast<std::size_t>(state->non_hermitian_phi_dof_count);
    PetscCheck(state->non_hermitian_cudss_shift->dimension() == nq + nphi,
               PETSC_COMM_SELF, PETSC_ERR_ARG_INCOMP,
               "cuDSS CUDSS_MTYPE_GENERAL dimension mismatch");

    const PetscScalar *d_x = nullptr;
    PetscScalar *d_y = nullptr;
    PetscCall(VecCUDAGetArrayRead(x, &d_x));
    const PetscErrorCode y_status = VecCUDAGetArrayWrite(y, &d_y);
    if (y_status != PETSC_SUCCESS) {
        (void)VecCUDARestoreArrayRead(x, &d_x);
        return y_status;
    }

    bool ok = cudaDeviceSynchronize() == cudaSuccess;
    double2 *d_rhs = state->non_hermitian_cudss_shift->rhs();
    const double2 *d_sol = state->non_hermitian_cudss_shift->solution();
    if (ok && nphi > 0u) {
        ok = cudaMemsetAsync(
                 d_rhs + nq, 0, nphi * sizeof(double2), state->non_hermitian_stream) ==
            cudaSuccess;
    }
    if (ok && nq > 0u) {
        double *rhs_scalar = reinterpret_cast<double *>(d_rhs);
        ok = cudaMemcpy2DAsync(
                 rhs_scalar, 2u * sizeof(double),
                 d_x, sizeof(double),
                 sizeof(double), nq,
                 cudaMemcpyDeviceToDevice, state->non_hermitian_stream) == cudaSuccess &&
             cudaMemcpy2DAsync(
                 rhs_scalar + 1, 2u * sizeof(double),
                 d_x + nq, sizeof(double),
                 sizeof(double), nq,
                 cudaMemcpyDeviceToDevice, state->non_hermitian_stream) == cudaSuccess;
    }
    if (ok) {
        ok = state->non_hermitian_cudss_shift->enqueue();
    }
    if (ok && nq > 0u) {
        const double *sol_scalar = reinterpret_cast<const double *>(d_sol);
        ok = cudaMemcpy2DAsync(
                 d_y, sizeof(double),
                 sol_scalar, 2u * sizeof(double),
                 sizeof(double), nq,
                 cudaMemcpyDeviceToDevice, state->non_hermitian_stream) == cudaSuccess &&
             cudaMemcpy2DAsync(
                 d_y + nq, sizeof(double),
                 sol_scalar + 1, 2u * sizeof(double),
                 sizeof(double), nq,
                 cudaMemcpyDeviceToDevice, state->non_hermitian_stream) == cudaSuccess;
    }
    if (ok) {
        ok = cudaStreamSynchronize(state->non_hermitian_stream) == cudaSuccess;
    }
    PetscCall(VecCUDARestoreArrayWrite(y, &d_y));
    PetscCall(VecCUDARestoreArrayRead(x, &d_x));
    PetscCheck(ok, PETSC_COMM_SELF, PETSC_ERR_LIB,
               "cuDSS CUDSS_MTYPE_GENERAL shift solve failed without CPU fallback");
    PetscFunctionReturn(PETSC_SUCCESS);
}
#endif

PetscInt requested_gpu_nev(
    const PoissonAirboxEigenBlockProblem &problem,
    PetscInt dimension) noexcept
{
    const std::uint64_t min_requested =
        is_non_hermitian_gpu_problem(problem) ? 8u : 4u;
    const std::uint64_t requested = std::max(
        min_requested,
        4u * static_cast<std::uint64_t>(
            std::max<std::uint32_t>(1u, problem.requested_mode_count)));
    const PetscInt maximum_nev = std::max<PetscInt>(1, dimension - 2);
    return static_cast<PetscInt>(std::min<std::uint64_t>(
        static_cast<std::uint64_t>(maximum_nev),
        requested));
}

thread_local PetscInt active_window_min_nev_capacity = 0;

struct ScopedWindowMinNevCapacity {
    PetscInt previous = 0;
    explicit ScopedWindowMinNevCapacity(PetscInt min_nev) noexcept
        : previous(active_window_min_nev_capacity)
    {
        active_window_min_nev_capacity = min_nev;
    }
    ~ScopedWindowMinNevCapacity() noexcept
    {
        active_window_min_nev_capacity = previous;
    }
};

bool create_gpu_solver_state(
    const PoissonAirboxEigenBlockProblem &problem,
    GpuPersistentContext *persistent,
    PetscInt dimension,
    double mass_scale,
    double angular_frequency_scale,
    double operator_scale,
    double target_omega,
    double target_eigenvalue,
    std::uint64_t *setup_h2d_transfer_count,
    bool *cleanup_failure_was_first)
{
    if (cleanup_failure_was_first != nullptr) {
        *cleanup_failure_was_first = false;
    }
    if (persistent == nullptr) {
        return false;
    }
    GpuSolverState &state = persistent->solver;
    if (!destroy_gpu_solver_state(&state)) {
        if (cleanup_failure_was_first != nullptr) {
            *cleanup_failure_was_first = true;
        }
        return false;
    }
    // The Schur A-blocks are already scaled when the cached context is
    // configured.  Do not multiply the split shell a second time.
    persistent->split.operator_scale = 1.0;
    const PetscInt nev = requested_gpu_nev(problem, dimension);
    const PetscInt maximum_nev = dimension >= 6
        ? (dimension - 3)
        : std::max<PetscInt>(1, dimension - 2);
    const PetscInt maximum_ncv = dimension >= 4
        ? (dimension - 1)
        : dimension;
    const bool use_lapack_validation =
        !is_non_hermitian_gpu_problem(problem) && problem.validation_only_adapter;
    const PetscInt capacity_nev = use_lapack_validation
        ? dimension
        : std::min<PetscInt>(
              maximum_nev,
              std::max(nev, active_window_min_nev_capacity));
    const PetscInt solver_nev = use_lapack_validation
        ? dimension
        : std::min<PetscInt>(nev, maximum_nev);
    state.dimension = dimension;
    state.nev_capacity = capacity_nev;
    state.ncv_capacity = use_lapack_validation
        ? dimension
        : std::min<PetscInt>(
              maximum_ncv,
              std::max<PetscInt>(capacity_nev + 1, 2 * capacity_nev));
    state.mass_scale = mass_scale;
    state.angular_frequency_scale = angular_frequency_scale;
    state.operator_scale = operator_scale;
    state.target_omega = target_omega;
    state.target_eigenvalue = target_eigenvalue;
    state.is_non_hermitian = is_non_hermitian_gpu_problem(problem);

    bool configured =
        MatCreateShell(
            PETSC_COMM_SELF,
            dimension,
            dimension,
            dimension,
            dimension,
            &persistent->split,
            &state.shell) == PETSC_SUCCESS &&
        set_mat_shell_vec_type_compat(state.shell, VECCUDA) == PETSC_SUCCESS &&
        MatShellSetOperation(
            state.shell,
            MATOP_MULT,
            reinterpret_cast<void (*)(void)>(split_schur_matmult)) == PETSC_SUCCESS &&
        MatSetUp(state.shell) == PETSC_SUCCESS &&
        create_split_mass_cuda(
            problem.B_qq,
            mass_scale,
            &state.mass,
            setup_h2d_transfer_count);
    if (!configured) {
        if (!destroy_gpu_solver_state(&state)) {
            return false;
        }
        return false;
    }

    if (state.is_non_hermitian) {
#if !FULLMAG_FEM_CUDSS_SHIFT_ENABLED
        if (!destroy_gpu_solver_state(&state)) {
            return false;
        }
        return false;
#else
        if (cudaStreamCreate(&state.non_hermitian_stream) != cudaSuccess ||
            state.non_hermitian_stream == nullptr) {
            if (!destroy_gpu_solver_state(&state)) {
                return false;
            }
            return false;
        }
        const auto pencil = assemble_non_hermitian_augmented_pencil(
            problem, operator_scale, target_omega);
        const char *cudss_failure = nullptr;
        if (!pencil.has_value()) {
            if (!destroy_gpu_solver_state(&state)) {
                return false;
            }
            return false;
        }
        const bool force_cudss_general =
            state.is_non_hermitian || problem.require_cudss_general;
        state.non_hermitian_cudss_shift = gpu::CudssModalShift::create(
            *pencil,
            1,
            state.non_hermitian_stream,
            &cudss_failure,
            std::nullopt,
            true,
            force_cudss_general);
        if (state.non_hermitian_cudss_shift == nullptr) {
            std::fprintf(
                stderr,
                "fullmag: GPU non-Hermitian cuDSS CUDSS_MTYPE_GENERAL initialization failed (%s); CPU fallback is disabled\n",
                cudss_failure != nullptr ? cudss_failure : "cudss_create_failed");
            if (!destroy_gpu_solver_state(&state)) {
                return false;
            }
            return false;
        }
        state.non_hermitian_q_dof_count = problem.q_dof_count;
        state.non_hermitian_phi_dof_count = problem.phi_dof_count;
        state.cudss_matrix_type_code =
            state.non_hermitian_cudss_shift->cudss_matrix_type_code();
        state.cudss_matrix_view_code =
            state.non_hermitian_cudss_shift->cudss_matrix_view_code();
        state.used_cudss_mtype_general =
            state.cudss_matrix_type_code == FULLMAG_FEM_CUDSS_MTYPE_GENERAL;
        state.exact_shifted_preconditioner = false;
        state.materialized_eigensolver_operator = false;
#endif
    } else {
        bool materialization_cleanup_failure_was_first = false;
        state.exact_shifted_preconditioner = problem.validation_only_adapter &&
            create_materialized_shifted_operator_cuda(
                state.shell,
                state.mass,
                dimension,
                target_eigenvalue,
                &state.preconditioner,
                &state.materialized_operator,
                &materialization_cleanup_failure_was_first);
        if (materialization_cleanup_failure_was_first) {
            if (cleanup_failure_was_first != nullptr) {
                *cleanup_failure_was_first = true;
            }
            return false;
        }
        if (fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked()) {
            return false;
        }
        state.materialized_eigensolver_operator =
            problem.validation_only_adapter && state.exact_shifted_preconditioner;
        if (!state.exact_shifted_preconditioner &&
            !create_hypre_shift_preconditioner_cuda(
                problem.A_qq,
                problem.B_qq,
                target_omega,
                operator_scale,
                &state.preconditioner)) {
            if (!destroy_gpu_solver_state(&state)) {
                return false;
            }
            return false;
        }
    }

    const bool use_direct_preonly =
        problem.validation_only_adapter || state.is_non_hermitian;
    configured =
        EPSCreate(PETSC_COMM_SELF, &state.eps) == PETSC_SUCCESS &&
        EPSSetOperators(
            state.eps,
            state.materialized_eigensolver_operator
                ? state.materialized_operator
                : state.shell,
            state.mass) == PETSC_SUCCESS &&
        EPSSetProblemType(state.eps, EPS_GNHEP) == PETSC_SUCCESS &&
        EPSSetType(
            state.eps,
            (!state.is_non_hermitian && problem.validation_only_adapter)
                ? EPSLAPACK
                : EPSKRYLOVSCHUR) == PETSC_SUCCESS &&
        EPSSetTrueResidual(
            state.eps,
            (!problem.validation_only_adapter && dimension <= 32)
                ? PETSC_FALSE
                : PETSC_TRUE) == PETSC_SUCCESS &&
        EPSSetDimensions(
            state.eps, solver_nev, state.ncv_capacity, PETSC_DEFAULT) == PETSC_SUCCESS &&
        EPSSetWhichEigenpairs(state.eps, EPS_TARGET_MAGNITUDE) == PETSC_SUCCESS &&
        EPSSetTarget(state.eps, target_eigenvalue) == PETSC_SUCCESS &&
        EPSSetTolerances(
            state.eps,
            transformed_eigensolver_tolerance(problem.residual_tolerance),
            std::max<PetscInt>(
                128, static_cast<PetscInt>(problem.max_outer_iterations))) == PETSC_SUCCESS &&
        EPSGetST(state.eps, &state.st) == PETSC_SUCCESS &&
        STSetType(
            state.st,
            (!state.is_non_hermitian && problem.validation_only_adapter)
                ? STSHIFT
                : STSINVERT) == PETSC_SUCCESS &&
        (!state.is_non_hermitian ||
         STSetMatMode(state.st, ST_MATMODE_SHELL) == PETSC_SUCCESS) &&
        STSetShift(state.st, target_eigenvalue) == PETSC_SUCCESS &&
        (use_direct_preonly ||
         set_st_preconditioner_mat_compat(state.st, state.preconditioner) == PETSC_SUCCESS) &&
        STGetKSP(state.st, &state.st_ksp) == PETSC_SUCCESS &&
        KSPSetType(
            state.st_ksp,
            use_direct_preonly ? KSPPREONLY : KSPFGMRES) == PETSC_SUCCESS &&
        (use_direct_preonly ||
         (KSPSetPCSide(state.st_ksp, PC_RIGHT) == PETSC_SUCCESS &&
          KSPSetNormType(state.st_ksp, KSP_NORM_UNPRECONDITIONED) == PETSC_SUCCESS &&
          KSPGMRESSetRestart(
               state.st_ksp, std::min<PetscInt>(dimension, 128)) == PETSC_SUCCESS &&
          KSPGMRESSetCGSRefinementType(
               state.st_ksp, KSP_GMRES_CGS_REFINE_ALWAYS) == PETSC_SUCCESS)) &&
        KSPGetPC(state.st_ksp, &state.st_pc) == PETSC_SUCCESS &&
        KSPSetTolerances(
            state.st_ksp,
            inner_linear_tolerance(problem.residual_tolerance),
            PETSC_DEFAULT,
            PETSC_DEFAULT,
            std::max<PetscInt>(
                512, static_cast<PetscInt>(problem.max_linear_iterations))) == PETSC_SUCCESS &&
        KSPSetErrorIfNotConverged(state.st_ksp, PETSC_TRUE) == PETSC_SUCCESS &&
        EPSSetStoppingTestFunction(
            state.eps,
            gpu_modal_eps_stopping_test,
            &persistent->solve_control,
            nullptr) == PETSC_SUCCESS &&
        EPSSetStoppingTest(state.eps, EPS_STOP_USER) == PETSC_SUCCESS &&
        EPSMonitorSet(
            state.eps,
            gpu_modal_eps_monitor,
            &persistent->solve_control,
            nullptr) == PETSC_SUCCESS &&
        create_cuda_vector(dimension, &state.xr) == PETSC_SUCCESS &&
        create_cuda_vector(dimension, &state.xi) == PETSC_SUCCESS;
    if (configured) {
        if (state.is_non_hermitian) {
#if FULLMAG_FEM_CUDSS_SHIFT_ENABLED
            configured =
                PCSetType(state.st_pc, PCSHELL) == PETSC_SUCCESS &&
                PCShellSetContext(state.st_pc, &state) == PETSC_SUCCESS &&
                PCShellSetApply(
                    state.st_pc, non_hermitian_cudss_pc_apply) == PETSC_SUCCESS;
#else
            configured = false;
#endif
        } else {
            configured = state.exact_shifted_preconditioner
                ? PCSetType(state.st_pc, PCILU) == PETSC_SUCCESS &&
                    PCFactorSetMatSolverType(
                        state.st_pc, MATSOLVERCUSPARSE) == PETSC_SUCCESS
                : PCSetType(state.st_pc, PCHYPRE) == PETSC_SUCCESS &&
                    PCHYPRESetType(state.st_pc, "boomeramg") == PETSC_SUCCESS &&
                    configure_gpu_boomeramg_options(state.st_pc);
        }
    }
    if (!configured) {
        if (!destroy_gpu_solver_state(&state)) {
            return false;
        }
        return false;
    }
    state.generation = next_solver_context_generation();
    state.ready = true;
    return true;
}

bool retarget_gpu_solver_state_in_place(
    const PoissonAirboxEigenBlockProblem &problem,
    GpuPersistentContext *persistent,
    double target_omega,
    double target_eigenvalue)
{
    if (persistent == nullptr || !persistent->solver.ready) {
        return false;
    }
    GpuSolverState &state = persistent->solver;
    if (state.is_non_hermitian) {
#if !FULLMAG_FEM_CUDSS_SHIFT_ENABLED
        return false;
#else
        const auto pencil = assemble_non_hermitian_augmented_pencil(
            problem, state.operator_scale, target_omega);
        const char *cudss_failure = nullptr;
        const bool force_cudss_general =
            state.is_non_hermitian || problem.require_cudss_general;
        if (!pencil.has_value() ||
            state.non_hermitian_cudss_shift == nullptr ||
            !state.non_hermitian_cudss_shift->refactor_for_shift(
                *pencil, 1, &cudss_failure, std::nullopt, true, force_cudss_general)) {
            return false;
        }
        state.cudss_matrix_type_code =
            state.non_hermitian_cudss_shift->cudss_matrix_type_code();
        state.cudss_matrix_view_code =
            state.non_hermitian_cudss_shift->cudss_matrix_view_code();
        state.used_cudss_mtype_general =
            state.cudss_matrix_type_code == FULLMAG_FEM_CUDSS_MTYPE_GENERAL;
#endif
    } else if (state.exact_shifted_preconditioner) {
        // Validation-only EPSLAPACK + STSHIFT solves the materialized pencil directly
        // without attaching state.preconditioner to ST; any non-validation exact
        // shifted preconditioner must fall back to full rebuild to avoid stale state.
        if (!problem.validation_only_adapter) {
            return false;
        }
    } else {
        if (!update_hypre_shift_preconditioner_cuda(
                problem.A_qq,
                problem.B_qq,
                target_omega,
                state.operator_scale,
                state.preconditioner) ||
            set_st_preconditioner_mat_compat(state.st, state.preconditioner) != PETSC_SUCCESS) {
            return false;
        }
    }
    if (EPSSetTarget(state.eps, target_eigenvalue) != PETSC_SUCCESS ||
        STSetShift(state.st, target_eigenvalue) != PETSC_SUCCESS) {
        return false;
    }
    state.target_omega = target_omega;
    state.target_eigenvalue = target_eigenvalue;
    return true;
}

bool configure_gpu_solver_request(
    const PoissonAirboxEigenBlockProblem &problem,
    GpuPersistentContext *persistent)
{
    if (persistent == nullptr || !persistent->solver.ready) {
        return false;
    }
    GpuSolverState &state = persistent->solver;
    const PetscInt nev = requested_gpu_nev(problem, state.dimension);
    const PetscInt maximum_nev = state.dimension >= 6
        ? (state.dimension - 3)
        : std::max<PetscInt>(1, state.dimension - 2);
    const bool use_lapack_validation =
        !state.is_non_hermitian && problem.validation_only_adapter;
    const PetscInt solver_nev = use_lapack_validation
        ? state.dimension
        : std::min<PetscInt>(nev, maximum_nev);
    const PetscInt desired_ncv = use_lapack_validation
        ? state.dimension
        : std::min(
              state.ncv_capacity,
              std::max<PetscInt>(solver_nev + 1, 2 * solver_nev));
    bool configured = solver_nev <= state.nev_capacity &&
        // EPSSetDimensions explicitly returns a solved EPS to INITIAL without
        // destroying the persistent EPS/ST/KSP/BV graph when capacities stay
        // unchanged.
        EPSSetDimensions(
            state.eps, solver_nev, desired_ncv, PETSC_DEFAULT) == PETSC_SUCCESS &&
        EPSSetTolerances(
            state.eps,
            transformed_eigensolver_tolerance(problem.residual_tolerance),
            std::max<PetscInt>(
                128, static_cast<PetscInt>(problem.max_outer_iterations))) == PETSC_SUCCESS &&
        KSPSetTolerances(
            state.st_ksp,
            inner_linear_tolerance(problem.residual_tolerance),
            PETSC_DEFAULT,
            PETSC_DEFAULT,
            std::max<PetscInt>(
                512, static_cast<PetscInt>(problem.max_linear_iterations))) == PETSC_SUCCESS &&
        KSPSetTolerances(
            persistent->schur.poisson_ksp,
            poisson_inner_linear_tolerance(problem.residual_tolerance),
            1.0e-50,
            PETSC_DEFAULT,
            std::max<PetscInt>(
                256, static_cast<PetscInt>(problem.max_linear_iterations))) == PETSC_SUCCESS;
    const bool apply_options =
        std::getenv("FULLMAG_FEM_GPU_K0_PETSC_OPTIONS") != nullptr;
    if (configured && apply_options) {
        configured =
            KSPSetFromOptions(state.st_ksp) == PETSC_SUCCESS &&
            KSPSetFromOptions(persistent->schur.poisson_ksp) == PETSC_SUCCESS;
    }
    if (configured &&
        (apply_options || !state.convergence_callbacks_installed)) {
        configured =
            install_gpu_modal_ksp_convergence_test(
                state.st_ksp, &persistent->solve_control,
                PoissonAirboxModalLinearSolverRole::shift_invert) == PETSC_SUCCESS;
        state.convergence_callbacks_installed = configured;
    }
    if (configured &&
        (apply_options ||
         !persistent->schur.convergence_callback_installed)) {
        configured =
            install_gpu_modal_ksp_convergence_test(
                persistent->schur.poisson_ksp, &persistent->solve_control,
                PoissonAirboxModalLinearSolverRole::poisson) == PETSC_SUCCESS;
        persistent->schur.convergence_callback_installed = configured;
    }
    return configured;
}

bool copy_cuda_vector_to_host(
    Vec vector,
    std::vector<double> *values,
    std::uint64_t *final_d2h_transfer_count = nullptr)
{
    PetscInt size = 0;
    if (values == nullptr || VecGetSize(vector, &size) != PETSC_SUCCESS) {
        return false;
    }
    const PetscScalar *array = nullptr;
    if (VecGetArrayRead(vector, &array) != PETSC_SUCCESS || array == nullptr) {
        return false;
    }
    values->assign(static_cast<std::size_t>(size), 0.0);
    for (PetscInt index = 0; index < size; ++index) {
        (*values)[static_cast<std::size_t>(index)] = static_cast<double>(array[index]);
    }
    const bool restored = VecRestoreArrayRead(vector, &array) == PETSC_SUCCESS;
    if (restored && final_d2h_transfer_count != nullptr) {
        ++*final_d2h_transfer_count;
    }
    return restored;
}

void fail_diagnostics_json_sanitization(
    PoissonAirboxModalEigenResult *result) noexcept
{
    if (result == nullptr) {
        return;
    }
    char previous_error[sizeof(result->error_message)]{};
    copy_message(previous_error, sizeof(previous_error), result->error_message);
    result->status = FrequencyDomainStatus::artifact_error;
    copy_message(
        result->stop_reason,
        sizeof(result->stop_reason),
        "diagnostics_json_sanitization_failed");
    copy_message(
        result->eps_stop_reason,
        sizeof(result->eps_stop_reason),
        "diagnostics_json_sanitization_failed");
    if (previous_error[0] == '\0') {
        copy_message(
            result->error_message,
            sizeof(result->error_message),
            "GPU modal diagnostics JSON sanitization failed");
    } else {
        std::snprintf(
            result->error_message,
            sizeof(result->error_message),
            "GPU modal diagnostics JSON sanitization failed after: %s",
            previous_error);
    }
    constexpr char fallback_json[] =
        "{\"schema_version\":\"poisson_airbox_modal_eigen_gpu_petsc.v1\","
        "\"status\":\"artifact_error\",\"complete\":false,"
        "\"reason\":\"diagnostics_json_sanitization_failed\","
        "\"requested_execution\":\"production_gpu\","
        "\"resolved_execution\":\"production_gpu\","
        "\"fallback_used\":false}";
    static_assert(
        sizeof(fallback_json) <= sizeof(result->diagnostics_json),
        "sanitization failure JSON must fit the bounded diagnostics buffer");
    std::memcpy(result->diagnostics_json, fallback_json, sizeof(fallback_json));
}

FrequencyDomainStatus fail(
    PoissonAirboxModalEigenResult *result,
    FrequencyDomainStatus status,
    const char *message,
    const char *reason,
    double observed_positive_min_hz = 0.0,
    double observed_positive_max_hz = 0.0) noexcept
{
    result->status = status;
    if (reason != result->stop_reason) {
        copy_message(result->stop_reason, sizeof(result->stop_reason), reason);
    }
    copy_message(result->error_message, sizeof(result->error_message), message);
    const GpuPersistenceSnapshot &persistence = latest_persistence_snapshot();
    std::snprintf(
        result->diagnostics_json,
        sizeof(result->diagnostics_json),
        "{\"schema_version\":\"poisson_airbox_modal_eigen_gpu_petsc.v1\","
        "\"status\":\"%s\",\"complete\":false,\"reason\":\"%s\","
        "\"requested_execution\":\"production_gpu\","
        "\"resolved_execution\":\"production_gpu\","
        "\"converged_eigenpair_count\":%u,"
        "\"finite_real_eigenpair_count\":%u,"
        "\"positive_frequency_eigenpair_count\":%u,"
        "\"action_residual_evaluated_count\":%u,"
        "\"reconstructed_mode_count\":%u,"
        "\"full_residual_accepted_count\":%u,"
        "\"best_action_residual\":%.17g,"
        "\"slepc_reported_backward_error\":%.17g,"
        "\"slepc_reported_relative_error\":%.17g,"
        "\"best_full_residual\":%.17g,"
        "\"best_magnetic_block_residual\":%.17g,"
        "\"best_poisson_block_residual\":%.17g,"
        "\"observed_positive_frequency_min_hz\":%.17g,"
        "\"observed_positive_frequency_max_hz\":%.17g,"
        "\"executed_subwindows\":%s,"
        "\"window_certificate\":%s,"
        "\"window_subwindow_count\":%u,"
        "\"window_completed_subwindow_count\":%u,"
        "\"window_failed_subwindow_count\":%u,"
        "\"window_empty_subwindow_count\":%u,"
        "\"window_complete\":%s,"
        "\"window_failed_subwindow\":%s,"
        "\"window_cancelled\":%s,"
        "\"stop_reason\":\"%s\","
        "\"persistent_solver_context\":%s,"
        "\"persistent_context_verified\":%s,"
        "\"operator_context_reused\":%s,"
        "\"solver_context_reused\":%s,"
        "\"public_petsc_object_ids_reused\":%s,"
        "\"persistence_verified\":%s,"
        "\"operator_context_generation\":%llu,"
        "\"solver_context_generation\":%llu,"
        "\"solve_control_generation\":%llu,"
        "\"reuse_mask\":\"0x%08x\","
        "\"invalidation_reason\":\"%s\","
        "\"operator_context_signature\":\"%s\","
        "\"eps_converged_reason\":%d,"
        "\"eps_reason_available\":%s,"
        "\"eps_stop_reason\":\"%s\","
        "\"eps_cancellation_observed\":%s,"
        "\"eps_monitor_iteration_count\":%u,"
        "\"operator_apply_count\":%llu,"
        "\"poisson_solve_count\":%llu,"
        "\"poisson_iteration_count\":%llu,"
        "\"shift_linear_iteration_count\":%llu,"
        "\"device_residency_verified\":%s,"
        "\"hot_loop_telemetry_measured\":%s,"
        "\"hot_loop_allocations\":%llu,"
        "\"hot_loop_h2d_bytes\":%llu,"
        "\"hot_loop_d2h_bytes\":%llu,"
        "\"setup_h2d_transfer_count\":%llu,"
        "\"final_d2h_transfer_count\":%llu,"
        "\"fallback_used\":false}",
        status == FrequencyDomainStatus::interrupted ? "interrupted" : "failed",
        reason != nullptr ? reason : "unknown",
        result->converged_eigenpair_count,
        result->finite_real_eigenpair_count,
        result->positive_frequency_eigenpair_count,
        result->action_residual_evaluated_count,
        result->reconstructed_mode_count,
        result->full_residual_accepted_count,
        std::isfinite(result->slepc_reported_backward_error)
            ? result->slepc_reported_backward_error
            : result->slepc_reported_relative_error,
        result->slepc_reported_backward_error,
        result->slepc_reported_relative_error,
        result->full_residual_reconstruction_relative_error,
        result->magnetic_block_backward_error,
        result->poisson_block_backward_error,
        observed_positive_min_hz,
        observed_positive_max_hz,
        result->executed_subwindows_json[0] != '\0'
            ? result->executed_subwindows_json
            : "[]",
        result->window_certificate_json[0] != '\0'
            ? result->window_certificate_json
            : "{}",
        result->window_subwindow_count,
        result->window_completed_subwindow_count,
        result->window_failed_subwindow_count,
        result->window_empty_subwindow_count,
        result->window_complete ? "true" : "false",
        result->window_failed_subwindow ? "true" : "false",
        result->window_cancelled ? "true" : "false",
        result->stop_reason[0] != '\0' ? result->stop_reason : "unknown",
        persistence.persistence_verified ? "true" : "false",
        persistence.persistence_verified ? "true" : "false",
        persistence.operator_context_reused ? "true" : "false",
        persistence.solver_context_reused ? "true" : "false",
        persistence.public_petsc_object_ids_reused ? "true" : "false",
        persistence.persistence_verified ? "true" : "false",
        static_cast<unsigned long long>(persistence.operator_context_generation),
        static_cast<unsigned long long>(persistence.solver_context_generation),
        static_cast<unsigned long long>(persistence.solve_control_generation),
        persistence.reuse_mask,
        persistence.invalidation_reason,
        result->operator_context_signature,
        static_cast<int>(result->eps_converged_reason),
        result->eps_reason_available ? "true" : "false",
        result->eps_stop_reason[0] != '\0' ? result->eps_stop_reason : "unknown",
        result->eps_cancellation_observed ? "true" : "false",
        result->eps_monitor_iteration_count,
        static_cast<unsigned long long>(result->operator_apply_count),
        static_cast<unsigned long long>(result->poisson_solve_count),
        static_cast<unsigned long long>(result->poisson_iteration_count),
        static_cast<unsigned long long>(result->shift_linear_iteration_count),
        result->device_residency_verified ? "true" : "false",
        result->hot_loop_telemetry_measured ? "true" : "false",
        static_cast<unsigned long long>(result->hot_loop_allocations),
        static_cast<unsigned long long>(result->hot_loop_h2d_bytes),
        static_cast<unsigned long long>(result->hot_loop_d2h_bytes),
        static_cast<unsigned long long>(result->setup_h2d_transfer_count),
        static_cast<unsigned long long>(result->final_d2h_transfer_count));
    if (!sanitize_nonfinite_json(result->diagnostics_json, sizeof(result->diagnostics_json))) {
        fail_diagnostics_json_sanitization(result);
    }
    return result->status;
}

bool validate_problem(
    const PoissonAirboxEigenBlockProblem &problem,
    PoissonAirboxModalEigenResult *result,
    const char **failure_reason,
    bool allow_internal_refinement_count = false,
    bool allow_zero_target = false,
    bool for_cudss_augmented = false) noexcept
{
    if (failure_reason != nullptr) {
        *failure_reason = "gpu_k0_scope_mismatch";
    }
    result->q_dof_count = problem.q_dof_count;
    result->phi_dof_count = problem.phi_dof_count;
    result->augmented_dof_count = problem.q_dof_count + problem.phi_dof_count;
    result->magnetic_pair_count = problem.magnetic_pair_count;
    result->airbox_pair_count = problem.airbox_pair_count;
    result->expected_reference_frequency_hz = problem.expected_reference_frequency_hz;
    const bool production_scope =
        problem.production_shared_domain &&
        string_equals(problem.assembly_kind, "mfem_weak_form_shared_domain");
    const bool validation_scope =
        problem.validation_only_adapter &&
        string_equals(problem.assembly_kind, "synthetic_algebraic_oracle");
    const auto present = [](const char *value) noexcept {
        return value != nullptr && value[0] != '\0';
    };
    const bool canonical_identity_complete =
        present(problem.mesh_generation_identity) &&
        present(problem.equilibrium_digest) &&
        present(problem.bias_field_sample_signature) &&
        present(problem.boundary_gauge_digest) &&
        present(problem.operator_input_digest);
    const bool nearest_target = string_equals(problem.target_kind, "nearest_frequency");
    const bool window_target = string_equals(problem.target_kind, "frequency_window");
    const bool valid_nearest_target = nearest_target &&
        std::isfinite(problem.target_frequency_hz) &&
        (allow_zero_target ? problem.target_frequency_hz >= 0.0 : problem.target_frequency_hz > 0.0);
    const bool valid_window_target = window_target &&
        std::isfinite(problem.frequency_min_hz) &&
        std::isfinite(problem.frequency_max_hz) &&
        problem.frequency_min_hz >= 0.0 &&
        problem.frequency_max_hz > problem.frequency_min_hz &&
        std::isfinite(problem.target_frequency_hz) &&
        problem.target_frequency_hz >= problem.frequency_min_hz &&
        problem.target_frequency_hz <= problem.frequency_max_hz;
    const bool valid_target = valid_nearest_target || valid_window_target;
    const bool valid_conventions =
        string_equals(problem.phasor_convention, "exp_plus_i_omega_t") &&
        string_equals(
            problem.eigenvalue_convention,
            "lambda_imag_positive_frequency");
    const std::uint32_t max_requested_count = for_cudss_augmented
        ? 512u
        : (allow_internal_refinement_count ? 128u : 64u);
    const bool valid_requested_count = problem.requested_mode_count > 0u &&
        problem.requested_mode_count <= max_requested_count;
    const bool valid_iteration_budgets = problem.max_outer_iterations > 0u &&
        problem.max_linear_iterations > 0u;
    const bool certificate_v6 =
        string_equals(problem.periodic_mesh_certificate_schema, "periodic_mesh_certificate.v6");
    const bool robin_outer =
        string_equals(problem.outer_boundary_kind, "poisson_robin") ||
        string_equals(problem.outer_boundary_kind, "poisson_robin_local") ||
        string_equals(problem.outer_boundary_kind, "poisson_dtn_robin");
    const bool dirichlet_outer =
        string_equals(problem.outer_boundary_kind, "poisson_dirichlet");
    const bool coercive_boundary =
        (robin_outer && std::isfinite(problem.robin_beta) && problem.robin_beta > 0.0 &&
         string_equals(problem.gauge_policy, "none") &&
         string_equals(problem.gauge_reason, "coercive_outer_boundary")) ||
        (dirichlet_outer && std::isfinite(problem.robin_beta) && problem.robin_beta >= 0.0 &&
         string_equals(problem.gauge_policy, "none") &&
         (string_equals(problem.gauge_reason, "coercive_outer_boundary") ||
          string_equals(problem.gauge_reason, "dirichlet_outer_boundary")));
    const bool valid_phi_mean_weights =
        problem.phi_dof_count >= 2u &&
        problem.phi_mean_weights != nullptr &&
        problem.phi_mean_weights_count == problem.phi_dof_count;
    const bool pure_neumann_k0_boundary =
        for_cudss_augmented &&
        string_equals(problem.outer_boundary_kind, "pure_neumann") &&
        string_equals(problem.gauge_policy, "mean_zero_augmented") &&
        valid_phi_mean_weights;
    const bool periodic_demag_identity =
        string_equals(problem.demag_kind, "periodic_airbox_k0") &&
        (production_scope || validation_scope) &&
        problem.magnetic_pair_count > 0u && problem.airbox_pair_count > 0u &&
        (coercive_boundary || pure_neumann_k0_boundary);
    // The isolated open-airbox K0 lane is production-only. The shared-domain
    // importer has already accepted the certificate-bound identity maps,
    // rejected periodic pair/seam metadata, and bound the coercive exterior
    // boundary (Robin or Dirichlet) before this adapter receives its blocks.
    const bool open_demag_identity =
        string_equals(problem.demag_kind, "open_airbox_k0") &&
        production_scope && !problem.validation_only_adapter && certificate_v6 &&
        problem.magnetic_pair_count == 0u && problem.airbox_pair_count == 0u &&
        coercive_boundary;
    const bool valid_demag_identity =
        periodic_demag_identity || open_demag_identity;
    const bool structural_invalid =
        problem.abi_version != kPoissonAirboxEigenBlockProblemAbiVersion ||
        problem.struct_size < sizeof(PoissonAirboxEigenBlockProblem) ||
        (!production_scope && !validation_scope) ||
        !problem.k0_only ||
        (for_cudss_augmented && !problem.alpha_zero_required) ||
        !problem.real_fem_blocks ||
        !valid_demag_identity || !certificate_v6 ||
        problem.q_dof_count < 2u || (problem.q_dof_count % 2u) != 0u ||
        problem.phi_dof_count == 0u ||
        problem.q_dof_count > static_cast<std::uint64_t>(std::numeric_limits<PetscInt>::max()) / 2u ||
        problem.phi_dof_count > static_cast<std::uint64_t>(std::numeric_limits<PetscInt>::max()) ||
        !std::isfinite(problem.residual_tolerance) || problem.residual_tolerance <= 0.0 ||
        !valid_csr(problem.A_qq, problem.q_dof_count, problem.q_dof_count) ||
        !valid_csr(problem.A_qphi, problem.q_dof_count, problem.phi_dof_count) ||
        !valid_csr(problem.A_phiq, problem.phi_dof_count, problem.q_dof_count) ||
        !valid_csr(problem.A_phiphi, problem.phi_dof_count, problem.phi_dof_count) ||
        !valid_csr(problem.B_qq, problem.q_dof_count, problem.q_dof_count);
    if (production_scope && !canonical_identity_complete) {
        if (failure_reason != nullptr) {
            *failure_reason = "gpu_k0_canonical_identity_incomplete";
        }
    } else if (!valid_requested_count) {
        if (failure_reason != nullptr) {
            *failure_reason = "gpu_k0_requested_mode_count_invalid";
        }
    } else if (!valid_target) {
        if (failure_reason != nullptr) {
            *failure_reason = "gpu_k0_target_invalid";
        }
    } else if (!valid_conventions) {
        if (failure_reason != nullptr) {
            *failure_reason = "gpu_k0_convention_invalid";
        }
    } else if (!valid_iteration_budgets) {
        if (failure_reason != nullptr) {
            *failure_reason = "gpu_k0_iteration_budget_invalid";
        }
    } else if (structural_invalid) {
        if (failure_reason != nullptr) {
            *failure_reason = "gpu_k0_scope_mismatch";
        }
    }
    if ((production_scope && !canonical_identity_complete) ||
        !valid_requested_count || !valid_target || !valid_conventions ||
        !valid_iteration_budgets || structural_invalid) {
        copy_message(
            result->error_message,
            sizeof(result->error_message),
            "GPU PETSc/SLEPc K0 requires a certified shared-domain descriptor");
        return false;
    }
    return true;
}

void write_cudss_symbolic_memory_observation_json(
    const CudssSymbolicMemoryObservation &observation,
    char *buffer,
    std::size_t capacity) noexcept
{
    if (buffer == nullptr || capacity == 0) {
        return;
    }
    if (!observation.available) {
        std::snprintf(buffer, capacity, "null");
        return;
    }
    const int written = std::snprintf(
        buffer,
        capacity,
        "{\"schema_version\":\"cudss_symbolic_memory_observation.v1\","
        "\"estimated_peak_device_bytes\":%llu,"
        "\"effective_hard_capacity_bytes\":%llu,"
        "\"device_free_bytes_at_analysis\":%llu,"
        "\"device_hard_reserve_bytes\":%llu,"
        "\"device_total_bytes_at_analysis\":%llu}",
        static_cast<unsigned long long>(observation.estimated_peak_device_bytes),
        static_cast<unsigned long long>(observation.effective_hard_capacity_bytes),
        static_cast<unsigned long long>(observation.device_free_bytes_at_analysis),
        static_cast<unsigned long long>(observation.device_hard_reserve_bytes),
        static_cast<unsigned long long>(observation.device_total_bytes_at_analysis));
    if (written < 0 || static_cast<std::size_t>(written) >= capacity) {
        std::snprintf(buffer, capacity, "null");
    }
}

void write_success_diagnostics(
    const PoissonAirboxEigenBlockProblem &problem,
    const PoissonAirboxModalEigenResult &result,
    const char *matrix_type,
    const char *vector_type,
    const char *basis_type,
    const char *poisson_pc_type,
    const char *shift_pc_type,
    const char *eigensolver_operator_kind,
    PoissonAirboxModalEigenResult *out) noexcept
{
    const bool validation_only = problem.validation_only_adapter;
    const bool complete = result.status == FrequencyDomainStatus::ok;
    const GpuPersistenceSnapshot &persistence = latest_persistence_snapshot();
    const char *status = complete
        ? "ok"
        : result.status == FrequencyDomainStatus::interrupted ? "interrupted" : "failed";
    const bool production_implication =
        !validation_only &&
        problem.production_shared_domain &&
        string_equals(problem.assembly_kind, "mfem_weak_form_shared_domain");
    const char *execution_lane = production_implication ? "production_gpu" : "validation_gpu";
    const bool scalable_selected_spectrum =
        production_implication &&
        string_equals(eigensolver_operator_kind, "matrix_free_schur_cuda");
    const bool modal_solver_device_resident =
        production_implication && result.device_residency_verified;
    const bool legacy_cudss_general =
        is_non_hermitian_gpu_problem(problem) && string_equals(shift_pc_type, "shell");
    const char *cudss_matrix_type_str = [&]() {
        switch (result.cudss_matrix_type_code) {
        case FULLMAG_FEM_CUDSS_MTYPE_GENERAL:
            return "CUDSS_MTYPE_GENERAL";
        case FULLMAG_FEM_CUDSS_MTYPE_HERMITIAN:
            return "CUDSS_MTYPE_HERMITIAN";
        case FULLMAG_FEM_CUDSS_MTYPE_SYMMETRIC:
            return "CUDSS_MTYPE_SYMMETRIC";
        case FULLMAG_FEM_CUDSS_MTYPE_HPD:
            return "CUDSS_MTYPE_HPD";
        case FULLMAG_FEM_CUDSS_MTYPE_SPD:
            return "CUDSS_MTYPE_SPD";
        default:
            return legacy_cudss_general ? "CUDSS_MTYPE_GENERAL" : "none";
        }
    }();
    const char *cudss_matrix_view_str = [&]() {
        switch (result.cudss_matrix_view_code) {
        case FULLMAG_FEM_CUDSS_MVIEW_FULL:
            return "CUDSS_MVIEW_FULL";
        case FULLMAG_FEM_CUDSS_MVIEW_LOWER:
            return "CUDSS_MVIEW_LOWER";
        case FULLMAG_FEM_CUDSS_MVIEW_UPPER:
            return "CUDSS_MVIEW_UPPER";
        default:
            return legacy_cudss_general ? "CUDSS_MVIEW_FULL" : "none";
        }
    }();
    const char *spectral_transform = validation_only
        ? "bounded_full_spectrum_shift"
        : "shift_invert";
    const char *eigensolver = validation_only
        ? "slepc_lapack"
        : "slepc_krylovschur";
    const char *poisson_solver = validation_only
        ? "preonly_cuda_ilu"
        : string_equals(poisson_pc_type, "jacobi")
            ? "cg_cuda_jacobi"
            : "cg_hypre_boomeramg";
    char cudss_memory_json[512]{};
    write_cudss_symbolic_memory_observation_json(
        result.cudss_symbolic_memory_observation,
        cudss_memory_json,
        sizeof(cudss_memory_json));
    std::snprintf(
        out->diagnostics_json,
        sizeof(out->diagnostics_json),
        "{"
        "\"schema_version\":\"poisson_airbox_modal_eigen_gpu_petsc.v1\","
        "\"status\":\"%s\","
        "\"complete\":%s,"
        "\"study_product\":\"modal_eigen\","
        "\"solver_adapter\":\"k0_poisson_airbox_gpu_petsc_slepc\","
        "\"cudss_matrix_type\":\"%s\","
        "\"cudss_matrix_view\":\"%s\","
        "\"cudss_symbolic_memory_observation\":%s,"
        "\"non_hermitian\":%s,"
        "\"execution_lane\":\"%s\","
        "\"q_dof_count\":%llu,"
        "\"phi_dof_count\":%llu,"
        "\"augmented_dof_count\":%llu,"
        "\"magnetization_order\":%u,"
        "\"potential_order\":%u,"
        "\"requested_execution\":\"production_gpu\","
        "\"resolved_execution\":\"production_gpu\","
        "\"assembly_kind\":\"%s\","
        "\"test_id\":\"%s\","
        "\"demag_kind\":\"%s\","
        "\"boundary_gauge_digest\":\"%s\","
        "\"periodic_mesh_certificate_schema\":\"%s\","
        "\"magnetic_pair_count\":%llu,"
        "\"airbox_pair_count\":%llu,"
        "\"production_implication\":%s,"
        "\"production_shared_domain\":%s,"
        "\"validation_only\":%s,"
        "\"outer_boundary_kind\":\"%s\","
        "\"robin_beta\":%.17g,"
        "\"robin_beta_unit\":\"1/m\","
        "\"gauge_policy\":\"%s\","
        "\"gauge_reason\":\"%s\","
        "\"phasor_convention\":\"%s\","
        "\"eigenvalue_convention\":\"%s\","
        "\"spectral_pencil_kind\":\"real_frequency_rotated\","
        "\"target_representation\":\"tau=omega_target\","
        "\"target_tau_rad_s\":%.17g,"
        "\"persistent_solver_context\":%s,"
        "\"persistent_context_verified\":%s,"
        "\"operator_context_reused\":%s,"
        "\"solver_context_reused\":%s,"
        "\"public_petsc_object_ids_reused\":%s,"
        "\"persistence_verified\":%s,"
        "\"operator_context_generation\":%llu,"
        "\"solver_context_generation\":%llu,"
        "\"solve_control_generation\":%llu,"
        "\"reuse_mask\":\"0x%08x\","
        "\"invalidation_reason\":\"%s\","
        "\"operator_context_signature\":\"%s\","
        "\"gpu_device_resident_modal_eigensolver\":%s,"
        "\"device_residency_verified\":%s,"
        "\"device_residual_certification\":%s,"
        "\"residual_evaluation_lane\":\"petsc_cuda_device_blocks\","
        "\"residual_host_vector_reconstruction\":false,"
        "\"petsc_matrix_type\":\"%s\","
        "\"petsc_vector_type\":\"%s\","
        "\"slepc_basis_vector_type\":\"%s\","
        "\"eigensolver_operator_kind\":\"%s\","
        "\"poisson_pc_type\":\"%s\","
        "\"shift_pc_type\":\"%s\","
        "\"poisson_solver\":\"%s\","
        "\"spectral_transform\":\"%s\","
        "\"eigensolver\":\"%s\","
        "\"true_residual_convergence\":true,"
        "\"certified_residual_tolerance\":%.17g,"
        "\"transformed_eigensolver_tolerance\":%.17g,"
        "\"inner_linear_tolerance\":%.17g,"
        "\"preconditioner_buffer_location\":\"device\","
        "\"operator_buffer_location\":\"device\","
        "\"krylov_vector_location\":\"device\","
        "\"per_iteration_h2d_transfer_count\":0,"
        "\"per_iteration_d2h_transfer_count\":0,"
        "\"per_iteration_full_vector_transfers\":0,"
        "\"per_iteration_transfer_telemetry_measured\":false,"
        "\"hot_loop_telemetry_measured\":%s,"
        "\"hot_loop_allocations\":%llu,"
        "\"hot_loop_h2d_bytes\":%llu,"
        "\"hot_loop_d2h_bytes\":%llu,"
        "\"scalable_selected_spectrum\":%s,"
        "\"setup_h2d_transfer_count\":%llu,"
        "\"final_d2h_transfer_count\":%llu,"
        "\"setup_h2d_block_transfers\":%llu,"
        "\"final_d2h_vector_transfers\":%llu,"
        "\"operator_apply_count\":%llu,"
        "\"poisson_solve_count\":%llu,"
        "\"poisson_iteration_count\":%llu,"
        "\"shift_linear_iteration_count\":%llu,"
        "\"eps_converged_reason\":%d,"
        "\"eps_reason_available\":%s,"
        "\"eps_stop_reason\":\"%s\","
        "\"eps_cancellation_observed\":%s,"
        "\"eps_monitor_iteration_count\":%u,"
        "\"window_complete\":%s,"
        "\"window_failed_subwindow\":%s,"
        "\"window_cancelled\":%s,"
        "\"window_subwindow_count\":%u,"
        "\"window_completed_subwindow_count\":%u,"
        "\"window_failed_subwindow_count\":%u,"
        "\"window_empty_subwindow_count\":%u,"
        "\"stop_reason\":\"%s\","
        "\"window_certificate\":%s,"
        "\"executed_subwindows\":%s,"
        "\"fallback_used\":false,"
        "\"cpu_fallback\":\"disabled\","
        "\"converged_eigenpair_count\":%u,"
        "\"accepted_mode_count\":%u,"
        "\"action_residual_evaluated_count\":%u,"
        "\"full_residual_accepted_count\":%u,"
        "\"outer_iterations\":%u,"
        "\"frequency_hz\":%.17g,"
        "\"residual_tolerance\":%.17g,"
        "\"best_action_residual\":%.17g,"
        "\"slepc_reported_backward_error\":%.17g,"
        "\"slepc_reported_relative_error\":%.17g,"
        "\"best_full_residual\":%.17g,"
        "\"magnetic_block_backward_error\":%.17g,"
        "\"poisson_block_backward_error\":%.17g,"
        "\"gauge_constraint_backward_error\":%.17g,"
        "\"poisson_constraint_relative_residual\":%.17g,"
        "\"full_residual_reconstruction_relative_error\":%.17g,"
        "\"full_residual_certified\":%s,"
        "\"block_residuals\":{"
            "\"eps_q\":%.17g,"
            "\"eps_phi\":%.17g,"
            "\"eps_gauge\":%.17g,"
            "\"eps_full\":%.17g,"
            "\"certification_tolerance\":%.17g,"
            "\"certified\":%s},"
        "\"boundary_gauge\":{"
            "\"magnetostatic_bc\":\"%s\","
            "\"outer_boundary_kind\":\"%s\","
            "\"robin_beta\":%.17g,"
            "\"robin_beta_unit\":\"1/m\","
            "\"gauge_policy\":\"%s\","
            "\"gauge_reason\":\"%s\","
            "\"eta_row_present\":false},"
        "\"certification\":{"
            "\"full_residual_certified\":%s}"
        "}",
        status,
        complete ? "true" : "false",
        cudss_matrix_type_str,
        cudss_matrix_view_str,
        cudss_memory_json,
        is_non_hermitian_gpu_problem(problem) ? "true" : "false",
        execution_lane,
        static_cast<unsigned long long>(result.q_dof_count),
        static_cast<unsigned long long>(result.phi_dof_count),
        static_cast<unsigned long long>(result.augmented_dof_count),
        problem.magnetization_order,
        problem.potential_order,
        problem.assembly_kind,
        problem.test_id != nullptr ? problem.test_id : "",
        problem.demag_kind != nullptr ? problem.demag_kind : "",
        problem.boundary_gauge_digest != nullptr ? problem.boundary_gauge_digest : "",
        problem.periodic_mesh_certificate_schema != nullptr
            ? problem.periodic_mesh_certificate_schema
            : "",
        static_cast<unsigned long long>(problem.magnetic_pair_count),
        static_cast<unsigned long long>(problem.airbox_pair_count),
        production_implication ? "true" : "false",
        problem.production_shared_domain ? "true" : "false",
        validation_only ? "true" : "false",
        problem.outer_boundary_kind != nullptr ? problem.outer_boundary_kind : "",
        problem.robin_beta,
        problem.gauge_policy != nullptr ? problem.gauge_policy : "",
        problem.gauge_reason != nullptr ? problem.gauge_reason : "",
        problem.phasor_convention != nullptr ? problem.phasor_convention : "",
        problem.eigenvalue_convention != nullptr ? problem.eigenvalue_convention : "",
        2.0 * 3.14159265358979323846264338327950288 * problem.target_frequency_hz,
        persistence.persistence_verified ? "true" : "false",
        persistence.persistence_verified ? "true" : "false",
        persistence.operator_context_reused ? "true" : "false",
        persistence.solver_context_reused ? "true" : "false",
        persistence.public_petsc_object_ids_reused ? "true" : "false",
        persistence.persistence_verified ? "true" : "false",
        static_cast<unsigned long long>(persistence.operator_context_generation),
        static_cast<unsigned long long>(persistence.solver_context_generation),
        static_cast<unsigned long long>(persistence.solve_control_generation),
        persistence.reuse_mask,
        persistence.invalidation_reason,
        result.operator_context_signature,
        modal_solver_device_resident ? "true" : "false",
        result.device_residency_verified ? "true" : "false",
        result.device_residency_verified ? "true" : "false",
        matrix_type != nullptr ? matrix_type : "",
        vector_type != nullptr ? vector_type : "",
        basis_type != nullptr ? basis_type : "",
        eigensolver_operator_kind != nullptr ? eigensolver_operator_kind : "",
        poisson_pc_type != nullptr ? poisson_pc_type : "",
        shift_pc_type != nullptr ? shift_pc_type : "",
        poisson_solver,
        spectral_transform,
        eigensolver,
        problem.residual_tolerance,
        transformed_eigensolver_tolerance(problem.residual_tolerance),
        inner_linear_tolerance(problem.residual_tolerance),
        result.hot_loop_telemetry_measured ? "true" : "false",
        static_cast<unsigned long long>(result.hot_loop_allocations),
        static_cast<unsigned long long>(result.hot_loop_h2d_bytes),
        static_cast<unsigned long long>(result.hot_loop_d2h_bytes),
        scalable_selected_spectrum ? "true" : "false",
        static_cast<unsigned long long>(result.setup_h2d_transfer_count),
        static_cast<unsigned long long>(result.final_d2h_transfer_count),
        static_cast<unsigned long long>(result.setup_h2d_transfer_count),
        static_cast<unsigned long long>(result.final_d2h_transfer_count),
        static_cast<unsigned long long>(result.operator_apply_count),
        static_cast<unsigned long long>(result.poisson_solve_count),
        static_cast<unsigned long long>(result.poisson_iteration_count),
        static_cast<unsigned long long>(result.shift_linear_iteration_count),
        static_cast<int>(result.eps_converged_reason),
        result.eps_reason_available ? "true" : "false",
        result.eps_stop_reason[0] != '\0' ? result.eps_stop_reason : "unknown",
        result.eps_cancellation_observed ? "true" : "false",
        result.eps_monitor_iteration_count,
        result.window_complete ? "true" : "false",
        result.window_failed_subwindow ? "true" : "false",
        result.window_cancelled ? "true" : "false",
        result.window_subwindow_count,
        result.window_completed_subwindow_count,
        result.window_failed_subwindow_count,
        result.window_empty_subwindow_count,
        result.stop_reason[0] != '\0' ? result.stop_reason : "unknown",
        result.window_certificate_json[0] != '\0'
            ? result.window_certificate_json
            : "{}",
        result.executed_subwindows_json[0] != '\0'
            ? result.executed_subwindows_json
            : "[]",
        result.converged_eigenpair_count,
        result.accepted_mode_count,
        result.action_residual_evaluated_count,
        result.full_residual_accepted_count,
        result.outer_iterations,
        result.frequency_hz,
        problem.residual_tolerance,
        std::isfinite(result.slepc_reported_backward_error)
            ? result.slepc_reported_backward_error
            : result.slepc_reported_relative_error,
        result.slepc_reported_backward_error,
        result.slepc_reported_relative_error,
        result.full_residual_reconstruction_relative_error,
        result.magnetic_block_backward_error,
        result.poisson_block_backward_error,
        result.gauge_constraint_backward_error,
        result.poisson_constraint_relative_residual,
        result.full_residual_reconstruction_relative_error,
        result.full_residual_certified ? "true" : "false",
        result.magnetic_block_backward_error,
        result.poisson_block_backward_error,
        result.gauge_constraint_backward_error,
        result.full_residual_reconstruction_relative_error,
        problem.residual_tolerance,
        result.full_residual_certified ? "true" : "false",
        problem.demag_kind != nullptr ? problem.demag_kind : "",
        problem.outer_boundary_kind != nullptr ? problem.outer_boundary_kind : "",
        problem.robin_beta,
        problem.gauge_policy != nullptr ? problem.gauge_policy : "",
        problem.gauge_reason != nullptr ? problem.gauge_reason : "",
        result.full_residual_certified ? "true" : "false");
    if (!sanitize_nonfinite_json(out->diagnostics_json, sizeof(out->diagnostics_json))) {
        fail_diagnostics_json_sanitization(out);
    }
}

FrequencyDomainStatus solve_gpu_single_shift_locked(
    const PoissonAirboxEigenBlockProblem &problem,
    PoissonAirboxModalEigenResult *out_result,
    bool allow_internal_refinement_count,
    bool allow_zero_target) noexcept;

FrequencyDomainStatus solve_gpu_frequency_window_locked(
    const PoissonAirboxEigenBlockProblem &problem,
    PoissonAirboxModalEigenResult *out_result) noexcept
{
    struct WindowCandidate {
        PoissonAirboxModalEigenResult::AcceptedMode mode{};
        std::uint32_t pass_index = 0u;
    };
    struct WindowTotals {
        std::uint64_t converged = 0u;
        std::uint64_t finite = 0u;
        std::uint64_t positive = 0u;
        std::uint64_t residual = 0u;
        std::uint64_t reconstructed = 0u;
        std::uint64_t accepted = 0u;
        std::uint64_t iterations = 0u;
        std::uint64_t setup_h2d = 0u;
        std::uint64_t final_d2h = 0u;
        std::uint64_t hot_loop_allocations = 0u;
        std::uint64_t hot_loop_h2d_bytes = 0u;
        std::uint64_t hot_loop_d2h_bytes = 0u;
        std::uint64_t operator_applies = 0u;
        std::uint64_t poisson_solves = 0u;
        std::uint64_t poisson_iterations = 0u;
        std::uint64_t shift_iterations = 0u;
        std::uint32_t eps_monitor_iterations = 0u;
        std::int32_t eps_reason = 0;
        bool eps_reason_available = false;
        bool eps_cancellation_observed = false;
        bool device_residency_observed = false;
        bool device_residency_verified = true;
        bool persistent_context_verified = false;
        bool operator_context_reused = false;
        bool hypre_policy_observed = false;
        bool hypre_policy_configured = true;
        bool hypre_memory_location_device = true;
        bool hypre_execution_policy_device = true;
        bool hypre_vendor_sptrans_enabled = true;
        bool hypre_vendor_spmv_enabled = true;
        bool hypre_vendor_spgemm_enabled = true;
        int hypre_first_error_code = 0;
        std::string hypre_failure_reason{};
        std::uint32_t cudss_matrix_type_code = FULLMAG_FEM_CUDSS_MTYPE_NONE;
        std::uint32_t cudss_matrix_view_code = FULLMAG_FEM_CUDSS_MVIEW_NONE;
        CudssSymbolicMemoryObservation cudss_symbolic_memory_observation{};
    } totals{};
    constexpr std::uint32_t base_subwindow_count = 16u;
    constexpr std::uint32_t refinement_partition_count = 32u;
    constexpr std::uint32_t refinement_subwindow_count =
        refinement_partition_count + 2u;
    constexpr std::uint32_t pass_count = 2u;
    constexpr double cluster_frequency_relative_tolerance = 1.0e-8;
    constexpr double cluster_frequency_absolute_tolerance_hz = 1.0;
    constexpr double subspace_overlap_threshold = 1.0 - 1.0e-6;
    const std::uint64_t split_dimension = 2u * problem.q_dof_count;
    const std::uint64_t maximum_nev = split_dimension >= 6u
        ? split_dimension - 3u
        : (split_dimension >= 4u ? split_dimension - 2u : 0u);
    const auto resolved_nev = [maximum_nev](std::uint32_t requested_count) {
        return std::min<std::uint64_t>(
            maximum_nev,
            4u * static_cast<std::uint64_t>(requested_count));
    };
    if (problem.requested_mode_count >
            std::numeric_limits<std::uint32_t>::max() / 4u ||
        maximum_nev == 0u) {
        copy_message(
            out_result->stop_reason,
            sizeof(out_result->stop_reason),
            "gpu_k0_requested_mode_count_invalid");
        return fail(
            out_result,
            FrequencyDomainStatus::validation_error,
            "GPU K0 frequency window cannot form a guarded nev",
            out_result->stop_reason);
    }
    const std::uint32_t refined_requested_mode_count =
        2u * problem.requested_mode_count;
    const std::uint64_t requested_nev = resolved_nev(problem.requested_mode_count);
    const std::uint64_t refined_nev = resolved_nev(refined_requested_mode_count);
    const bool refined_nev_increased = refined_nev > requested_nev;
    std::array<std::uint32_t, pass_count> pass_planned_subwindow_count{
        base_subwindow_count,
        refinement_subwindow_count};
    std::array<std::uint32_t, pass_count> pass_completed_subwindow_count{};
    std::array<std::uint32_t, pass_count> pass_failed_subwindow_count{};
    std::array<bool, pass_count> pass_cancelled{};
    std::vector<WindowCandidate> candidates;
    candidates.reserve(
        static_cast<std::size_t>(problem.requested_mode_count) * 4u);
    // Candidate selection only needs the accepted mode and its pass. Keep one
    // heap-owned result as the aggregate metadata template instead of copying
    // the ~800 KiB diagnostics record into every candidate.
    std::unique_ptr<PoissonAirboxModalEigenResult> candidate_template_storage(
        new (std::nothrow) PoissonAirboxModalEigenResult{});
    if (!candidate_template_storage) {
        return fail(
            out_result,
            FrequencyDomainStatus::operator_error,
            "GPU K0 frequency-window template allocation failed",
            "gpu_window_template_allocation_failure");
    }
    bool candidate_template_initialized = false;
    bool window_interrupted = false;
    bool window_failed = false;
    std::uint32_t empty_subwindow_count = 0u;
    // The complete two-pass schedule is hundreds of KiB. Keep it off the
    // caller stack, which already contains large modal result records.
    std::vector<char> executed_subwindows(
        sizeof(out_result->executed_subwindows_json),
        '\0');
    std::size_t executed_subwindows_size = 1u;
    executed_subwindows[0] = '[';
    bool schedule_complete = true;
    auto append_schedule = [&](const char *format, auto... values) {
        if (!schedule_complete ||
            executed_subwindows_size >= executed_subwindows.size()) {
            schedule_complete = false;
            return;
        }
        const int written = std::snprintf(
            executed_subwindows.data() + executed_subwindows_size,
            executed_subwindows.size() - executed_subwindows_size,
            format,
            values...);
        if (written < 0 ||
            static_cast<std::size_t>(written) >=
                executed_subwindows.size() - executed_subwindows_size) {
            schedule_complete = false;
            return;
        }
        executed_subwindows_size += static_cast<std::size_t>(written);
    };
    const auto accumulate = [&](const PoissonAirboxModalEigenResult &result) {
        totals.converged += result.converged_eigenpair_count;
        totals.finite += result.finite_real_eigenpair_count;
        totals.positive += result.positive_frequency_eigenpair_count;
        totals.residual += result.action_residual_evaluated_count;
        totals.reconstructed += result.reconstructed_mode_count;
        totals.accepted += result.full_residual_accepted_count;
        totals.iterations += result.outer_iterations;
        totals.setup_h2d += result.setup_h2d_transfer_count;
        totals.final_d2h += result.final_d2h_transfer_count;
        totals.hot_loop_allocations += result.hot_loop_allocations;
        totals.hot_loop_h2d_bytes += result.hot_loop_h2d_bytes;
        totals.hot_loop_d2h_bytes += result.hot_loop_d2h_bytes;
        totals.operator_applies += result.operator_apply_count;
        totals.poisson_solves += result.poisson_solve_count;
        totals.poisson_iterations += result.poisson_iteration_count;
        totals.shift_iterations += result.shift_linear_iteration_count;
        totals.eps_monitor_iterations = std::max(
            totals.eps_monitor_iterations,
            result.eps_monitor_iteration_count);
        totals.eps_reason = result.eps_converged_reason;
        totals.eps_reason_available =
            totals.eps_reason_available || result.eps_reason_available;
        totals.eps_cancellation_observed =
            totals.eps_cancellation_observed || result.eps_cancellation_observed;
        totals.persistent_context_verified =
            totals.persistent_context_verified || result.persistent_context_verified;
        totals.operator_context_reused =
            totals.operator_context_reused || result.operator_context_reused;
        totals.hypre_policy_observed = totals.hypre_policy_observed || result.hypre_device_policy_observed;
        if (result.cudss_matrix_type_code != FULLMAG_FEM_CUDSS_MTYPE_NONE) {
            totals.cudss_matrix_type_code = result.cudss_matrix_type_code;
            totals.cudss_matrix_view_code = result.cudss_matrix_view_code;
        }
        const auto &memory_observation = result.cudss_symbolic_memory_observation;
        if (memory_observation.available &&
            (!totals.cudss_symbolic_memory_observation.available ||
             memory_observation.estimated_peak_device_bytes >
                 totals.cudss_symbolic_memory_observation.estimated_peak_device_bytes)) {
            totals.cudss_symbolic_memory_observation = memory_observation;
        }
        if (result.hypre_device_policy_observed) {
            totals.hypre_policy_observed = true;
            totals.hypre_policy_configured =
                totals.hypre_policy_configured && result.hypre_device_policy_configured;
            totals.hypre_memory_location_device =
                totals.hypre_memory_location_device && result.hypre_memory_location_device;
            totals.hypre_execution_policy_device =
                totals.hypre_execution_policy_device && result.hypre_execution_policy_device;
            totals.hypre_vendor_sptrans_enabled =
                totals.hypre_vendor_sptrans_enabled && result.hypre_vendor_sptrans_enabled;
            totals.hypre_vendor_spmv_enabled =
                totals.hypre_vendor_spmv_enabled && result.hypre_vendor_spmv_enabled;
            totals.hypre_vendor_spgemm_enabled =
                totals.hypre_vendor_spgemm_enabled && result.hypre_vendor_spgemm_enabled;
            if (totals.hypre_first_error_code == 0 && result.hypre_first_error_code != 0) {
                totals.hypre_first_error_code = result.hypre_first_error_code;
                totals.hypre_failure_reason = result.hypre_failure_reason;
            }
        }
    };
    const auto q_duplicate = [&](const WindowCandidate &existing,
                                 const PoissonAirboxModalEigenResult::AcceptedMode &mode,
                                 std::uint32_t pass_index) {
        if (existing.pass_index != pass_index ||
            existing.mode.full_vector.size() <
                static_cast<std::size_t>(problem.q_dof_count) ||
            mode.full_vector.size() <
                static_cast<std::size_t>(problem.q_dof_count)) {
            return false;
        }
        const double frequency_scale = std::max(
            std::abs(existing.mode.frequency_hz),
            std::abs(mode.frequency_hz));
        const double frequency_tolerance_hz = std::max(
            cluster_frequency_absolute_tolerance_hz,
            cluster_frequency_relative_tolerance * frequency_scale);
        if (std::abs(existing.mode.frequency_hz - mode.frequency_hz) >
            frequency_tolerance_hz) {
            return false;
        }
        Complex overlap = 0.0;
        double existing_norm = 0.0;
        double candidate_norm = 0.0;
        for (std::size_t component = 0;
             component < static_cast<std::size_t>(problem.q_dof_count);
             ++component) {
            overlap += std::conj(existing.mode.full_vector[component]) *
                mode.full_vector[component];
            existing_norm += std::norm(existing.mode.full_vector[component]);
            candidate_norm += std::norm(mode.full_vector[component]);
        }
        return std::abs(overlap) /
            (std::sqrt(existing_norm * candidate_norm) + 1.0e-300) >=
            1.0 - 1.0e-6;
    };
    const double window_width =
        problem.frequency_max_hz - problem.frequency_min_hz;
    const double refinement_spacing =
        window_width / static_cast<double>(refinement_partition_count);
    double refinement_first_shift_hz = 0.0;
    double refinement_last_shift_hz = 0.0;
    if (!compute_modal_window_refinement_shift_bounds(
            problem.frequency_min_hz,
            problem.frequency_max_hz,
            refinement_partition_count,
            &refinement_first_shift_hz,
            &refinement_last_shift_hz)) {
        copy_message(
            out_result->stop_reason,
            sizeof(out_result->stop_reason),
            "gpu_frequency_window_refinement_bounds_unrepresentable");
        return fail(
            out_result,
            FrequencyDomainStatus::validation_error,
            "GPU K0 frequency window cannot represent positive exterior refinement shifts",
            out_result->stop_reason);
    }
    const double lower_coverage_margin_hz =
        problem.frequency_min_hz - refinement_first_shift_hz;
    const double upper_coverage_margin_hz =
        refinement_last_shift_hz - problem.frequency_max_hz;
    const ScopedWindowMinNevCapacity window_nev_scope(
        static_cast<PetscInt>(std::min<std::uint64_t>(
            refined_nev,
            static_cast<std::uint64_t>(std::numeric_limits<PetscInt>::max()))));
    const auto window_started_at = std::chrono::steady_clock::now();
    for (std::uint32_t pass_index = 0u;
         pass_index < pass_count && !window_interrupted;
         ++pass_index) {
        if (poisson_airbox_modal_cancel_requested(problem)) {
            window_interrupted = true;
            pass_cancelled[pass_index] = true;
            break;
        }
        for (std::uint32_t subwindow_index = 0u;
             subwindow_index < pass_planned_subwindow_count[pass_index];
             ++subwindow_index) {
            const auto subwindow_started_at = std::chrono::steady_clock::now();
            const std::uint32_t current_subwindow =
                1u + (pass_index == 0u
                          ? subwindow_index
                          : base_subwindow_count + subwindow_index);
            PoissonAirboxEigenBlockProblem shifted = problem;
            shifted.progress_window_phase =
                pass_index == 0u ? "base" : "refinement";
            shifted.progress_current_subwindow = current_subwindow;
            shifted.progress_total_subwindows =
                base_subwindow_count + refinement_subwindow_count;
            shifted.progress_subwindow_elapsed_seconds = 0.0;
            shifted.progress_window_elapsed_seconds =
                std::chrono::duration<double>(
                    subwindow_started_at - window_started_at)
                    .count();
            poisson_airbox_modal_emit_progress(
                shifted,
                pass_index == 0u
                    ? "frequency_window_base_subwindow"
                    : "frequency_window_refinement_subwindow",
                "production_gpu",
                subwindow_index,
                0u,
                0u,
                0u,
                0.0);
            if (poisson_airbox_modal_cancel_requested(problem)) {
                window_interrupted = true;
                pass_cancelled[pass_index] = true;
                break;
            }
            shifted.target_kind = "nearest_frequency";
            shifted.target_frequency_hz = pass_index == 0u
                ? problem.frequency_min_hz +
                    (static_cast<double>(subwindow_index) + 0.5) *
                        window_width /
                        static_cast<double>(base_subwindow_count)
                : modal_window_refinement_shift_hz(
                    problem.frequency_min_hz,
                    refinement_spacing,
                    subwindow_index,
                    refinement_partition_count,
                    refinement_first_shift_hz,
                    refinement_last_shift_hz);
            shifted.retain_window_discovery_pool = true;
            shifted.requested_mode_count = pass_index == 0u
                ? problem.requested_mode_count
                : refined_requested_mode_count;
            std::unique_ptr<PoissonAirboxModalEigenResult> shifted_result_storage(
                new (std::nothrow) PoissonAirboxModalEigenResult{});
            if (!shifted_result_storage) {
                return fail(
                    out_result,
                    FrequencyDomainStatus::operator_error,
                    "GPU K0 frequency-window result allocation failed",
                    "gpu_window_result_allocation_failure");
            }
            PoissonAirboxModalEigenResult &shifted_result =
                *shifted_result_storage;
            const FrequencyDomainStatus shifted_status =
                solve_gpu_single_shift_locked(
                    shifted,
                    &shifted_result,
                    pass_index > 0u,
                    problem.frequency_min_hz == 0.0);
            const auto subwindow_finished_at = std::chrono::steady_clock::now();
            const double subwindow_elapsed_seconds =
                std::chrono::duration<double>(
                    subwindow_finished_at - subwindow_started_at)
                    .count();
            shifted.progress_subwindow_elapsed_seconds =
                subwindow_elapsed_seconds;
            shifted.progress_window_elapsed_seconds =
                std::chrono::duration<double>(
                    subwindow_finished_at - window_started_at)
                    .count();
            poisson_airbox_modal_emit_progress(
                shifted,
                "frequency_window_subwindow_complete",
                "production_gpu",
                shifted_result.outer_iterations,
                shifted_result.raw_ritz_in_window_count,
                shifted_result.accepted_mode_count,
                static_cast<std::uint32_t>(std::min<std::uint64_t>(
                    shifted_result.poisson_iteration_count,
                    std::numeric_limits<std::uint32_t>::max())),
                shifted_result.eigen_residual_relative);
            accumulate(shifted_result);
            if (!candidate_template_initialized &&
                shifted_status == FrequencyDomainStatus::ok) {
                *candidate_template_storage = shifted_result;
                candidate_template_initialized = true;
            }
            std::vector<const PoissonAirboxModalEigenResult::AcceptedMode *>
                in_window_modes;
            in_window_modes.reserve(shifted_result.accepted_modes.size());
            for (const auto &mode : shifted_result.accepted_modes) {
                if (mode.frequency_hz >= problem.frequency_min_hz &&
                    mode.frequency_hz <= problem.frequency_max_hz) {
                    in_window_modes.push_back(&mode);
                }
            }
            append_schedule(
                "%s{\"pass\":\"%s\",\"subwindow_index\":%u,"
                "\"shift_frequency_hz\":%.17g,\"requested_nev\":%llu,"
                "\"status\":\"%s\",\"converged_eigenpair_count\":%u,"
                "\"candidate_mode_count\":%u,"
                "\"candidate_mode_count_kind\":\"raw_ritz_in_window\","
                "\"raw_ritz_in_window_count\":%u,"
                "\"action_residual_evaluated_count\":%u,"
                "\"reconstructed_mode_count\":%u,"
                "\"full_residual_accepted_count\":%u,"
                "\"accepted_mode_count\":%zu,"
                "\"elapsed_seconds\":%.17g,"
                "\"stop_reason\":\"%s\",\"accepted_frequencies_hz\":[",
                pass_index == 0u && subwindow_index == 0u ? "" : ",",
                pass_index == 0u ? "base" : "refinement",
                subwindow_index,
                shifted.target_frequency_hz,
                static_cast<unsigned long long>(
                    pass_index == 0u ? requested_nev : refined_nev),
                shifted_status == FrequencyDomainStatus::ok ? "ok" : "failed",
                shifted_result.converged_eigenpair_count,
                shifted_result.raw_ritz_in_window_count,
                shifted_result.raw_ritz_in_window_count,
                shifted_result.action_residual_evaluated_count,
                shifted_result.reconstructed_mode_count,
                shifted_result.full_residual_accepted_count,
                in_window_modes.size(),
                subwindow_elapsed_seconds,
                shifted_result.stop_reason[0] != '\0'
                    ? shifted_result.stop_reason
                    : (shifted_status == FrequencyDomainStatus::ok
                           ? "converged"
                           : "subwindow_failed"));
            for (std::size_t mode_index = 0u;
                 mode_index < in_window_modes.size();
                 ++mode_index) {
                append_schedule(
                    "%s%.17g",
                    mode_index == 0u ? "" : ",",
                    in_window_modes[mode_index]->frequency_hz);
            }
            const auto &attestation = shifted_result.gpu_execution_attestation;
            const auto &phases = attestation.host_phase_boundaries;
            append_schedule(
                "],\"host_phase_boundaries\":{\"setup_begin_ns\":%llu,"
                "\"eps_begin_ns\":%llu,\"eps_end_ns\":%llu,"
                "\"first_export_begin_ns\":%llu,\"last_export_end_ns\":%llu},"
                "\"native_eps_trace\":{\"complete\":%s,\"flags\":%llu,"
                "\"phase_coverage\":%llu,\"counter_coverage\":%llu,"
                "\"observed_activity_records\":%llu}}",
                static_cast<unsigned long long>(phases.setup_begin_ns),
                static_cast<unsigned long long>(phases.eps_begin_ns),
                static_cast<unsigned long long>(phases.eps_end_ns),
                static_cast<unsigned long long>(phases.first_export_begin_ns),
                static_cast<unsigned long long>(phases.last_export_end_ns),
                attestation.native_trace_complete ? "true" : "false",
                static_cast<unsigned long long>(attestation.native_trace_flags),
                static_cast<unsigned long long>(attestation.native_trace_phase_coverage),
                static_cast<unsigned long long>(attestation.native_trace_counter_coverage),
                static_cast<unsigned long long>(attestation.native_trace_observed_activity_records));
            if (shifted_status != FrequencyDomainStatus::ok) {
                if (shifted_status == FrequencyDomainStatus::interrupted) {
                    window_interrupted = true;
                    pass_cancelled[pass_index] = true;
                    totals.eps_cancellation_observed = true;
                    break;
                }
                window_failed = true;
                ++pass_failed_subwindow_count[pass_index];
                continue;
            }
            ++pass_completed_subwindow_count[pass_index];
            totals.device_residency_observed = true;
            totals.device_residency_verified =
                totals.device_residency_verified &&
                shifted_result.device_residency_verified;
            if (in_window_modes.empty()) {
                ++empty_subwindow_count;
            }
            for (const auto &mode : shifted_result.accepted_modes) {
                if (mode.frequency_hz < problem.frequency_min_hz ||
                    mode.frequency_hz > problem.frequency_max_hz) {
                    continue;
                }
                const bool duplicate = std::any_of(
                    candidates.begin(),
                    candidates.end(),
                    [&](const WindowCandidate &existing) {
                        return q_duplicate(existing, mode, pass_index);
                    });
                if (!duplicate) {
                    candidates.emplace_back();
                    WindowCandidate &candidate = candidates.back();
                    candidate.mode = mode;
                    candidate.pass_index = pass_index;
                }
            }
            if (poisson_airbox_modal_cancel_requested(problem)) {
                window_interrupted = true;
                pass_cancelled[pass_index] = true;
                break;
            }
        }
        if (pass_index == 0u &&
            pass_completed_subwindow_count[0] == base_subwindow_count &&
            pass_failed_subwindow_count[0] == 0u) {
            poisson_airbox_modal_emit_progress(
                problem,
                "frequency_window_base_complete",
                "production_gpu",
                base_subwindow_count,
                static_cast<std::uint32_t>(candidates.size()),
                0u,
                0u,
                0.0);
            if (poisson_airbox_modal_cancel_requested(problem)) {
                window_interrupted = true;
                pass_cancelled[1] = true;
            }
        }
    }
    append_schedule("%s", "]");
    if (!schedule_complete) {
        window_failed = true;
        std::snprintf(
            executed_subwindows.data(),
            executed_subwindows.size(),
            "[{\"status\":\"diagnostics_truncated\"}]");
    }
    std::sort(
        candidates.begin(),
        candidates.end(),
        [](const WindowCandidate &left, const WindowCandidate &right) {
            if (left.pass_index != right.pass_index) {
                return left.pass_index < right.pass_index;
            }
            return left.mode.frequency_hz < right.mode.frequency_hz;
        });

    struct WindowCluster {
        double frequency_sum_hz = 0.0;
        std::size_t frequency_sample_count = 0u;
        std::vector<std::size_t> independent_candidate_indices{};
        std::vector<std::vector<Complex>> orthonormal_basis{};

        double frequency_hz() const noexcept
        {
            return frequency_sample_count > 0u
                ? frequency_sum_hz /
                    static_cast<double>(frequency_sample_count)
                : 0.0;
        }
    };
    const auto frequencies_match = [&](double left_hz, double right_hz) {
        const double tolerance_hz = std::max(
            cluster_frequency_absolute_tolerance_hz,
            cluster_frequency_relative_tolerance *
                std::max(std::abs(left_hz), std::abs(right_hz)));
        return std::abs(left_hz - right_hz) <= tolerance_hz;
    };
    const auto build_clusters = [&](std::uint32_t pass_index) {
        std::vector<WindowCluster> clusters;
        for (std::size_t candidate_index = 0u;
             candidate_index < candidates.size();
             ++candidate_index) {
            const WindowCandidate &candidate = candidates[candidate_index];
            if (candidate.pass_index != pass_index ||
                candidate.mode.full_vector.size() <
                    static_cast<std::size_t>(problem.q_dof_count)) {
                continue;
            }
            if (clusters.empty() ||
                !frequencies_match(
                    clusters.back().frequency_hz(),
                    candidate.mode.frequency_hz)) {
                clusters.emplace_back();
            }
            WindowCluster &cluster = clusters.back();
            cluster.frequency_sum_hz += candidate.mode.frequency_hz;
            ++cluster.frequency_sample_count;
            std::vector<Complex> vector(
                candidate.mode.full_vector.begin(),
                candidate.mode.full_vector.begin() +
                    static_cast<std::ptrdiff_t>(problem.q_dof_count));
            for (int orthogonalization_pass = 0;
                 orthogonalization_pass < 2;
                 ++orthogonalization_pass) {
                for (const auto &basis_vector : cluster.orthonormal_basis) {
                    Complex projection = 0.0;
                    for (std::size_t component = 0u;
                         component < vector.size();
                         ++component) {
                        projection += std::conj(basis_vector[component]) *
                            vector[component];
                    }
                    for (std::size_t component = 0u;
                         component < vector.size();
                         ++component) {
                        vector[component] -=
                            projection * basis_vector[component];
                    }
                }
            }
            double norm_squared = 0.0;
            for (const Complex value : vector) {
                norm_squared += std::norm(value);
            }
            const double norm = std::sqrt(norm_squared);
            if (!(norm > 1.0e-8) || !std::isfinite(norm)) {
                continue;
            }
            for (Complex &value : vector) {
                value /= norm;
            }
            cluster.orthonormal_basis.push_back(std::move(vector));
            cluster.independent_candidate_indices.push_back(candidate_index);
        }
        return clusters;
    };
    const std::vector<WindowCluster> base_clusters = build_clusters(0u);
    const std::vector<WindowCluster> refinement_clusters = build_clusters(1u);
    struct ClusterSelection {
        std::vector<std::size_t> cluster_indices{};
        std::size_t covered_mode_count = 0u;
        std::size_t split_cluster_index =
            std::numeric_limits<std::size_t>::max();
        bool complete = false;
        bool splits_cluster = false;
    };
    const std::size_t requested_mode_count = static_cast<std::size_t>(
        problem.requested_mode_count);
    const auto select_clusters = [requested_mode_count](
        const std::vector<WindowCluster> &clusters) {
        ClusterSelection selection{};
        for (std::size_t cluster_index = 0u;
             cluster_index < clusters.size();
             ++cluster_index) {
            const std::size_t rank =
                clusters[cluster_index].orthonormal_basis.size();
            if (rank == 0u) {
                continue;
            }
            if (selection.covered_mode_count + rank > requested_mode_count) {
                selection.splits_cluster = true;
                selection.split_cluster_index = cluster_index;
                break;
            }
            selection.cluster_indices.push_back(cluster_index);
            selection.covered_mode_count += rank;
            if (selection.covered_mode_count == requested_mode_count) {
                selection.complete = true;
                break;
            }
        }
        return selection;
    };
    const ClusterSelection base_selection = select_clusters(base_clusters);
    const ClusterSelection refinement_selection =
        select_clusters(refinement_clusters);
    const bool base_pass_complete =
        pass_completed_subwindow_count[0] == pass_planned_subwindow_count[0] &&
        pass_failed_subwindow_count[0] == 0u &&
        !pass_cancelled[0];
    const bool refinement_pass_complete =
        pass_completed_subwindow_count[1] == pass_planned_subwindow_count[1] &&
        pass_failed_subwindow_count[1] == 0u &&
        !pass_cancelled[1];
    const bool lower_margin_valid = problem.frequency_min_hz == 0.0
        ? lower_coverage_margin_hz >= 0.0
        : lower_coverage_margin_hz > 0.0;
    const bool coverage_margins_positive =
        std::isfinite(lower_coverage_margin_hz) &&
        std::isfinite(upper_coverage_margin_hz) &&
        lower_margin_valid &&
        upper_coverage_margin_hz > 0.0;
    bool refinement_disagreement = false;
    const char *perturbation_result = "stable";
    double min_subspace_overlap = 1.0;
    if (!refined_nev_increased) {
        refinement_disagreement = true;
        perturbation_result = "refined_nev_not_greater";
    } else if (base_selection.splits_cluster ||
               refinement_selection.splits_cluster) {
        refinement_disagreement = true;
        perturbation_result = "requested_count_splits_cluster";
        min_subspace_overlap = 0.0;
    } else if (base_selection.complete && refinement_selection.complete) {
        if (base_selection.cluster_indices.size() !=
            refinement_selection.cluster_indices.size()) {
            refinement_disagreement = true;
            perturbation_result = "cluster_count_mismatch";
        } else {
            for (std::size_t selected_cluster = 0u;
                 selected_cluster < base_selection.cluster_indices.size();
                 ++selected_cluster) {
                const WindowCluster &base_cluster = base_clusters[
                    base_selection.cluster_indices[selected_cluster]];
                const WindowCluster &refinement_cluster = refinement_clusters[
                    refinement_selection.cluster_indices[selected_cluster]];
                const std::size_t base_rank =
                    base_cluster.orthonormal_basis.size();
                const std::size_t refinement_rank =
                    refinement_cluster.orthonormal_basis.size();
                if (!frequencies_match(
                        base_cluster.frequency_hz(),
                        refinement_cluster.frequency_hz())) {
                    refinement_disagreement = true;
                    perturbation_result = "cluster_frequency_mismatch";
                    break;
                }
                if (base_rank == 0u || base_rank != refinement_rank) {
                    refinement_disagreement = true;
                    perturbation_result = "cluster_rank_mismatch";
                    break;
                }
                double squared_overlap_sum = 0.0;
                for (const auto &base_vector : base_cluster.orthonormal_basis) {
                    for (const auto &refinement_vector :
                         refinement_cluster.orthonormal_basis) {
                        Complex overlap = 0.0;
                        for (std::size_t component = 0u;
                             component < base_vector.size();
                             ++component) {
                            overlap += std::conj(base_vector[component]) *
                                refinement_vector[component];
                        }
                        squared_overlap_sum += std::norm(overlap);
                    }
                }
                const double subspace_overlap = std::sqrt(std::max(
                    0.0,
                    squared_overlap_sum /
                        static_cast<double>(base_rank)));
                min_subspace_overlap = std::min(
                    min_subspace_overlap,
                    std::min(1.0, subspace_overlap));
                if (!std::isfinite(subspace_overlap) ||
                    subspace_overlap < subspace_overlap_threshold) {
                    refinement_disagreement = true;
                    perturbation_result = "invariant_subspace_mismatch";
                    break;
                }
            }
        }
    } else {
        min_subspace_overlap = 0.0;
        if (base_selection.complete != refinement_selection.complete ||
            base_selection.covered_mode_count !=
                refinement_selection.covered_mode_count) {
            refinement_disagreement = true;
            perturbation_result = "cluster_coverage_mismatch";
        } else {
            perturbation_result = "insufficient_requested_mode_coverage";
        }
    }
    if (!coverage_margins_positive && !refinement_disagreement) {
        refinement_disagreement = true;
        perturbation_result = "nonpositive_coverage_margin";
    }
    if (window_interrupted) {
        perturbation_result = "cancelled";
        min_subspace_overlap = 0.0;
    } else if (window_failed || !base_pass_complete ||
               !refinement_pass_complete) {
        perturbation_result = "pass_incomplete";
        min_subspace_overlap = 0.0;
    }

    std::vector<WindowCandidate> selected_base_candidates;
    for (const std::size_t cluster_index : base_selection.cluster_indices) {
        for (const std::size_t candidate_index :
             base_clusters[cluster_index].independent_candidate_indices) {
            selected_base_candidates.push_back(candidates[candidate_index]);
        }
    }
    if (!base_selection.complete || base_selection.splits_cluster) {
        selected_base_candidates.clear();
    }
    char cluster_frequencies_json[2048] = "[]";
    char cluster_ranks_json[1024] = "[]";
    bool cluster_json_complete = true;
    const std::vector<WindowCluster> *reported_clusters = &base_clusters;
    const std::vector<std::size_t> *reported_cluster_indices =
        &base_selection.cluster_indices;
    std::vector<std::size_t> split_cluster_indices;
    if (base_selection.splits_cluster &&
        base_selection.split_cluster_index < base_clusters.size()) {
        split_cluster_indices.push_back(base_selection.split_cluster_index);
        reported_cluster_indices = &split_cluster_indices;
    } else if (refinement_selection.splits_cluster &&
               refinement_selection.split_cluster_index < refinement_clusters.size()) {
        split_cluster_indices.push_back(refinement_selection.split_cluster_index);
        reported_clusters = &refinement_clusters;
        reported_cluster_indices = &split_cluster_indices;
    }
    std::size_t frequencies_size = 1u;
    std::size_t ranks_size = 1u;
    cluster_frequencies_json[0] = '[';
    cluster_ranks_json[0] = '[';
    for (std::size_t index = 0u;
         index < reported_cluster_indices->size();
         ++index) {
        const WindowCluster &cluster =
            (*reported_clusters)[(*reported_cluster_indices)[index]];
        const int frequency_written = std::snprintf(
            cluster_frequencies_json + frequencies_size,
            sizeof(cluster_frequencies_json) - frequencies_size,
            "%s%.17g",
            index == 0u ? "" : ",",
            cluster.frequency_hz());
        const int rank_written = std::snprintf(
            cluster_ranks_json + ranks_size,
            sizeof(cluster_ranks_json) - ranks_size,
            "%s%zu",
            index == 0u ? "" : ",",
            cluster.orthonormal_basis.size());
        if (frequency_written < 0 || rank_written < 0 ||
            static_cast<std::size_t>(frequency_written) >=
                sizeof(cluster_frequencies_json) - frequencies_size ||
            static_cast<std::size_t>(rank_written) >=
                sizeof(cluster_ranks_json) - ranks_size) {
            cluster_json_complete = false;
            break;
        }
        frequencies_size += static_cast<std::size_t>(frequency_written);
        ranks_size += static_cast<std::size_t>(rank_written);
    }
    if (cluster_json_complete) {
        cluster_json_complete =
            std::snprintf(
                cluster_frequencies_json + frequencies_size,
                sizeof(cluster_frequencies_json) - frequencies_size,
                "]") == 1 &&
            std::snprintf(
                cluster_ranks_json + ranks_size,
                sizeof(cluster_ranks_json) - ranks_size,
                "]") == 1;
    }
    if (!cluster_json_complete) {
        window_failed = true;
        std::snprintf(
            cluster_frequencies_json,
            sizeof(cluster_frequencies_json),
            "[]");
        std::snprintf(
            cluster_ranks_json,
            sizeof(cluster_ranks_json),
            "[]");
    }

    std::unique_ptr<PoissonAirboxModalEigenResult> aggregate_storage(
        new (std::nothrow) PoissonAirboxModalEigenResult{});
    if (!aggregate_storage) {
        return fail(
            out_result,
            FrequencyDomainStatus::operator_error,
            "GPU K0 frequency-window aggregate allocation failed",
            "gpu_window_aggregate_allocation_failure");
    }
    PoissonAirboxModalEigenResult &aggregate = *aggregate_storage;
    if (candidate_template_initialized) {
        aggregate = *candidate_template_storage;
    } else {
        aggregate.q_dof_count = problem.q_dof_count;
        aggregate.phi_dof_count = problem.phi_dof_count;
        aggregate.augmented_dof_count =
            problem.q_dof_count + problem.phi_dof_count;
        aggregate.magnetic_pair_count = problem.magnetic_pair_count;
        aggregate.airbox_pair_count = problem.airbox_pair_count;
    }
    aggregate.accepted_modes.clear();
    for (const WindowCandidate &candidate : selected_base_candidates) {
        aggregate.accepted_modes.push_back(candidate.mode);
    }
    aggregate.accepted_mode_count = static_cast<std::uint32_t>(
        aggregate.accepted_modes.size());
    if (!aggregate.accepted_modes.empty()) {
        const auto &selected = aggregate.accepted_modes.front();
        aggregate.selected_eigenpair_index = selected.eigenpair_index;
        aggregate.eigenvalue_real = selected.eigenvalue_real;
        aggregate.eigenvalue_imag = selected.eigenvalue_imag;
        aggregate.omega_rad_s = selected.omega_rad_s;
        aggregate.frequency_hz = selected.frequency_hz;
        aggregate.eigen_residual_relative = selected.relative_residual;
        aggregate.slepc_reported_backward_error =
            selected.slepc_reported_backward_error;
        aggregate.slepc_reported_relative_error =
            selected.slepc_reported_relative_error;
        aggregate.full_residual_reconstruction_relative_error =
            selected.full_residual_reconstruction_relative_error;
        aggregate.reconstructed_full_descriptor_backward_error =
            selected.full_residual_reconstruction_relative_error;
        aggregate.magnetic_block_backward_error =
            selected.magnetic_block_backward_error;
        aggregate.poisson_block_backward_error =
            selected.poisson_block_backward_error;
        aggregate.gauge_constraint_backward_error =
            selected.gauge_constraint_backward_error;
        aggregate.magnetic_residual_l2 = selected.magnetic_residual_l2;
        aggregate.poisson_residual_l2 = selected.poisson_residual_l2;
        aggregate.gauge_residual_abs = selected.gauge_residual_abs;
        aggregate.gauge_mean_abs = selected.gauge_mean_abs;
        aggregate.positive_frequency_branch_found = true;
        aggregate.full_residual_certified = std::all_of(
            aggregate.accepted_modes.begin(),
            aggregate.accepted_modes.end(),
            [&](const auto &mode) {
                return mode.relative_residual <= problem.residual_tolerance;
            });
    } else {
        aggregate.positive_frequency_branch_found = false;
        aggregate.full_residual_certified = false;
    }
    const auto bounded_u32 = [](std::uint64_t value) {
        return static_cast<std::uint32_t>(std::min<std::uint64_t>(
            value,
            std::numeric_limits<std::uint32_t>::max()));
    };
    aggregate.converged_eigenpair_count = bounded_u32(totals.converged);
    aggregate.finite_real_eigenpair_count = bounded_u32(totals.finite);
    aggregate.positive_frequency_eigenpair_count = bounded_u32(totals.positive);
    aggregate.action_residual_evaluated_count = bounded_u32(totals.residual);
    aggregate.reconstructed_mode_count = bounded_u32(totals.reconstructed);
    aggregate.full_residual_accepted_count = bounded_u32(totals.accepted);
    aggregate.outer_iterations = bounded_u32(totals.iterations);
    aggregate.setup_h2d_transfer_count = totals.setup_h2d;
    aggregate.final_d2h_transfer_count = totals.final_d2h;
    aggregate.hot_loop_allocations = totals.hot_loop_allocations;
    aggregate.hot_loop_h2d_bytes = totals.hot_loop_h2d_bytes;
    aggregate.hot_loop_d2h_bytes = totals.hot_loop_d2h_bytes;
    aggregate.operator_apply_count = totals.operator_applies;
    aggregate.poisson_solve_count = totals.poisson_solves;
    aggregate.poisson_iteration_count = totals.poisson_iterations;
    aggregate.shift_linear_iteration_count = totals.shift_iterations;
    aggregate.eps_monitor_iteration_count = totals.eps_monitor_iterations;
    aggregate.eps_converged_reason = totals.eps_reason;
    aggregate.eps_reason_available = totals.eps_reason_available;
    aggregate.eps_cancellation_observed =
        totals.eps_cancellation_observed || window_interrupted;
    if (totals.cudss_matrix_type_code != FULLMAG_FEM_CUDSS_MTYPE_NONE) {
        aggregate.cudss_matrix_type_code = totals.cudss_matrix_type_code;
        aggregate.cudss_matrix_view_code = totals.cudss_matrix_view_code;
    }
    aggregate.cudss_symbolic_memory_observation =
        totals.cudss_symbolic_memory_observation;
    aggregate.device_residency_verified =
        totals.device_residency_observed && totals.device_residency_verified;
    aggregate.persistent_context_verified = totals.persistent_context_verified;
    aggregate.operator_context_reused = totals.operator_context_reused;
    aggregate.hypre_device_policy_observed = totals.hypre_policy_observed;
    aggregate.hypre_device_policy_configured =
        totals.hypre_policy_observed && totals.hypre_policy_configured;
    aggregate.hypre_memory_location_device =
        totals.hypre_policy_observed && totals.hypre_memory_location_device;
    aggregate.hypre_execution_policy_device =
        totals.hypre_policy_observed && totals.hypre_execution_policy_device;
    aggregate.hypre_vendor_sptrans_enabled =
        totals.hypre_policy_observed && totals.hypre_vendor_sptrans_enabled;
    aggregate.hypre_vendor_spmv_enabled =
        totals.hypre_policy_observed && totals.hypre_vendor_spmv_enabled;
    aggregate.hypre_vendor_spgemm_enabled =
        totals.hypre_policy_observed && totals.hypre_vendor_spgemm_enabled;
    aggregate.hypre_first_error_code = totals.hypre_first_error_code;
    copy_message(
        aggregate.hypre_failure_reason,
        sizeof(aggregate.hypre_failure_reason),
        totals.hypre_failure_reason.c_str());
    // The aggregate inherits problem metadata from the first successful
    // subsolve. Its timing and activity cannot attest the other shifts.
    auto &window_attestation = aggregate.gpu_execution_attestation;
    window_attestation.host_phase_boundaries = {};
    window_attestation.native_trace_complete = false;
    window_attestation.native_trace_sha256 = {};
    window_attestation.native_trace_flags =
        fullmag::fem::cuda_trace::modal_eps_trace_unavailable;
    window_attestation.native_trace_phase_coverage = 0u;
    window_attestation.native_trace_counter_coverage = 0u;
    window_attestation.native_trace_start_ns = 0u;
    window_attestation.native_trace_end_ns = 0u;
    window_attestation.native_trace_observed_activity_records = 0u;
    window_attestation.native_trace_unavailable_reason =
        "aggregate_eps_trace_unavailable_see_subwindows";
    window_attestation.measurement_coverage_flags &=
        ~static_cast<std::uint64_t>(FULLMAG_FEM_MODAL_GPU_COVERAGE_FULLMAG_HOT_LOOP);
    aggregate.window_subwindow_count =
        base_subwindow_count + refinement_subwindow_count;
    aggregate.window_completed_subwindow_count =
        pass_completed_subwindow_count[0] +
        pass_completed_subwindow_count[1];
    aggregate.window_failed_subwindow_count =
        pass_failed_subwindow_count[0] +
        pass_failed_subwindow_count[1];
    aggregate.window_empty_subwindow_count = empty_subwindow_count;
    aggregate.window_failed_subwindow = window_failed;
    aggregate.window_cancelled = window_interrupted;
    const bool mode_coverage_complete =
        base_selection.complete && refinement_selection.complete;
    const bool search_stability_complete =
        !window_failed && !window_interrupted &&
        base_pass_complete && refinement_pass_complete &&
        mode_coverage_complete && !refinement_disagreement &&
        coverage_margins_positive && cluster_json_complete &&
        schedule_complete;
    aggregate.window_complete = false;
    const auto pass_state = [&](std::uint32_t pass_index) {
        if (pass_cancelled[pass_index]) {
            return "cancelled";
        }
        if (pass_failed_subwindow_count[pass_index] > 0u) {
            return "failed";
        }
        if (pass_completed_subwindow_count[pass_index] ==
            pass_planned_subwindow_count[pass_index]) {
            return "completed";
        }
        return pass_completed_subwindow_count[pass_index] == 0u
            ? "not_run"
            : "incomplete";
    };
    const char *window_stop_reason = search_stability_complete
        ? "selected_spectrum_stable_count_unavailable"
        : (window_interrupted
               ? "cancel_requested"
               : (!schedule_complete || !cluster_json_complete
                      ? "frequency_window_certificate_truncated"
                      : (window_failed || !base_pass_complete ||
                                 !refinement_pass_complete
                             ? "frequency_window_subwindow_failed"
                             : (refinement_disagreement
                                    ? "frequency_window_refinement_disagreement"
                                    : "frequency_window_incomplete_mode_coverage"))));
    copy_message(
        aggregate.stop_reason,
        sizeof(aggregate.stop_reason),
        window_stop_reason);
    copy_message(
        aggregate.eps_stop_reason,
        sizeof(aggregate.eps_stop_reason),
        window_stop_reason);
    copy_message(
        aggregate.executed_subwindows_json,
        sizeof(aggregate.executed_subwindows_json),
        executed_subwindows.data());
    const char *certificate_status =
        window_failed ? "failed" : "not_certified";
    const char *search_stability_status =
        search_stability_complete ? "stable" : "not_established";
    const int certificate_written = std::snprintf(
        aggregate.window_certificate_json,
        sizeof(aggregate.window_certificate_json),
        "{\"schema_version\":\"poisson_airbox_frequency_window_certificate.v2\","
        "\"status\":\"%s\","
        "\"spectrum_scope\":\"selected\","
        "\"window_complete\":false,"
        "\"count_certificate\":{\"status\":\"not_performed\",\"method\":null,\"count\":null},"
        "\"search_stability\":{\"status\":\"%s\",\"requested_cluster_limit_covered\":%s},"
        "\"method\":\"shift_nev_refinement_subspace_v1\","
        "\"requested_min_hz\":%.17g,\"requested_max_hz\":%.17g,"
        "\"requested_mode_count\":%u,\"requested_nev\":%llu,"
        "\"refined_requested_mode_count\":%u,\"refined_nev\":%llu,"
        "\"discovered_mode_count\":%zu,\"accepted_mode_count\":%u,"
        "\"base_schedule\":{\"state\":\"%s\","
        "\"planned_subwindow_count\":%u,\"completed_subwindow_count\":%u,"
        "\"failed_subwindow_count\":%u,\"cancelled\":%s,"
        "\"first_shift_hz\":%.17g,\"last_shift_hz\":%.17g},"
        "\"refinement_schedule\":{\"state\":\"%s\","
        "\"planned_subwindow_count\":%u,\"completed_subwindow_count\":%u,"
        "\"failed_subwindow_count\":%u,\"cancelled\":%s,"
        "\"first_shift_hz\":%.17g,\"last_shift_hz\":%.17g},"
        "\"accepted_cluster_frequencies_hz\":%s,\"cluster_ranks\":%s,"
        "\"coverage_margins_hz\":{\"lower\":%.17g,\"upper\":%.17g},"
        "\"min_subspace_overlap\":%.17g,"
        "\"subspace_overlap_threshold\":%.17g,"
        "\"perturbation_result\":\"%s\","
        "\"base_schedule_summary_ref\":\"executed_subwindows_json#pass=base\","
        "\"refinement_schedule_summary_ref\":\"executed_subwindows_json#pass=refinement\","
        "\"stop_reason\":\"%s\"}",
        certificate_status,
        search_stability_status,
        mode_coverage_complete ? "true" : "false",
        problem.frequency_min_hz,
        problem.frequency_max_hz,
        problem.requested_mode_count,
        static_cast<unsigned long long>(requested_nev),
        refined_requested_mode_count,
        static_cast<unsigned long long>(refined_nev),
        candidates.size(),
        aggregate.accepted_mode_count,
        pass_state(0u),
        pass_planned_subwindow_count[0],
        pass_completed_subwindow_count[0],
        pass_failed_subwindow_count[0],
        pass_cancelled[0] ? "true" : "false",
        problem.frequency_min_hz +
            0.5 * window_width / static_cast<double>(base_subwindow_count),
        problem.frequency_max_hz -
            0.5 * window_width / static_cast<double>(base_subwindow_count),
        pass_state(1u),
        pass_planned_subwindow_count[1],
        pass_completed_subwindow_count[1],
        pass_failed_subwindow_count[1],
        pass_cancelled[1] ? "true" : "false",
        refinement_first_shift_hz,
        refinement_last_shift_hz,
        cluster_frequencies_json,
        cluster_ranks_json,
        lower_coverage_margin_hz,
        upper_coverage_margin_hz,
        min_subspace_overlap,
        subspace_overlap_threshold,
        perturbation_result,
        window_stop_reason);
    const bool certificate_complete =
        schedule_complete && cluster_json_complete &&
        certificate_written > 0 &&
        static_cast<std::size_t>(certificate_written) <
            sizeof(aggregate.window_certificate_json);
    if (!certificate_complete) {
        aggregate.window_complete = false;
        aggregate.window_failed_subwindow = true;
        copy_message(
            aggregate.stop_reason,
            sizeof(aggregate.stop_reason),
            "frequency_window_certificate_truncated");
        copy_message(
            aggregate.eps_stop_reason,
            sizeof(aggregate.eps_stop_reason),
            aggregate.stop_reason);
        std::snprintf(
            aggregate.window_certificate_json,
            sizeof(aggregate.window_certificate_json),
            "{\"schema_version\":\"poisson_airbox_frequency_window_certificate.v2\","
            "\"status\":\"failed\","
            "\"spectrum_scope\":\"selected\","
            "\"window_complete\":false,"
            "\"count_certificate\":{\"status\":\"not_performed\",\"method\":null,\"count\":null},"
            "\"search_stability\":{\"status\":\"not_established\",\"requested_cluster_limit_covered\":false},"
            "\"method\":\"shift_nev_refinement_subspace_v1\","
            "\"truncated\":true,"
            "\"perturbation_result\":\"certificate_truncated\","
            "\"stop_reason\":\"frequency_window_certificate_truncated\"}");
    }
    aggregate.status = search_stability_complete && certificate_complete
        ? FrequencyDomainStatus::ok
        : (window_interrupted
               ? FrequencyDomainStatus::interrupted
               : FrequencyDomainStatus::solve_error);
    copy_message(
        aggregate.error_message,
        sizeof(aggregate.error_message),
        aggregate.status == FrequencyDomainStatus::ok
            ? ""
            : (window_interrupted
                   ? "GPU K0 frequency window was cancelled"
                   : "GPU K0 frequency window was not certified"));
    const bool validation_only = problem.validation_only_adapter;
    const char *window_shift_pc_type = is_non_hermitian_gpu_problem(problem)
        ? "shell"
        : (validation_only ? "none" : "hypre");
    write_success_diagnostics(
        problem,
        aggregate,
        "seqaijcusparse",
        "seqcuda",
        "seqcuda",
        validation_only ? "ilu" : "hypre",
        window_shift_pc_type,
        validation_only
            ? "materialized_schur_cuda"
            : "matrix_free_schur_cuda",
        &aggregate);
    *out_result = std::move(aggregate);
    return out_result->status;
}

} // namespace

#if FULLMAG_FEM_CUDSS_SHIFT_ENABLED
bool begin_modal_gpu_path_cache() noexcept
{
    if (path_cudss_session) return false;
    path_cudss_session.emplace();
    return true;
}

void end_modal_gpu_path_cache() noexcept
{
    const std::lock_guard<std::mutex> lock(
        fullmag::fem::runtime::petsc_slepc_process_mutex());
    path_cudss_session.reset();
}
#endif

bool begin_modal_gpu_native_scope_v1(
    const std::uint8_t *session_context_sha256,
    std::uint64_t *token) noexcept
{
    if (token == nullptr) return false;
    *token = 0u;
    if (session_context_sha256 == nullptr || active_modal_gpu_native_scope != nullptr ||
        std::all_of(
            session_context_sha256,
            session_context_sha256 + 32u,
            [](std::uint8_t byte) { return byte == 0u; })) {
        return false;
    }
    try {
        auto scope = std::make_unique<ModalGpuNativeScopeState>();
        scope->token = g_modal_gpu_native_scope_token.fetch_add(
            1u, std::memory_order_relaxed);
        if (scope->token == 0u) {
            scope->token = g_modal_gpu_native_scope_token.fetch_add(
                1u, std::memory_order_relaxed);
        }
        std::copy(
            session_context_sha256,
            session_context_sha256 + scope->session_context_sha256.size(),
            scope->session_context_sha256.begin());
        *token = scope->token;
        active_modal_gpu_native_scope = std::move(scope);
        return true;
    } catch (...) {
        return false;
    }
}

bool finish_modal_gpu_native_scope_v1(
    std::uint64_t token,
    ModalGpuNativeScopeReportV1 *report) noexcept
{
    if (report == nullptr) return false;
    *report = {};
    ModalGpuNativeScopeState *scope = active_modal_gpu_native_scope.get();
    if (token == 0u || scope == nullptr || scope->token != token) return false;

    report->scope_completed = true;
    report->gpu_context_acquired = scope->gpu_context_acquired;
    report->operator_identity_consistent =
        scope->operator_key_seen && scope->operator_identity_consistent;
    report->operator_state_generation = scope->operator_state_generation;
    report->target_state_generation = scope->target_state_generation;
    report->operator_reuse_count = scope->operator_reuse_count;
    report->target_rebuild_count = scope->target_rebuild_count;
    report->subsolve_count = scope->subsolve_count;
    if (scope->operator_key_seen && scope->operator_identity_consistent) {
        report->operator_key_sha256 = scope->operator_key_sha256;
    }
    if (scope->target_schedule_valid && scope->subsolve_count > 0u) {
        (void)digest_builder_to_sha256(
            scope->target_schedule_digest,
            &report->target_key_sha256);
    }

    {
        const std::lock_guard<std::mutex> lock(
            fullmag::fem::runtime::petsc_slepc_process_mutex());
#if FULLMAG_FEM_CUDSS_SHIFT_ENABLED
        if (!path_cudss_session) {
            release_cached_cudss_modal_session_locked();
        }
#endif
        GpuPersistentContext *cached = cached_gpu_context();
        if (cached != nullptr && cached->stage_owner_token == token) {
            if (!destroy_cached_gpu_context_locked()) {
                fullmag::fem::runtime::mark_petsc_slepc_process_unsafe_locked();
            } else {
                report->resources_released = true;
            }
        } else {
            report->resources_released = true;
        }
    }
    if (report->gpu_context_acquired && report->resources_released) {
        report->session_context_sha256 = scope->session_context_sha256;
    }
    active_modal_gpu_native_scope.reset();
    return report->resources_released;
}

#if FULLMAG_FEM_CUDSS_SHIFT_ENABLED
namespace {

double floquet_csr_infinity_norm(
    const PoissonAirboxSharedDomainComplexCsrMatrix &matrix) noexcept
{
    if (matrix.row_count == 0 || matrix.row_offsets.empty() ||
        matrix.row_offsets.size() - 1 != matrix.row_count ||
        matrix.row_offsets.front() != 0 || matrix.row_offsets.back() != matrix.values.size()) {
        return std::numeric_limits<double>::quiet_NaN();
    }
    double maximum = 0.0;
    for (std::size_t row = 0; row < matrix.row_count; ++row) {
        const auto begin = matrix.row_offsets[row];
        const auto end = matrix.row_offsets[row + 1];
        if (end < begin || end > matrix.values.size()) {
            return std::numeric_limits<double>::quiet_NaN();
        }
        double sum = 0.0;
        for (auto index = begin; index < end; ++index) {
            sum += std::abs(matrix.values[index]);
        }
        if (!std::isfinite(sum)) {
            return std::numeric_limits<double>::quiet_NaN();
        }
        maximum = std::max(maximum, sum);
    }
    return maximum;
}

FrequencyDomainStatus solve_airbox_modal_eigen_gpu_augmented(
    const PoissonAirboxEigenBlockProblem &problem,
    const gpu::FloquetAirboxAugmentedPencilView *floquet,
    const std::array<double, 3> *k_rad_per_m, double mu0,
    PoissonAirboxModalEigenResult *result) noexcept
{
    if (result == nullptr) {
        return FrequencyDomainStatus::validation_error;
    }
    const auto safe_cstr = [](const char *value, const char *fallback = "") noexcept -> const char * {
        return (value != nullptr && value[0] != '\0') ? value : fallback;
    };
    const char *adapter = floquet != nullptr ? kAugmentedFloquetGpuAdapter : kAugmentedRobinGpuAdapter;
    const char *operator_kind = floquet != nullptr
        ? "augmented_floquet_cudss_cuda" : "augmented_robin_cudss_cuda";
    const auto report_failure = [&](FrequencyDomainStatus status, const char *reason) {
        const char *safe_reason = safe_cstr(reason, "unknown");
        result->status = status;
        std::snprintf(result->error_message, sizeof(result->error_message), "%s", safe_reason);
        std::snprintf(result->diagnostics_json, sizeof(result->diagnostics_json),
            "{\"schema_version\":\"frequency_domain_modal_diagnostics.v1\","
            "\"study_product\":\"modal_eigen\",\"status\":\"%s\",\"complete\":false,"
            "\"reason\":\"%s\",\"execution_lane\":\"production_gpu\","
            "\"solver_adapter\":\"%s\",\"fallback_used\":false}",
            status == FrequencyDomainStatus::interrupted ? "interrupted" : "failed",
            safe_reason, adapter);
        return result->status;
    };
    try {
        const char *failure = nullptr;
        const bool is_window = string_equals(problem.target_kind, "frequency_window");
        bool periodic_k0 = false;
        if (floquet != nullptr) {
            constexpr auto max_index = static_cast<std::uint64_t>(std::numeric_limits<int>::max());
            const bool valid_target =
                string_equals(problem.target_kind, "nearest_frequency") ||
                (is_window &&
                 std::isfinite(problem.frequency_min_hz) &&
                 std::isfinite(problem.frequency_max_hz) &&
                 problem.frequency_min_hz >= 0.0 &&
                 problem.frequency_max_hz > problem.frequency_min_hz);
            if (!string_equals(problem.demag_kind, "floquet_airbox") ||
                !valid_target ||
                !std::isfinite(mu0) || mu0 <= 0.0 ||
                problem.q_dof_count == 0 || problem.phi_dof_count == 0 ||
                problem.q_dof_count > max_index ||
                problem.phi_dof_count > max_index - problem.q_dof_count ||
                problem.q_dof_count != floquet->a_qq.row_count ||
                problem.phi_dof_count != floquet->p.row_count ||
                !std::isfinite(problem.residual_tolerance) || problem.residual_tolerance <= 0.0) {
                return report_failure(FrequencyDomainStatus::validation_error, "cudss_floquet_problem_invalid");
            }
            result->q_dof_count = problem.q_dof_count;
            result->phi_dof_count = problem.phi_dof_count;
            result->augmented_dof_count = problem.q_dof_count + problem.phi_dof_count;
            result->q_layout_interleaved_node_component = true;
            if (!gpu_operator_scaling_from_norms(
                    floquet_csr_infinity_norm(floquet->b_qq), floquet_csr_infinity_norm(floquet->a_qq),
                    &result->descriptor_mass_norm, &result->descriptor_operator_norm,
                    &result->angular_frequency_scale, &result->mass_scale, &result->operator_scale)) {
                return report_failure(FrequencyDomainStatus::operator_error, "cudss_floquet_scaling_invalid");
            }
        } else {
            const bool open_k0 = string_equals(problem.demag_kind, "open_airbox_k0");
            periodic_k0 = string_equals(problem.demag_kind, "periodic_airbox_k0") &&
                problem.production_shared_domain && !problem.validation_only_adapter &&
                gpu::k0_airbox_augmented_pencil_eligible(problem, mu0);
            if ((!open_k0 && !periodic_k0) ||
                !std::isfinite(mu0) || mu0 <= 0.0 ||
                !validate_problem(problem, result, &failure, false, false, /*for_cudss_augmented=*/true)) {
                return report_failure(FrequencyDomainStatus::validation_error,
                    failure != nullptr ? failure : "cudss_robin_problem_invalid");
            }
            if (!gpu_operator_scaling(problem, &result->descriptor_mass_norm, &result->descriptor_operator_norm,
                                      &result->angular_frequency_scale, &result->mass_scale, &result->operator_scale)) {
                return report_failure(FrequencyDomainStatus::operator_error, "cudss_robin_scaling_invalid");
            }
        }

        // CUPTI tags and GPU solver sessions are process-wide. Unify with the
        // PETSc/SLEPc process mutex so concurrent GPU modal calls never overlap
        // CUPTI capture windows (R-9).
        std::unique_lock<std::mutex> exclusive(
            fullmag::fem::runtime::petsc_slepc_process_mutex(), std::defer_lock);
        while (!exclusive.try_lock()) {
            if (poisson_airbox_modal_cancel_requested(problem)) {
                return report_failure(FrequencyDomainStatus::interrupted,
                    floquet != nullptr ? "cudss_floquet_cancelled" : "cudss_robin_cancelled");
            }
            std::this_thread::sleep_for(std::chrono::milliseconds(10));
        }
        auto &session = cached_cudss_modal_session();
        if (session == nullptr) {
            auto created = gpu::AugmentedModalGpuSession::create(&failure);
            if (!created) {
                return report_failure(FrequencyDomainStatus::operator_error,
                    failure != nullptr ? failure : "cudss_session_init_failed");
            }
            session = std::move(created);
        }
        const auto setup_begin = fullmag::fem::cuda_trace::host_activity_timestamp_ns();
        const auto solve_begin = std::chrono::steady_clock::now();
        auto solved = floquet != nullptr
            ? (is_window
                ? gpu::solve_floquet_airbox_augmented_window_with_session(
                    *session, problem, *floquet, result->operator_scale, result->mass_scale,
                    result->angular_frequency_scale, mu0, &failure)
                : gpu::solve_floquet_airbox_augmented_nearest_with_session(
                    *session, problem, *floquet, result->operator_scale, result->mass_scale,
                    result->angular_frequency_scale, mu0, &failure))
            : (is_window
                ? gpu::solve_k0_airbox_augmented_window_with_session(
                    *session, problem, result->operator_scale, result->mass_scale,
                    result->angular_frequency_scale, mu0, &failure, periodic_k0)
                : gpu::solve_k0_airbox_augmented_nearest_with_session(
                    *session, problem, result->operator_scale, result->mass_scale,
                    result->angular_frequency_scale, mu0, &failure, periodic_k0));
        if (!solved) {
            const bool cancelled = poisson_airbox_modal_cancel_requested(problem);
            if (!cancelled) {
                release_cached_cudss_modal_session_locked();
            }
            return report_failure(
                cancelled ? FrequencyDomainStatus::interrupted : FrequencyDomainStatus::solve_error,
                failure != nullptr ? failure :
                    (floquet != nullptr ? "cudss_floquet_solve_failed" : "cudss_robin_solve_failed"));
        }

        const double certification_and_ritz_seconds =
            std::chrono::duration<double>(std::chrono::steady_clock::now() - solve_begin).count();
        auto &evidence = result->gpu_execution_attestation;
        evidence.operator_kind = floquet != nullptr
            ? FULLMAG_FEM_MODAL_OPERATOR_AUGMENTED_FLOQUET_CUDSS_CUDA
            : FULLMAG_FEM_MODAL_OPERATOR_AUGMENTED_ROBIN_CUDSS_CUDA;
        evidence.production_shared_domain = true;
        evidence.operator_dimension = result->augmented_dof_count;
        evidence.host_phase_boundaries.setup_begin_ns = setup_begin;
        capture_gpu_device_identity(&evidence);
        fullmag_fem_runtime_build_info_v2 build_info{};
        if (fullmag::fem::runtime_build_info_v2(build_info)) {
            evidence.mfem_version = build_info.mfem_version;
        }

        int cudss_major = -1, cudss_minor = -1, cudss_patch = -1;
        const bool library_identified =
            cudssGetProperty(MAJOR_VERSION, &cudss_major) == CUDSS_STATUS_SUCCESS &&
            cudssGetProperty(MINOR_VERSION, &cudss_minor) == CUDSS_STATUS_SUCCESS &&
            cudssGetProperty(PATCH_LEVEL, &cudss_patch) == CUDSS_STATUS_SUCCESS &&
            cudss_major >= 0 && cudss_minor >= 0 && cudss_patch >= 0;
        CanonicalDigestBuilder graph(floquet != nullptr
            ? "modal_gpu_augmented_floquet_device_graph.v1"
            : "modal_gpu_augmented_robin_device_graph.v1");
        if (library_identified) {
            graph.add_u64("cudss_major", static_cast<std::uint64_t>(cudss_major));
            graph.add_u64("cudss_minor", static_cast<std::uint64_t>(cudss_minor));
            graph.add_u64("cudss_patch", static_cast<std::uint64_t>(cudss_patch));
        }
        graph.add_u64("dimension", evidence.operator_dimension);
        graph.add_u64("complex_scalar_width", sizeof(std::complex<double>));
        graph.add_bytes("device_uuid", evidence.device_uuid.data(), evidence.device_uuid.size());
        bool resources_observed = !solved->subsolves.empty() && library_identified;
        bool memory_sampled = !solved->subsolves.empty();
        for (const auto &shift : solved->subsolves) {
            const auto &observed = shift.measurements;
            resources_observed = resources_observed && observed.checked_release && observed.qualified_graph_nodes > 0;
            memory_sampled = memory_sampled && observed.memory_sampled;
            graph.add_double("shift_hz", shift.shift_hz);
            graph.add_u64("block_columns", static_cast<std::uint64_t>(shift.block_columns));
            graph.add_u64("qualified_cuda_graph_nodes", observed.qualified_graph_nodes);
            evidence.setup_h2d_count += observed.setup_host_upload_count;
            evidence.setup_h2d_bytes += observed.setup_host_upload_bytes;
            evidence.export_d2h_count += observed.vector_export_count;
            evidence.export_d2h_bytes += observed.vector_export_bytes;
            if (&shift == &solved->subsolves.front()) {
                evidence.device_memory_baseline_bytes = observed.memory_at_setup_bytes;
                evidence.host_phase_boundaries.first_export_begin_ns = observed.first_export_ns;
            }
            evidence.device_memory_final_bytes = observed.memory_after_release_bytes;
            evidence.device_memory_peak_bytes = std::max({evidence.device_memory_peak_bytes,
                observed.memory_at_setup_bytes, observed.memory_before_iteration_bytes, observed.memory_after_release_bytes});
            evidence.host_phase_boundaries.last_export_end_ns = observed.last_export_ns;
        }
        if (resources_observed && digest_builder_to_sha256(graph, &evidence.object_graph_sha256)) {
            evidence.measurement_coverage_flags |= FULLMAG_FEM_MODAL_GPU_COVERAGE_OBJECT_GRAPH;
            evidence.device_residency_verified =
                std::any_of(evidence.device_uuid.begin(), evidence.device_uuid.end(), [](std::uint8_t byte) { return byte != 0u; });
        }
        if (resources_observed && memory_sampled && evidence.setup_h2d_count > 0) {
            evidence.measurement_coverage_flags |= FULLMAG_FEM_MODAL_GPU_COVERAGE_SETUP;
        }
        if (resources_observed && evidence.export_d2h_count > 0) {
            evidence.measurement_coverage_flags |= FULLMAG_FEM_MODAL_GPU_COVERAGE_EXPORT;
        }
        const bool trace_bound = gpu::bind_augmented_iteration_trace(*solved, evidence);
        if (trace_bound) {
            evidence.host_phase_boundaries.eps_begin_ns = evidence.native_trace_start_ns;
            evidence.host_phase_boundaries.eps_end_ns = evidence.native_trace_end_ns;
        } else {
            evidence.measurement_unavailable_reason = evidence.native_trace_unavailable_reason;
        }

        // The existing V20 scope binds the actual schedule to the stage's
        // session digest. Record the scope only after checked per-shift teardown.
        auto *scope = active_modal_gpu_native_scope.get();
        if (scope != nullptr && resources_observed && evidence.device_residency_verified &&
            scope->subsolve_count == 0 && !scope->gpu_context_acquired) {
            CanonicalDigestBuilder op(floquet != nullptr
                ? "modal_gpu_augmented_floquet_operator_key.v1"
                : "modal_gpu_augmented_robin_operator_key.v1");
            if (k_rad_per_m != nullptr) {
                op.add_double("kx_rad_per_m", (*k_rad_per_m)[0]);
                op.add_double("ky_rad_per_m", (*k_rad_per_m)[1]);
                op.add_double("kz_rad_per_m", (*k_rad_per_m)[2]);
            }
            op.add_string("mesh_generation_identity", safe_cstr(problem.mesh_generation_identity));
            op.add_string("equilibrium_digest", safe_cstr(problem.equilibrium_digest));
            op.add_string("bias_field_sample_signature", safe_cstr(problem.bias_field_sample_signature));
            op.add_string("boundary_gauge_digest", safe_cstr(problem.boundary_gauge_digest));
            op.add_string("operator_input_digest", safe_cstr(problem.operator_input_digest));
            op.add_double("mu0", mu0);
            op.add_double("operator_scale", result->operator_scale);
            op.add_double("mass_scale", result->mass_scale);
            op.add_u64("magnetic_dofs", problem.q_dof_count);
            op.add_u64("potential_dofs", problem.phi_dof_count);
            if (digest_builder_to_sha256(op, &scope->operator_key_sha256)) {
                scope->target_schedule_digest.add_string("target_kind", safe_cstr(problem.target_kind));
                scope->target_schedule_digest.add_double("target_hz", problem.target_frequency_hz);
                scope->target_schedule_digest.add_double("lower_hz", problem.frequency_min_hz);
                scope->target_schedule_digest.add_double("upper_hz", problem.frequency_max_hz);
                for (const auto &shift : solved->subsolves) {
                    scope->target_schedule_digest.add_double("interval_lower_hz", shift.lower_hz);
                    scope->target_schedule_digest.add_double("interval_upper_hz", shift.upper_hz);
                    scope->target_schedule_digest.add_double("executed_shift_hz", shift.shift_hz);
                    scope->target_schedule_digest.add_u64("ritz_block_columns", static_cast<std::uint64_t>(shift.block_columns));
                    ++scope->subsolve_count;
                }
                scope->gpu_context_acquired = true;
                scope->operator_key_seen = true;
                scope->operator_state_generation = scope->token;
                scope->target_state_generation = scope->subsolve_count;
                scope->target_rebuild_count = scope->subsolve_count;
            }
        }

        result->accepted_modes = std::move(solved->modes);
        result->accepted_mode_count = static_cast<std::uint32_t>(result->accepted_modes.size());
        result->converged_eigenpair_count = result->accepted_mode_count;
        result->finite_real_eigenpair_count = result->accepted_mode_count;
        result->positive_frequency_eigenpair_count = result->accepted_mode_count;
        result->reconstructed_mode_count = result->accepted_mode_count;
        result->full_residual_accepted_count = result->accepted_mode_count;
        result->window_complete = is_window && !solved->truncated_by_requested_count;
        result->positive_frequency_branch_found = !result->accepted_modes.empty();
        double max_full_residual = 0.0;
        double max_magnetic_residual = 0.0;
        double max_poisson_residual = 0.0;
        double max_magnetic_l2 = 0.0;
        double max_poisson_l2 = 0.0;
        double max_gauge_err = 0.0;
        double max_gauge_mean = 0.0;
        bool all_within_tol = !result->accepted_modes.empty();
        for (const auto &m : result->accepted_modes) {
            max_full_residual = std::max(max_full_residual, m.relative_residual);
            max_magnetic_residual = std::max(max_magnetic_residual, m.magnetic_block_backward_error);
            max_poisson_residual = std::max(max_poisson_residual, m.poisson_block_backward_error);
            max_magnetic_l2 = std::max(max_magnetic_l2, m.magnetic_residual_l2);
            max_poisson_l2 = std::max(max_poisson_l2, m.poisson_residual_l2);
            max_gauge_err = std::max(max_gauge_err, m.gauge_constraint_backward_error);
            max_gauge_mean = std::max(max_gauge_mean, m.gauge_mean_abs);
            if (!std::isfinite(m.relative_residual) || m.relative_residual > problem.residual_tolerance) {
                all_within_tol = false;
            }
        }
        result->full_residual_certified = all_within_tol;
        if (!result->accepted_modes.empty()) {
            const auto &mode = result->accepted_modes.front();
            result->eigenvalue_real = mode.eigenvalue_real;
            result->eigenvalue_imag = mode.eigenvalue_imag;
            result->frequency_hz = mode.frequency_hz;
            result->omega_rad_s = mode.omega_rad_s;
            result->eigen_residual_relative = max_full_residual;
            result->full_residual_reconstruction_relative_error = max_full_residual;
            result->reconstructed_full_descriptor_backward_error = max_full_residual;
            result->magnetic_block_backward_error = max_magnetic_residual;
            result->poisson_block_backward_error = max_poisson_residual;
            result->poisson_constraint_relative_residual = max_poisson_residual;
            result->magnetic_residual_l2 = max_magnetic_l2;
            result->poisson_residual_l2 = max_poisson_l2;
            result->gauge_constraint_backward_error = max_gauge_err;
            result->gauge_mean_abs = max_gauge_mean;
            if (std::isfinite(problem.expected_reference_frequency_hz) && problem.expected_reference_frequency_hz > 0.0) {
                result->relative_reference_frequency_error =
                    std::abs(mode.frequency_hz / problem.expected_reference_frequency_hz - 1.0);
            }
        }
        result->cudss_symbolic_memory_observation = {};
        evidence.eps_iteration_count = 0u;
        for (const auto &shift : solved->subsolves) {
            evidence.eps_iteration_count += static_cast<std::uint64_t>(
                shift.completed_sweeps > 0 ? shift.completed_sweeps
                                           : static_cast<int>(problem.max_outer_iterations));
            const auto &memory_observation = shift.measurements.cudss_symbolic_memory_observation;
            if (memory_observation.available &&
                (!result->cudss_symbolic_memory_observation.available ||
                 memory_observation.estimated_peak_device_bytes >
                     result->cudss_symbolic_memory_observation.estimated_peak_device_bytes)) {
                result->cudss_symbolic_memory_observation = memory_observation;
            }
        }
        evidence.operator_apply_count = evidence.eps_iteration_count;
        result->status = FrequencyDomainStatus::ok;
        result->cudss_matrix_type_code = FULLMAG_FEM_CUDSS_MTYPE_HERMITIAN;
        result->cudss_matrix_view_code = FULLMAG_FEM_CUDSS_MVIEW_LOWER;
        const char *spectrum_completeness = !is_window ? "selected_only" :
            result->window_complete ? "certified_window" : "incomplete_window";
        char cudss_memory_json[512]{};
        write_cudss_symbolic_memory_observation_json(
            result->cudss_symbolic_memory_observation,
            cudss_memory_json,
            sizeof(cudss_memory_json));
        char gauge_err_json[48]{};
        if (floquet != nullptr) {
            std::snprintf(gauge_err_json, sizeof(gauge_err_json), "null");
        } else {
            std::snprintf(gauge_err_json, sizeof(gauge_err_json), "%.17g", result->gauge_constraint_backward_error);
        }
        std::snprintf(result->diagnostics_json, sizeof(result->diagnostics_json),
            "{\"schema_version\":\"frequency_domain_modal_diagnostics.v1\",\"study_product\":\"modal_eigen\","
            "\"status\":\"ok\",\"complete\":true,\"execution_lane\":\"production_gpu\","
            "\"cudss_matrix_type\":\"CUDSS_MTYPE_HERMITIAN\",\"cudss_matrix_view\":\"CUDSS_MVIEW_LOWER\","
            "\"cudss_symbolic_memory_observation\":%s,"
            "\"solver_adapter\":\"%s\",\"engine_id\":\"native_fem.frequency_domain.%s.v1\","
            "\"solve_succeeded\":true,\"fields_available\":%s,"
            "\"spectrum_completeness\":\"%s\",\"window_complete\":%s,"
            "\"demag_kind\":\"%s\","
            "\"assembly_kind\":\"mfem_weak_form_shared_domain\",\"outer_boundary_kind\":\"%s\","
            "\"robin_beta\":%.17g,\"gauge_policy\":\"%s\",\"gauge_reason\":\"%s\","
            "\"target_kind\":\"%s\",\"frequency_window_complete\":%s,\"certified_mode_count\":%llu,"
            "\"accepted_mode_count\":%u,\"truncated_by_requested_count\":%s,"
            "\"cudss_certification_and_ritz_seconds\":%.17g,"
            "\"cudss_certified_inertia_factorizations\":%zu,\"cudss_reused_inertia_probes\":%zu,"
            "\"cudss_symbolic_analysis_count\":%zu,\"cudss_symbolic_analysis_reused\":%s,"
            "\"cudss_warm_solve_count\":%zu,"
            "\"magnetic_block_backward_error\":%.17g,\"poisson_block_backward_error\":%.17g,"
            "\"gauge_constraint_backward_error\":%s,\"gauge_mean_abs\":%.17g,"
            "\"residual_tolerance\":%.17g,\"full_residual_certified\":%s,"
            "\"production_solver_available\":true,\"production_native_solver_available\":true,"
            "\"production_implication\":true,\"production_shared_domain\":true,\"validation_only\":false,"
            "\"fallback_used\":false,\"cpu_fallback\":\"disabled\","
            "\"eigensolver_operator_kind\":\"%s\","
            "\"device_residency_verified\":%s,"
            "\"gpu_device_resident_modal_eigensolver\":%s,\"persistent_solver_context\":%s,"
            "\"scalable_selected_spectrum\":true,\"host_ritz_extraction\":false}",
            cudss_memory_json, adapter, adapter,
            result->positive_frequency_branch_found ? "true" : "false",
            spectrum_completeness, result->window_complete ? "true" : "false",
            safe_cstr(problem.demag_kind),
            safe_cstr(problem.outer_boundary_kind, floquet != nullptr ? "" : "poisson_robin"),
            problem.robin_beta,
            safe_cstr(problem.gauge_policy, "none"),
            safe_cstr(problem.gauge_reason, floquet != nullptr ? "" : "coercive_outer_boundary"),
            safe_cstr(problem.target_kind), result->window_complete ? "true" : "false",
            static_cast<unsigned long long>(solved->certified_mode_count), result->accepted_mode_count,
            solved->truncated_by_requested_count ? "true" : "false", certification_and_ritz_seconds,
            solved->certified_inertia_factorizations, solved->reused_inertia_probes,
            solved->cudss_analysis_count, solved->cudss_analysis_reused ? "true" : "false",
            solved->cudss_warm_solve_count,
            result->magnetic_block_backward_error,
            result->poisson_block_backward_error, gauge_err_json, result->gauge_mean_abs,
            problem.residual_tolerance, result->full_residual_certified ? "true" : "false",
            operator_kind,
            evidence.device_residency_verified ? "true" : "false", evidence.device_residency_verified ? "true" : "false",
            resources_observed ? "true" : "false");
        if (is_window) {
            std::ostringstream diagnostics;
            diagnostics.imbue(std::locale::classic());
            diagnostics << std::setprecision(std::numeric_limits<double>::max_digits10);
            const std::string_view base(result->diagnostics_json);
            diagnostics << base.substr(0, base.size() - 1)
                << ",\"window_certificate\":{"
                   "\"schema_version\":\"poisson_airbox_augmented_inertia_window_certificate.v1\","
                   "\"status\":\"certified\",\"window_complete\":"
                << (result->window_complete ? "true" : "false")
                << ",\"requested_min_hz\":" << problem.frequency_min_hz << ",\"requested_max_hz\":" << problem.frequency_max_hz
                << ",\"negative_at_origin\":" << solved->negative_at_origin
                << ",\"negative_at_lower\":" << solved->negative_at_lower
                << ",\"negative_at_upper\":" << solved->negative_at_upper
                << ",\"certified_count\":" << solved->certified_mode_count
                << ",\"partition\":[";
            bool first = true;
            for (const auto &leaf : solved->certified_intervals) {
                if (!first) {
                    diagnostics << ',';
                }
                first = false;
                diagnostics << "{\"lower_hz\":" << leaf.lower_hz << ",\"upper_hz\":" << leaf.upper_hz
                    << ",\"negative_at_lower\":" << leaf.inertia_below
                    << ",\"negative_at_upper\":" << leaf.inertia_above
                    << ",\"accepted_count\":" << leaf.accepted_count << '}';
            }
            diagnostics << "]},\"window_completeness\":{\"policy\":\"certified_count\","
                           "\"certification_method\":\"guarded_hermitian_inertia\",\"status\":"
                << (solved->truncated_by_requested_count ? "\"truncated_by_requested_count\"" : "\"certified\"")
                << ",\"certified_modes_in_window\":" << solved->certified_mode_count
                << ",\"additional_modes_may_exist\":"
                << (solved->truncated_by_requested_count ? "true" : "false") << "}}";
            const std::string encoded = diagnostics.str();
            if (encoded.size() >= sizeof(result->diagnostics_json)) {
                return report_failure(FrequencyDomainStatus::artifact_error, "cudss_window_certificate_size_exceeded");
            }
            std::memcpy(result->diagnostics_json, encoded.c_str(), encoded.size() + 1);
        }
        return result->status;
    } catch (...) {
        return report_failure(FrequencyDomainStatus::operator_error,
            floquet != nullptr ? "cudss_floquet_native_exception" : "cudss_robin_native_exception");
    }
}

} // namespace

FrequencyDomainStatus solve_poisson_airbox_modal_eigen_gpu_augmented_robin(
    const PoissonAirboxEigenBlockProblem &problem, double mu0,
    PoissonAirboxModalEigenResult *result) noexcept
{
    return solve_airbox_modal_eigen_gpu_augmented(problem, nullptr, nullptr, mu0, result);
}

FrequencyDomainStatus solve_floquet_airbox_modal_eigen_gpu_augmented(
    const PoissonAirboxEigenBlockProblem &problem,
    const gpu::FloquetAirboxAugmentedPencilView &blocks,
    const std::array<double, 3> &k_rad_per_m, double mu0,
    PoissonAirboxModalEigenResult *result) noexcept
{
    return solve_airbox_modal_eigen_gpu_augmented(problem, &blocks, &k_rad_per_m, mu0, result);
}
#endif

namespace {

FrequencyDomainStatus solve_gpu_single_shift_locked(
    const PoissonAirboxEigenBlockProblem &problem,
    PoissonAirboxModalEigenResult *out_result,
    bool allow_internal_refinement_count,
    bool allow_zero_target) noexcept
{
    if (out_result == nullptr) {
        return FrequencyDomainStatus::validation_error;
    }
    latest_persistence_snapshot() = GpuPersistenceSnapshot{};
    // This record owns fixed JSON buffers of roughly 800 KiB. Construct it in
    // place so a reset on the production caller stack does not materialize a
    // same-sized temporary (the CPU Schur entry point follows the same rule).
    out_result->~PoissonAirboxModalEigenResult();
    ::new (static_cast<void *>(out_result)) PoissonAirboxModalEigenResult();
    const char *validation_failure_reason = "gpu_k0_scope_mismatch";
    if (!validate_problem(
            problem,
            out_result,
            &validation_failure_reason,
            allow_internal_refinement_count,
            allow_zero_target,
            false)) {
        return fail(
            out_result,
            FrequencyDomainStatus::validation_error,
            out_result->error_message,
            validation_failure_reason);
    }

#if !defined(PETSC_HAVE_CUDA) || !defined(PETSC_HAVE_HYPRE)
    return fail(
        out_result,
        FrequencyDomainStatus::unavailable,
        "GPU K0 requires PETSc CUDA and hypre support",
        "petsc_cuda_hypre_unavailable");
#else
#if !FULLMAG_FEM_CUDSS_SHIFT_ENABLED
    if (is_non_hermitian_gpu_problem(problem)) {
        return fail(
            out_result,
            FrequencyDomainStatus::unavailable,
            "GPU non-Hermitian MTJ eigensolver requires cuDSS CUDSS_MTYPE_GENERAL support (FULLMAG_FEM_CUDSS_SHIFT_ENABLED=1); CPU fallback is disabled",
            "cudss_general_shift_unavailable");
    }
#endif
    if (fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked()) {
        return fail(
            out_result,
            FrequencyDomainStatus::operator_error,
            "GPU K0 PETSc/SLEPc runtime is quarantined after a cleanup failure",
            "petsc_slepc_runtime_unsafe");
    }
    auto &host_phases = out_result->gpu_execution_attestation.host_phase_boundaries;
    host_phases.setup_begin_ns = fullmag::fem::cuda_trace::host_activity_timestamp_ns();
    if (!ensure_slepc_initialized(out_result->error_message)) {
        return fail(
            out_result,
            FrequencyDomainStatus::unavailable,
            out_result->error_message,
            "slepc_cuda_initialization_failed");
    }
#if FULLMAG_HAS_MFEM_STACK && defined(MFEM_USE_MPI)
    // HYPRE's process-wide policy setters require the MFEM/HYPRE runtime to
    // be initialized first. The modal lane reaches the policy before it
    // creates any PCHYPRE object, so perform the same idempotent initialization
    // used by the time-domain demag owner here.
    mfem::Hypre::Init();
    mfem::Hypre::InitDevice();
#endif
    if (!problem.validation_only_adapter) {
        const HypreDevicePolicySnapshot hypre_policy =
            configure_hypre_cuda_device_policy();
        publish_hypre_device_policy(hypre_policy, out_result);
        if (!hypre_cuda_device_policy_is_available(hypre_policy)) {
            return fail(
                out_result,
                FrequencyDomainStatus::unavailable,
                "GPU K0 HYPRE CUDA device policy is unavailable",
                kHypreCudaDevicePolicyUnavailable);
        }
    }

    GpuPersistentContext *persistent = nullptr;
    GpuSchurContext *schur = nullptr;
    GpuSplitContext *split = nullptr;
    std::uint64_t operator_apply_before = 0;
    std::uint64_t poisson_solve_before = 0;
    std::uint64_t poisson_iteration_before = 0;
    const std::uint64_t operator_signature = modal_operator_signature(problem);
    std::snprintf(
        out_result->operator_context_signature,
        sizeof(out_result->operator_context_signature),
        "fnv1a64:%016llx",
        static_cast<unsigned long long>(operator_signature));
    Mat shell = nullptr;
    Mat mass = nullptr;
    EPS eps = nullptr;
    KSP st_ksp = nullptr;
    PC st_pc = nullptr;
    Vec xr = nullptr;
    Vec xi = nullptr;
    bool materialized_shifted_operator = false;
    auto cleanup = []() noexcept {};
    GpuSolveControlArm solve_control_arm{};
    auto fail_after_solver_cleanup = [&](
        PoissonAirboxModalEigenResult *result,
        FrequencyDomainStatus status,
        const char *message,
        const char *reason) noexcept {
        const bool state_cleaned =
            !fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked() &&
            (persistent == nullptr || destroy_gpu_solver_state(&persistent->solver));
        if (state_cleaned) {
            return fail(result, status, message, reason);
        }
        char cleanup_message[512]{};
        std::snprintf(
            cleanup_message,
            sizeof(cleanup_message),
            "%s; PETSc cleanup failed and the runtime was quarantined",
            message != nullptr ? message : "GPU K0 solver failed");
        return fail(result, status, cleanup_message, reason);
    };

    try {
        bool context_reused = false;
        const char *invalidation_reason = "cold_start";
        persistent = acquire_cached_gpu_context(
            problem, &context_reused, &invalidation_reason);
        if (persistent == nullptr) {
            cleanup();
            return fail(
                out_result,
                FrequencyDomainStatus::operator_error,
                fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked()
                    ? "GPU K0 PETSc CUDA Schur context setup failed; cleanup failed and runtime quarantined"
                    : "GPU K0 PETSc CUDA Schur context setup failed",
                "gpu_schur_context_setup_failed");
        }
        persistent->solve_control.arm(problem);
        solve_control_arm.control = &persistent->solve_control;
        GpuPersistenceSnapshot &persistence = latest_persistence_snapshot();
        persistence.operator_context_generation = persistent->operator_generation;
        persistence.solve_control_generation = persistent->solve_control.generation;
        persistence.operator_context_reused = context_reused;
        persistence.invalidation_reason = invalidation_reason;
        persistence.reuse_mask = context_reused ? kReuseResidualWorkspace : 0u;
        schur = &persistent->schur;
        if (!problem.validation_only_adapter) {
            publish_hypre_device_policy(schur->hypre_device_policy, out_result);
        }
        split = &persistent->split;
        operator_apply_before = schur->operator_apply_count;
        poisson_solve_before = schur->poisson_solve_count;
        poisson_iteration_before = schur->poisson_iteration_count;
        // An identical operator identity reuses all five uploaded CSR blocks.
        // Solver-only rebuilds account separately for a new split-mass upload.
        out_result->setup_h2d_transfer_count = context_reused
            ? 0u
            : schur->setup_h2d_transfer_count;
        const PetscInt base = schur->q_count;
        const PetscInt dimension = 2 * base;
        std::array<std::uint8_t, 32> target_key_sha256{};
        const bool target_key_available =
            modal_gpu_target_key_sha256(problem, &target_key_sha256);
        if (!target_key_available) {
            out_result->gpu_execution_attestation.measurement_unavailable_reason =
                "native_actual_target_key_unavailable";
        }
        const double target_omega =
            2.0 * 3.14159265358979323846264338327950288 * problem.target_frequency_hz;
        double mass_norm = 0.0;
        double operator_norm = 0.0;
        double angular_frequency_scale = 0.0;
        double mass_scale = 0.0;
        double operator_scale = 0.0;
        if (!gpu_operator_scaling(
                problem,
                &mass_norm,
                &operator_norm,
                &angular_frequency_scale,
                &mass_scale,
                &operator_scale)) {
            cleanup();
            return fail(
                out_result,
                FrequencyDomainStatus::operator_error,
                "GPU K0 descriptor mass scaling is invalid",
                "gpu_descriptor_scaling_invalid");
        }
        const double target_eigenvalue = target_omega / angular_frequency_scale;
        // `configure_schur_context` applied operator_scale to every A block;
        // the split shell only assembles the two real/imaginary actions.
        split->operator_scale = 1.0;
        const PetscInt nev = requested_gpu_nev(problem, dimension);
        bool solver_reused = persistent->solver.ready;
        const bool target_reconfigured = solver_reused &&
            (!target_key_available ||
             persistent->solver.target_key_sha256 != target_key_sha256 ||
             persistent->solver.target_omega != target_omega ||
             persistent->solver.target_eigenvalue != target_eigenvalue);
        const bool solver_shape_matches = solver_reused &&
            persistent->solver.is_non_hermitian == is_non_hermitian_gpu_problem(problem) &&
            persistent->solver.dimension == dimension &&
            nev <= persistent->solver.nev_capacity &&
            persistent->solver.mass_scale == mass_scale &&
            persistent->solver.angular_frequency_scale == angular_frequency_scale &&
            persistent->solver.operator_scale == operator_scale;
        bool retargeted_in_place = false;
        if (solver_shape_matches && target_reconfigured &&
            problem.retain_window_discovery_pool &&
            retarget_gpu_solver_state_in_place(
                problem, persistent, target_omega, target_eigenvalue)) {
            retargeted_in_place = true;
        }
        if (solver_reused &&
            (!solver_shape_matches || (target_reconfigured && !retargeted_in_place))) {
            if (!destroy_gpu_solver_state(&persistent->solver)) {
                return fail(
                    out_result,
                    FrequencyDomainStatus::operator_error,
                    "GPU K0 persistent SLEPc state cleanup failed; runtime quarantined",
                    "gpu_slepc_cleanup_failed");
            }
            solver_reused = false;
            if (persistence.invalidation_reason == nullptr ||
                string_equals(persistence.invalidation_reason, "none")) {
                persistence.invalidation_reason = target_reconfigured
                    ? "target_reconfigured"
                    : "solver_capacity_changed";
            }
        }
        const GpuSolverObjectIds previous_successful_object_ids =
            solver_reused
                ? persistent->solver.last_successful_object_ids
                : GpuSolverObjectIds{};
        bool solver_cleanup_failure_was_first = false;
        if (!persistent->solver.ready &&
            !create_gpu_solver_state(
                problem,
                persistent,
                dimension,
                mass_scale,
                angular_frequency_scale,
                operator_scale,
                target_omega,
                target_eigenvalue,
                &out_result->setup_h2d_transfer_count,
                &solver_cleanup_failure_was_first)) {
            cleanup();
            return fail(
                out_result,
                FrequencyDomainStatus::solve_error,
                solver_cleanup_failure_was_first
                    ? "GPU K0 PETSc solver cleanup failed before configuration; runtime quarantined"
                    : fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked()
                    ? "GPU K0 SLEPc CUDA solver configuration failed; cleanup failed and runtime quarantined"
                    : "GPU K0 SLEPc CUDA solver configuration failed",
                solver_cleanup_failure_was_first
                    ? "gpu_petsc_cleanup_failed"
                    : "gpu_slepc_configuration_failed");
        }
        if (!configure_gpu_solver_request(problem, persistent)) {
            cleanup();
            return fail_after_solver_cleanup(
                out_result,
                FrequencyDomainStatus::solve_error,
                "GPU K0 persistent SLEPc state reconfiguration failed",
                "gpu_slepc_reconfiguration_failed");
        }
        ST configured_st = nullptr;
        KSP configured_st_ksp = nullptr;
        PC configured_st_pc = nullptr;
        BV configured_basis = nullptr;
        if (EPSGetST(persistent->solver.eps, &configured_st) != PETSC_SUCCESS ||
            STGetKSP(configured_st, &configured_st_ksp) != PETSC_SUCCESS ||
            KSPGetPC(configured_st_ksp, &configured_st_pc) != PETSC_SUCCESS ||
            EPSGetBV(persistent->solver.eps, &configured_basis) != PETSC_SUCCESS) {
            cleanup();
            return fail_after_solver_cleanup(
                out_result,
                FrequencyDomainStatus::solve_error,
                "GPU K0 persistent SLEPc object graph inspection failed",
                "gpu_slepc_persistence_inspection_failed");
        }
        persistent->solver.st = configured_st;
        persistent->solver.st_ksp = configured_st_ksp;
        persistent->solver.st_pc = configured_st_pc;
        persistent->solver.basis = configured_basis;
        PetscInt eps_max_iterations = 0;
        if (EPSGetTolerances(persistent->solver.eps, nullptr, &eps_max_iterations) != PETSC_SUCCESS) {
            eps_max_iterations = 0;
        }
        persistent->solve_control.callback_problem.max_outer_iterations =
            gpu_progress_count(eps_max_iterations);
        persistent->solver.target_key_sha256 = target_key_available
            ? target_key_sha256
            : std::array<std::uint8_t, 32>{};
        persistence.solver_context_generation = persistent->solver.generation;
        persistence.solver_context_reused = solver_reused;
        persistence.persistence_verified = false;
        out_result->operator_context_reused = persistence.operator_context_reused;
        out_result->persistent_context_verified = false;

        GpuSolverState &solver = persistent->solver;
        observe_modal_gpu_native_subsolve(
            problem,
            *persistent,
            target_key_sha256,
            solver.generation,
            context_reused);
        shell = solver.shell;
        mass = solver.mass;
        eps = solver.eps;
        st_ksp = solver.st_ksp;
        st_pc = solver.st_pc;
        xr = solver.xr;
        xi = solver.xi;
        materialized_shifted_operator = solver.materialized_eigensolver_operator;
        std::snprintf(
            out_result->shifted_preconditioner_kind,
            sizeof(out_result->shifted_preconditioner_kind),
            "%s",
            solver.is_non_hermitian
                ? "cudss_general_shift_cuda"
                : (materialized_shifted_operator
                    ? "materialized_shifted_schur_cuda"
                    : "magnetic_shift_preconditioner_cuda"));
        if (poisson_airbox_modal_cancel_requested(problem)) {
            cleanup();
            return fail(
                out_result,
                FrequencyDomainStatus::interrupted,
                "GPU K0 SLEPc solve was cancelled before EPSSolve",
                "cancel_requested");
        }

        PetscInt iterations = 0;
        PetscInt converged = 0;
        EPSConvergedReason eps_reason = EPS_CONVERGED_ITERATING;
        if (PetscPushErrorHandler(
                gpu_k0_petsc_debug_enabled()
                    ? PetscTraceBackErrorHandler
                    : PetscReturnErrorHandler,
                nullptr) != PETSC_SUCCESS) {
            cleanup();
            return fail_after_solver_cleanup(
                out_result,
                FrequencyDomainStatus::solve_error,
                "GPU K0 PETSc error handler installation failed",
                "gpu_slepc_error_handler_failed");
        }
        // Prepare the Krylov basis and true-residual workspace before tracing EPSSolve.
        const PetscErrorCode eps_setup_status = EPSSetUp(eps);
        if (eps_setup_status != PETSC_SUCCESS) {
            const PetscErrorCode pop_status = PetscPopErrorHandler();
            const bool interrupted = persistent->solve_control.cancellation_observed ||
                poisson_airbox_modal_cancel_requested(problem);
            out_result->eps_cancellation_observed = interrupted;
            cleanup();
            return fail_after_solver_cleanup(
                out_result,
                interrupted ? FrequencyDomainStatus::interrupted : FrequencyDomainStatus::solve_error,
                pop_status != PETSC_SUCCESS
                    ? "GPU K0 PETSc error handler restoration failed"
                    : interrupted
                        ? "GPU K0 SLEPc CUDA setup was cancelled"
                        : "GPU K0 SLEPc CUDA setup failed before the iteration",
                pop_status != PETSC_SUCCESS
                    ? "gpu_slepc_error_handler_failed"
                    : interrupted ? "cancel_requested" : "gpu_slepc_setup_failed");
        }
        fullmag::fem::cuda_trace::PhaseTokenV1 eps_trace_token{};
        fullmag::fem::cuda_trace::ModalEpsSolveTraceV1 eps_trace{};
        bool eps_trace_started = false;
        if (dimension > 0 &&
            static_cast<std::uint64_t>(dimension) <=
                std::numeric_limits<std::uint64_t>::max() / sizeof(PetscScalar)) {
            fullmag::fem::cuda_trace::ModalEpsSolveTraceConfigV1 trace_config{};
            trace_config.scalar_telemetry_bytes = sizeof(PetscScalar);
            trace_config.full_vector_bytes =
                static_cast<std::uint64_t>(dimension) * sizeof(PetscScalar);
            eps_trace_started =
                fullmag::fem::cuda_trace::begin_modal_eps_solve_v1(
                    trace_config,
                    &eps_trace_token);
        }
        PetscInt shift_linear_iterations_before = 0;
        if (st_ksp != nullptr) {
            (void)KSPGetTotalIterations(st_ksp, &shift_linear_iterations_before);
        }
        host_phases.eps_begin_ns = fullmag::fem::cuda_trace::host_activity_timestamp_ns();
        const PetscErrorCode eps_solve_status =
            detail::g_gpu_modal_test_eps_solve_error_once.exchange(
                false, std::memory_order_relaxed)
            ? PETSC_ERR_USER
            : EPSSolve(eps);
        host_phases.eps_end_ns = fullmag::fem::cuda_trace::host_activity_timestamp_ns();
        const bool eps_trace_completed = eps_trace_started &&
            fullmag::fem::cuda_trace::end_modal_eps_solve_v1(
                eps_trace_token,
                &eps_trace);
        ModalGpuExecutionAttestation &gpu_attestation =
            out_result->gpu_execution_attestation;
        if (eps_trace_started) {
            gpu_attestation.native_trace_flags = eps_trace.flags;
            gpu_attestation.native_trace_phase_coverage = eps_trace.phase_coverage;
            gpu_attestation.native_trace_counter_coverage = eps_trace.counter_coverage;
            gpu_attestation.native_trace_start_ns = eps_trace.start_ns;
            gpu_attestation.native_trace_end_ns = eps_trace.end_ns;
            gpu_attestation.native_trace_observed_activity_records =
                eps_trace.observed_activity_records;
        }
        if (eps_trace_completed &&
            eps_trace.flags ==
                fullmag::fem::cuda_trace::modal_eps_trace_complete) {
            const bool native_trace_digest_decoded = decode_sha256_hex(
                eps_trace.native_trace_sha256,
                &gpu_attestation.native_trace_sha256);
            gpu_attestation.native_trace_complete = native_trace_digest_decoded &&
                std::any_of(
                    gpu_attestation.native_trace_sha256.begin(),
                    gpu_attestation.native_trace_sha256.end(),
                    [](std::uint8_t byte) { return byte != 0u; });
            if (gpu_attestation.native_trace_complete) {
                gpu_attestation.native_trace_kernel_records = eps_trace.kernel_records;
                gpu_attestation.native_trace_kernel_duration_ns =
                    eps_trace.kernel_duration_ns;
                gpu_attestation.native_trace_h2d_count = eps_trace.h2d_count;
                gpu_attestation.native_trace_h2d_bytes = eps_trace.h2d_bytes;
                gpu_attestation.native_trace_d2h_count = eps_trace.d2h_count;
                gpu_attestation.native_trace_d2h_bytes = eps_trace.d2h_bytes;
                gpu_attestation.native_trace_d2d_count = eps_trace.d2d_count;
                gpu_attestation.native_trace_d2d_bytes = eps_trace.d2d_bytes;
                gpu_attestation.native_trace_allocation_count = eps_trace.allocation_count;
                gpu_attestation.native_trace_allocation_bytes = eps_trace.allocation_bytes;
                gpu_attestation.native_trace_release_count = eps_trace.release_count;
                gpu_attestation.native_trace_release_bytes = eps_trace.release_bytes;
                gpu_attestation.native_trace_host_sync_count = eps_trace.host_sync_count;
                gpu_attestation.native_trace_host_sync_duration_ns =
                    eps_trace.host_sync_duration_ns;
                gpu_attestation.measurement_coverage_flags |=
                    FULLMAG_FEM_MODAL_GPU_COVERAGE_FULLMAG_HOT_LOOP;
            } else {
                gpu_attestation.measurement_unavailable_reason =
                    "native_eps_trace_digest_missing";
                gpu_attestation.native_trace_unavailable_reason =
                    "native_eps_trace_digest_missing";
            }
        } else {
            gpu_attestation.measurement_unavailable_reason = eps_trace_started
                ? "native_eps_trace_window_incomplete"
                : "native_eps_trace_capture_unavailable";
            gpu_attestation.native_trace_unavailable_reason = eps_trace_started
                ? "native_eps_trace_window_incomplete"
                : "native_eps_trace_capture_unavailable";
        }
        const bool solve_interrupted = persistent->solve_control.cancellation_observed ||
            poisson_airbox_modal_cancel_requested(problem);
        if (eps_solve_status != PETSC_SUCCESS) {
            PetscInt failed_shift_iterations = 0;
            KSPConvergedReason failed_shift_reason = KSP_CONVERGED_ITERATING;
            (void)KSPGetTotalIterations(st_ksp, &failed_shift_iterations);
            (void)KSPGetConvergedReason(st_ksp, &failed_shift_reason);
            const PetscInt delta_failed_shift_iterations =
                failed_shift_iterations >= shift_linear_iterations_before
                    ? failed_shift_iterations - shift_linear_iterations_before
                    : failed_shift_iterations;
            out_result->shift_linear_iteration_count = static_cast<std::uint64_t>(
                std::max<PetscInt>(0, delta_failed_shift_iterations));
            out_result->operator_apply_count = schur->operator_apply_count -
                operator_apply_before;
            out_result->poisson_solve_count = schur->poisson_solve_count -
                poisson_solve_before;
            out_result->poisson_iteration_count = schur->poisson_iteration_count -
                poisson_iteration_before;
            if (gpu_k0_petsc_debug_enabled()) {
                std::fprintf(
                    stderr,
                    "GPU K0 EPSSolve failure: eps_status=%d st_ksp_reason=%d "
                    "st_ksp_iterations=%d operator_applies=%llu poisson_solves=%llu "
                    "poisson_iterations=%llu\n",
                    static_cast<int>(eps_solve_status),
                    static_cast<int>(failed_shift_reason),
                    static_cast<int>(failed_shift_iterations),
                    static_cast<unsigned long long>(out_result->operator_apply_count),
                    static_cast<unsigned long long>(out_result->poisson_solve_count),
                    static_cast<unsigned long long>(out_result->poisson_iteration_count));
            }
            persistence.solver_context_reused = false;
            persistence.persistence_verified = false;
            persistence.reuse_mask = 0u;
            persistence.invalidation_reason = "eps_solve_failed";
            out_result->persistent_context_verified = false;
            out_result->eps_reason_available = false;
            out_result->eps_cancellation_observed = solve_interrupted;
            std::snprintf(
                out_result->eps_stop_reason,
                sizeof(out_result->eps_stop_reason),
                "%s",
                solve_interrupted ? "cancel_requested" : "gpu_slepc_solve_failed");
            const PetscErrorCode pop_status = PetscPopErrorHandler();
            cleanup();
            return fail_after_solver_cleanup(
                out_result,
                solve_interrupted
                    ? FrequencyDomainStatus::interrupted
                    : FrequencyDomainStatus::solve_error,
                pop_status != PETSC_SUCCESS
                    ? "GPU K0 PETSc error handler restoration failed"
                    : solve_interrupted
                        ? "GPU K0 SLEPc CUDA solve was cancelled"
                        : "GPU K0 SLEPc CUDA solve failed",
                pop_status != PETSC_SUCCESS
                    ? "gpu_slepc_error_handler_failed"
                    : solve_interrupted
                        ? "cancel_requested"
                        : "gpu_slepc_solve_failed");
        }
        if (PetscPopErrorHandler() != PETSC_SUCCESS) {
            cleanup();
            return fail_after_solver_cleanup(
                out_result,
                FrequencyDomainStatus::solve_error,
                "GPU K0 PETSc error handler restoration failed",
                "gpu_slepc_error_handler_failed");
        }
        const PetscErrorCode iteration_status = EPSGetIterationNumber(eps, &iterations);
        const PetscErrorCode converged_status = EPSGetConverged(eps, &converged);
        const PetscErrorCode reason_status = EPSGetConvergedReason(eps, &eps_reason);
        out_result->eps_reason_available = reason_status == PETSC_SUCCESS;
        out_result->eps_converged_reason = static_cast<std::int32_t>(eps_reason);
        out_result->eps_cancellation_observed = solve_interrupted;
        out_result->eps_monitor_iteration_count =
            persistent->solve_control.monitor_iteration_count;
        std::snprintf(
            out_result->eps_stop_reason,
            sizeof(out_result->eps_stop_reason),
            "%s",
            gpu_eps_reason_name(eps_reason, solve_interrupted));
        if (iteration_status != PETSC_SUCCESS ||
            converged_status != PETSC_SUCCESS ||
            reason_status != PETSC_SUCCESS ||
            (!solve_interrupted && eps_reason <= EPS_CONVERGED_ITERATING)) {
            persistence.persistence_verified = false;
            out_result->persistent_context_verified = false;
            cleanup();
            return fail_after_solver_cleanup(
                out_result,
                solve_interrupted
                    ? FrequencyDomainStatus::interrupted
                    : FrequencyDomainStatus::solve_error,
                solve_interrupted
                    ? "GPU K0 SLEPc CUDA solve was cancelled"
                    : "GPU K0 SLEPc CUDA solve failed",
                solve_interrupted
                    ? "cancel_requested"
                    : eps_reason == EPS_DIVERGED_ITS
                        ? "gpu_slepc_max_iterations"
                        : eps_reason == EPS_DIVERGED_BREAKDOWN
                            ? "gpu_slepc_breakdown"
                            : "gpu_slepc_solve_failed");
        }
        configured_st = nullptr;
        configured_st_ksp = nullptr;
        configured_st_pc = nullptr;
        configured_basis = nullptr;
        if (EPSGetST(persistent->solver.eps, &configured_st) != PETSC_SUCCESS ||
            STGetKSP(configured_st, &configured_st_ksp) != PETSC_SUCCESS ||
            KSPGetPC(configured_st_ksp, &configured_st_pc) != PETSC_SUCCESS ||
            EPSGetBV(persistent->solver.eps, &configured_basis) != PETSC_SUCCESS) {
            persistence.persistence_verified = false;
            out_result->persistent_context_verified = false;
            cleanup();
            return fail_after_solver_cleanup(
                out_result,
                FrequencyDomainStatus::solve_error,
                "GPU K0 post-solve SLEPc object graph inspection failed",
                "gpu_slepc_persistence_inspection_failed");
        }
        persistent->solver.st = configured_st;
        persistent->solver.st_ksp = configured_st_ksp;
        persistent->solver.st_pc = configured_st_pc;
        persistent->solver.basis = configured_basis;
        GpuSolverObjectIds current_object_ids{};
        if (!capture_gpu_solver_object_ids(*persistent, &current_object_ids)) {
            persistence.persistence_verified = false;
            out_result->persistent_context_verified = false;
            cleanup();
            return fail_after_solver_cleanup(
                out_result,
                FrequencyDomainStatus::solve_error,
                "GPU K0 PETSc object identity evidence capture failed",
                "gpu_slepc_persistence_evidence_failed");
        }
        persistence.reuse_mask = gpu_solver_object_reuse_mask(
            previous_successful_object_ids, current_object_ids);
        persistence.public_petsc_object_ids_reused =
            persistence.operator_context_reused &&
            persistence.solver_context_reused &&
            same_gpu_solver_object_graph(
                previous_successful_object_ids, current_object_ids);
        // Public PetscObject identities do not prove that PETSc/SLEPc made no
        // internal EPSSolve allocations.  Leave the stronger claim false until
        // hot-loop object creation is measured directly.
        persistence.persistence_verified = false;
        out_result->persistent_context_verified = false;
        persistent->solver.last_successful_object_ids = current_object_ids;
        out_result->outer_iterations = static_cast<std::uint32_t>(std::max<PetscInt>(0, iterations));
        out_result->converged_eigenpair_count =
            static_cast<std::uint32_t>(std::max<PetscInt>(0, converged));
        out_result->cudss_matrix_type_code = solver.cudss_matrix_type_code;
        out_result->cudss_matrix_view_code = solver.cudss_matrix_view_code;
#if FULLMAG_FEM_CUDSS_SHIFT_ENABLED
        if (solver.non_hermitian_cudss_shift != nullptr) {
            out_result->cudss_symbolic_memory_observation =
                solver.non_hermitian_cudss_shift->symbolic_memory_observation();
        }
#endif
        PetscInt shift_linear_iterations = 0;
        if (st_ksp != nullptr &&
            KSPGetTotalIterations(st_ksp, &shift_linear_iterations) == PETSC_SUCCESS) {
            const PetscInt delta_shift_iterations =
                shift_linear_iterations >= shift_linear_iterations_before
                    ? shift_linear_iterations - shift_linear_iterations_before
                    : shift_linear_iterations;
            out_result->shift_linear_iteration_count = static_cast<std::uint64_t>(
                std::max<PetscInt>(0, delta_shift_iterations));
        }

        // Preserve converged Ritz pairs on cancellation without ever rebinding
        // a persistent PETSc callback to request-local storage.
        if (solve_interrupted) {
            persistent->solve_control.cancel_poll_enabled = false;
            persistent->solve_control.progress_enabled = false;
        }

        struct DeviceComplexPhiPair {
            Vec real = nullptr;
            Vec imag = nullptr;

            DeviceComplexPhiPair() = default;
            DeviceComplexPhiPair(const DeviceComplexPhiPair &) = delete;
            DeviceComplexPhiPair &operator=(const DeviceComplexPhiPair &) = delete;
            DeviceComplexPhiPair(DeviceComplexPhiPair &&other) noexcept
                : real(other.real), imag(other.imag)
            {
                other.real = nullptr;
                other.imag = nullptr;
            }
            DeviceComplexPhiPair &operator=(DeviceComplexPhiPair &&other) noexcept
            {
                if (this != &other) {
                    if (!fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked()) {
                        (void)close();
                    }
                    real = other.real;
                    imag = other.imag;
                    other.real = nullptr;
                    other.imag = nullptr;
                }
                return *this;
            }

            bool close() noexcept
            {
                if (!destroy_petsc_handle_checked(real, VecDestroy)) {
                    return false;
                }
                return destroy_petsc_handle_checked(imag, VecDestroy);
            }

            ~DeviceComplexPhiPair()
            {
                if (!fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked()) {
                    (void)close();
                }
            }
        };

        struct Candidate {
            PetscInt index = -1;
            double lambda_real = 0.0;
            double omega = 0.0;
            double frequency = 0.0;
            double imag_sign = 0.0;
            double action_residual = 0.0;
            double slepc_reported_backward_error = std::numeric_limits<double>::quiet_NaN();
            double slepc_reported_relative_error = std::numeric_limits<double>::quiet_NaN();
            PoissonAirboxModalResidualMetrics metrics{};
            DeviceComplexPhiPair phi{};
        };
        std::vector<Candidate> candidates;
        candidates.reserve(static_cast<std::size_t>(std::max<PetscInt>(0, converged)));
        const auto in_discovery_window = [&problem](double frequency_hz) {
            return frequency_hz >= problem.frequency_min_hz &&
                frequency_hz <= problem.frequency_max_hz;
        };
        double best_action_residual = std::numeric_limits<double>::infinity();
        double observed_positive_min_hz = std::numeric_limits<double>::infinity();
        double observed_positive_max_hz = 0.0;
        PoissonAirboxModalResidualMetrics best_metrics{};
        best_metrics.reconstructed_full_descriptor_backward_error =
            std::numeric_limits<double>::infinity();
        const double imag_rel_tol = std::max(1.0e-6, 10.0 * problem.residual_tolerance);
        const double imag_abs_tol = imag_rel_tol * std::max(angular_frequency_scale, 1.0);
        for (PetscInt index = 0; index < converged; ++index) {
            PetscScalar kr = 0.0;
            PetscScalar ki = 0.0;
            if (EPSGetEigenpair(eps, index, &kr, &ki, xr, xi) != PETSC_SUCCESS) {
                continue;
            }
            PetscReal slepc_backward_raw = 0.0;
            const bool have_slepc_backward_error =
                solver.materialized_eigensolver_operator &&
                EPSComputeError(eps, index, EPS_ERROR_BACKWARD, &slepc_backward_raw) == PETSC_SUCCESS &&
                std::isfinite(static_cast<double>(slepc_backward_raw)) &&
                slepc_backward_raw >= 0.0;
            const double measured_slepc_error = have_slepc_backward_error
                ? static_cast<double>(slepc_backward_raw)
                : std::numeric_limits<double>::quiet_NaN();
            PetscReal slepc_relative_raw = 0.0;
            const bool have_slepc_relative_error =
                EPSComputeError(eps, index, EPS_ERROR_RELATIVE, &slepc_relative_raw) == PETSC_SUCCESS &&
                std::isfinite(static_cast<double>(slepc_relative_raw)) &&
                slepc_relative_raw >= 0.0;
            const double measured_slepc_relative_error = have_slepc_relative_error
                ? static_cast<double>(slepc_relative_raw)
                : std::numeric_limits<double>::quiet_NaN();
            const double eigenvalue = static_cast<double>(PetscRealPart(kr));
            const double omega = eigenvalue * angular_frequency_scale;
            const double kr_imag = static_cast<double>(PetscImaginaryPart(kr));
            const double imaginary =
                (std::abs(kr_imag) > 0.0
                    ? kr_imag
                    : static_cast<double>(PetscRealPart(ki))) *
                angular_frequency_scale;
            if (!solver.is_non_hermitian) {
                if (!std::isfinite(omega) || !std::isfinite(imaginary) ||
                    std::abs(imaginary) > std::max(imag_abs_tol, imag_rel_tol * std::abs(omega))) {
                    continue;
                }
            } else if (!std::isfinite(omega) || !std::isfinite(imaginary)) {
                continue;
            }
            double lambda_real = solver.is_non_hermitian ? -imaginary : 0.0;
            ++out_result->finite_real_eigenpair_count;
            const ModeKinematics kinematics = map_eigenvalue(
                {lambda_real, omega}, FrequencyDomainPhaseConvention::exp_i_omega_t);
            if (!select_positive_frequency_mode(kinematics, ZeroFrequencyModePolicy::exclude)) {
                continue;
            }
            ++out_result->positive_frequency_eigenpair_count;
            observed_positive_min_hz = std::min(
                observed_positive_min_hz, kinematics.frequency_hz);
            observed_positive_max_hz = std::max(
                observed_positive_max_hz, kinematics.frequency_hz);
            if (problem.retain_window_discovery_pool &&
                in_discovery_window(kinematics.frequency_hz)) {
                ++out_result->raw_ritz_in_window_count;
            }

            double action_residual = std::numeric_limits<double>::infinity();
            double selected_imag_sign = 0.0;
            PoissonAirboxModalResidualMetrics metrics{};
            FrequencyDomainStatus residual_status = FrequencyDomainStatus::operator_error;
            if (!solver.is_non_hermitian) {
                // Compute the Schur action and phi lift ONCE per converged eigenpair,
                // then assemble action_probe directly from y_real/y_imag and cache
                // phi_real/phi_imag on accepted candidates (eliminating triple
                // redundant Poisson solves, R-5).
                PetscReal action_norm = 0.0;
                PetscReal mass_norm = 0.0;
                PetscReal residual_norm = 0.0;
                PetscErrorCode residual_error = scatter_split_input(split, xr);
                if (residual_error == PETSC_SUCCESS) {
                    residual_error = apply_schur(schur, split->q_real, split->y_real, split->phi_real);
                }
                if (residual_error == PETSC_SUCCESS) {
                    residual_error = apply_schur(schur, split->q_imag, split->y_imag, split->phi_imag);
                }
                if (residual_error == PETSC_SUCCESS) {
                    residual_error = assemble_split_output(split, persistent->action_probe);
                }
                if (residual_error == PETSC_SUCCESS) {
                    residual_error = MatMult(mass, xr, persistent->mass_action_probe);
                }
                if (residual_error == PETSC_SUCCESS) {
                    residual_error = VecWAXPY(
                        persistent->residual_probe,
                        -eigenvalue,
                        persistent->mass_action_probe,
                        persistent->action_probe);
                }
                if (residual_error == PETSC_SUCCESS) {
                    residual_error = VecNorm(persistent->action_probe, NORM_2, &action_norm);
                }
                if (residual_error == PETSC_SUCCESS) {
                    residual_error = VecNorm(persistent->mass_action_probe, NORM_2, &mass_norm);
                }
                if (residual_error == PETSC_SUCCESS) {
                    residual_error = VecNorm(persistent->residual_probe, NORM_2, &residual_norm);
                }
                if (residual_error != PETSC_SUCCESS) {
                    continue;
                }
                ++out_result->action_residual_evaluated_count;
                action_residual = residual_norm /
                    (action_norm + std::abs(eigenvalue) * mass_norm + 1.0e-300);
                best_action_residual = std::min(best_action_residual, action_residual);
                if (gpu_k0_petsc_debug_enabled()) {
                    PetscReal q_real_norm = 0.0;
                    PetscReal q_imag_norm = 0.0;
                    PetscReal phi_real_norm = 0.0;
                    PetscReal phi_imag_norm = 0.0;
                    (void)VecNorm(split->q_real, NORM_2, &q_real_norm);
                    (void)VecNorm(split->q_imag, NORM_2, &q_imag_norm);
                    (void)VecNorm(split->phi_real, NORM_2, &phi_real_norm);
                    (void)VecNorm(split->phi_imag, NORM_2, &phi_imag_norm);
                    std::fprintf(
                        stderr,
                        "GPU K0 residual input norms: q_real=%.17g q_imag=%.17g "
                        "phi_real=%.17g phi_imag=%.17g\n",
                        static_cast<double>(q_real_norm),
                        static_cast<double>(q_imag_norm),
                        static_cast<double>(phi_real_norm),
                        static_cast<double>(phi_imag_norm));
                }
                const PetscErrorCode device_residual_error = device_modal_residual_metrics(
                    problem,
                    schur,
                    split,
                    &persistent->residual_workspace,
                    omega,
                    measured_slepc_error,
                    &metrics,
                    lambda_real);
                metrics.slepc_reported_relative_error = measured_slepc_relative_error;
                residual_status = device_residual_error == PETSC_SUCCESS
                    ? FrequencyDomainStatus::ok
                    : FrequencyDomainStatus::operator_error;
            } else {
                const double imag_signs[2] = {1.0, -1.0};
#if defined(PETSC_USE_COMPLEX)
                const int sign_attempts = 1;
#else
                const int sign_attempts = std::abs(imaginary) > 0.0 ? 2 : 1;
#endif
                double best_candidate_error = std::numeric_limits<double>::infinity();
                for (int attempt = 0; attempt < sign_attempts; ++attempt) {
                    const double try_sign =
                        (std::abs(imaginary) > 0.0) ? imag_signs[attempt] : 0.0;
#if defined(PETSC_USE_COMPLEX)
                    const double attempt_lambda_real = -imaginary;
#else
                    const double attempt_lambda_real =
                        (std::abs(imaginary) > 0.0) ? (-try_sign * imaginary) : 0.0;
#endif
                    if (scatter_complex_split_input(split, xr, xi, try_sign) != PETSC_SUCCESS) {
                        continue;
                    }
                    PetscReal qr_norm = 0.0;
                    PetscReal qi_norm = 0.0;
                    if (VecNorm(split->q_real, NORM_2, &qr_norm) != PETSC_SUCCESS ||
                        VecNorm(split->q_imag, NORM_2, &qi_norm) != PETSC_SUCCESS ||
                        !(std::hypot(static_cast<double>(qr_norm),
                                     static_cast<double>(qi_norm)) > 1.0e-15)) {
                        continue;
                    }
                    if (apply_schur(schur, split->q_real, split->y_real, split->phi_real) != PETSC_SUCCESS ||
                        apply_schur(schur, split->q_imag, split->y_imag, split->phi_imag) != PETSC_SUCCESS) {
                        continue;
                    }
                    PoissonAirboxModalResidualMetrics attempt_metrics{};
                    if (device_modal_residual_metrics(
                            problem,
                            schur,
                            split,
                            &persistent->residual_workspace,
                            omega,
                            measured_slepc_error,
                            &attempt_metrics,
                            attempt_lambda_real) != PETSC_SUCCESS) {
                        continue;
                    }
                    attempt_metrics.slepc_reported_relative_error =
                        measured_slepc_relative_error;
                    if (attempt_metrics.reconstructed_full_descriptor_backward_error <
                        best_candidate_error) {
                        best_candidate_error =
                            attempt_metrics.reconstructed_full_descriptor_backward_error;
                        metrics = attempt_metrics;
                        action_residual = have_slepc_backward_error
                            ? measured_slepc_error
                            : (have_slepc_relative_error
                                   ? measured_slepc_relative_error
                                   : best_candidate_error);
                        selected_imag_sign = try_sign;
                        lambda_real = attempt_lambda_real;
                        residual_status = FrequencyDomainStatus::ok;
                    }
                }
                if (residual_status == FrequencyDomainStatus::ok) {
                    ++out_result->action_residual_evaluated_count;
                    best_action_residual = std::min(best_action_residual, action_residual);
                }
            }
            if (residual_status == FrequencyDomainStatus::ok) {
                ++out_result->reconstructed_mode_count;
            }
            if (residual_status == FrequencyDomainStatus::ok &&
                metrics.reconstructed_full_descriptor_backward_error <
                    best_metrics.reconstructed_full_descriptor_backward_error) {
                best_metrics = metrics;
            }
            if (residual_status != FrequencyDomainStatus::ok ||
                metrics.reconstructed_full_descriptor_backward_error > problem.residual_tolerance) {
                continue;
            }
            DeviceComplexPhiPair cached_phi{};
            if (VecDuplicate(split->phi_real, &cached_phi.real) != PETSC_SUCCESS ||
                VecDuplicate(split->phi_imag, &cached_phi.imag) != PETSC_SUCCESS ||
                VecCopy(split->phi_real, cached_phi.real) != PETSC_SUCCESS ||
                VecCopy(split->phi_imag, cached_phi.imag) != PETSC_SUCCESS) {
                continue;
            }
            ++out_result->full_residual_accepted_count;
            Candidate accepted{};
            accepted.index = index;
            accepted.lambda_real = lambda_real;
            accepted.omega = omega;
            accepted.frequency = kinematics.frequency_hz;
            accepted.imag_sign = selected_imag_sign;
            accepted.action_residual = action_residual;
            accepted.slepc_reported_backward_error = metrics.slepc_reported_backward_error;
            accepted.slepc_reported_relative_error = metrics.slepc_reported_relative_error;
            accepted.metrics = metrics;
            accepted.phi = std::move(cached_phi);
            candidates.push_back(std::move(accepted));
        }
        if (candidates.empty()) {
            out_result->slepc_reported_backward_error =
                best_metrics.slepc_reported_backward_error;
            out_result->slepc_reported_relative_error =
                best_metrics.slepc_reported_relative_error;
            if (std::isfinite(best_metrics.reconstructed_full_descriptor_backward_error)) {
                out_result->full_residual_reconstruction_relative_error =
                    best_metrics.reconstructed_full_descriptor_backward_error;
                out_result->magnetic_block_backward_error =
                    best_metrics.magnetic_block_backward_error;
                out_result->poisson_block_backward_error =
                    best_metrics.poisson_block_backward_error;
            }
            cleanup();
            return fail(
                out_result,
                solve_interrupted
                    ? FrequencyDomainStatus::interrupted
                    : FrequencyDomainStatus::solve_error,
                solve_interrupted
                    ? "GPU K0 cancellation preserved no complete mode"
                    : "GPU K0 SLEPc found no certified positive-frequency mode",
                solve_interrupted
                    ? "cancel_requested"
                    : "gpu_no_certified_positive_frequency_mode",
                std::isfinite(observed_positive_min_hz) ? observed_positive_min_hz : 0.0,
                observed_positive_max_hz);
        }
        std::sort(candidates.begin(), candidates.end(), [target_omega](const Candidate &left, const Candidate &right) {
            return std::abs(left.omega - target_omega) < std::abs(right.omega - target_omega);
        });

        std::size_t publication_limit = problem.requested_mode_count;
        if (problem.retain_window_discovery_pool) {
            const auto outside_window = [&](const Candidate &candidate) {
                return !in_discovery_window(candidate.frequency);
            };
            if (std::all_of(candidates.begin(), candidates.end(), outside_window)) {
                // A guard probe can converge without finding any interior mode.
                publication_limit = 1u;
            } else {
                candidates.erase(
                    std::remove_if(candidates.begin(), candidates.end(), outside_window),
                    candidates.end());
                publication_limit = candidates.size();
            }
        }

        struct DeviceComplexBasisVector {
            Vec real = nullptr;
            Vec imag = nullptr;
            double frequency_hz = 0.0;
            double lambda_real = 0.0;

            DeviceComplexBasisVector() = default;
            DeviceComplexBasisVector(const DeviceComplexBasisVector &) = delete;
            DeviceComplexBasisVector &operator=(const DeviceComplexBasisVector &) = delete;
            DeviceComplexBasisVector(DeviceComplexBasisVector &&other) noexcept
                : real(other.real), imag(other.imag), frequency_hz(other.frequency_hz),
                  lambda_real(other.lambda_real)
            {
                other.real = nullptr;
                other.imag = nullptr;
            }
            DeviceComplexBasisVector &operator=(DeviceComplexBasisVector &&) = delete;

            bool close() noexcept
            {
                if (!destroy_petsc_handle_checked(real, VecDestroy)) {
                    return false;
                }
                return destroy_petsc_handle_checked(imag, VecDestroy);
            }

            ~DeviceComplexBasisVector()
            {
                if (!fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked()) {
                    // A destructor cannot report cleanup status to its caller;
                    // close() sets the shared unsafe latch on the first error.
                    if (!close()) {
                        // The retained handle is intentionally not retried.
                    }
                }
            }
        };
        std::vector<DeviceComplexBasisVector> selected_basis;
        std::vector<Candidate> independent_candidates;
        selected_basis.reserve(publication_limit);
        independent_candidates.reserve(publication_limit);
        for (Candidate &candidate : candidates) {
            PetscScalar candidate_kr = 0.0;
            PetscScalar candidate_ki = 0.0;
            if (EPSGetEigenpair(
                    eps,
                    candidate.index,
                    &candidate_kr,
                    &candidate_ki,
                    xr,
                    xi) != PETSC_SUCCESS ||
                scatter_complex_split_input(
                    split, xr, xi, candidate.imag_sign) != PETSC_SUCCESS) {
                cleanup();
                return fail(
                    out_result,
                    FrequencyDomainStatus::solve_error,
                    "GPU K0 physical-mode rank selection failed",
                    "gpu_mode_rank_selection_failed");
            }
            for (const DeviceComplexBasisVector &basis : selected_basis) {
                const double frequency_tolerance_hz = std::max(
                    1.0,
                    1.0e-8 * std::max(
                        std::abs(candidate.frequency),
                        std::abs(basis.frequency_hz)));
                const double damping_tolerance_per_s = std::max(
                    1.0,
                    1.0e-6 * std::max(
                        std::abs(candidate.omega),
                        std::max(
                            std::abs(candidate.lambda_real),
                            std::abs(basis.lambda_real))));
                if (std::abs(candidate.frequency - basis.frequency_hz) >
                        frequency_tolerance_hz ||
                    (solver.is_non_hermitian &&
                     std::abs(candidate.lambda_real - basis.lambda_real) >
                         damping_tolerance_per_s)) {
                    continue;
                }
                PetscScalar real_real = 0.0;
                PetscScalar imag_imag = 0.0;
                PetscScalar real_imag = 0.0;
                PetscScalar imag_real = 0.0;
                if (VecDot(basis.real, split->q_real, &real_real) != PETSC_SUCCESS ||
                    VecDot(basis.imag, split->q_imag, &imag_imag) != PETSC_SUCCESS ||
                    VecDot(basis.real, split->q_imag, &real_imag) != PETSC_SUCCESS ||
                    VecDot(basis.imag, split->q_real, &imag_real) != PETSC_SUCCESS) {
                    cleanup();
                    return fail(
                        out_result,
                        FrequencyDomainStatus::solve_error,
                        "GPU K0 physical-mode overlap evaluation failed",
                        "gpu_mode_rank_selection_failed");
                }
                const PetscScalar projection_real = real_real + imag_imag;
                const PetscScalar projection_imag = real_imag - imag_real;
                if (VecAXPY(split->q_real, -projection_real, basis.real) != PETSC_SUCCESS ||
                    VecAXPY(split->q_real, projection_imag, basis.imag) != PETSC_SUCCESS ||
                    VecAXPY(split->q_imag, -projection_real, basis.imag) != PETSC_SUCCESS ||
                    VecAXPY(split->q_imag, -projection_imag, basis.real) != PETSC_SUCCESS) {
                    cleanup();
                    return fail(
                        out_result,
                        FrequencyDomainStatus::solve_error,
                        "GPU K0 physical-mode orthogonalization failed",
                        "gpu_mode_rank_selection_failed");
                }
            }
            PetscReal q_real_norm = 0.0;
            PetscReal q_imag_norm = 0.0;
            if (VecNorm(split->q_real, NORM_2, &q_real_norm) != PETSC_SUCCESS ||
                VecNorm(split->q_imag, NORM_2, &q_imag_norm) != PETSC_SUCCESS) {
                cleanup();
                return fail(
                    out_result,
                    FrequencyDomainStatus::solve_error,
                    "GPU K0 physical-mode norm evaluation failed",
                    "gpu_mode_rank_selection_failed");
            }
            const double q_norm = std::hypot(
                static_cast<double>(q_real_norm),
                static_cast<double>(q_imag_norm));
            if (!(q_norm > 1.0e-8) || !std::isfinite(q_norm)) {
                continue;
            }
            DeviceComplexBasisVector basis{};
            basis.frequency_hz = candidate.frequency;
            basis.lambda_real = candidate.lambda_real;
            if (VecDuplicate(split->q_real, &basis.real) != PETSC_SUCCESS ||
                VecDuplicate(split->q_imag, &basis.imag) != PETSC_SUCCESS ||
                VecCopy(split->q_real, basis.real) != PETSC_SUCCESS ||
                VecCopy(split->q_imag, basis.imag) != PETSC_SUCCESS ||
                VecScale(basis.real, 1.0 / q_norm) != PETSC_SUCCESS ||
                VecScale(basis.imag, 1.0 / q_norm) != PETSC_SUCCESS) {
                cleanup();
                return fail(
                    out_result,
                    FrequencyDomainStatus::solve_error,
                    "GPU K0 physical-mode basis construction failed",
                    "gpu_mode_rank_selection_failed");
            }
            selected_basis.push_back(std::move(basis));
            independent_candidates.push_back(std::move(candidate));
            if (independent_candidates.size() >= publication_limit) {
                break;
            }
        }
        candidates = std::move(independent_candidates);
        if (candidates.empty()) {
            cleanup();
            return fail(
                out_result,
                FrequencyDomainStatus::solve_error,
                "GPU K0 found no independent physical mode",
                "gpu_no_independent_physical_mode");
        }
        for (Candidate &candidate : candidates) {
            PetscScalar candidate_kr = 0.0;
            PetscScalar candidate_ki = 0.0;
            if (EPSGetEigenpair(eps, candidate.index, &candidate_kr, &candidate_ki, xr, xi) !=
                    PETSC_SUCCESS ||
                scatter_complex_split_input(split, xr, xi, candidate.imag_sign) !=
                    PETSC_SUCCESS ||
                (solver.is_non_hermitian
                     ? (apply_schur(schur, split->q_real, split->y_real, split->phi_real) !=
                            PETSC_SUCCESS ||
                        apply_schur(schur, split->q_imag, split->y_imag, split->phi_imag) !=
                            PETSC_SUCCESS)
                     : (candidate.phi.real == nullptr || candidate.phi.imag == nullptr))) {
                cleanup();
                return fail(
                    out_result,
                    FrequencyDomainStatus::solve_error,
                    "GPU K0 accepted mode export failed",
                    "gpu_final_mode_export_failed");
            }
            std::vector<double> q_real;
            std::vector<double> q_imag;
            std::vector<double> phi_real;
            std::vector<double> phi_imag;
            if (host_phases.first_export_begin_ns == 0u) {
                host_phases.first_export_begin_ns =
                    fullmag::fem::cuda_trace::host_activity_timestamp_ns();
            }
            if (!copy_cuda_vector_to_host(
                    split->q_real,
                    &q_real,
                    &out_result->final_d2h_transfer_count) ||
                !copy_cuda_vector_to_host(
                    split->q_imag,
                    &q_imag,
                    &out_result->final_d2h_transfer_count) ||
                !copy_cuda_vector_to_host(
                    candidate.phi.real,
                    &phi_real,
                    &out_result->final_d2h_transfer_count) ||
                !copy_cuda_vector_to_host(
                    candidate.phi.imag,
                    &phi_imag,
                    &out_result->final_d2h_transfer_count)) {
                cleanup();
                return fail(
                    out_result,
                    FrequencyDomainStatus::solve_error,
                    "GPU K0 accepted mode host export failed",
                    "gpu_final_mode_host_export_failed");
            }
            host_phases.last_export_end_ns =
                fullmag::fem::cuda_trace::host_activity_timestamp_ns();
            PoissonAirboxModalEigenResult::AcceptedMode mode{};
            mode.eigenpair_index = static_cast<std::uint32_t>(candidate.index);
            mode.eigenvalue_real = candidate.lambda_real;
            mode.eigenvalue_imag = candidate.omega;
            mode.omega_rad_s = candidate.omega;
            mode.frequency_hz = candidate.frequency;
            mode.slepc_reported_backward_error = candidate.metrics.slepc_reported_backward_error;
            mode.slepc_reported_relative_error = candidate.metrics.slepc_reported_relative_error;
            mode.relative_residual = candidate.metrics.reconstructed_full_descriptor_backward_error;
            mode.full_residual_reconstruction_relative_error = mode.relative_residual;
            mode.magnetic_block_backward_error = candidate.metrics.magnetic_block_backward_error;
            mode.poisson_block_backward_error = candidate.metrics.poisson_block_backward_error;
            mode.gauge_constraint_backward_error = candidate.metrics.gauge_constraint_backward_error;
            mode.gauge_mean_abs = candidate.metrics.gauge_mean_abs;
            mode.full_vector.reserve(q_real.size() + phi_real.size());
            for (std::size_t component = 0; component < q_real.size(); ++component) {
                mode.full_vector.emplace_back(q_real[component], q_imag[component]);
            }
            for (std::size_t component = 0; component < phi_real.size(); ++component) {
                mode.full_vector.emplace_back(phi_real[component], phi_imag[component]);
            }
            out_result->accepted_modes.push_back(std::move(mode));
        }
        for (Candidate &candidate : candidates) {
            if (!candidate.phi.close()) {
                out_result->accepted_modes.clear();
                cleanup();
                return fail(
                    out_result,
                    FrequencyDomainStatus::operator_error,
                    "GPU K0 accepted-mode cached potential cleanup failed; runtime quarantined",
                    "gpu_petsc_cleanup_failed");
            }
        }
        for (DeviceComplexBasisVector &basis : selected_basis) {
            if (!basis.close()) {
                out_result->accepted_modes.clear();
                cleanup();
                return fail(
                    out_result,
                    FrequencyDomainStatus::operator_error,
                    "GPU K0 accepted-mode temporary vector cleanup failed; runtime quarantined",
                    "gpu_petsc_cleanup_failed");
            }
        }
        const Candidate &selected = candidates.front();
        out_result->operator_apply_count = schur->operator_apply_count - operator_apply_before;
        out_result->poisson_solve_count = schur->poisson_solve_count - poisson_solve_before;
        out_result->poisson_iteration_count =
            schur->poisson_iteration_count - poisson_iteration_before;
        out_result->accepted_mode_count = static_cast<std::uint32_t>(candidates.size());
        out_result->selected_eigenpair_index = static_cast<std::uint32_t>(selected.index);
        out_result->positive_frequency_branch_found = true;
        out_result->eigenvalue_real = selected.lambda_real;
        out_result->eigenvalue_imag = selected.omega;
        out_result->omega_rad_s = selected.omega;
        out_result->frequency_hz = selected.frequency;
        if (apply_poisson_airbox_modal_residual_certification(
                selected.metrics, problem.residual_tolerance, out_result) != FrequencyDomainStatus::ok) {
            cleanup();
            return fail(
                out_result,
                FrequencyDomainStatus::solve_error,
                "GPU K0 full descriptor residual certification failed",
                "gpu_full_residual_not_certified");
        }
        if (problem.expected_reference_frequency_hz > 0.0) {
            out_result->relative_reference_frequency_error =
                std::abs(out_result->frequency_hz - problem.expected_reference_frequency_hz) /
                problem.expected_reference_frequency_hz;
        }
        out_result->reference_frequency_certified =
            problem.expected_reference_frequency_hz <= 0.0 ||
            out_result->relative_reference_frequency_error <= 1.0e-7;
        out_result->status = solve_interrupted
            ? FrequencyDomainStatus::interrupted
            : FrequencyDomainStatus::ok;
        copy_message(out_result->error_message, sizeof(out_result->error_message), "");
        const char *matrix_type = nullptr;
        const char *vector_type = nullptr;
        std::array<char, 64> basis_type{};
        const char *shell_type = nullptr;
        const char *eps_type = nullptr;
        const char *st_type = nullptr;
        const char *ksp_type = nullptr;
        const char *slepc_bv_type = nullptr;
        const char *poisson_pc_type = nullptr;
        const char *shift_pc_type = nullptr;
        std::array<char, 64> shell_domain_type{};
        std::array<char, 64> shell_range_type{};
        Vec shell_domain = nullptr;
        Vec shell_range = nullptr;
        MatGetType(shell, &shell_type);
        MatGetType(mass, &matrix_type);
        VecGetType(xr, &vector_type);
        PC poisson_pc = nullptr;
        KSPGetPC(schur->poisson_ksp, &poisson_pc);
        PCGetType(poisson_pc, &poisson_pc_type);
        PCGetType(st_pc, &shift_pc_type);
        EPSGetType(eps, &eps_type);
        if (solver.st != nullptr) STGetType(solver.st, &st_type);
        if (st_ksp != nullptr) KSPGetType(st_ksp, &ksp_type);
        BV basis = nullptr;
        Vec basis_column = nullptr;
        if (EPSGetBV(eps, &basis) == PETSC_SUCCESS) {
            solver.basis = basis;
            BVGetType(basis, &slepc_bv_type);
        }
        if (basis != nullptr &&
            BVGetColumn(basis, 0, &basis_column) == PETSC_SUCCESS) {
            const char *type = nullptr;
            if (VecGetType(basis_column, &type) == PETSC_SUCCESS) {
                copy_message(basis_type.data(), basis_type.size(), type);
            }
            if (BVRestoreColumn(basis, 0, &basis_column) != PETSC_SUCCESS) {
                basis_type.fill('\0');
            }
        }
        if (MatCreateVecs(shell, &shell_domain, &shell_range) == PETSC_SUCCESS &&
            shell_domain != nullptr && shell_range != nullptr) {
            // PETSc owns these type names and frees them with the vectors.
            const char *domain_type = nullptr;
            const char *range_type = nullptr;
            if (VecGetType(shell_domain, &domain_type) == PETSC_SUCCESS &&
                VecGetType(shell_range, &range_type) == PETSC_SUCCESS) {
                copy_message(shell_domain_type.data(), shell_domain_type.size(), domain_type);
                copy_message(shell_range_type.data(), shell_range_type.size(), range_type);
            }
        }
        const bool shell_vectors_released =
            destroy_petsc_handle_checked(shell_domain, VecDestroy) &&
            destroy_petsc_handle_checked(shell_range, VecDestroy);

        gpu_attestation.device_residency_verified =
            shell_vectors_released &&
            string_equals(matrix_type, "seqaijcusparse") &&
            string_equals(vector_type, "seqcuda") &&
            string_equals(basis_type.data(), "seqcuda") &&
            string_equals(shell_domain_type.data(), "seqcuda") &&
            string_equals(shell_range_type.data(), "seqcuda");
        gpu_attestation.production_shared_domain =
            problem.production_shared_domain &&
            string_equals(problem.assembly_kind, "mfem_weak_form_shared_domain");
        gpu_attestation.validation_only = problem.validation_only_adapter;
        gpu_attestation.operator_kind = materialized_shifted_operator
            ? FULLMAG_FEM_MODAL_OPERATOR_MATERIALIZED_VALIDATION_CUDA
            : FULLMAG_FEM_MODAL_OPERATOR_MATRIX_FREE_SCHUR_CUDA;
        gpu_attestation.hypre_memory_location =
            out_result->hypre_memory_location_device
                ? FULLMAG_FEM_MODAL_HYPRE_MEMORY_DEVICE
                : FULLMAG_FEM_MODAL_HYPRE_MEMORY_UNSPECIFIED;
        gpu_attestation.hypre_execution_policy =
            out_result->hypre_execution_policy_device
                ? FULLMAG_FEM_MODAL_HYPRE_EXEC_DEVICE
                : FULLMAG_FEM_MODAL_HYPRE_EXEC_UNSPECIFIED;
        if (shell_type != nullptr) gpu_attestation.matshell_vec_type = shell_domain_type.data();
        if (matrix_type != nullptr) gpu_attestation.petsc_matrix_type = matrix_type;
        if (vector_type != nullptr) gpu_attestation.petsc_vec_type = vector_type;
        if (slepc_bv_type != nullptr) gpu_attestation.slepc_bv_type = slepc_bv_type;
        if (eps_type != nullptr) gpu_attestation.eps_type = eps_type;
        if (st_type != nullptr) gpu_attestation.st_type = st_type;
        if (ksp_type != nullptr) gpu_attestation.ksp_type = ksp_type;
        if (poisson_pc_type != nullptr) gpu_attestation.poisson_pc_type = poisson_pc_type;
        if (shift_pc_type != nullptr) gpu_attestation.shift_pc_type = shift_pc_type;
        gpu_attestation.operator_dimension = static_cast<std::uint64_t>(dimension);
        gpu_attestation.setup_h2d_count = out_result->setup_h2d_transfer_count;
        gpu_attestation.operator_apply_count = out_result->operator_apply_count;
        gpu_attestation.poisson_solve_count = out_result->poisson_solve_count;
        gpu_attestation.poisson_iteration_count = out_result->poisson_iteration_count;
        gpu_attestation.eps_iteration_count =
            static_cast<std::uint64_t>(std::max<PetscInt>(0, iterations));
        gpu_attestation.eps_converged_reason = static_cast<std::int64_t>(eps_reason);
        gpu_attestation.export_d2h_count = out_result->final_d2h_transfer_count;
        gpu_attestation.operator_state_generation =
            persistence.operator_context_generation;
        gpu_attestation.target_state_generation = solver.generation;
        gpu_attestation.operator_reuse_count =
            persistence.operator_context_reused ? 1u : 0u;
        gpu_attestation.target_rebuild_count = solver_reused ? 0u : 1u;
        gpu_attestation.operator_key_sha256 = persistent->operator_key_sha256;
        gpu_attestation.target_key_sha256 = solver.target_key_sha256;
        gpu_attestation.last_invalidation_reason =
            persistence.invalidation_reason != nullptr
                ? persistence.invalidation_reason
                : "unavailable";
        capture_gpu_device_identity(&gpu_attestation);
        capture_gpu_library_versions(&gpu_attestation);
        const bool object_graph_measured = gpu_object_graph_digest(
            current_object_ids,
            static_cast<std::uint64_t>(dimension),
            shell_type,
            matrix_type,
            vector_type,
            shell_domain_type.data(),
            basis_type.data(),
            slepc_bv_type,
            eps_type,
            st_type,
            ksp_type,
            poisson_pc_type,
            shift_pc_type,
            &gpu_attestation.object_graph_sha256);
        if (object_graph_measured) {
            gpu_attestation.measurement_coverage_flags |=
                FULLMAG_FEM_MODAL_GPU_COVERAGE_OBJECT_GRAPH;
        }
        gpu_attestation.measurement_coverage_flags |=
            FULLMAG_FEM_MODAL_GPU_COVERAGE_SETUP;
        if (out_result->final_d2h_transfer_count > 0u) {
            gpu_attestation.measurement_coverage_flags |=
                FULLMAG_FEM_MODAL_GPU_COVERAGE_EXPORT;
        }
        if (gpu_attestation.measurement_unavailable_reason.empty()) {
            gpu_attestation.measurement_unavailable_reason =
                "session_scoped_gpu_context_identity_unavailable";
        }
        out_result->device_residency_verified =
            gpu_attestation.device_residency_verified;
        if (!out_result->device_residency_verified) {
            cleanup();
            return fail(
                out_result,
                FrequencyDomainStatus::operator_error,
                "GPU K0 PETSc/SLEPc device object residency could not be verified",
                "gpu_device_residency_unverified");
        }
        write_success_diagnostics(
            problem,
            *out_result,
            matrix_type,
            vector_type,
            basis_type.data(),
            poisson_pc_type,
            shift_pc_type,
            materialized_shifted_operator
                ? "materialized_schur_cuda"
                : "matrix_free_schur_cuda",
            out_result);
        cleanup();
        return out_result->status;
    } catch (...) {
        cleanup();
        return fail(
            out_result,
            FrequencyDomainStatus::operator_error,
            "GPU K0 PETSc/SLEPc allocation failed",
            "gpu_allocation_failure");
    }
#endif
}

} // namespace

FrequencyDomainStatus solve_poisson_airbox_modal_eigen_gpu_petsc_slepc(
    const PoissonAirboxEigenBlockProblem &problem,
    PoissonAirboxModalEigenResult *out_result) noexcept
{
    if (out_result == nullptr) {
        return FrequencyDomainStatus::validation_error;
    }
    const std::lock_guard<std::mutex> lock(
        fullmag::fem::runtime::petsc_slepc_process_mutex());
    latest_persistence_snapshot() = GpuPersistenceSnapshot{};
    out_result->~PoissonAirboxModalEigenResult();
    ::new (static_cast<void *>(out_result)) PoissonAirboxModalEigenResult();
    const char *validation_failure_reason = "gpu_k0_scope_mismatch";
    if (!validate_problem(problem, out_result, &validation_failure_reason)) {
        return fail(
            out_result,
            FrequencyDomainStatus::validation_error,
            out_result->error_message,
            validation_failure_reason);
    }
#if !defined(PETSC_HAVE_CUDA) || !defined(PETSC_HAVE_HYPRE)
    return fail(
        out_result,
        FrequencyDomainStatus::unavailable,
        "GPU K0 requires PETSc CUDA and hypre support",
        "petsc_cuda_hypre_unavailable");
#else
    const bool requested_frequency_window =
        string_equals(problem.target_kind, "frequency_window") &&
        problem.frequency_min_hz >= 0.0 &&
        problem.frequency_max_hz > problem.frequency_min_hz;
    if (requested_frequency_window) {
        return solve_gpu_frequency_window_locked(problem, out_result);
    }
    return solve_gpu_single_shift_locked(problem, out_result, false, false);
#endif
}

FrequencyDomainStatus finalize_poisson_airbox_modal_eigen_gpu_petsc_slepc_runtime() noexcept
{
#if !FULLMAG_FEM_WITH_SLEPC
    return FrequencyDomainStatus::unavailable;
#else
    const std::lock_guard<std::mutex> lock(
        fullmag::fem::runtime::petsc_slepc_process_mutex());
#if FULLMAG_FEM_CUDSS_SHIFT_ENABLED
    release_cached_cudss_modal_session_locked();
#endif
    if (!owns_slepc_initialization() && cached_gpu_context() == nullptr) {
        return FrequencyDomainStatus::ok;
    }
    if (fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked()) {
        return FrequencyDomainStatus::operator_error;
    }
    if (!owns_slepc_initialization()) {
        return destroy_cached_gpu_context_locked()
            ? FrequencyDomainStatus::ok
            : FrequencyDomainStatus::operator_error;
    }
    return finalize_owned_slepc_locked();
#endif
}

} // namespace fullmag::fem::frequency_domain
