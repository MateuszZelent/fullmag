#include "cpu/frequency_domain/engines/sparse_direct/cpu_sparse_direct_engine.hpp"
#include "core/petsc_slepc_runtime.hpp"

#include "cpu/frequency_domain/engines/sparse_direct/assemble_real_split_csr.hpp"

#include <algorithm>
#include <cmath>
#include <cstring>
#include <limits>
#include <mutex>
#include <vector>

#if FULLMAG_FEM_WITH_SLEPC
#include <petscksp.h>
#endif

namespace fullmag::fem::frequency_domain {

#ifndef FULLMAG_FEM_WITH_SLEPC
#define FULLMAG_FEM_WITH_SLEPC 0
#endif

namespace {

constexpr double kTwoPi = 6.283185307179586476925286766559;

void copy_error(CpuSparseDirectSolveResult *result, const char *message) noexcept
{
    if (result == nullptr) {
        return;
    }
    std::strncpy(result->error_message, message, sizeof(result->error_message) - 1);
    result->error_message[sizeof(result->error_message) - 1] = '\0';
}

bool square_count_matches(std::uint64_t n, std::uint64_t count) noexcept
{
    return n <= std::numeric_limits<std::uint64_t>::max() / n && count == n * n;
}

bool finite_values(const double *values, std::uint64_t count) noexcept
{
    if (values == nullptr) {
        return false;
    }
    for (std::uint64_t index = 0; index < count; ++index) {
        if (!std::isfinite(values[index])) {
            return false;
        }
    }
    return true;
}

FrequencyDomainStatus validate_problem(
    const CpuSparseDirectRealSplitProblem &problem,
    CpuSparseDirectSolveResult *result) noexcept
{
    const std::uint64_t n = problem.tangent_dof_count;
    if (n == 0 ||
        !std::isfinite(problem.frequency_hz) ||
        !(problem.frequency_hz > 0.0) ||
        !std::isfinite(problem.angular_frequency_sign) ||
        problem.angular_frequency_sign == 0.0) {
        copy_error(result, "CPU sparse/direct real-split problem requires positive finite dimensions and frequency");
        return FrequencyDomainStatus::validation_error;
    }
    if (!square_count_matches(n, problem.stiffness_value_count) ||
        !square_count_matches(n, problem.mass_value_count) ||
        !finite_values(problem.stiffness_matrix_row_major, problem.stiffness_value_count) ||
        !finite_values(problem.mass_matrix_row_major, problem.mass_value_count)) {
        copy_error(result, "CPU sparse/direct real-split problem requires finite square stiffness and mass matrices");
        return FrequencyDomainStatus::validation_error;
    }
    if (problem.drive_real_count != n ||
        problem.drive_imag_count != n ||
        !finite_values(problem.drive_real, problem.drive_real_count) ||
        !finite_values(problem.drive_imag, problem.drive_imag_count)) {
        copy_error(result, "CPU sparse/direct real-split problem requires finite real and imaginary drive vectors");
        return FrequencyDomainStatus::validation_error;
    }
    if (problem.out_response_real == nullptr ||
        problem.out_response_imag == nullptr ||
        problem.response_capacity < n) {
        copy_error(result, "CPU sparse/direct real-split problem requires response output buffers");
        return FrequencyDomainStatus::validation_error;
    }
    return FrequencyDomainStatus::ok;
}

void compute_true_residual(
    const CpuSparseDirectRealSplitProblem &problem,
    CpuSparseDirectSolveResult *result) noexcept
{
    const std::uint64_t n = problem.tangent_dof_count;
    const double omega = problem.angular_frequency_sign * kTwoPi * problem.frequency_hz;
    double residual_l2_squared = 0.0;
    double rhs_l2_squared = 0.0;
    for (std::uint64_t row = 0; row < n; ++row) {
        const double drive_real = problem.drive_real[row];
        const double drive_imag = problem.drive_imag[row];
        double residual_real = -drive_real;
        double residual_imag = -drive_imag;
        rhs_l2_squared += drive_real * drive_real + drive_imag * drive_imag;
        for (std::uint64_t column = 0; column < n; ++column) {
            const double stiffness =
                problem.stiffness_matrix_row_major[row * n + column];
            const double omega_mass =
                omega * problem.mass_matrix_row_major[row * n + column];
            const double solution_real = problem.out_response_real[column];
            const double solution_imag = problem.out_response_imag[column];
            residual_real += stiffness * solution_real + omega_mass * solution_imag;
            residual_imag += stiffness * solution_imag - omega_mass * solution_real;
        }
        residual_l2_squared += residual_real * residual_real + residual_imag * residual_imag;
    }
    result->residual_l2_norm = std::sqrt(residual_l2_squared);
    result->relative_residual_l2_norm =
        rhs_l2_squared > 0.0 ?
        result->residual_l2_norm / std::sqrt(rhs_l2_squared) :
        result->residual_l2_norm;
}

#if FULLMAG_FEM_WITH_SLEPC

bool ensure_petsc_initialized(CpuSparseDirectSolveResult *result) noexcept
{
    if (fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked()) {
        copy_error(result, "petsc_runtime_unsafe: PETSc graph is quarantined");
        return false;
    }

    PetscBool finalized = PETSC_FALSE;
    if (PetscFinalized(&finalized) != 0) {
        copy_error(result, "PETSc finalization state query failed");
        return false;
    }
    if (finalized == PETSC_TRUE) {
        copy_error(result, "PETSc runtime is finalized and cannot be reinitialized");
        return false;
    }

    PetscBool initialized = PETSC_FALSE;
    if (PetscInitialized(&initialized) != 0) {
        copy_error(result, "PETSc initialization query failed");
        return false;
    }
    if (!initialized && PetscInitializeNoArguments() != 0) {
        copy_error(result, "PETSc initialization failed");
        return false;
    }
    return true;
}

void destroy_petsc_objects(Mat *matrix, Vec *rhs, Vec *solution, KSP *ksp) noexcept
{
    if (ksp != nullptr && *ksp != nullptr) {
        KSPDestroy(ksp);
        *ksp = nullptr;
    }
    if (solution != nullptr && *solution != nullptr) {
        VecDestroy(solution);
        *solution = nullptr;
    }
    if (rhs != nullptr && *rhs != nullptr) {
        VecDestroy(rhs);
        *rhs = nullptr;
    }
    if (matrix != nullptr && *matrix != nullptr) {
        MatDestroy(matrix);
        *matrix = nullptr;
    }
}

struct PetscSymbolicReuseCache {
    bool valid = false;
    bool finalize_hook_registered = false;
    std::uint64_t row_count = 0;
    std::uint64_t column_count = 0;
    std::vector<std::uint32_t> row_offsets;
    std::vector<std::uint32_t> column_indices;
    std::vector<PetscInt> col_scratch;
    std::vector<PetscScalar> val_scratch;
    Mat matrix = nullptr;
    Vec rhs = nullptr;
    Vec solution = nullptr;
    KSP ksp = nullptr;
    PC pc = nullptr;
    CpuSparseDirectSymbolicCacheStats stats{};

    bool matches_pattern(const RealSplitCsrMatrix &csr) const noexcept
    {
        return valid &&
            matrix != nullptr &&
            rhs != nullptr &&
            solution != nullptr &&
            ksp != nullptr &&
            row_count == csr.row_count &&
            column_count == csr.column_count &&
            row_offsets == csr.row_offsets &&
            column_indices == csr.column_indices;
    }

    void destroy_handles() noexcept
    {
        PetscBool finalized = PETSC_FALSE;
        if (PetscFinalized(&finalized) == 0 && finalized == PETSC_FALSE) {
            destroy_petsc_objects(&matrix, &rhs, &solution, &ksp);
        } else {
            matrix = nullptr;
            rhs = nullptr;
            solution = nullptr;
            ksp = nullptr;
        }
        pc = nullptr;
        valid = false;
        row_count = 0;
        column_count = 0;
        row_offsets.clear();
        column_indices.clear();
    }
};

PetscSymbolicReuseCache &petsc_symbolic_cache() noexcept
{
    static PetscSymbolicReuseCache cache{};
    return cache;
}

PetscErrorCode petsc_symbolic_cache_finalize_hook()
{
    petsc_symbolic_cache().destroy_handles();
    return 0;
}

bool update_petsc_matrix_values_in_place(
    const RealSplitCsrMatrix &csr,
    Mat matrix,
    std::vector<PetscInt> &col_scratch,
    std::vector<PetscScalar> &val_scratch) noexcept
{
    const PetscInt rows = static_cast<PetscInt>(csr.row_count);
    const PetscInt columns = static_cast<PetscInt>(csr.column_count);
    for (PetscInt row = 0; row < rows; ++row) {
        const std::uint32_t row_begin = csr.row_offsets[static_cast<std::size_t>(row)];
        const std::uint32_t row_end = csr.row_offsets[static_cast<std::size_t>(row + 1)];
        const std::size_t row_nnz = static_cast<std::size_t>(row_end - row_begin);
        col_scratch.clear();
        val_scratch.clear();
        col_scratch.reserve(row_nnz + 1u);
        val_scratch.reserve(row_nnz + 1u);
        bool has_diagonal = false;
        for (std::size_t i = 0; i < row_nnz; ++i) {
            const std::uint32_t entry = row_begin + static_cast<std::uint32_t>(i);
            const PetscInt col = static_cast<PetscInt>(csr.column_indices[entry]);
            if (col == row) {
                has_diagonal = true;
            }
            col_scratch.push_back(col);
            val_scratch.push_back(static_cast<PetscScalar>(csr.values[entry]));
        }
        // PETSc SeqAIJ PCLU requires structural presence of every diagonal entry.
        if (!has_diagonal && row < columns) {
            col_scratch.push_back(row);
            val_scratch.push_back(static_cast<PetscScalar>(0.0));
        }
        if (col_scratch.empty()) {
            continue;
        }
        if (MatSetValues(
                matrix,
                1,
                &row,
                static_cast<PetscInt>(col_scratch.size()),
                col_scratch.data(),
                val_scratch.data(),
                INSERT_VALUES) != 0) {
            return false;
        }
    }
    return MatAssemblyBegin(matrix, MAT_FINAL_ASSEMBLY) == 0 &&
        MatAssemblyEnd(matrix, MAT_FINAL_ASSEMBLY) == 0;
}

bool create_petsc_matrix_from_csr(
    const RealSplitCsrMatrix &csr,
    Mat *matrix,
    std::vector<PetscInt> &col_scratch,
    std::vector<PetscScalar> &val_scratch) noexcept
{
    if (csr.row_count > static_cast<std::uint64_t>(std::numeric_limits<PetscInt>::max()) ||
        csr.column_count > static_cast<std::uint64_t>(std::numeric_limits<PetscInt>::max()) ||
        csr.values.size() > static_cast<std::size_t>(std::numeric_limits<PetscInt>::max())) {
        return false;
    }
    const PetscInt rows = static_cast<PetscInt>(csr.row_count);
    const PetscInt columns = static_cast<PetscInt>(csr.column_count);
    std::vector<PetscInt> row_nonzeros;
    row_nonzeros.reserve(static_cast<std::size_t>(rows));
    for (PetscInt row = 0; row < rows; ++row) {
        const std::uint32_t row_begin = csr.row_offsets[static_cast<std::size_t>(row)];
        const std::uint32_t row_end = csr.row_offsets[static_cast<std::size_t>(row + 1)];
        bool has_diagonal = false;
        for (std::uint32_t entry = row_begin; entry < row_end; ++entry) {
            if (static_cast<PetscInt>(csr.column_indices[entry]) == row) {
                has_diagonal = true;
                break;
            }
        }
        const PetscInt extra_diag = (!has_diagonal && row < columns) ? 1 : 0;
        row_nonzeros.push_back(static_cast<PetscInt>(row_end - row_begin) + extra_diag);
    }
    if (MatCreateSeqAIJ(
            PETSC_COMM_SELF,
            rows,
            columns,
            0,
            row_nonzeros.data(),
            matrix) != 0) {
        return false;
    }
    if (!update_petsc_matrix_values_in_place(csr, *matrix, col_scratch, val_scratch)) {
        return false;
    }
    // Lock nonzero structure so subsequent same-pattern frequencies reuse PCLU symbolic analysis.
    (void)MatSetOption(*matrix, MAT_NEW_NONZERO_LOCATIONS, PETSC_FALSE);
    return true;
}

bool update_petsc_rhs_and_zero_solution(
    const CpuSparseDirectRealSplitProblem &problem,
    Vec rhs,
    Vec solution) noexcept
{
    const std::uint64_t n = problem.tangent_dof_count;
    PetscScalar *rhs_values = nullptr;
    if (VecGetArray(rhs, &rhs_values) != 0 || rhs_values == nullptr) {
        return false;
    }
    for (std::uint64_t row = 0; row < n; ++row) {
        rhs_values[row] = static_cast<PetscScalar>(problem.drive_real[row]);
        rhs_values[row + n] = static_cast<PetscScalar>(problem.drive_imag[row]);
    }
    if (VecRestoreArray(rhs, &rhs_values) != 0) {
        return false;
    }
    return VecSet(solution, 0.0) == 0;
}

bool create_petsc_rhs_and_solution(
    const CpuSparseDirectRealSplitProblem &problem,
    Vec *rhs,
    Vec *solution) noexcept
{
    const PetscInt block_size = static_cast<PetscInt>(2 * problem.tangent_dof_count);
    if (VecCreateSeq(PETSC_COMM_SELF, block_size, rhs) != 0 ||
        VecCreateSeq(PETSC_COMM_SELF, block_size, solution) != 0) {
        return false;
    }
    return update_petsc_rhs_and_zero_solution(problem, *rhs, *solution);
}

bool copy_solution_from_petsc(
    Vec solution,
    CpuSparseDirectRealSplitProblem problem) noexcept
{
    const PetscScalar *values = nullptr;
    if (VecGetArrayRead(solution, &values) != 0 || values == nullptr) {
        return false;
    }
    const std::uint64_t n = problem.tangent_dof_count;
    bool ok = true;
    for (std::uint64_t index = 0; index < n; ++index) {
        const double real = static_cast<double>(PetscRealPart(values[index]));
        const double imag = static_cast<double>(PetscRealPart(values[index + n]));
        if (!std::isfinite(real) || !std::isfinite(imag)) {
            ok = false;
            break;
        }
        problem.out_response_real[index] = real;
        problem.out_response_imag[index] = imag;
    }
    VecRestoreArrayRead(solution, &values);
    return ok;
}
#endif

} // namespace

FrequencyDomainStatus solve_cpu_sparse_direct_real_split(
    const CpuSparseDirectRealSplitProblem &problem,
    CpuSparseDirectSolveResult *out_result) noexcept
{
    if (out_result == nullptr) {
        return FrequencyDomainStatus::validation_error;
    }
    *out_result = CpuSparseDirectSolveResult{};
    const FrequencyDomainStatus validation_status = validate_problem(problem, out_result);
    if (validation_status != FrequencyDomainStatus::ok) {
        return validation_status;
    }

    char csr_error[128]{};
    RealSplitCsrMatrix csr{};
    const FrequencyDomainStatus csr_status = assemble_real_split_csr(
        RealSplitCsrOperator{
            problem.tangent_dof_count,
            problem.angular_frequency_sign * kTwoPi * problem.frequency_hz,
            problem.stiffness_matrix_row_major,
            problem.stiffness_value_count,
            problem.mass_matrix_row_major,
            problem.mass_value_count,
        },
        &csr,
        csr_error);
    if (csr_status != FrequencyDomainStatus::ok) {
        copy_error(out_result, csr_error);
        return csr_status;
    }
    out_result->nnz = static_cast<std::uint64_t>(csr.values.size());

#if !FULLMAG_FEM_WITH_SLEPC
    copy_error(
        out_result,
        "PETSc sparse/direct solver is unavailable; build with FULLMAG_FEM_WITH_SLEPC");
    return FrequencyDomainStatus::unavailable;
#else
    std::lock_guard<std::mutex> lock(
        fullmag::fem::runtime::petsc_slepc_process_mutex());
    if (!ensure_petsc_initialized(out_result)) {
        return FrequencyDomainStatus::solve_error;
    }

    PetscSymbolicReuseCache &cache = petsc_symbolic_cache();
    if (!cache.finalize_hook_registered) {
        if (PetscRegisterFinalize(petsc_symbolic_cache_finalize_hook) == 0) {
            cache.finalize_hook_registered = true;
        }
    }

    const bool reuse_symbolic = cache.matches_pattern(csr);
    if (reuse_symbolic) {
        if (!update_petsc_matrix_values_in_place(
                csr, cache.matrix, cache.col_scratch, cache.val_scratch) ||
            !update_petsc_rhs_and_zero_solution(problem, cache.rhs, cache.solution) ||
            KSPSetOperators(cache.ksp, cache.matrix, cache.matrix) != 0 ||
            KSPSolve(cache.ksp, cache.rhs, cache.solution) != 0) {
            cache.destroy_handles();
            copy_error(out_result, "PETSc KSPPREONLY/PCLU sparse direct solve failed");
            return FrequencyDomainStatus::solve_error;
        }
        ++cache.stats.symbolic_reuses;
        ++cache.stats.numeric_factorizations;
    } else {
        cache.destroy_handles();
        if (!create_petsc_matrix_from_csr(
                csr, &cache.matrix, cache.col_scratch, cache.val_scratch) ||
            !create_petsc_rhs_and_solution(problem, &cache.rhs, &cache.solution) ||
            KSPCreate(PETSC_COMM_SELF, &cache.ksp) != 0 ||
            KSPSetOperators(cache.ksp, cache.matrix, cache.matrix) != 0 ||
            KSPSetType(cache.ksp, KSPPREONLY) != 0 ||
            KSPGetPC(cache.ksp, &cache.pc) != 0 ||
            PCSetType(cache.pc, PCLU) != 0 ||
            KSPSolve(cache.ksp, cache.rhs, cache.solution) != 0) {
            cache.destroy_handles();
            copy_error(out_result, "PETSc KSPPREONLY/PCLU sparse direct solve failed");
            return FrequencyDomainStatus::solve_error;
        }
        cache.row_count = csr.row_count;
        cache.column_count = csr.column_count;
        cache.row_offsets = csr.row_offsets;
        cache.column_indices = csr.column_indices;
        cache.valid = true;
        ++cache.stats.symbolic_factorizations;
        ++cache.stats.numeric_factorizations;
    }

    KSPConvergedReason reason = KSP_CONVERGED_ITERATING;
    if (KSPGetConvergedReason(cache.ksp, &reason) != 0 || reason < 0) {
        cache.destroy_handles();
        copy_error(out_result, "PETSc KSPPREONLY/PCLU sparse direct solve did not converge");
        return FrequencyDomainStatus::solve_error;
    }
    if (!copy_solution_from_petsc(cache.solution, problem)) {
        cache.destroy_handles();
        copy_error(out_result, "PETSc sparse direct solution contains non-finite values");
        return FrequencyDomainStatus::solve_error;
    }
    out_result->solver_package = "petsc";
    out_result->linear_solver = "ksppreonly_pclu";
    compute_true_residual(problem, out_result);
    if (!std::isfinite(out_result->residual_l2_norm) ||
        !std::isfinite(out_result->relative_residual_l2_norm)) {
        copy_error(out_result, "CPU sparse/direct true residual is non-finite");
        return FrequencyDomainStatus::solve_error;
    }
    return FrequencyDomainStatus::ok;
#endif
}

CpuSparseDirectSymbolicCacheStats cpu_sparse_direct_symbolic_cache_stats() noexcept
{
#if FULLMAG_FEM_WITH_SLEPC
    std::lock_guard<std::mutex> lock(
        fullmag::fem::runtime::petsc_slepc_process_mutex());
    return petsc_symbolic_cache().stats;
#else
    return CpuSparseDirectSymbolicCacheStats{};
#endif
}

void clear_cpu_sparse_direct_symbolic_cache() noexcept
{
#if FULLMAG_FEM_WITH_SLEPC
    std::lock_guard<std::mutex> lock(
        fullmag::fem::runtime::petsc_slepc_process_mutex());
    PetscSymbolicReuseCache &cache = petsc_symbolic_cache();
    cache.destroy_handles();
    cache.stats = CpuSparseDirectSymbolicCacheStats{};
#endif
}

} // namespace fullmag::fem::frequency_domain
