#include "cpu/frequency_domain/poisson_airbox_modal_eigen.hpp"
#include "fullmag_fem_mtj_eigen.h"
#include "core/petsc_slepc_runtime.hpp"
#include "cpu/frequency_domain/mfem_linearized_operator.hpp"
#include "cpu/frequency_domain/operators/poisson_airbox_shared_domain.hpp"
#include "cpu/frequency_domain/poisson_airbox_schur_matshell.hpp"
#include "frequency_domain/canonical_digest.hpp"
#include "frequency_domain/modal_gpu_krylov.hpp"
#include "frequency_domain/mode_kinematics.hpp"
#include "frequency_domain/real_frequency_rotated_pencil.hpp"

#include <algorithm>
#include <cmath>
#include <complex>
#include <cstdio>
#include <cstring>
#include <limits>
#include <memory>
#include <mutex>
#include <new>
#include <vector>

#if FULLMAG_FEM_WITH_SLEPC
#include <petscksp.h>
#include <slepceps.h>
#endif

namespace fullmag::fem::frequency_domain {

inline void reset_modal_eigen_result_in_place(
    PoissonAirboxModalEigenResult *result) noexcept
{
    result->~PoissonAirboxModalEigenResult();
    ::new (static_cast<void *>(result)) PoissonAirboxModalEigenResult{};
}

#ifndef FULLMAG_FEM_WITH_SLEPC
#define FULLMAG_FEM_WITH_SLEPC 0
#endif

#if FULLMAG_HAS_CUDA_RUNTIME && FULLMAG_FEM_WITH_SLEPC && FULLMAG_FEM_CUDSS_SHIFT_ENABLED
FrequencyDomainStatus solve_poisson_airbox_modal_eigen_gpu_augmented_robin(
    const PoissonAirboxEigenBlockProblem &problem,
    double mu0,
    PoissonAirboxModalEigenResult *result) noexcept;
#endif

namespace {

using Complex = std::complex<double>;

// The synthetic algebraic oracle is intentionally bounded so validation tests
// cannot accidentally become a production-sized dense solve.  The real
// shared-domain MFEM/SLEPc lane is limited only by PETSc index capacity and
// the managed runtime memory envelope.
constexpr std::uint64_t kMaxPaE2ValidationDofCount = 128;

bool string_equals(const char *actual, const char *expected) noexcept
{
    return actual != nullptr && expected != nullptr && std::strcmp(actual, expected) == 0;
}

bool uses_mean_zero_gauge(const PoissonAirboxEigenBlockProblem &problem) noexcept
{
    return string_equals(problem.gauge_policy, "mean_zero_augmented");
}

const char *algebraic_form_for(const PoissonAirboxEigenBlockProblem &problem) noexcept
{
    if (string_equals(problem.solver_adapter, "k0_poisson_airbox_cpu_schur_slepc")) {
        return "schur_reduced_descriptor";
    }
    return uses_mean_zero_gauge(problem) ?
        "full_coupled_descriptor_augmented_gauge" :
        "full_coupled_descriptor_no_gauge";
}

std::uint64_t augmented_dof_count_for(
    const PoissonAirboxEigenBlockProblem &problem) noexcept
{
    return problem.q_dof_count + problem.phi_dof_count +
        (uses_mean_zero_gauge(problem) ? 1U : 0U);
}

void copy_message(char *destination, std::size_t destination_size, const char *message) noexcept
{
    if (destination == nullptr || destination_size == 0) {
        return;
    }
    std::strncpy(destination, message != nullptr ? message : "", destination_size - 1);
    destination[destination_size - 1] = '\0';
}

double complex_l2_norm(const std::vector<Complex> &values) noexcept
{
    long double sum = 0.0L;
    for (const Complex &value : values) {
        sum += static_cast<long double>(std::norm(value));
    }
    return std::sqrt(static_cast<double>(sum));
}

bool csr_shape_is(
    const CsrMatrixView &matrix,
    std::uint64_t rows,
    std::uint64_t columns) noexcept
{
    return matrix.row_count == rows &&
        matrix.column_count == columns &&
        matrix.row_offsets != nullptr &&
        matrix.row_offsets_len == rows + 1 &&
        matrix.column_indices != nullptr &&
        matrix.values != nullptr &&
        matrix.column_indices_len == matrix.values_len;
}

bool finite_valid_csr(
    const CsrMatrixView &matrix,
    std::uint64_t max_dimension) noexcept
{
    if (matrix.row_count > max_dimension ||
        matrix.column_count > max_dimension ||
        matrix.values_len > std::numeric_limits<std::uint32_t>::max()) {
        return false;
    }
    if (matrix.row_offsets[0] != 0 ||
        matrix.row_offsets[matrix.row_count] != matrix.values_len) {
        return false;
    }
    for (std::uint64_t row = 0; row < matrix.row_count; ++row) {
        if (matrix.row_offsets[row] > matrix.row_offsets[row + 1]) {
            return false;
        }
    }
    for (std::uint64_t entry = 0; entry < matrix.values_len; ++entry) {
        if (matrix.column_indices[entry] >= matrix.column_count ||
            !std::isfinite(matrix.values[entry])) {
            return false;
        }
    }
    return true;
}

bool positive_normalized_weights(const double *weights, std::uint64_t count) noexcept
{
    if (weights == nullptr || count == 0) {
        return false;
    }
    long double sum = 0.0L;
    for (std::uint64_t index = 0; index < count; ++index) {
        const double weight = weights[index];
        if (!std::isfinite(weight) || !(weight > 0.0)) {
            return false;
        }
        sum += static_cast<long double>(weight);
    }
    return std::abs(static_cast<double>(sum - 1.0L)) <= 1.0e-10;
}

bool csr_has_nonzero_value(const CsrMatrixView &matrix) noexcept
{
    for (std::uint64_t entry = 0; entry < matrix.values_len; ++entry) {
        if (std::abs(matrix.values[entry]) > 0.0) {
            return true;
        }
    }
    return false;
}

double csr_max_abs(const CsrMatrixView &matrix) noexcept
{
    double max_val = 0.0;
    for (std::uint64_t i = 0; i < matrix.values_len; ++i) {
        max_val = std::max(max_val, std::abs(matrix.values[i]));
    }
    return max_val;
}

bool is_non_hermitian_problem(const PoissonAirboxEigenBlockProblem &problem) noexcept
{
    return !problem.alpha_zero_required;
}

void write_diagnostics_json(
    const PoissonAirboxEigenBlockProblem &problem,
    const PoissonAirboxModalEigenResult &result,
    const char *status,
    const char *reason,
    PoissonAirboxModalEigenResult *out) noexcept
{
    if (out == nullptr) {
        return;
    }
    const ModeKinematics kinematics = map_eigenvalue(
        {result.eigenvalue_real, result.eigenvalue_imag},
        FrequencyDomainPhaseConvention::exp_i_omega_t);
    const bool production_shared_domain =
        problem.production_shared_domain &&
        string_equals(problem.assembly_kind, "mfem_weak_form_shared_domain") &&
        string_equals(problem.periodic_mesh_certificate_schema, "periodic_mesh_certificate.v6");
    std::snprintf(
        out->diagnostics_json,
        sizeof(out->diagnostics_json),
        "{"
        "\"schema_version\":\"poisson_airbox_modal_eigen_slepc.v1\","
        "\"status\":\"%s\","
        "\"reason\":\"%s\","
        "\"target_kind\":\"%s\","
        "\"requested_mode_count\":%u,"
        "\"slepc_converged_reason\":\"%s\","
        "\"slepc_converged_reason_code\":%d,"
        "\"stop_reason\":\"%s\","
        "\"study_product\":\"modal_eigen\","
        "\"test_id\":\"%s\","
        "\"solver_adapter\":\"%s\","
        "\"demag_kind\":\"%s\","
        "\"outer_boundary_kind\":\"%s\","
        "\"robin_beta\":%.17g,"
        "\"gauge_policy\":\"%s\","
        "\"gauge_reason\":\"%s\","
        "\"assembly_kind\":\"%s\","
        "\"production_implication\":%s,"
        "\"validation_only\":%s,"
        "\"phasor_convention\":\"%s\","
        "\"eigenvalue_convention\":\"%s\","
        "\"zero_frequency_mode_policy\":\"exclude_zero_frequency\","
        "\"algebraic_form\":\"%s\","
        "\"matrix_format\":\"real_split_seq_aij\","
        "\"spectral_pencil_kind\":\"real_frequency_rotated\","
        "\"target_representation\":\"tau=omega_target\","
        "\"target_tau_rad_s\":%.17g,"
        "\"periodic_mesh_certificate\":{"
        "\"schema_version\":\"%s\","
        "\"magnetic_pair_count\":%llu,"
        "\"airbox_pair_count\":%llu,"
        "\"certificate_required\":%s"
        "},"
        "\"k_vector_rad_per_m\":[0.0,0.0,0.0],"
        "\"alpha\":0.0,"
        "\"q_dof_count\":%llu,"
        "\"phi_dof_count\":%llu,"
        "\"augmented_dof_count\":%llu,"
        "\"slepc\":{"
        "\"eps_type\":\"krylovschur\","
        "\"problem_type\":\"gnhep\","
        "\"spectral_transform\":\"shift_invert\","
        "\"which_eigenpairs\":\"target_magnitude\","
        "\"ksp_type\":\"preonly\","
        "\"pc_type\":\"lu\","
        "\"converged_eigenpair_count\":%u,"
        "\"accepted_mode_count\":%u,"
        "\"outer_iterations\":%u"
        "},"
        "\"metrics\":{"
        "\"full_residual_reconstruction_relative_error\":%.17g,"
        "\"slepc_reported_backward_error\":%.17g,"
        "\"reconstructed_full_descriptor_backward_error\":%.17g,"
        "\"reconstruction_vs_slepc_ratio\":%.17g,"
        "\"magnetic_block_backward_error\":%.17g,"
        "\"poisson_block_backward_error\":%.17g,"
        "\"gauge_constraint_backward_error\":%.17g,"
        "\"poisson_constraint_relative_residual\":%.17g,"
        "\"gauge_mean_abs\":%.17g,"
        "\"eigen_residual_relative\":%.17g,"
        "\"relative_reference_frequency_error\":%.17g"
        "},"
        "\"residual_fields\":{"
        "\"residual_acceptance_name\":\"modal_original_unscaled_full_descriptor_backward_error\","
        "\"modal_original_unscaled_full_descriptor_backward_error\":%.17g,"
        "\"modal_original_unscaled_magnetic_block_backward_error\":%.17g,"
        "\"modal_original_unscaled_poisson_block_backward_error\":%.17g,"
        "\"modal_original_unscaled_gauge_constraint_backward_error\":%.17g,"
        "\"modal_original_unscaled_magnetic_residual_l2\":%.17g,"
        "\"modal_original_unscaled_poisson_residual_l2\":%.17g,"
        "\"modal_original_unscaled_gauge_residual_abs\":%.17g,"
        "\"modal_original_unscaled_full_descriptor_threshold\":%.17g,"
        "\"slepc_reported_backward_error_diagnostic\":%.17g,"
        "\"scaled_descriptor_backward_error_diagnostic\":null,"
        "\"transformed_pencil_backward_error_diagnostic\":null,"
        "\"reconstruction_vs_slepc_ratio\":%.17g,"
        "\"eps_full_original_unscaled\":%.17g,"
        "\"eta_row_present\":%s,"
        "\"finite_mode_filter_status\":\"%s\""
        "},"
        "\"eigenpair\":{"
        "\"eigenvalue_real\":%.17g,"
        "\"eigenvalue_imag\":%.17g,"
        "\"lambda_real_per_s\":%.17g,"
        "\"lambda_imag_rad_per_s\":%.17g,"
        "\"omega_rad_s\":%.17g,"
        "\"frequency_hz\":%.17g,"
        "\"decay_rate_per_s\":%.17g,"
        "\"branch_sign\":%d,"
        "\"finite\":%s,"
        "\"stable\":%s,"
        "\"zero_frequency_mode\":%s,"
        "\"eigenpair_found\":%s,"
        "\"eigenpair_accepted\":%s,"
        "\"positive_frequency_branch_found\":%s"
        "},"
        "\"certification\":{"
        "\"full_residual_certified\":%s,"
        "\"reference_frequency_certified\":%s"
        "}"
        "}",
        status != nullptr ? status : "unknown",
        reason != nullptr ? reason : "",
        problem.target_kind != nullptr ? problem.target_kind : "",
        problem.requested_mode_count,
        result.slepc_converged_reason[0] != '\0'
            ? result.slepc_converged_reason
            : "not_available",
        result.slepc_converged_reason_code,
        result.stop_reason[0] != '\0' ? result.stop_reason :
            (reason != nullptr ? reason : "not_available"),
        problem.test_id != nullptr ? problem.test_id : "",
        problem.solver_adapter != nullptr ? problem.solver_adapter : "",
        problem.demag_kind != nullptr ? problem.demag_kind : "",
        problem.outer_boundary_kind != nullptr ? problem.outer_boundary_kind : "",
        problem.robin_beta,
        problem.gauge_policy != nullptr ? problem.gauge_policy : "",
        problem.gauge_reason != nullptr ? problem.gauge_reason : "",
        problem.assembly_kind != nullptr ? problem.assembly_kind : "",
        production_shared_domain ? "true" : "false",
        production_shared_domain ? "false" : "true",
        problem.phasor_convention != nullptr ? problem.phasor_convention : "",
        problem.eigenvalue_convention != nullptr ? problem.eigenvalue_convention : "",
        algebraic_form_for(problem),
        omega_rad_s_from_frequency_hz(std::max(0.0, problem.target_frequency_hz)),
        problem.periodic_mesh_certificate_schema != nullptr ?
            problem.periodic_mesh_certificate_schema : "",
        static_cast<unsigned long long>(result.magnetic_pair_count),
        static_cast<unsigned long long>(result.airbox_pair_count),
        problem.periodic_mesh_certificate_required ? "true" : "false",
        static_cast<unsigned long long>(result.q_dof_count),
        static_cast<unsigned long long>(result.phi_dof_count),
        static_cast<unsigned long long>(result.augmented_dof_count),
        result.converged_eigenpair_count,
        result.accepted_mode_count,
        result.outer_iterations,
        result.full_residual_reconstruction_relative_error,
        result.slepc_reported_backward_error,
        result.reconstructed_full_descriptor_backward_error,
        result.reconstruction_vs_slepc_ratio,
        result.magnetic_block_backward_error,
        result.poisson_block_backward_error,
        result.gauge_constraint_backward_error,
        result.poisson_constraint_relative_residual,
        result.gauge_mean_abs,
        result.eigen_residual_relative,
        result.relative_reference_frequency_error,
        result.reconstructed_full_descriptor_backward_error,
        result.magnetic_block_backward_error,
        result.poisson_block_backward_error,
        result.gauge_constraint_backward_error,
        result.magnetic_residual_l2,
        result.poisson_residual_l2,
        result.gauge_residual_abs,
        problem.residual_tolerance,
        result.slepc_reported_backward_error,
        result.reconstruction_vs_slepc_ratio,
        result.reconstructed_full_descriptor_backward_error,
        uses_mean_zero_gauge(problem) ? "true" : "false",
        result.positive_frequency_branch_found ? "passed" : "failed",
        result.eigenvalue_real,
        result.eigenvalue_imag,
        kinematics.lambda.real_per_s,
        kinematics.lambda.imag_rad_per_s,
        kinematics.omega_rad_s,
        kinematics.frequency_hz,
        kinematics.decay_rate_per_s,
        kinematics.branch_sign,
        kinematics.finite ? "true" : "false",
        kinematics.stable ? "true" : "false",
        kinematics.zero_frequency_mode ? "true" : "false",
        result.converged_eigenpair_count > 0 ? "true" : "false",
        result.accepted_mode_count > 0 ? "true" : "false",
        result.positive_frequency_branch_found ? "true" : "false",
        result.full_residual_certified ? "true" : "false",
        result.reference_frequency_certified ? "true" : "false");
}

FrequencyDomainStatus fail(
    const PoissonAirboxEigenBlockProblem &problem,
    PoissonAirboxModalEigenResult *result,
    FrequencyDomainStatus status,
    const char *message,
    const char *reason) noexcept
{
    if (result != nullptr) {
        result->status = status;
        copy_message(result->error_message, sizeof(result->error_message), message);
        copy_message(result->stop_reason, sizeof(result->stop_reason), reason);
        const char *status_json = "failed";
        if (status == FrequencyDomainStatus::unavailable) {
            status_json = "unavailable";
        } else if (status == FrequencyDomainStatus::validation_error) {
            status_json = "validation_error";
        } else if (status == FrequencyDomainStatus::operator_error) {
            status_json = "operator_error";
        } else if (status == FrequencyDomainStatus::solve_error) {
            status_json = "solve_error";
        }
        write_diagnostics_json(problem, *result, status_json, reason, result);
    }
    return status;
}

FrequencyDomainStatus validate_problem(
    const PoissonAirboxEigenBlockProblem &problem,
    PoissonAirboxModalEigenResult *result) noexcept
{
    if (result == nullptr) {
        return FrequencyDomainStatus::validation_error;
    }
    reset_modal_eigen_result_in_place(result);
    result->q_dof_count = problem.q_dof_count;
    result->phi_dof_count = problem.phi_dof_count;
    result->augmented_dof_count = augmented_dof_count_for(problem);
    result->magnetic_pair_count = problem.magnetic_pair_count;
    result->airbox_pair_count = problem.airbox_pair_count;
    result->expected_reference_frequency_hz = problem.expected_reference_frequency_hz;

    if (problem.requested_mode_count == 0) {
        return fail(
            problem,
            result,
            FrequencyDomainStatus::validation_error,
            "PA-E2 Poisson-airbox modal eigensolver requires requested_mode_count > 0",
            "poisson_airbox_eigen_invalid_requested_mode_count");
    }
    const bool nearest_target = string_equals(problem.target_kind, "nearest_frequency");
    const bool window_target = string_equals(problem.target_kind, "frequency_window");
    if (!nearest_target && !window_target) {
        return fail(
            problem,
            result,
            FrequencyDomainStatus::validation_error,
            "PA-E2 Poisson-airbox modal eigensolver requires target_kind=nearest_frequency or frequency_window",
            problem.target_kind == nullptr
                ? "poisson_airbox_eigen_missing_target_kind"
                : "poisson_airbox_eigen_unsupported_target_kind");
    }
    if (!std::isfinite(problem.frequency_min_hz) ||
        !std::isfinite(problem.frequency_max_hz) ||
        problem.frequency_min_hz < 0.0 ||
        problem.frequency_max_hz < 0.0 ||
        (window_target && !(problem.frequency_max_hz > problem.frequency_min_hz))) {
        return fail(
            problem,
            result,
            FrequencyDomainStatus::validation_error,
            "PA-E2 Poisson-airbox modal eigensolver requires a finite positive frequency window only for frequency_window",
            "poisson_airbox_eigen_invalid_frequency_window");
    }
    if (!std::isfinite(problem.target_frequency_hz) || problem.target_frequency_hz < 0.0 ||
        (window_target && problem.target_frequency_hz != 0.0 &&
         (problem.target_frequency_hz < problem.frequency_min_hz ||
          problem.target_frequency_hz > problem.frequency_max_hz))) {
        return fail(
            problem,
            result,
            FrequencyDomainStatus::validation_error,
            "PA-E2 target_frequency_hz must be finite and non-negative; a non-zero frequency_window target must lie inside the requested window",
            "poisson_airbox_eigen_target_outside_frequency_window");
    }

    if (problem.abi_version != kPoissonAirboxEigenBlockProblemAbiVersion ||
        problem.struct_size < sizeof(PoissonAirboxEigenBlockProblem)) {
        return fail(
            problem,
            result,
            FrequencyDomainStatus::validation_error,
            "PA-E2 Poisson-airbox modal eigensolver requires ABI version 6",
            "poisson_airbox_eigen_unsupported_abi");
    }
    const bool robin = string_equals(problem.outer_boundary_kind, "poisson_robin");
    const bool dtn_robin = string_equals(problem.outer_boundary_kind, "poisson_dtn_robin");
    const bool robin_local = string_equals(problem.outer_boundary_kind, "poisson_robin_local");
    const bool dirichlet = string_equals(problem.outer_boundary_kind, "poisson_dirichlet");
    const bool pure_neumann = string_equals(problem.outer_boundary_kind, "pure_neumann");
    if (!robin && !dtn_robin && !robin_local && !dirichlet && !pure_neumann) {
        return fail(
            problem,
            result,
            FrequencyDomainStatus::validation_error,
            "PA-E2 Poisson-airbox modal eigensolver requires a supported outer boundary kind",
            "poisson_airbox_eigen_unsupported_outer_boundary");
    }
    const bool valid_robin_beta = std::isfinite(problem.robin_beta) &&
        ((robin || dtn_robin)
             ? (problem.robin_beta > 0.0)
             : (robin_local ? (problem.robin_beta >= 0.0) : (problem.robin_beta == 0.0)));
    if (!valid_robin_beta) {
        return fail(
            problem,
            result,
            FrequencyDomainStatus::validation_error,
            "PA-E2 Poisson-airbox modal eigensolver requires valid robin_beta for the selected boundary kind",
            "poisson_airbox_eigen_invalid_robin_beta");
    }
    if ((robin || dtn_robin || robin_local || dirichlet) && !string_equals(problem.gauge_policy, "none")) {
        return fail(
            problem,
            result,
            FrequencyDomainStatus::validation_error,
            "PA-E2 Poisson-airbox Robin/Dirichlet boundaries require gauge_policy=none",
            "poisson_airbox_eigen_boundary_gauge_mismatch");
    }
    if (pure_neumann && !string_equals(problem.gauge_policy, "mean_zero_augmented")) {
        return fail(
            problem,
            result,
            FrequencyDomainStatus::validation_error,
            "PA-E2 Poisson-airbox pure Neumann boundary requires gauge_policy=mean_zero_augmented",
            "poisson_airbox_eigen_boundary_gauge_mismatch");
    }
    const char *expected_gauge_reason = pure_neumann ?
        "pure_neumann_nullspace" : "coercive_outer_boundary";
    if (!string_equals(problem.gauge_reason, expected_gauge_reason)) {
        return fail(
            problem,
            result,
            FrequencyDomainStatus::validation_error,
            "PA-E2 Poisson-airbox modal eigensolver requires boundary-consistent gauge provenance",
            "poisson_airbox_eigen_gauge_reason_mismatch");
    }
    const bool synthetic_oracle =
        string_equals(problem.assembly_kind, "synthetic_algebraic_oracle");
    const bool shared_domain =
        string_equals(problem.assembly_kind, "mfem_weak_form_shared_domain");
    if (!synthetic_oracle && !shared_domain) {
        return fail(
            problem,
            result,
            FrequencyDomainStatus::validation_error,
            "PA-E2 Poisson-airbox modal eigensolver requires a supported assembled operator",
            "poisson_airbox_eigen_unsupported_assembly_kind");
    }
    if ((robin || dtn_robin || robin_local || dirichlet) &&
        (problem.phi_mean_weights != nullptr || problem.phi_mean_weights_count != 0)) {
        return fail(
            problem,
            result,
            FrequencyDomainStatus::validation_error,
            "PA-E2 Poisson-airbox no-gauge boundary must not carry phi mean weights",
            "poisson_airbox_eigen_unexpected_phi_mean_weights");
    }
    const std::uint64_t max_dimension = synthetic_oracle
        ? kMaxPaE2ValidationDofCount
        : std::numeric_limits<std::uint64_t>::max();
    if (problem.q_dof_count == 0 ||
        problem.phi_dof_count == 0 ||
        (synthetic_oracle &&
         (problem.q_dof_count > max_dimension ||
          problem.phi_dof_count > max_dimension ||
          augmented_dof_count_for(problem) > max_dimension))) {
        return fail(
            problem,
            result,
            FrequencyDomainStatus::validation_error,
            "PA-E2 Poisson-airbox modal eigensolver requires positive small q/phi dimensions",
            "poisson_airbox_eigen_invalid_dimensions");
    }
    if (!csr_shape_is(problem.A_qq, problem.q_dof_count, problem.q_dof_count) ||
        !csr_shape_is(problem.A_qphi, problem.q_dof_count, problem.phi_dof_count) ||
        !csr_shape_is(problem.A_phiq, problem.phi_dof_count, problem.q_dof_count) ||
        !csr_shape_is(problem.A_phiphi, problem.phi_dof_count, problem.phi_dof_count) ||
        !csr_shape_is(problem.B_qq, problem.q_dof_count, problem.q_dof_count)) {
        return fail(
            problem,
            result,
            FrequencyDomainStatus::validation_error,
            "PA-E2 Poisson-airbox modal eigensolver CSR shape mismatch",
            "poisson_airbox_eigen_csr_shape_mismatch");
    }
    if (!finite_valid_csr(problem.A_qq, max_dimension) ||
        !finite_valid_csr(problem.A_qphi, max_dimension) ||
        !finite_valid_csr(problem.A_phiq, max_dimension) ||
        !finite_valid_csr(problem.A_phiphi, max_dimension) ||
        !finite_valid_csr(problem.B_qq, max_dimension)) {
        return fail(
            problem,
            result,
            FrequencyDomainStatus::validation_error,
            "PA-E2 Poisson-airbox modal eigensolver requires finite valid CSR blocks",
            "poisson_airbox_eigen_invalid_csr");
    }
    if (pure_neumann) {
        if (problem.phi_mean_weights == nullptr ||
            problem.phi_mean_weights_count != problem.phi_dof_count) {
            return fail(
                problem,
                result,
                FrequencyDomainStatus::validation_error,
                "PA-E2 Poisson-airbox modal eigensolver requires mean-zero gauge weights",
                "poisson_airbox_eigen_requires_mean_zero_gauge");
        }
        if (!positive_normalized_weights(
            problem.phi_mean_weights,
            problem.phi_mean_weights_count)) {
            return fail(
                problem,
                result,
                FrequencyDomainStatus::validation_error,
                "PA-E2 Poisson-airbox modal eigensolver gauge weights must be positive normalized mean-zero weights",
                "poisson_airbox_eigen_requires_mean_zero_gauge");
        }
    }
    // open_airbox_k0: isolated body, coercive BC (robin, robin_local, dirichlet)
    // on the outer boundary, no periodic seams; only the production shared-domain
    // assembly may claim it (R-3).
    const bool open_airbox = string_equals(problem.demag_kind, "open_airbox_k0");
    if (!string_equals(problem.demag_kind, "periodic_airbox_k0") &&
        !(open_airbox && shared_domain && (robin || robin_local || dirichlet))) {
        return fail(
            problem,
            result,
            FrequencyDomainStatus::validation_error,
            "PA-E2 Poisson-airbox modal eigensolver requires demag_kind=periodic_airbox_k0 or a coercive shared-domain open_airbox_k0",
            "poisson_airbox_eigen_requires_periodic_airbox_k0");
    }
    if (!string_equals(problem.phasor_convention, "exp_plus_i_omega_t") ||
        !string_equals(problem.eigenvalue_convention, "lambda_imag_positive_frequency")) {
        return fail(
            problem,
            result,
            FrequencyDomainStatus::validation_error,
            "PA-E2 Poisson-airbox modal eigensolver requires exp_plus_i_omega_t and lambda_imag_positive_frequency",
            "poisson_airbox_eigen_convention_mismatch");
    }
    if (!string_equals(problem.solver_adapter, "k0_poisson_airbox_cpu_full_coupled_slepc") &&
        !string_equals(problem.solver_adapter, "k0_poisson_airbox_cpu_schur_slepc") &&
        !string_equals(problem.solver_adapter, "k0_poisson_airbox_gpu_petsc_slepc")) {
        return fail(
            problem,
            result,
            FrequencyDomainStatus::validation_error,
            "PA-E2 Poisson-airbox modal residual evaluator requires a supported CPU/GPU SLEPc adapter",
            "poisson_airbox_eigen_solver_adapter_mismatch");
    }
    const bool gpu_adapter =
        string_equals(problem.solver_adapter, "k0_poisson_airbox_gpu_petsc_slepc");
    if (!problem.k0_only ||
        (!problem.alpha_zero_required && gpu_adapter) ||
        !problem.symmetric_mesh_certificate_required ||
        !problem.periodic_mesh_certificate_required ||
        !problem.real_fem_blocks) {
        return fail(
            problem,
            result,
            FrequencyDomainStatus::validation_error,
            "PA-E2 Poisson-airbox modal eigensolver is limited to k=0 real FEM blocks with a mesh certificate",
            "poisson_airbox_eigen_pa_e2_scope_mismatch");
    }
    const bool certificate_v5 =
        string_equals(problem.periodic_mesh_certificate_schema, "periodic_mesh_certificate.v5");
    const bool certificate_v6 =
        string_equals(problem.periodic_mesh_certificate_schema, "periodic_mesh_certificate.v6");
    const bool pair_counts_valid = open_airbox
        ? (problem.magnetic_pair_count == 0 && problem.airbox_pair_count == 0)
        : (problem.magnetic_pair_count != 0 && problem.airbox_pair_count != 0);
    if ((!synthetic_oracle && !certificate_v6) ||
        (synthetic_oracle && !certificate_v5) ||
        !pair_counts_valid) {
        return fail(
            problem,
            result,
            FrequencyDomainStatus::validation_error,
            "PA-E2 Poisson-airbox modal eigensolver requires v6 shared-domain or v5 validation mesh certificate with magnetic and airbox pair counts",
            "poisson_airbox_eigen_requires_periodic_mesh_certificate");
    }
    if (!csr_has_nonzero_value(problem.A_qphi) ||
        !csr_has_nonzero_value(problem.A_phiq)) {
        return fail(
            problem,
            result,
            FrequencyDomainStatus::validation_error,
            "PA-E2 Poisson-airbox modal eigensolver requires nonzero q-phi and phi-q demag coupling blocks",
            "poisson_airbox_eigen_requires_full_coupled_blocks");
    }
    if (!(problem.residual_tolerance > 0.0) ||
        !std::isfinite(problem.residual_tolerance) ||
        (problem.target_frequency_hz < 0.0) ||
        !std::isfinite(problem.target_frequency_hz) ||
        (problem.expected_reference_frequency_hz < 0.0) ||
        !std::isfinite(problem.expected_reference_frequency_hz)) {
        return fail(
            problem,
            result,
            FrequencyDomainStatus::validation_error,
            "PA-E2 Poisson-airbox modal eigensolver requires finite non-negative frequencies and positive tolerance",
            "poisson_airbox_eigen_invalid_tolerance_or_frequency");
    }
    return FrequencyDomainStatus::ok;
}

std::vector<Complex> csr_matvec(
    const CsrMatrixView &matrix,
    const std::vector<Complex> &x)
{
    std::vector<Complex> y(static_cast<std::size_t>(matrix.row_count), Complex{});
    if (matrix.column_count != x.size()) {
        return y;
    }
    for (std::uint64_t row = 0; row < matrix.row_count; ++row) {
        Complex value{};
        for (std::uint32_t entry = matrix.row_offsets[row];
             entry < matrix.row_offsets[row + 1];
             ++entry) {
            value += matrix.values[entry] * x[static_cast<std::size_t>(matrix.column_indices[entry])];
        }
        y[static_cast<std::size_t>(row)] = value;
    }
    return y;
}

void add_csr_to_dense(
    const CsrMatrixView &matrix,
    std::uint64_t row_offset,
    std::uint64_t column_offset,
    std::vector<Complex> &dense,
    std::uint64_t dense_columns)
{
    for (std::uint64_t row = 0; row < matrix.row_count; ++row) {
        for (std::uint32_t entry = matrix.row_offsets[row];
             entry < matrix.row_offsets[row + 1];
             ++entry) {
            dense[static_cast<std::size_t>(
                (row_offset + row) * dense_columns + column_offset + matrix.column_indices[entry])] +=
                matrix.values[entry];
        }
    }
}

std::vector<Complex> dense_matvec(
    const std::vector<Complex> &matrix,
    std::uint64_t rows,
    std::uint64_t columns,
    const std::vector<Complex> &x)
{
    std::vector<Complex> y(static_cast<std::size_t>(rows), Complex{});
    if (x.size() != columns) {
        return y;
    }
    for (std::uint64_t row = 0; row < rows; ++row) {
        Complex value{};
        for (std::uint64_t column = 0; column < columns; ++column) {
            value += matrix[static_cast<std::size_t>(row * columns + column)] *
                x[static_cast<std::size_t>(column)];
        }
        y[static_cast<std::size_t>(row)] = value;
    }
    return y;
}

bool solve_dense_complex_linear_system(
    std::vector<Complex> matrix,
    std::vector<Complex> rhs,
    std::vector<Complex> &solution)
{
    const std::size_t n = rhs.size();
    if (matrix.size() != n * n || n == 0) {
        return false;
    }
    for (std::size_t column = 0; column < n; ++column) {
        std::size_t pivot = column;
        double pivot_norm = std::abs(matrix[column * n + column]);
        for (std::size_t row = column + 1; row < n; ++row) {
            const double candidate_norm = std::abs(matrix[row * n + column]);
            if (candidate_norm > pivot_norm) {
                pivot = row;
                pivot_norm = candidate_norm;
            }
        }
        if (!(pivot_norm > 0.0) || !std::isfinite(pivot_norm)) {
            return false;
        }
        if (pivot != column) {
            for (std::size_t k = column; k < n; ++k) {
                std::swap(matrix[column * n + k], matrix[pivot * n + k]);
            }
            std::swap(rhs[column], rhs[pivot]);
        }
        const Complex pivot_value = matrix[column * n + column];
        for (std::size_t row = column + 1; row < n; ++row) {
            const Complex factor = matrix[row * n + column] / pivot_value;
            matrix[row * n + column] = Complex{};
            for (std::size_t k = column + 1; k < n; ++k) {
                matrix[row * n + k] -= factor * matrix[column * n + k];
            }
            rhs[row] -= factor * rhs[column];
        }
    }
    solution.assign(n, Complex{});
    for (std::size_t reverse = 0; reverse < n; ++reverse) {
        const std::size_t row = n - 1 - reverse;
        Complex value = rhs[row];
        for (std::size_t column = row + 1; column < n; ++column) {
            value -= matrix[row * n + column] * solution[column];
        }
        solution[row] = value / matrix[row * n + row];
    }
    return true;
}

void write_shift_invert_action_diagnostics_json(
    const PoissonAirboxEigenBlockProblem &problem,
    const PoissonAirboxModalShiftInvertActionResult &result,
    const char *status,
    const char *reason,
    PoissonAirboxModalShiftInvertActionResult *out) noexcept
{
    if (out == nullptr) {
        return;
    }
    std::snprintf(
        out->diagnostics_json,
        sizeof(out->diagnostics_json),
        "{"
        "\"schema_version\":\"poisson_airbox_modal_shift_invert_action.v1\","
        "\"status\":\"%s\","
        "\"reason\":\"%s\","
        "\"study_product\":\"modal_eigen\","
        "\"operator_family\":\"full_modal_shift_invert\","
        "\"algebraic_action\":\"(A - sigma B)^-1 Bv\","
        "\"solver_adapter\":\"k0_poisson_airbox_cpu_full_coupled_shift_invert_reference\","
        "\"demag_kind\":\"%s\","
        "\"gauge_policy\":\"%s\","
        "\"phasor_convention\":\"%s\","
        "\"eigenvalue_convention\":\"%s\","
        "\"full_modal_shift_invert_claim\":%s,"
        "\"q_dof_count\":%llu,"
        "\"phi_dof_count\":%llu,"
        "\"augmented_dof_count\":%llu,"
        "\"sigma\":{\"real\":%.17g,\"imag\":%.17g},"
        "\"metrics\":{"
        "\"rhs_l2_norm\":%.17g,"
        "\"output_q_l2_norm\":%.17g,"
        "\"shifted_system_relative_residual\":%.17g"
        "}"
        "}",
        status != nullptr ? status : "unknown",
        reason != nullptr ? reason : "",
        problem.demag_kind != nullptr ? problem.demag_kind : "",
        problem.gauge_policy != nullptr ? problem.gauge_policy : "",
        problem.phasor_convention != nullptr ? problem.phasor_convention : "",
        problem.eigenvalue_convention != nullptr ? problem.eigenvalue_convention : "",
        result.full_modal_shift_invert_claim ? "true" : "false",
        static_cast<unsigned long long>(result.q_dof_count),
        static_cast<unsigned long long>(result.phi_dof_count),
        static_cast<unsigned long long>(result.augmented_dof_count),
        result.sigma_real,
        result.sigma_imag,
        result.rhs_l2_norm,
        result.output_q_l2_norm,
        result.shifted_system_relative_residual);
}

FrequencyDomainStatus fail_shift_invert_action(
    const PoissonAirboxEigenBlockProblem &problem,
    PoissonAirboxModalShiftInvertActionResult *result,
    FrequencyDomainStatus status,
    const char *message,
    const char *reason) noexcept
{
    if (result != nullptr) {
        result->status = status;
        copy_message(result->error_message, sizeof(result->error_message), message);
        const char *status_json = "failed";
        if (status == FrequencyDomainStatus::unavailable) {
            status_json = "unavailable";
        } else if (status == FrequencyDomainStatus::validation_error) {
            status_json = "validation_error";
        } else if (status == FrequencyDomainStatus::operator_error) {
            status_json = "operator_error";
        } else if (status == FrequencyDomainStatus::solve_error) {
            status_json = "solve_error";
        }
        write_shift_invert_action_diagnostics_json(problem, *result, status_json, reason, result);
    }
    return status;
}

std::vector<Complex> slice(
    const std::vector<Complex> &values,
    std::uint64_t begin,
    std::uint64_t count)
{
    return std::vector<Complex>(
        values.begin() + static_cast<std::ptrdiff_t>(begin),
        values.begin() + static_cast<std::ptrdiff_t>(begin + count));
}

struct ResidualMetrics {
    double full_relative = 0.0;
    double q_relative = 0.0;
    double phi_relative = 0.0;
    double gauge_relative = 0.0;
    double gauge_abs = 0.0;
    double q_l2 = 0.0;
    double phi_l2 = 0.0;
};

ResidualMetrics compute_residual_metrics(
    const PoissonAirboxEigenBlockProblem &problem,
    const std::vector<Complex> &full_vector,
    Complex lambda)
{
    const std::uint64_t nq = problem.q_dof_count;
    const std::uint64_t np = problem.phi_dof_count;
    const bool gauge = uses_mean_zero_gauge(problem);
    const std::vector<Complex> q = slice(full_vector, 0, nq);
    const std::vector<Complex> phi = slice(full_vector, nq, np);
    const Complex eta = gauge ?
        full_vector[static_cast<std::size_t>(nq + np)] : Complex{};

    std::vector<Complex> a_qq_q = csr_matvec(problem.A_qq, q);
    std::vector<Complex> a_qphi_phi = csr_matvec(problem.A_qphi, phi);
    std::vector<Complex> b_qq_q = csr_matvec(problem.B_qq, q);
    std::vector<Complex> q_residual;
    q_residual.reserve(static_cast<std::size_t>(nq));
    for (std::uint64_t row = 0; row < nq; ++row) {
        q_residual.push_back(
            a_qq_q[static_cast<std::size_t>(row)] +
            a_qphi_phi[static_cast<std::size_t>(row)] -
            lambda * b_qq_q[static_cast<std::size_t>(row)]);
    }

    std::vector<Complex> a_phiq_q = csr_matvec(problem.A_phiq, q);
    std::vector<Complex> a_phiphi_phi = csr_matvec(problem.A_phiphi, phi);
    std::vector<Complex> phi_residual;
    phi_residual.reserve(static_cast<std::size_t>(np));
    for (std::uint64_t row = 0; row < np; ++row) {
        const Complex value =
            a_phiq_q[static_cast<std::size_t>(row)] +
            a_phiphi_phi[static_cast<std::size_t>(row)] +
            (gauge ? problem.phi_mean_weights[row] * eta : Complex{});
        phi_residual.push_back(value);
    }

    Complex gauge_residual{};
    long double weight_norm_squared = 0.0L;
    if (gauge) {
        for (std::uint64_t row = 0; row < np; ++row) {
            gauge_residual +=
                problem.phi_mean_weights[row] * phi[static_cast<std::size_t>(row)];
            const long double weight = problem.phi_mean_weights[row];
            weight_norm_squared += weight * weight;
        }
    }
    const double weight_norm = std::sqrt(static_cast<double>(weight_norm_squared));
    ResidualMetrics metrics{};
    metrics.q_l2 = complex_l2_norm(q_residual);
    metrics.phi_l2 = complex_l2_norm(phi_residual);
    metrics.q_relative = metrics.q_l2 /
        (complex_l2_norm(a_qq_q) + complex_l2_norm(a_qphi_phi) +
         std::abs(lambda) * complex_l2_norm(b_qq_q) + 1.0e-30);
    metrics.phi_relative = metrics.phi_l2 /
        (complex_l2_norm(a_phiq_q) + complex_l2_norm(a_phiphi_phi) +
         weight_norm * std::abs(eta) + 1.0e-30);
    metrics.gauge_abs = std::abs(gauge_residual);
    metrics.gauge_relative = metrics.gauge_abs /
        (weight_norm * complex_l2_norm(phi) + 1.0e-30);
    metrics.full_relative = std::max(
        metrics.q_relative,
        std::max(metrics.phi_relative, metrics.gauge_relative));
    return metrics;
}

#if FULLMAG_FEM_WITH_SLEPC

bool ensure_slepc_initialized(PoissonAirboxModalEigenResult *result)
{
    if (fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked()) {
        copy_message(result->error_message, sizeof(result->error_message),
                     "petsc_runtime_unsafe: PETSc/SLEPc graph is quarantined");
        return false;
    }

    PetscBool petsc_finalized = PETSC_FALSE;
    if (PetscFinalized(&petsc_finalized) != 0) {
        copy_message(result->error_message, sizeof(result->error_message),
                     "PETSc finalization state query failed");
        return false;
    }
    if (petsc_finalized == PETSC_TRUE) {
        copy_message(result->error_message, sizeof(result->error_message),
                     "PETSc/SLEPc runtime is finalized and cannot be reinitialized");
        return false;
    }

    PetscBool initialized = PETSC_FALSE;
    if (SlepcInitialized(&initialized) != 0) {
        copy_message(result->error_message, sizeof(result->error_message), "SLEPc initialization query failed");
        return false;
    }
    if (!initialized) {
        int argc = 3;
        char program[] = "fullmag-fem";
        char option[] = "-use_gpu_aware_mpi";
        char value[] = "0";
        char *arguments[] = {program, option, value, nullptr};
        char **argv = arguments;
        if (SlepcInitialize(&argc, &argv, nullptr, nullptr) != 0) {
            copy_message(result->error_message, sizeof(result->error_message), "SLEPc initialization failed");
            return false;
        }
    }
    return true;
}

void destroy_slepc_objects(EPS *eps, Vec *xr, Vec *xi, Mat *A, Mat *B)
{
    if (xr != nullptr && *xr != nullptr) {
        VecDestroy(xr);
    }
    if (xi != nullptr && *xi != nullptr) {
        VecDestroy(xi);
    }
    if (eps != nullptr && *eps != nullptr) {
        EPSDestroy(eps);
    }
    if (A != nullptr && *A != nullptr) {
        MatDestroy(A);
    }
    if (B != nullptr && *B != nullptr) {
        MatDestroy(B);
    }
}

struct OwnedCsrMatrix {
    std::vector<std::uint32_t> row_offsets{};
    std::vector<std::uint32_t> column_indices{};
    std::vector<double> values{};

    CsrMatrixView view(std::uint64_t rows, std::uint64_t columns) const noexcept
    {
        return CsrMatrixView{
            rows,
            columns,
            row_offsets.data(),
            static_cast<std::uint64_t>(row_offsets.size()),
            column_indices.data(),
            static_cast<std::uint64_t>(column_indices.size()),
            values.data(),
            static_cast<std::uint64_t>(values.size())};
    }
};

bool append_csr_row(
    const CsrMatrixView &source,
    std::uint64_t source_row,
    std::uint64_t row_offset,
    std::uint64_t column_offset,
    OwnedCsrMatrix *destination)
{
    for (std::uint32_t entry = source.row_offsets[source_row];
         entry < source.row_offsets[source_row + 1u];
         ++entry) {
        const std::uint64_t column =
            column_offset + source.column_indices[entry];
        if (column > std::numeric_limits<std::uint32_t>::max() ||
            destination->values.size() >= std::numeric_limits<std::uint32_t>::max()) {
            return false;
        }
        destination->column_indices.push_back(static_cast<std::uint32_t>(column));
        destination->values.push_back(source.values[entry]);
    }
    (void)row_offset;
    return true;
}

bool assemble_full_coupled_csr(
    const PoissonAirboxEigenBlockProblem &problem,
    OwnedCsrMatrix *out_a,
    OwnedCsrMatrix *out_b)
{
    if (out_a == nullptr || out_b == nullptr) {
        return false;
    }
    *out_a = OwnedCsrMatrix{};
    *out_b = OwnedCsrMatrix{};
    const std::uint64_t nq = problem.q_dof_count;
    const std::uint64_t np = problem.phi_dof_count;
    const bool gauge = uses_mean_zero_gauge(problem);
    const std::uint64_t total = nq + np + (gauge ? 1u : 0u);
    out_a->row_offsets.reserve(static_cast<std::size_t>(total + 1u));
    out_b->row_offsets.reserve(static_cast<std::size_t>(total + 1u));
    out_a->row_offsets.push_back(0u);
    out_b->row_offsets.push_back(0u);
    for (std::uint64_t row = 0; row < nq; ++row) {
        if (!append_csr_row(problem.A_qq, row, row, 0u, out_a) ||
            !append_csr_row(problem.A_qphi, row, row, nq, out_a) ||
            !append_csr_row(problem.B_qq, row, row, 0u, out_b)) {
            return false;
        }
        out_a->row_offsets.push_back(static_cast<std::uint32_t>(out_a->values.size()));
        out_b->row_offsets.push_back(static_cast<std::uint32_t>(out_b->values.size()));
    }
    for (std::uint64_t row = 0; row < np; ++row) {
        if (!append_csr_row(problem.A_phiq, row, nq + row, 0u, out_a) ||
            !append_csr_row(problem.A_phiphi, row, nq + row, nq, out_a)) {
            return false;
        }
        if (gauge) {
            const double weight = problem.phi_mean_weights[row];
            if (weight != 0.0) {
                out_a->column_indices.push_back(static_cast<std::uint32_t>(nq + np));
                out_a->values.push_back(weight);
            }
        }
        out_a->row_offsets.push_back(static_cast<std::uint32_t>(out_a->values.size()));
        out_b->row_offsets.push_back(static_cast<std::uint32_t>(out_b->values.size()));
    }
    if (gauge) {
        for (std::uint64_t row = 0; row < np; ++row) {
            const double weight = problem.phi_mean_weights[row];
            if (weight != 0.0) {
                out_a->column_indices.push_back(static_cast<std::uint32_t>(nq + row));
                out_a->values.push_back(weight);
            }
        }
        out_a->row_offsets.push_back(static_cast<std::uint32_t>(out_a->values.size()));
        out_b->row_offsets.push_back(static_cast<std::uint32_t>(out_b->values.size()));
    }
    return true;
}

bool create_sequential_sparse_matrix(
    const RealSplitCsrMatrix &csr,
    Mat *matrix)
{
    if (matrix == nullptr ||
        csr.row_count > static_cast<std::uint64_t>(std::numeric_limits<PetscInt>::max()) ||
        csr.column_count > static_cast<std::uint64_t>(std::numeric_limits<PetscInt>::max()) ||
        csr.values.size() > static_cast<std::size_t>(std::numeric_limits<PetscInt>::max())) {
        return false;
    }
    const PetscInt rows = static_cast<PetscInt>(csr.row_count);
    const PetscInt columns = static_cast<PetscInt>(csr.column_count);
    std::vector<PetscInt> row_nonzeros;
    row_nonzeros.reserve(static_cast<std::size_t>(rows));
    for (PetscInt row = 0; row < rows; ++row) {
        row_nonzeros.push_back(1 + static_cast<PetscInt>(
            csr.row_offsets[static_cast<std::size_t>(row + 1)] -
            csr.row_offsets[static_cast<std::size_t>(row)]));
    }
    if (MatCreateSeqAIJ(PETSC_COMM_SELF, rows, columns, 0, row_nonzeros.data(), matrix) != 0) {
        return false;
    }
    if (MatSetOption(*matrix, MAT_NEW_NONZERO_ALLOCATION_ERR, PETSC_FALSE) != 0 ||
        MatSetOption(*matrix, MAT_IGNORE_ZERO_ENTRIES, PETSC_FALSE) != 0) {
        return false;
    }
    for (PetscInt row = 0; row < rows; ++row) {
        const std::uint32_t begin = csr.row_offsets[static_cast<std::size_t>(row)];
        const std::uint32_t end = csr.row_offsets[static_cast<std::size_t>(row + 1)];
        bool diagonal_present = false;
        for (std::uint32_t entry = begin; entry < end; ++entry) {
            diagonal_present = diagonal_present ||
                static_cast<PetscInt>(csr.column_indices[entry]) == row;
            if (MatSetValue(
                    *matrix,
                    row,
                    static_cast<PetscInt>(csr.column_indices[entry]),
                    static_cast<PetscScalar>(csr.values[entry]),
                    INSERT_VALUES) != 0) {
                return false;
            }
        }
        // Shift-and-invert LU requires a structural diagonal even when the
        // real-frequency-rotated physics has an exact zero at this location.
        if (row < columns && !diagonal_present &&
            MatSetValue(*matrix, row, row, 0.0, INSERT_VALUES) != 0) {
            return false;
        }
    }
    return MatAssemblyBegin(*matrix, MAT_FINAL_ASSEMBLY) == 0 &&
        MatAssemblyEnd(*matrix, MAT_FINAL_ASSEMBLY) == 0;
}

bool assemble_monolithic_matrices(
    const PoissonAirboxEigenBlockProblem &problem,
    Mat *A,
    Mat *B)
{
    OwnedCsrMatrix base_a{};
    OwnedCsrMatrix base_b{};
    if (!assemble_full_coupled_csr(problem, &base_a, &base_b)) {
        return false;
    }
    RealFrequencyRotatedPencil pencil{};
    char error_message[128]{};
    const std::uint64_t base_total = augmented_dof_count_for(problem);
    if (assemble_real_frequency_rotated_pencil(
            base_a.view(base_total, base_total),
            base_b.view(base_total, base_total),
            &pencil,
            error_message) != FrequencyDomainStatus::ok) {
        return false;
    }
    return create_sequential_sparse_matrix(pencil.lhs, A) &&
        create_sequential_sparse_matrix(pencil.rhs, B);
}

double petsc_eigenvalue_real_part(PetscScalar kr)
{
    return static_cast<double>(PetscRealPart(kr));
}

double petsc_eigenvalue_imaginary_part(PetscScalar kr, PetscScalar ki)
{
    const double scalar_imaginary = static_cast<double>(PetscImaginaryPart(kr));
    if (std::abs(scalar_imaginary) > 0.0) {
        return scalar_imaginary;
    }
    return static_cast<double>(PetscRealPart(ki));
}

std::vector<Complex> copy_real_split_eigenvector_variant(
    Vec xr,
    Vec xi,
    PetscInt base_size,
    double imag_sign)
{
    std::vector<Complex> vector;
    const PetscScalar *real_values = nullptr;
    const PetscScalar *imag_values = nullptr;
    if (VecGetArrayRead(xr, &real_values) != 0 ||
        VecGetArrayRead(xi, &imag_values) != 0) {
        if (real_values != nullptr) {
            VecRestoreArrayRead(xr, &real_values);
        }
        if (imag_values != nullptr) {
            VecRestoreArrayRead(xi, &imag_values);
        }
        return vector;
    }
    vector.reserve(static_cast<std::size_t>(base_size));
    for (PetscInt index = 0; index < base_size; ++index) {
#if defined(PETSC_USE_COMPLEX)
        const Complex real_half{
            static_cast<double>(PetscRealPart(real_values[index])),
            static_cast<double>(PetscImaginaryPart(real_values[index]))};
        const Complex imag_half{
            static_cast<double>(PetscRealPart(real_values[index + base_size])),
            static_cast<double>(PetscImaginaryPart(real_values[index + base_size]))};
        const Complex value = real_half + Complex{0.0, 1.0} * imag_half;
        (void)imag_sign;
#else
        const Complex real_half{
            static_cast<double>(PetscRealPart(real_values[index])),
            imag_sign * static_cast<double>(PetscRealPart(imag_values[index]))};
        const Complex imag_half{
            static_cast<double>(PetscRealPart(real_values[index + base_size])),
            imag_sign * static_cast<double>(PetscRealPart(imag_values[index + base_size]))};
        const Complex value = real_half + Complex{0.0, 1.0} * imag_half;
#endif
        if (!std::isfinite(value.real()) || !std::isfinite(value.imag())) {
            vector.clear();
            break;
        }
        vector.push_back(value);
    }
    VecRestoreArrayRead(xr, &real_values);
    VecRestoreArrayRead(xi, &imag_values);
    return vector;
}

std::vector<Complex> copy_real_split_eigenvector(Vec xr, Vec xi, PetscInt base_size)
{
    return copy_real_split_eigenvector_variant(xr, xi, base_size, 1.0);
}

double csr_row_inf_norm(const CsrMatrixView &matrix) noexcept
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

void build_scaled_csr(
    const CsrMatrixView &source,
    double factor,
    OwnedCsrMatrix *out)
{
    out->row_offsets.assign(source.row_offsets, source.row_offsets + source.row_count + 1);
    out->column_indices.assign(source.column_indices, source.column_indices + source.values_len);
    out->values.resize(static_cast<std::size_t>(source.values_len));
    for (std::uint64_t i = 0; i < source.values_len; ++i) {
        out->values[static_cast<std::size_t>(i)] = factor * source.values[i];
    }
}

struct BalancedNonHermitianSystem {
    OwnedCsrMatrix a_qq{};
    OwnedCsrMatrix a_qphi{};
    OwnedCsrMatrix a_phiq{};
    OwnedCsrMatrix a_phiphi{};
    OwnedCsrMatrix b_qq{};
    std::vector<double> scaled_weights{};
    PoissonAirboxEigenBlockProblem problem{};
    double omega_scale = 1.0;
    double phi_column_scale = 1.0;
};

bool build_balanced_non_hermitian_system(
    const PoissonAirboxEigenBlockProblem &source,
    BalancedNonHermitianSystem *out) noexcept
{
    if (out == nullptr) {
        return false;
    }
    *out = BalancedNonHermitianSystem{};
    const double op_norm = std::max(1.0e-300, csr_row_inf_norm(source.A_qq));
    const double mass_norm = std::max(1.0e-300, csr_row_inf_norm(source.B_qq));
    const double phi_norm = std::max(1.0e-300, csr_row_inf_norm(source.A_phiphi));
    const double qphi_norm = std::max(1.0e-300, csr_max_abs(source.A_qphi));
    const double phiq_norm = std::max(1.0e-300, csr_max_abs(source.A_phiq));
    const double omega_scale = std::max(1.0, op_norm / mass_norm);
    const double row_q = 1.0 / op_norm;
    const double b_scale = omega_scale * row_q;
    const double coupling_ratio = std::max(1.0e-12, qphi_norm / phiq_norm);
    const double phi_column_scale = std::sqrt(op_norm / (coupling_ratio * phi_norm));
    const double row_phi = -std::sqrt(coupling_ratio / (op_norm * phi_norm));
    if (!std::isfinite(omega_scale) || !std::isfinite(row_q) || !std::isfinite(b_scale) ||
        !std::isfinite(phi_column_scale) || !std::isfinite(row_phi) ||
        !(phi_column_scale > 0.0) || !(omega_scale > 0.0)) {
        return false;
    }
    build_scaled_csr(source.A_qq, row_q, &out->a_qq);
    build_scaled_csr(source.A_qphi, row_q * phi_column_scale, &out->a_qphi);
    build_scaled_csr(source.A_phiq, row_phi, &out->a_phiq);
    build_scaled_csr(source.A_phiphi, row_phi * phi_column_scale, &out->a_phiphi);
    build_scaled_csr(source.B_qq, b_scale, &out->b_qq);

    out->problem = source;
    out->problem.A_qq = out->a_qq.view(source.q_dof_count, source.q_dof_count);
    out->problem.A_qphi = out->a_qphi.view(source.q_dof_count, source.phi_dof_count);
    out->problem.A_phiq = out->a_phiq.view(source.phi_dof_count, source.q_dof_count);
    out->problem.A_phiphi = out->a_phiphi.view(source.phi_dof_count, source.phi_dof_count);
    out->problem.B_qq = out->b_qq.view(source.q_dof_count, source.q_dof_count);
    if (uses_mean_zero_gauge(source) && source.phi_mean_weights != nullptr) {
        out->scaled_weights.resize(static_cast<std::size_t>(source.phi_dof_count));
        for (std::uint64_t i = 0; i < source.phi_dof_count; ++i) {
            out->scaled_weights[static_cast<std::size_t>(i)] =
                row_phi * phi_column_scale * source.phi_mean_weights[i];
        }
        out->problem.phi_mean_weights = out->scaled_weights.data();
    }
    out->omega_scale = omega_scale;
    out->phi_column_scale = phi_column_scale;
    return true;
}
#endif

} // namespace

FrequencyDomainStatus evaluate_poisson_airbox_modal_residuals(
    const PoissonAirboxEigenBlockProblem &problem,
    const double *full_vector_real,
    const double *full_vector_imag,
    std::uint64_t full_vector_count,
    double lambda_real,
    double lambda_imag,
    double slepc_reported_backward_error,
    PoissonAirboxModalResidualMetrics *out_metrics) noexcept
{
    if (out_metrics == nullptr) {
        return FrequencyDomainStatus::validation_error;
    }
    *out_metrics = PoissonAirboxModalResidualMetrics{};
    std::unique_ptr<PoissonAirboxModalEigenResult> validation_result(
        new (std::nothrow) PoissonAirboxModalEigenResult{});
    if (!validation_result) {
        return FrequencyDomainStatus::operator_error;
    }
    if (validate_problem(problem, validation_result.get()) != FrequencyDomainStatus::ok) {
        return FrequencyDomainStatus::validation_error;
    }
    const std::uint64_t expected_count = augmented_dof_count_for(problem);
    const bool backward_unavailable = std::isnan(slepc_reported_backward_error);
    if (full_vector_real == nullptr || full_vector_count != expected_count ||
        !std::isfinite(lambda_real) || !std::isfinite(lambda_imag) ||
        (!backward_unavailable &&
         (!std::isfinite(slepc_reported_backward_error) ||
          slepc_reported_backward_error < 0.0))) {
        return FrequencyDomainStatus::validation_error;
    }
    std::vector<Complex> full_vector(static_cast<std::size_t>(full_vector_count));
    for (std::uint64_t index = 0; index < full_vector_count; ++index) {
        const double real = full_vector_real[index];
        const double imag = full_vector_imag != nullptr ? full_vector_imag[index] : 0.0;
        if (!std::isfinite(real) || !std::isfinite(imag)) {
            return FrequencyDomainStatus::validation_error;
        }
        full_vector[static_cast<std::size_t>(index)] = Complex{real, imag};
    }
    // Reject collapsed/zero magnetic eigenvectors before residual evaluation:
    // dividing a zero residual by the regularization denominator 1e-30 would
    // otherwise falsely certify q = 0 with relative residual 0.0.
    const double q_l2_norm = complex_l2_norm(slice(full_vector, 0, problem.q_dof_count));
    if (!std::isfinite(q_l2_norm) ||
        !(q_l2_norm > std::sqrt(std::numeric_limits<double>::epsilon()))) {
        *out_metrics = PoissonAirboxModalResidualMetrics{};
        return FrequencyDomainStatus::operator_error;
    }
    const ResidualMetrics residuals = compute_residual_metrics(
        problem,
        full_vector,
        Complex{lambda_real, lambda_imag});
    out_metrics->slepc_reported_backward_error = slepc_reported_backward_error;
    out_metrics->reconstructed_full_descriptor_backward_error = residuals.full_relative;
    if (backward_unavailable) {
        out_metrics->reconstruction_vs_slepc_ratio = std::numeric_limits<double>::quiet_NaN();
    } else if (slepc_reported_backward_error > 0.0) {
        const long double ratio =
            static_cast<long double>(residuals.full_relative) /
            static_cast<long double>(slepc_reported_backward_error);
        out_metrics->reconstruction_vs_slepc_ratio = static_cast<double>(
            std::min(
                ratio,
                static_cast<long double>(std::numeric_limits<double>::max())));
    } else {
        out_metrics->reconstruction_vs_slepc_ratio = residuals.full_relative == 0.0 ?
            1.0 : std::numeric_limits<double>::max();
    }
    out_metrics->magnetic_block_backward_error = residuals.q_relative;
    out_metrics->poisson_block_backward_error = residuals.phi_relative;
    out_metrics->gauge_constraint_backward_error = residuals.gauge_relative;
    out_metrics->gauge_mean_abs = residuals.gauge_abs;
    out_metrics->magnetic_residual_l2 = residuals.q_l2;
    out_metrics->poisson_residual_l2 = residuals.phi_l2;
    out_metrics->gauge_residual_abs = residuals.gauge_abs;
    if (!std::isfinite(out_metrics->reconstructed_full_descriptor_backward_error) ||
        (!backward_unavailable && !std::isfinite(out_metrics->reconstruction_vs_slepc_ratio)) ||
        !std::isfinite(out_metrics->magnetic_block_backward_error) ||
        !std::isfinite(out_metrics->poisson_block_backward_error) ||
        !std::isfinite(out_metrics->gauge_constraint_backward_error) ||
        !std::isfinite(out_metrics->gauge_mean_abs) ||
        !std::isfinite(out_metrics->magnetic_residual_l2) ||
        !std::isfinite(out_metrics->poisson_residual_l2) ||
        !std::isfinite(out_metrics->gauge_residual_abs)) {
        *out_metrics = PoissonAirboxModalResidualMetrics{};
        return FrequencyDomainStatus::operator_error;
    }
    return FrequencyDomainStatus::ok;
}

FrequencyDomainStatus apply_poisson_airbox_modal_residual_certification(
    const PoissonAirboxModalResidualMetrics &metrics,
    double residual_tolerance,
    PoissonAirboxModalEigenResult *out_result) noexcept
{
    if (out_result == nullptr || !std::isfinite(residual_tolerance) ||
        !(residual_tolerance > 0.0)) {
        return FrequencyDomainStatus::validation_error;
    }
    const double expected_full = std::max(
        metrics.magnetic_block_backward_error,
        std::max(
            metrics.poisson_block_backward_error,
            metrics.gauge_constraint_backward_error));
    const bool backward_unavailable = std::isnan(metrics.slepc_reported_backward_error);
    if ((!backward_unavailable &&
         (!std::isfinite(metrics.slepc_reported_backward_error) ||
          !std::isfinite(metrics.reconstruction_vs_slepc_ratio) ||
          metrics.slepc_reported_backward_error < 0.0)) ||
        (backward_unavailable && !std::isnan(metrics.reconstruction_vs_slepc_ratio)) ||
        !std::isfinite(metrics.reconstructed_full_descriptor_backward_error) ||
        !std::isfinite(metrics.magnetic_block_backward_error) ||
        !std::isfinite(metrics.poisson_block_backward_error) ||
        !std::isfinite(metrics.gauge_constraint_backward_error) ||
        !std::isfinite(metrics.magnetic_residual_l2) ||
        !std::isfinite(metrics.poisson_residual_l2) ||
        !std::isfinite(metrics.gauge_residual_abs) ||
        !std::isfinite(metrics.gauge_mean_abs) ||
        metrics.reconstructed_full_descriptor_backward_error < 0.0 ||
        metrics.magnetic_block_backward_error < 0.0 ||
        metrics.poisson_block_backward_error < 0.0 ||
        metrics.gauge_constraint_backward_error < 0.0 ||
        metrics.magnetic_residual_l2 < 0.0 ||
        metrics.poisson_residual_l2 < 0.0 ||
        metrics.gauge_residual_abs < 0.0 ||
        metrics.reconstructed_full_descriptor_backward_error != expected_full) {
        return FrequencyDomainStatus::operator_error;
    }
    out_result->eigen_residual_relative = backward_unavailable
        ? metrics.reconstructed_full_descriptor_backward_error
        : metrics.slepc_reported_backward_error;
    out_result->slepc_reported_backward_error = metrics.slepc_reported_backward_error;
    out_result->slepc_reported_relative_error = metrics.slepc_reported_relative_error;
    out_result->reconstructed_full_descriptor_backward_error =
        metrics.reconstructed_full_descriptor_backward_error;
    out_result->reconstruction_vs_slepc_ratio = metrics.reconstruction_vs_slepc_ratio;
    out_result->magnetic_block_backward_error = metrics.magnetic_block_backward_error;
    out_result->poisson_block_backward_error = metrics.poisson_block_backward_error;
    out_result->gauge_constraint_backward_error = metrics.gauge_constraint_backward_error;
    out_result->magnetic_residual_l2 = metrics.magnetic_residual_l2;
    out_result->poisson_residual_l2 = metrics.poisson_residual_l2;
    out_result->gauge_residual_abs = metrics.gauge_residual_abs;
    out_result->full_residual_reconstruction_relative_error =
        metrics.reconstructed_full_descriptor_backward_error;
    out_result->poisson_constraint_relative_residual = metrics.poisson_block_backward_error;
    out_result->gauge_mean_abs = metrics.gauge_mean_abs;
    out_result->full_residual_certified =
        metrics.reconstructed_full_descriptor_backward_error <= residual_tolerance;
    out_result->status = out_result->full_residual_certified ?
        FrequencyDomainStatus::ok : FrequencyDomainStatus::solve_error;
    return out_result->status;
}

FrequencyDomainStatus apply_poisson_airbox_modal_shift_invert_action_cpu_reference(
    const PoissonAirboxEigenBlockProblem &problem,
    double sigma_real,
    double sigma_imag,
    const double *v_q_real,
    const double *v_q_imag,
    std::uint64_t v_q_count,
    double *out_q_real,
    double *out_q_imag,
    std::uint64_t out_q_count,
    PoissonAirboxModalShiftInvertActionResult *out_result) noexcept
{
    if (out_result == nullptr) {
        return FrequencyDomainStatus::validation_error;
    }
    *out_result = PoissonAirboxModalShiftInvertActionResult{};
    out_result->q_dof_count = problem.q_dof_count;
    out_result->phi_dof_count = problem.phi_dof_count;
    out_result->augmented_dof_count = augmented_dof_count_for(problem);
    out_result->sigma_real = sigma_real;
    out_result->sigma_imag = sigma_imag;

    std::unique_ptr<PoissonAirboxModalEigenResult> validation_result(
        new (std::nothrow) PoissonAirboxModalEigenResult{});
    if (!validation_result) {
        return fail_shift_invert_action(
            problem,
            out_result,
            FrequencyDomainStatus::operator_error,
            "failed to allocate modal validation result",
            "poisson_airbox_shift_invert_action_oom");
    }
    FrequencyDomainStatus status = validate_problem(problem, validation_result.get());
    if (status != FrequencyDomainStatus::ok) {
        return fail_shift_invert_action(
            problem,
            out_result,
            status,
            validation_result->error_message,
            "poisson_airbox_shift_invert_action_invalid_problem");
    }
    if (v_q_real == nullptr ||
        out_q_real == nullptr ||
        out_q_imag == nullptr ||
        v_q_count != problem.q_dof_count ||
        out_q_count != problem.q_dof_count ||
        !std::isfinite(sigma_real) ||
        !std::isfinite(sigma_imag)) {
        return fail_shift_invert_action(
            problem,
            out_result,
            FrequencyDomainStatus::validation_error,
            "PA-G3 shift-invert action requires finite sigma and q-sized complex input/output buffers",
            "poisson_airbox_shift_invert_action_invalid_buffers");
    }

    const std::uint64_t nq = problem.q_dof_count;
    const std::uint64_t np = problem.phi_dof_count;
    const bool gauge = uses_mean_zero_gauge(problem);
    const std::uint64_t total = augmented_dof_count_for(problem);
    const Complex sigma{sigma_real, sigma_imag};

    std::vector<Complex> v(static_cast<std::size_t>(nq), Complex{});
    for (std::uint64_t row = 0; row < nq; ++row) {
        const double real = v_q_real[row];
        const double imag = v_q_imag != nullptr ? v_q_imag[row] : 0.0;
        if (!std::isfinite(real) || !std::isfinite(imag)) {
            return fail_shift_invert_action(
                problem,
                out_result,
                FrequencyDomainStatus::validation_error,
                "PA-G3 shift-invert action input vector must be finite",
                "poisson_airbox_shift_invert_action_nonfinite_input");
        }
        v[static_cast<std::size_t>(row)] = Complex{real, imag};
    }

    std::vector<Complex> matrix(static_cast<std::size_t>(total * total), Complex{});
    add_csr_to_dense(problem.A_qq, 0, 0, matrix, total);
    add_csr_to_dense(problem.A_qphi, 0, nq, matrix, total);
    add_csr_to_dense(problem.A_phiq, nq, 0, matrix, total);
    add_csr_to_dense(problem.A_phiphi, nq, nq, matrix, total);
    if (gauge) {
        for (std::uint64_t row = 0; row < np; ++row) {
            matrix[static_cast<std::size_t>((nq + row) * total + nq + np)] +=
                problem.phi_mean_weights[row];
            matrix[static_cast<std::size_t>((nq + np) * total + nq + row)] +=
                problem.phi_mean_weights[row];
        }
    }
    for (std::uint64_t row = 0; row < problem.B_qq.row_count; ++row) {
        for (std::uint32_t entry = problem.B_qq.row_offsets[row];
             entry < problem.B_qq.row_offsets[row + 1];
             ++entry) {
            matrix[static_cast<std::size_t>(row * total + problem.B_qq.column_indices[entry])] -=
                sigma * problem.B_qq.values[entry];
        }
    }

    std::vector<Complex> rhs(static_cast<std::size_t>(total), Complex{});
    const std::vector<Complex> b_v = csr_matvec(problem.B_qq, v);
    for (std::uint64_t row = 0; row < nq; ++row) {
        rhs[static_cast<std::size_t>(row)] = b_v[static_cast<std::size_t>(row)];
    }
    out_result->rhs_l2_norm = complex_l2_norm(rhs);

    std::vector<Complex> solution;
    if (!solve_dense_complex_linear_system(matrix, rhs, solution)) {
        return fail_shift_invert_action(
            problem,
            out_result,
            FrequencyDomainStatus::solve_error,
            "PA-G3 shift-invert action failed to solve the shifted full-coupled descriptor system",
            "poisson_airbox_shift_invert_action_solve_failed");
    }

    std::vector<Complex> residual = dense_matvec(matrix, total, total, solution);
    for (std::uint64_t row = 0; row < total; ++row) {
        residual[static_cast<std::size_t>(row)] -= rhs[static_cast<std::size_t>(row)];
    }
    out_result->shifted_system_relative_residual =
        complex_l2_norm(residual) /
        (complex_l2_norm(rhs) + complex_l2_norm(dense_matvec(matrix, total, total, solution)) + 1.0e-30);

    std::vector<Complex> q(static_cast<std::size_t>(nq), Complex{});
    for (std::uint64_t row = 0; row < nq; ++row) {
        q[static_cast<std::size_t>(row)] = solution[static_cast<std::size_t>(row)];
        out_q_real[row] = q[static_cast<std::size_t>(row)].real();
        out_q_imag[row] = q[static_cast<std::size_t>(row)].imag();
    }
    out_result->output_q_l2_norm = complex_l2_norm(q);
    out_result->full_modal_shift_invert_claim = true;
    out_result->status = FrequencyDomainStatus::ok;
    write_shift_invert_action_diagnostics_json(problem, *out_result, "ok", "", out_result);
    return FrequencyDomainStatus::ok;
}

FrequencyDomainStatus solve_poisson_airbox_modal_eigen_cpu_slepc(
    const PoissonAirboxEigenBlockProblem &problem,
    PoissonAirboxModalEigenResult *out_result) noexcept
{
    FrequencyDomainStatus status = validate_problem(problem, out_result);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }

    // The real shared-domain payload is the production dynamic-demag lane.
    // Keep the legacy full-coupled implementation for the bounded synthetic
    // oracle only; production shared-domain solves must eliminate the scalar
    // Poisson block before entering the eigensolver.
    // A pure-Neumann descriptor needs the augmented-gauge Schur realization
    // even when the caller requested the legacy full-coupled adapter.  Keep
    // the requested adapter in the Schur diagnostics so the resolution is
    // auditable; non-gauged synthetic fixtures still exercise the bounded
    // full-coupled oracle.
    const bool non_hermitian = is_non_hermitian_problem(problem);
    const bool requested_frequency_window = string_equals(
        problem.target_kind,
        "frequency_window");
    const bool shared_domain = string_equals(
        problem.assembly_kind,
        "mfem_weak_form_shared_domain");
    const bool production_shared_domain = problem.production_shared_domain && shared_domain;
    if (non_hermitian) {
        if (string_equals(problem.solver_adapter, "k0_poisson_airbox_cpu_schur_slepc")) {
            return fail(
                problem,
                out_result,
                FrequencyDomainStatus::validation_error,
                "PA-E2 non-Hermitian MTJ eigensolver requires full-coupled SLEPc adapter",
                "poisson_airbox_eigen_non_hermitian_requires_full_coupled");
        }
    } else {
        if (string_equals(problem.solver_adapter, "k0_poisson_airbox_cpu_schur_slepc") ||
            (string_equals(problem.solver_adapter, "k0_poisson_airbox_cpu_full_coupled_slepc") &&
             (uses_mean_zero_gauge(problem) ||
              (requested_frequency_window && production_shared_domain)))) {
            return solve_poisson_airbox_modal_eigen_cpu_schur(problem, out_result);
        }
        if (requested_frequency_window) {
            return fail(
                problem,
                out_result,
                FrequencyDomainStatus::validation_error,
                "PA-E2 frequency_window requires the CPU Schur selected-spectrum adapter",
                "poisson_airbox_eigen_frequency_window_requires_schur_adapter");
        }
    }

#if !FULLMAG_FEM_WITH_SLEPC
    return fail(
        problem,
        out_result,
        FrequencyDomainStatus::unavailable,
        "PA-E2 Poisson-airbox modal eigensolver requires PETSc/SLEPc",
        "slepc_not_available");
#else
    const std::lock_guard<std::mutex> lock(
        fullmag::fem::runtime::petsc_slepc_process_mutex());
    if (fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked()) {
        return fail(problem, out_result, FrequencyDomainStatus::solve_error,
                    "PETSc/SLEPc graph is quarantined; process restart required",
                    "petsc_runtime_unsafe");
    }
    if (!ensure_slepc_initialized(out_result)) {
        return fail(
            problem,
            out_result,
            FrequencyDomainStatus::solve_error,
            out_result->error_message,
            "slepc_initialization_failed");
    }

    BalancedNonHermitianSystem balanced{};
    const PoissonAirboxEigenBlockProblem *solve_problem = &problem;
    double omega_scale = 1.0;
    double phi_column_scale = 1.0;
    if (non_hermitian) {
        if (!build_balanced_non_hermitian_system(problem, &balanced)) {
            return fail(
                problem,
                out_result,
                FrequencyDomainStatus::operator_error,
                "PA-E2 failed to scale non-Hermitian system",
                "poisson_airbox_eigen_scaling_failed");
        }
        solve_problem = &balanced.problem;
        omega_scale = balanced.omega_scale;
        phi_column_scale = balanced.phi_column_scale;
    }

    Mat A = nullptr;
    Mat B = nullptr;
    EPS eps = nullptr;
    Vec xr = nullptr;
    Vec xi = nullptr;
    const std::uint64_t base_total_u64 = augmented_dof_count_for(problem);
    if (base_total_u64 >
        static_cast<std::uint64_t>(std::numeric_limits<PetscInt>::max()) / 2u) {
        return fail(
            problem,
            out_result,
            FrequencyDomainStatus::validation_error,
            "PA-E2 real-frequency-rotated pencil exceeds PETSc index capacity",
            "poisson_airbox_eigen_real_split_index_overflow");
    }
    const PetscInt base_total = static_cast<PetscInt>(base_total_u64);
    const PetscInt total = static_cast<PetscInt>(2u * base_total_u64);
    if (!assemble_monolithic_matrices(*solve_problem, &A, &B)) {
        destroy_slepc_objects(nullptr, nullptr, nullptr, &A, &B);
        return fail(
            problem,
            out_result,
            FrequencyDomainStatus::operator_error,
            "PA-E2 failed to assemble the real-frequency-rotated SeqAIJ descriptor matrices",
            "poisson_airbox_eigen_real_split_assembly_failed");
    }

    ST st = nullptr;
    KSP ksp = nullptr;
    PC pc = nullptr;
    const PetscInt requested_pairs = std::max<PetscInt>(
        1,
        static_cast<PetscInt>(std::max<std::uint32_t>(1, problem.requested_mode_count) * 2));
    const PetscInt nev = non_hermitian
        ? std::min<PetscInt>(
              total,
              std::max<PetscInt>(
                  requested_pairs * 2,
                  requested_frequency_window ? 32 : 12))
        : std::min<PetscInt>(total, requested_pairs);
    const PetscReal tolerance = static_cast<PetscReal>(problem.residual_tolerance);
    const PetscInt max_outer = problem.max_outer_iterations > 0 ?
        static_cast<PetscInt>(problem.max_outer_iterations) :
        PETSC_DEFAULT;
    const PetscInt max_linear = problem.max_linear_iterations > 0 ?
        static_cast<PetscInt>(problem.max_linear_iterations) :
        PETSC_DEFAULT;
    const double effective_target_hz =
        (requested_frequency_window && problem.target_frequency_hz == 0.0)
        ? 0.5 * (problem.frequency_min_hz + problem.frequency_max_hz)
        : std::max(0.0, problem.target_frequency_hz);
    const double target_omega = omega_rad_s_from_frequency_hz(effective_target_hz);
    const double scaled_target_omega = target_omega / omega_scale;
    bool configured =
        EPSCreate(PETSC_COMM_SELF, &eps) == 0 &&
        EPSSetOperators(eps, A, B) == 0 &&
        EPSSetProblemType(eps, EPS_GNHEP) == 0 &&
        EPSSetType(eps, EPSKRYLOVSCHUR) == 0 &&
        EPSSetDimensions(eps, nev, PETSC_DEFAULT, PETSC_DEFAULT) == 0 &&
        EPSGetST(eps, &st) == 0 &&
        STSetType(st, STSINVERT) == 0 &&
        EPSSetWhichEigenpairs(eps, EPS_TARGET_MAGNITUDE) == 0 &&
        // The real-scalar representation has eigenvalues tau=+/-omega (scaled by omega_scale).
        EPSSetTarget(eps, static_cast<PetscScalar>(scaled_target_omega)) == 0 &&
        EPSSetTolerances(eps, tolerance, max_outer) == 0 &&
        STGetKSP(st, &ksp) == 0 &&
        KSPSetType(ksp, KSPPREONLY) == 0 &&
        KSPGetPC(ksp, &pc) == 0 &&
        PCSetType(pc, PCLU) == 0 &&
#if defined(PETSC_HAVE_MUMPS)
        (!non_hermitian ||
         PCFactorSetMatSolverType(pc, MATSOLVERMUMPS) == 0) &&
        (non_hermitian ||
         (PCFactorReorderForNonzeroDiagonal(pc, 1.0e-12) == 0 &&
          PCFactorSetShiftType(pc, MAT_SHIFT_NONE) == 0)) &&
#else
        // Solver-name macros are defined by PETSc headers regardless of
        // whether that optional package was configured. Let PETSc select its
        // available sequential LU implementation for this bounded oracle.
        // The descriptor's rotated-real ordering has exact zero diagonal
        // blocks despite a nonsingular shifted system.  PETSc's built-in
        // sparse LU does not numerically pivot, so move existing nonzeros onto
        // the diagonal without perturbing the operator.
        PCFactorReorderForNonzeroDiagonal(pc, 1.0e-12) == 0 &&
        PCFactorSetShiftType(pc, MAT_SHIFT_NONE) == 0 &&
#endif
        KSPSetTolerances(ksp, std::min(0.01 * tolerance, 1.0e-10), 1.0e-14, PETSC_DEFAULT, max_linear) == 0 &&
        VecCreateSeq(PETSC_COMM_SELF, total, &xr) == 0 &&
        VecCreateSeq(PETSC_COMM_SELF, total, &xi) == 0;
    if (!configured) {
        destroy_slepc_objects(&eps, &xr, &xi, &A, &B);
        return fail(
            problem,
            out_result,
            FrequencyDomainStatus::solve_error,
            "PA-E2 failed to configure SLEPc shift-invert descriptor eigensolver",
            "slepc_solver_configuration_failed");
    }

    PetscInt outer_iterations = 0;
    PetscInt converged = 0;
    const PetscErrorCode eps_solve_status = EPSSolve(eps);
    EPSConvergedReason eps_reason = EPS_CONVERGED_ITERATING;
    if (eps_solve_status != 0 ||
        EPSGetIterationNumber(eps, &outer_iterations) != 0 ||
        EPSGetConverged(eps, &converged) != 0 ||
        EPSGetConvergedReason(eps, &eps_reason) != 0) {
        destroy_slepc_objects(&eps, &xr, &xi, &A, &B);
        return fail(
            problem,
            out_result,
            FrequencyDomainStatus::solve_error,
            "PA-E2 SLEPc eigensolve failed",
            "slepc_solve_failed");
    }
    out_result->slepc_converged_reason_code = static_cast<int>(eps_reason);
    copy_message(
        out_result->slepc_converged_reason,
        sizeof(out_result->slepc_converged_reason),
        eps_reason > 0 ? "eps_converged" :
            eps_reason < 0 ? "eps_diverged" : "eps_iterating");
    if (eps_reason <= 0) {
        destroy_slepc_objects(&eps, &xr, &xi, &A, &B);
        return fail(
            problem,
            out_result,
            FrequencyDomainStatus::solve_error,
            "PA-E2 SLEPc did not report a converged eigensolve",
            "slepc_not_converged");
    }
    copy_message(out_result->stop_reason, sizeof(out_result->stop_reason), "converged");
    out_result->outer_iterations = static_cast<std::uint32_t>(std::max<PetscInt>(0, outer_iterations));
    out_result->converged_eigenpair_count = static_cast<std::uint32_t>(std::max<PetscInt>(0, converged));

    struct Candidate {
        PetscInt eigenpair_index = -1;
        double target_distance = 0.0;
        double lambda_real = 0.0;
        double lambda_imag = 0.0;
        double frequency_hz = 0.0;
        double omega_rad_s = 0.0;
        double slepc_residual = 0.0;
        std::vector<Complex> full_vector{};
    };
    bool saw_positive = false;
    std::vector<Candidate> candidates;
    candidates.reserve(static_cast<std::size_t>(std::max<std::uint32_t>(
        1u, problem.requested_mode_count)));
    for (PetscInt index = 0; index < converged; ++index) {
        PetscScalar kr = 0.0;
        PetscScalar ki = 0.0;
        PetscReal residual = 0.0;
        if (EPSGetEigenpair(eps, index, &kr, &ki, xr, xi) != 0 ||
            EPSComputeError(eps, index, EPS_ERROR_BACKWARD, &residual) != 0) {
            continue;
        }
        const double split_eigenvalue = petsc_eigenvalue_real_part(kr);
        const double split_eigenvalue_imag =
            petsc_eigenvalue_imaginary_part(kr, ki);
        if (!non_hermitian) {
            // The rotated real-scalar descriptor is mathematically real, but
            // SLEPc may return a tiny projected imaginary component.  Compare it
            // in the dimensionless scaled pencil, where the solver tolerance is
            // defined; comparing the unscaled rad/s value against 1e-10 would
            // reject harmless roundoff after the physical scaling.
            const double scaled_real_axis_tolerance = std::max(
                1.0e-8,
                10.0 * std::max(problem.residual_tolerance, 0.0));
            if (std::abs(split_eigenvalue_imag) >
                scaled_real_axis_tolerance * std::max(1.0, std::abs(split_eigenvalue))) {
                continue;
            }
        }
        // Recover lambda = -Gamma + i * omega from tau = omega / s + i * Gamma / s.
        double accepted_lambda_real = non_hermitian ? (-split_eigenvalue_imag * omega_scale) : 0.0;
        const double lambda_imag = split_eigenvalue * omega_scale;
        const ModeKinematics kinematics = map_eigenvalue(
            {accepted_lambda_real, lambda_imag},
            FrequencyDomainPhaseConvention::exp_i_omega_t);
        if (!select_positive_frequency_mode(
                kinematics,
                ZeroFrequencyModePolicy::exclude)) {
            continue;
        }
        saw_positive = true;
        if (requested_frequency_window &&
            (kinematics.frequency_hz < problem.frequency_min_hz ||
             kinematics.frequency_hz > problem.frequency_max_hz)) {
            continue;
        }
        const double slepc_accept_tol = non_hermitian
            ? std::max(1.0e-6, 100.0 * std::max(problem.residual_tolerance, 0.0))
            : problem.residual_tolerance;
        if (static_cast<double>(residual) > slepc_accept_tol) {
            continue;
        }

        std::vector<Complex> best_vector;
        double best_full_error = std::numeric_limits<double>::infinity();
        if (!non_hermitian) {
            best_vector = copy_real_split_eigenvector(xr, xi, base_total);
            if (best_vector.size() != static_cast<std::size_t>(base_total)) {
                continue;
            }
        } else {
            const double imag_signs[2] = {1.0, -1.0};
#if defined(PETSC_USE_COMPLEX)
            const int sign_attempts = 1;
#else
            const int sign_attempts = std::abs(split_eigenvalue_imag) > 0.0 ? 2 : 1;
#endif
            for (int attempt = 0; attempt < sign_attempts; ++attempt) {
                const double try_sign = imag_signs[attempt];
                std::vector<Complex> vec = copy_real_split_eigenvector_variant(
                    xr, xi, base_total, try_sign);
                if (vec.size() != static_cast<std::size_t>(base_total)) {
                    continue;
                }
                for (std::uint64_t row = problem.q_dof_count; row < base_total_u64; ++row) {
                    vec[static_cast<std::size_t>(row)] *= phi_column_scale;
                }
                if (!(complex_l2_norm(vec) > 0.0)) {
                    continue;
                }
                std::vector<double> vr(vec.size(), 0.0);
                std::vector<double> vi(vec.size(), 0.0);
                for (std::size_t c = 0; c < vec.size(); ++c) {
                    vr[c] = vec[c].real();
                    vi[c] = vec[c].imag();
                }
#if defined(PETSC_USE_COMPLEX)
                const double attempt_lambda_real = -split_eigenvalue_imag * omega_scale;
#else
                const double attempt_lambda_real = -try_sign * split_eigenvalue_imag * omega_scale;
#endif
                PoissonAirboxModalResidualMetrics check_metrics{};
                if (evaluate_poisson_airbox_modal_residuals(
                        problem,
                        vr.data(),
                        vi.data(),
                        static_cast<std::uint64_t>(vec.size()),
                        attempt_lambda_real,
                        lambda_imag,
                        static_cast<double>(residual),
                        &check_metrics) != FrequencyDomainStatus::ok) {
                    continue;
                }
                if (check_metrics.reconstructed_full_descriptor_backward_error < best_full_error) {
                    best_full_error = check_metrics.reconstructed_full_descriptor_backward_error;
                    accepted_lambda_real = attempt_lambda_real;
                    best_vector = std::move(vec);
                }
            }
            if (best_vector.size() != static_cast<std::size_t>(base_total) ||
                best_full_error > problem.residual_tolerance) {
                continue;
            }
            bool duplicate = false;
            const double norm_best = complex_l2_norm(best_vector);
            for (const Candidate &prev : candidates) {
                if (std::abs(prev.frequency_hz - kinematics.frequency_hz) <=
                        1.0e-6 * std::max(1.0, prev.frequency_hz) &&
                    std::abs(prev.lambda_real - accepted_lambda_real) <=
                        1.0e-6 * std::max(1.0, kinematics.omega_rad_s)) {
                    const double norm_prev = complex_l2_norm(prev.full_vector);
                    if (norm_prev > 0.0 && norm_best > 0.0) {
                        Complex dot{};
                        for (std::size_t k = 0; k < best_vector.size(); ++k) {
                            dot += std::conj(prev.full_vector[k]) * best_vector[k];
                        }
                        if (std::abs(dot) / (norm_prev * norm_best) > 0.999) {
                            duplicate = true;
                            break;
                        }
                    }
                }
            }
            if (duplicate) {
                continue;
            }
        }
        candidates.push_back(Candidate{
            index,
            std::abs(kinematics.omega_rad_s - target_omega),
            accepted_lambda_real,
            lambda_imag,
            kinematics.frequency_hz,
            kinematics.omega_rad_s,
            static_cast<double>(residual),
            std::move(best_vector)});
    }
    destroy_slepc_objects(&eps, &xr, &xi, &A, &B);

    std::sort(
        candidates.begin(),
        candidates.end(),
        [requested_frequency_window](const Candidate &left, const Candidate &right) {
            if (requested_frequency_window) {
                if (left.frequency_hz != right.frequency_hz) {
                    return left.frequency_hz < right.frequency_hz;
                }
                return left.eigenpair_index < right.eigenpair_index;
            }
            if (left.target_distance != right.target_distance) {
                return left.target_distance < right.target_distance;
            }
            return left.frequency_hz < right.frequency_hz;
        });

    struct AcceptedCandidate {
        Candidate candidate{};
        PoissonAirboxModalResidualMetrics metrics{};
    };
    std::vector<AcceptedCandidate> accepted_candidates;
    accepted_candidates.reserve(candidates.size());
    const std::size_t requested_mode_count = static_cast<std::size_t>(std::max<std::uint32_t>(
        1u, problem.requested_mode_count));
    for (Candidate &candidate : candidates) {
        std::vector<double> vector_real(candidate.full_vector.size(), 0.0);
        std::vector<double> vector_imag(candidate.full_vector.size(), 0.0);
        for (std::size_t component = 0; component < candidate.full_vector.size(); ++component) {
            vector_real[component] = candidate.full_vector[component].real();
            vector_imag[component] = candidate.full_vector[component].imag();
        }
        PoissonAirboxModalResidualMetrics metrics{};
        if (evaluate_poisson_airbox_modal_residuals(
                problem,
                vector_real.data(),
                vector_imag.data(),
                static_cast<std::uint64_t>(candidate.full_vector.size()),
                candidate.lambda_real,
                candidate.lambda_imag,
                candidate.slepc_residual,
                &metrics) != FrequencyDomainStatus::ok ||
            metrics.reconstructed_full_descriptor_backward_error > problem.residual_tolerance) {
            continue;
        }
        // Collapse real-split J-copies (q and i*q represent the same physical
        // complex eigenmode) using magnetic tangent-block overlap.
        const std::size_t q_len = static_cast<std::size_t>(problem.q_dof_count);
        bool is_j_duplicate = false;
        for (const AcceptedCandidate &existing : accepted_candidates) {
            const double freq_tol = std::max(
                1.0,
                1.0e-8 * std::max(std::abs(existing.candidate.frequency_hz),
                                  std::abs(candidate.frequency_hz)));
            if (std::abs(existing.candidate.frequency_hz - candidate.frequency_hz) > freq_tol) {
                continue;
            }
            Complex overlap{0.0, 0.0};
            double norm_a_sq = 0.0;
            double norm_b_sq = 0.0;
            for (std::size_t idx = 0u; idx < q_len; ++idx) {
                overlap += std::conj(existing.candidate.full_vector[idx]) *
                    candidate.full_vector[idx];
                norm_a_sq += std::norm(existing.candidate.full_vector[idx]);
                norm_b_sq += std::norm(candidate.full_vector[idx]);
            }
            const double denom = std::sqrt(norm_a_sq * norm_b_sq);
            if (denom > 0.0 && (std::abs(overlap) / denom) >= 0.90) {
                is_j_duplicate = true;
                break;
            }
        }
        if (is_j_duplicate) {
            continue;
        }
        accepted_candidates.push_back(AcceptedCandidate{std::move(candidate), metrics});
        if (accepted_candidates.size() >= requested_mode_count) {
            break;
        }
    }

    if (accepted_candidates.empty()) {
        return fail(
            problem,
            out_result,
            FrequencyDomainStatus::solve_error,
            saw_positive ? "PA-E2 found no accepted positive-frequency mode within residual tolerance" :
                "PA-E2 found no positive-frequency mode",
            saw_positive ? "no_accepted_positive_frequency_mode" : "no_positive_frequency_eigenpair");
    }

    const AcceptedCandidate &selected = accepted_candidates.front();
    out_result->accepted_modes.clear();
    out_result->accepted_modes.reserve(accepted_candidates.size());
    for (const AcceptedCandidate &accepted : accepted_candidates) {
        const ModeKinematics mode_kinematics = map_eigenvalue(
            {accepted.candidate.lambda_real, accepted.candidate.lambda_imag},
            FrequencyDomainPhaseConvention::exp_i_omega_t);
        PoissonAirboxModalEigenResult::AcceptedMode mode{};
        mode.eigenpair_index = static_cast<std::uint32_t>(accepted.candidate.eigenpair_index);
        mode.eigenvalue_real = accepted.candidate.lambda_real;
        mode.eigenvalue_imag = accepted.candidate.lambda_imag;
        mode.omega_rad_s = mode_kinematics.omega_rad_s;
        mode.frequency_hz = mode_kinematics.frequency_hz;
        mode.slepc_reported_backward_error = accepted.candidate.slepc_residual;
        mode.full_residual_reconstruction_relative_error =
            accepted.metrics.reconstructed_full_descriptor_backward_error;
        mode.relative_residual = mode.full_residual_reconstruction_relative_error;
        mode.magnetic_block_backward_error = accepted.metrics.magnetic_block_backward_error;
        mode.poisson_block_backward_error = accepted.metrics.poisson_block_backward_error;
        mode.gauge_constraint_backward_error = accepted.metrics.gauge_constraint_backward_error;
        mode.magnetic_residual_l2 = accepted.metrics.magnetic_residual_l2;
        mode.poisson_residual_l2 = accepted.metrics.poisson_residual_l2;
        mode.gauge_residual_abs = accepted.metrics.gauge_residual_abs;
        mode.gauge_mean_abs = accepted.metrics.gauge_mean_abs;
        mode.full_vector = accepted.candidate.full_vector;
        out_result->accepted_modes.push_back(std::move(mode));
    }

    out_result->accepted_mode_count = static_cast<std::uint32_t>(out_result->accepted_modes.size());
    out_result->selected_eigenpair_index = static_cast<std::uint32_t>(selected.candidate.eigenpair_index);
    out_result->positive_frequency_branch_found = true;
    out_result->eigenvalue_real = selected.candidate.lambda_real;
    out_result->eigenvalue_imag = selected.candidate.lambda_imag;
    const ModeKinematics selected_kinematics = map_eigenvalue(
        {selected.candidate.lambda_real, selected.candidate.lambda_imag},
        FrequencyDomainPhaseConvention::exp_i_omega_t);
    out_result->omega_rad_s = selected_kinematics.omega_rad_s;
    out_result->frequency_hz = selected_kinematics.frequency_hz;
    out_result->gauge_augmented = uses_mean_zero_gauge(problem);

    const FrequencyDomainStatus certification_status =
        apply_poisson_airbox_modal_residual_certification(
            selected.metrics,
            problem.residual_tolerance,
            out_result);
    if (certification_status == FrequencyDomainStatus::operator_error) {
        return fail(
            problem,
            out_result,
            FrequencyDomainStatus::operator_error,
            "PA-E2 residual metrics are non-finite or internally inconsistent",
            "poisson_airbox_eigen_invalid_residual_metrics");
    }
    if (problem.expected_reference_frequency_hz > 0.0) {
        out_result->relative_reference_frequency_error =
            std::abs(out_result->frequency_hz - problem.expected_reference_frequency_hz) /
            problem.expected_reference_frequency_hz;
    }
    out_result->reference_frequency_certified =
        problem.expected_reference_frequency_hz <= 0.0 ||
        out_result->relative_reference_frequency_error <= 1.0e-10;

    // An analytical Kittel value is an optional postsolve comparison only.
    // It must never select a mode or turn a physically certified descriptor
    // solve into a failure; independent validation owns that comparison.
    if (!out_result->full_residual_certified) {
        return fail(
            problem,
            out_result,
            FrequencyDomainStatus::solve_error,
            "PA-E2 full descriptor residual reconstruction failed certification",
            "poisson_airbox_eigen_full_residual_not_certified");
    }

    out_result->status = FrequencyDomainStatus::ok;
    copy_message(out_result->error_message, sizeof(out_result->error_message), "");
    write_diagnostics_json(problem, *out_result, "ok", "", out_result);
    return FrequencyDomainStatus::ok;
#endif
}

} // namespace fullmag::fem::frequency_domain

extern "C" {

int32_t fullmag_fem_modal_mtj_extension_v1_validate(
    const FullmagFemModalMtjExtensionV1 *extension,
    uint32_t term_presence_mask,
    uint64_t node_count,
    uint64_t element_count,
    char *out_error_message,
    uint64_t out_error_message_capacity)
{
    if (out_error_message != nullptr && out_error_message_capacity > 0u) {
        out_error_message[0] = '\0';
    }
    if (extension == nullptr) {
        if (out_error_message != nullptr && out_error_message_capacity > 0u) {
            std::strncpy(out_error_message,
                         "FullmagFemModalMtjExtensionV1 pointer is null",
                         static_cast<std::size_t>(out_error_message_capacity - 1u));
            out_error_message[out_error_message_capacity - 1u] = '\0';
        }
        return static_cast<int32_t>(
            fullmag::fem::frequency_domain::FrequencyDomainStatus::validation_error);
    }
    char error_buf[256]{};
    const auto status = fullmag::fem::frequency_domain::validate_modal_mtj_extension_v1(
        *extension, term_presence_mask, node_count, element_count, error_buf);
    if (out_error_message != nullptr && out_error_message_capacity > 0u) {
        std::strncpy(out_error_message, error_buf,
                     static_cast<std::size_t>(out_error_message_capacity - 1u));
        out_error_message[out_error_message_capacity - 1u] = '\0';
    }
    return static_cast<int32_t>(status);
}

int32_t fullmag_fem_modal_mtj_shared_domain_solve_v1(
    const FullmagFemModalMtjSolveRequestV1 *request,
    FullmagFemModalMtjSolveResultV1 *out_result)
{
    using fullmag::fem::frequency_domain::FrequencyDomainStatus;

    if (out_result == nullptr) {
        return static_cast<int32_t>(FrequencyDomainStatus::validation_error);
    }
    *out_result = FullmagFemModalMtjSolveResultV1{};
    out_result->prefix.abi_version = FULLMAG_MTJ_ABI_V1;
    out_result->prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
    out_result->prefix.struct_size = sizeof(FullmagFemModalMtjSolveResultV1);
    out_result->status = static_cast<int32_t>(FrequencyDomainStatus::validation_error);
    const auto write_mtj_error = [&](FrequencyDomainStatus st, const char *msg, const char *reason) {
        out_result->status = static_cast<int32_t>(st);
        std::strncpy(out_result->error_message, msg != nullptr ? msg : "",
                     sizeof(out_result->error_message) - 1u);
        std::strncpy(out_result->stop_reason, reason != nullptr ? reason : "",
                     sizeof(out_result->stop_reason) - 1u);
        std::snprintf(
            out_result->diagnostics_json,
            sizeof(out_result->diagnostics_json),
            "{\"status\":\"%s\",\"reason\":\"%s\",\"is_non_hermitian\":%u,"
            "\"used_cudss_mtype_general\":%u,\"used_cudss_mtype_hermitian\":%u,"
            "\"cudss_matrix_type_code\":%u,\"cudss_matrix_view_code\":%u,"
            "\"cpu_fallback_used\":%u,\"cpu_fallback\":\"%s\",\"fallback_used\":%s}",
            st == FrequencyDomainStatus::ok ? "ok" : "error",
            reason != nullptr ? reason : "",
            out_result->is_non_hermitian,
            out_result->used_cudss_mtype_general,
            out_result->used_cudss_mtype_hermitian,
            out_result->cudss_matrix_type_code,
            out_result->cudss_matrix_view_code,
            out_result->cpu_fallback_used,
            request != nullptr && request->execution_target == FULLMAG_FEM_MODAL_MTJ_EXECUTION_GPU
                ? "disabled"
                : (out_result->cpu_fallback_used ? "used" : "not_needed"),
            out_result->cpu_fallback_used ? "true" : "false");
        return out_result->status;
    };

#if !FULLMAG_HAS_MFEM_STACK
    return write_mtj_error(
        FrequencyDomainStatus::unavailable,
        "MTJ shared-domain modal solver requires FULLMAG_HAS_MFEM_STACK=1",
        "mfem_stack_unavailable");
#else
    using fullmag::fem::frequency_domain::CanonicalDigestBuilder;
    using fullmag::fem::frequency_domain::PoissonAirboxEigenBlockProblem;
    using fullmag::fem::frequency_domain::PoissonAirboxModalEigenResult;
    using fullmag::fem::frequency_domain::PoissonAirboxSharedDomainAssemblyResult;
    using fullmag::fem::frequency_domain::assemble_poisson_airbox_shared_domain_payload;
    using fullmag::fem::frequency_domain::kPoissonAirboxEigenBlockProblemAbiVersion;
    using fullmag::fem::frequency_domain::solve_poisson_airbox_modal_eigen_cpu_slepc;

    if (request == nullptr ||
        request->prefix.abi_version != FULLMAG_MTJ_ABI_V1 ||
        request->prefix.struct_version != FULLMAG_MTJ_STRUCT_VERSION_V1 ||
        request->prefix.struct_size < FULLMAG_FEM_MODAL_MTJ_SOLVE_REQUEST_V1_MIN_SIZE ||
        request->prefix.reserved_flags != 0u ||
        (request->prefix.required_features & ~FULLMAG_MTJ_KNOWN_FEATURES_V1) != 0u ||
        request->prefix.reserved0 != 0u ||
        request->shared_domain_payload == nullptr ||
        request->shared_domain_payload->linearization_descriptor == nullptr) {
        return write_mtj_error(
            FrequencyDomainStatus::validation_error,
            "Invalid FullmagFemModalMtjSolveRequestV1 header or null shared-domain payload",
            "mtj_solve_v1_invalid_request");
    }
    if (request->execution_target != FULLMAG_FEM_MODAL_MTJ_EXECUTION_AUTO &&
        request->execution_target != FULLMAG_FEM_MODAL_MTJ_EXECUTION_CPU &&
        request->execution_target != FULLMAG_FEM_MODAL_MTJ_EXECUTION_GPU) {
        return write_mtj_error(
            FrequencyDomainStatus::validation_error,
            "Unknown FullmagFemModalMtjSolveRequestV1 execution_target",
            "mtj_solve_v1_invalid_execution_target");
    }
    if (!std::isfinite(request->alpha_uniform) || request->alpha_uniform < 0.0 ||
        !std::isfinite(request->gamma0_m_per_a_s) || !(request->gamma0_m_per_a_s > 0.0) ||
        !std::isfinite(request->mu0_t_m_a) || !(request->mu0_t_m_a > 0.0)) {
        return write_mtj_error(
            FrequencyDomainStatus::validation_error,
            "Invalid gyromagnetic, permeability, or damping constants in MTJ modal request",
            "mtj_solve_v1_invalid_constants");
    }

    const FullmagFemModalSharedDomainPayload &base_payload = *request->shared_domain_payload;
    constexpr double kSiMu0 = 1.256637061435917295385e-6;
    if (std::abs(request->gamma0_m_per_a_s - base_payload.gamma0_m_per_a_s) >
            1.0e-12 * std::max(1.0, std::abs(base_payload.gamma0_m_per_a_s)) ||
        std::abs(request->mu0_t_m_a - kSiMu0) > 1.0e-12 * kSiMu0) {
        return write_mtj_error(
            FrequencyDomainStatus::validation_error,
            "MTJ solve request gamma0 or mu0 diverges from shared-domain payload or SI permeability",
            "mtj_solve_v1_constants_mismatch");
    }
    FullmagFemModalSharedDomainPayload effective_payload = base_payload;
    FullmagFemModalLinearizationDescriptor effective_descriptor =
        *base_payload.linearization_descriptor;
    std::vector<double> synthesized_alpha_per_node;
    FullmagFemModalMtjExtensionV1 effective_mtj_ext{};
    std::string synthesized_ext_digest;
    const FullmagFemModalMtjExtensionV1 *effective_mtj_ptr = request->mtj_extension;

    if (request->include_gilbert_damping != 0) {
        if (effective_descriptor.alpha_per_node == nullptr) {
            synthesized_alpha_per_node.assign(
                static_cast<std::size_t>(effective_descriptor.node_count),
                request->alpha_uniform);
            effective_descriptor.alpha_per_node = synthesized_alpha_per_node.data();
            effective_descriptor.alpha_per_node_count =
                static_cast<std::uint64_t>(synthesized_alpha_per_node.size());
            effective_payload.linearization_descriptor = &effective_descriptor;
        }
        if (effective_mtj_ptr != nullptr) {
            effective_mtj_ext = *effective_mtj_ptr;
            effective_mtj_ext.mtj_flags |=
                FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_GILBERT_DAMPING |
                FULLMAG_FEM_MODAL_MTJ_FLAG_NON_HERMITIAN;
        } else {
            effective_mtj_ext.prefix.abi_version = FULLMAG_MTJ_ABI_V1;
            effective_mtj_ext.prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
            effective_mtj_ext.prefix.struct_size = sizeof(FullmagFemModalMtjExtensionV1);
            effective_mtj_ext.schema_version = FULLMAG_FEM_MODAL_MTJ_EXTENSION_V1_SCHEMA;
            CanonicalDigestBuilder d("mtj_modal_extension_gilbert_synth.v1");
            d.add_double("alpha_uniform", request->alpha_uniform);
            d.add_u64("node_count", effective_descriptor.node_count);
            synthesized_ext_digest = d.sha256_hex();
            effective_mtj_ext.mtj_extension_digest = synthesized_ext_digest.c_str();
            effective_mtj_ext.mtj_flags =
                FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_GILBERT_DAMPING |
                FULLMAG_FEM_MODAL_MTJ_FLAG_NON_HERMITIAN;
        }
        effective_mtj_ptr = &effective_mtj_ext;
    }

    PoissonAirboxSharedDomainAssemblyResult assembly{};
    const FrequencyDomainStatus assembly_status = assemble_poisson_airbox_shared_domain_payload(
        effective_payload,
        &assembly,
        nullptr,
        0u,
        nullptr,
        nullptr,
        true,
        effective_mtj_ptr);
    if (assembly_status != FrequencyDomainStatus::ok ||
        assembly.status != FrequencyDomainStatus::ok) {
        return write_mtj_error(
            assembly_status != FrequencyDomainStatus::ok ? assembly_status : assembly.status,
            assembly.error_message,
            "mtj_solve_v1_assembly_failed");
    }

    PoissonAirboxEigenBlockProblem problem{};
    problem.abi_version = kPoissonAirboxEigenBlockProblemAbiVersion;
    problem.struct_size = sizeof(PoissonAirboxEigenBlockProblem);
    problem.q_dof_count = assembly.q_dof_count;
    problem.phi_dof_count = assembly.phi_dof_count;
    problem.A_qq = assembly.a_qq.view();
    problem.A_qphi = assembly.a_qphi.view();
    problem.A_phiq = assembly.a_phiq.view();
    problem.A_phiphi = assembly.p.view();
    problem.B_qq = assembly.b_qq.view();
    if (!assembly.phi_mean_weights.empty()) {
        problem.phi_mean_weights = assembly.phi_mean_weights.data();
        problem.phi_mean_weights_count =
            static_cast<std::uint64_t>(assembly.phi_mean_weights.size());
    }
    problem.k0_demag_probe = &assembly.k0_demag_probe;
    problem.target_kind =
        request->target_kind != nullptr ? request->target_kind : "nearest_frequency";
    problem.target_frequency_hz = request->target_frequency_hz;
    problem.frequency_min_hz = request->frequency_min_hz;
    problem.frequency_max_hz = request->frequency_max_hz;
    problem.residual_tolerance =
        request->residual_tolerance > 0.0 ? request->residual_tolerance : 1.0e-10;
    problem.requested_mode_count = std::max<std::uint32_t>(1u, request->requested_mode_count);
    problem.max_outer_iterations = request->max_outer_iterations > 0
        ? static_cast<std::uint32_t>(request->max_outer_iterations)
        : 64u;
    problem.max_linear_iterations = request->max_linear_iterations > 0
        ? static_cast<std::uint32_t>(request->max_linear_iterations)
        : 128u;
    problem.outer_boundary_kind = assembly.boundary_kind;
    problem.robin_beta = effective_payload.robin_beta;
    problem.gauge_policy = assembly.gauge_policy;
    problem.gauge_reason = std::strcmp(assembly.gauge_policy, "mean_zero_augmented") == 0
        ? "pure_neumann_nullspace"
        : "coercive_outer_boundary";
    problem.assembly_kind = "mfem_weak_form_shared_domain";
    problem.demag_kind = (effective_payload.magnetic_pair_count == 0u &&
                          effective_payload.airbox_pair_count == 0u)
        ? "open_airbox_k0"
        : "periodic_airbox_k0";
    problem.phasor_convention = "exp_plus_i_omega_t";
    problem.eigenvalue_convention = "lambda_imag_positive_frequency";
    problem.periodic_mesh_certificate_schema = effective_payload.mesh_certificate_schema;
    problem.magnetic_pair_count = effective_payload.magnetic_pair_count;
    problem.airbox_pair_count = effective_payload.airbox_pair_count;
    problem.mesh_generation_identity = effective_payload.mesh_certificate_digest;
    problem.equilibrium_digest = effective_payload.equilibrium_digest;
    problem.bias_field_sample_signature = effective_payload.bias_field_sample_signature;
    problem.boundary_gauge_digest = effective_payload.boundary_gauge_digest;
    problem.operator_input_digest = assembly.operator_digest;
    problem.k0_only = true;
    const bool is_non_hermitian = assembly.non_hermitian ||
        (request->include_gilbert_damping != 0);
    problem.alpha_zero_required = !is_non_hermitian;
    problem.symmetric_mesh_certificate_required = true;
    problem.periodic_mesh_certificate_required = true;
    problem.real_fem_blocks = true;
    problem.production_shared_domain = true;
    problem.require_cudss_general =
        effective_mtj_ptr != nullptr &&
        (effective_mtj_ptr->mtj_flags & FULLMAG_FEM_MODAL_MTJ_FLAG_REQUIRE_CUDSS_GENERAL) != 0u;
    out_result->is_non_hermitian = is_non_hermitian ? 1u : 0u;
    out_result->q_dof_count = assembly.q_dof_count;
    out_result->phi_dof_count = assembly.phi_dof_count;

    std::unique_ptr<PoissonAirboxModalEigenResult> eigen_result_storage(
        new (std::nothrow) PoissonAirboxModalEigenResult{});
    if (!eigen_result_storage) {
        return write_mtj_error(
            FrequencyDomainStatus::operator_error,
            "failed to allocate modal eigen result",
            "mtj_solve_v1_oom");
    }
    PoissonAirboxModalEigenResult &eigen_result = *eigen_result_storage;
    FrequencyDomainStatus solve_status = FrequencyDomainStatus::unavailable;
    bool attempted_gpu = false;
    bool solved_on_gpu = false;
    if (request->execution_target == FULLMAG_FEM_MODAL_MTJ_EXECUTION_GPU ||
        request->execution_target == FULLMAG_FEM_MODAL_MTJ_EXECUTION_AUTO) {
        attempted_gpu = true;
#if FULLMAG_HAS_CUDA_RUNTIME && FULLMAG_FEM_WITH_SLEPC
        problem.solver_adapter = "k0_poisson_airbox_gpu_petsc_slepc";
#if FULLMAG_FEM_CUDSS_SHIFT_ENABLED
        if (!is_non_hermitian && !problem.require_cudss_general) {
            solve_status = fullmag::fem::frequency_domain::solve_poisson_airbox_modal_eigen_gpu_augmented_robin(
                problem, request->mu0_t_m_a, &eigen_result);
        } else {
            solve_status = fullmag::fem::frequency_domain::solve_poisson_airbox_modal_eigen_gpu_petsc_slepc(
                problem, &eigen_result);
        }
#else
        solve_status = fullmag::fem::frequency_domain::solve_poisson_airbox_modal_eigen_gpu_petsc_slepc(
            problem, &eigen_result);
#endif
        out_result->cudss_matrix_type_code = eigen_result.cudss_matrix_type_code;
        out_result->cudss_matrix_view_code = eigen_result.cudss_matrix_view_code;
        out_result->used_cudss_mtype_general =
            eigen_result.cudss_matrix_type_code == FULLMAG_FEM_CUDSS_MTYPE_GENERAL ? 1u : 0u;
        out_result->used_cudss_mtype_hermitian =
            eigen_result.cudss_matrix_type_code == FULLMAG_FEM_CUDSS_MTYPE_HERMITIAN ? 1u : 0u;
        if (solve_status == FrequencyDomainStatus::ok) {
            solved_on_gpu = true;
        }
#else
        solve_status = FrequencyDomainStatus::unavailable;
        std::strncpy(
            eigen_result.error_message,
            "GPU modal eigensolver requires FULLMAG_HAS_CUDA_RUNTIME && FULLMAG_FEM_WITH_SLEPC",
            sizeof(eigen_result.error_message) - 1u);
        std::strncpy(
            eigen_result.stop_reason,
            "gpu_modal_slepc_unavailable",
            sizeof(eigen_result.stop_reason) - 1u);
#endif
        if (request->execution_target == FULLMAG_FEM_MODAL_MTJ_EXECUTION_GPU &&
            solve_status != FrequencyDomainStatus::ok) {
            out_result->cpu_fallback_used = 0u;
            std::strncpy(out_result->solver_adapter, "k0_poisson_airbox_gpu_petsc_slepc",
                         sizeof(out_result->solver_adapter) - 1u);
            return write_mtj_error(
                solve_status,
                eigen_result.error_message,
                eigen_result.stop_reason[0] != '\0'
                    ? eigen_result.stop_reason
                    : "mtj_gpu_solve_failed_no_cpu_fallback");
        }
    }

    if (!solved_on_gpu) {
        if (attempted_gpu && request->execution_target == FULLMAG_FEM_MODAL_MTJ_EXECUTION_AUTO &&
            solve_status != FrequencyDomainStatus::unavailable) {
            out_result->cpu_fallback_used = 0u;
            std::strncpy(out_result->solver_adapter, "k0_poisson_airbox_gpu_petsc_slepc",
                         sizeof(out_result->solver_adapter) - 1u);
            return write_mtj_error(solve_status, eigen_result.error_message, eigen_result.stop_reason);
        }
        if (attempted_gpu && request->execution_target == FULLMAG_FEM_MODAL_MTJ_EXECUTION_AUTO) {
            out_result->cpu_fallback_used = 1u;
        }
        out_result->cudss_matrix_type_code = FULLMAG_FEM_CUDSS_MTYPE_NONE;
        out_result->cudss_matrix_view_code = FULLMAG_FEM_CUDSS_MVIEW_NONE;
        out_result->used_cudss_mtype_general = 0u;
        out_result->used_cudss_mtype_hermitian = 0u;
        fullmag::fem::frequency_domain::reset_modal_eigen_result_in_place(&eigen_result);
        problem.solver_adapter = is_non_hermitian
            ? "k0_poisson_airbox_cpu_full_coupled_slepc"
            : "k0_poisson_airbox_cpu_schur_slepc";
        solve_status = solve_poisson_airbox_modal_eigen_cpu_slepc(problem, &eigen_result);
    }

    std::strncpy(out_result->solver_adapter, problem.solver_adapter,
                 sizeof(out_result->solver_adapter) - 1u);
    std::strncpy(out_result->stop_reason, eigen_result.stop_reason,
                 sizeof(out_result->stop_reason) - 1u);
    if (solve_status != FrequencyDomainStatus::ok || eigen_result.accepted_modes.empty()) {
        return write_mtj_error(
            solve_status != FrequencyDomainStatus::ok
                ? solve_status
                : FrequencyDomainStatus::solve_error,
            eigen_result.error_message,
            eigen_result.stop_reason);
    }

    const std::size_t n_modes = eigen_result.accepted_modes.size();
    out_result->accepted_mode_count = static_cast<std::uint32_t>(n_modes);
    out_result->relative_residual = eigen_result.eigen_residual_relative;
    out_result->magnetic_block_backward_error = eigen_result.magnetic_block_backward_error;
    out_result->poisson_block_backward_error = eigen_result.poisson_block_backward_error;
    out_result->slepc_reported_backward_error = eigen_result.slepc_reported_backward_error;
    out_result->eigenvalue_real_per_s = new double[n_modes]{};
    out_result->eigenvalue_imag_rad_per_s = new double[n_modes]{};
    out_result->omega_rad_s = new double[n_modes]{};
    out_result->frequency_hz = new double[n_modes]{};
    out_result->decay_rate_per_s = new double[n_modes]{};
    out_result->mode_relative_residuals = new double[n_modes]{};
    if (request->export_eigenvectors != 0 && assembly.q_dof_count > 0u) {
        const std::uint64_t len = 2u * assembly.q_dof_count * static_cast<std::uint64_t>(n_modes);
        out_result->mode_q_real_imag = new double[static_cast<std::size_t>(len)]{};
        out_result->mode_q_real_imag_len = len;
    }
    for (std::size_t m = 0u; m < n_modes; ++m) {
        const auto &mode = eigen_result.accepted_modes[m];
        out_result->eigenvalue_real_per_s[m] = mode.eigenvalue_real;
        out_result->eigenvalue_imag_rad_per_s[m] = mode.eigenvalue_imag;
        out_result->omega_rad_s[m] = mode.omega_rad_s;
        out_result->frequency_hz[m] = mode.frequency_hz;
        out_result->decay_rate_per_s[m] = -mode.eigenvalue_real;
        out_result->mode_relative_residuals[m] = mode.relative_residual;
        if (out_result->mode_q_real_imag != nullptr) {
            const std::size_t base = m * static_cast<std::size_t>(2u * assembly.q_dof_count);
            for (std::size_t k = 0u; k < static_cast<std::size_t>(assembly.q_dof_count); ++k) {
                if (k < mode.full_vector.size()) {
                    out_result->mode_q_real_imag[base + 2u * k] = mode.full_vector[k].real();
                    out_result->mode_q_real_imag[base + 2u * k + 1u] = mode.full_vector[k].imag();
                }
            }
        }
    }
    return write_mtj_error(FrequencyDomainStatus::ok, "", eigen_result.stop_reason);
#endif
}

void fullmag_fem_modal_mtj_result_v1_destroy(FullmagFemModalMtjSolveResultV1 *result)
{
    if (result == nullptr) {
        return;
    }
    delete[] result->eigenvalue_real_per_s;
    delete[] result->eigenvalue_imag_rad_per_s;
    delete[] result->omega_rad_s;
    delete[] result->frequency_hz;
    delete[] result->decay_rate_per_s;
    delete[] result->mode_relative_residuals;
    delete[] result->mode_q_real_imag;
    *result = FullmagFemModalMtjSolveResultV1{};
}

} // extern "C"
