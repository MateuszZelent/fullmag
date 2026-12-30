#include "cpu/frequency_domain/modal/floquet_modal_solver.hpp"
#include "cpu/frequency_domain/operators/poisson_airbox_shared_domain.hpp"
#include "cpu/frequency_domain/floquet_k_classification.hpp"
#include "core/petsc_slepc_runtime.hpp"
#include "fem_common.hpp"
#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

#include <algorithm>
#include <array>
#include <cmath>
#include <complex>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <mutex>
#include <string>
#include <tuple>
#include <utility>
#include <vector>

#ifndef FULLMAG_FEM_WITH_SLEPC
#define FULLMAG_FEM_WITH_SLEPC 0
#endif

#if FULLMAG_FEM_WITH_SLEPC
#include <petscksp.h>
#include <slepceps.h>
#include "cpu/frequency_domain/modal/shifted_ksp_true_convergence.hpp"
#endif

namespace fd = fullmag::fem::frequency_domain;

namespace {

void check(bool condition, const char *message)
{
    if (!condition) {
        std::fprintf(stderr, "FAIL: %s\n", message);
        std::exit(1);
    }
}

#if FULLMAG_FEM_WITH_SLEPC
struct CancelAfterPolls {
    int poll_count = 0;
    int cancel_on_poll = 3;
};

struct CancelOnceOnPoll {
    int poll_count = 0;
    int cancel_on_poll = 3;
    bool fired = false;
};

int cancel_after_polls(void *raw_context)
{
    if (raw_context == nullptr) {
        return 0;
    }
    auto *context = static_cast<CancelAfterPolls *>(raw_context);
    ++context->poll_count;
    return context->poll_count >= context->cancel_on_poll ? 1 : 0;
}

int cancel_once_on_poll(void *raw_context)
{
    if (raw_context == nullptr) {
        return 0;
    }
    auto *context = static_cast<CancelOnceOnPoll *>(raw_context);
    ++context->poll_count;
    if (!context->fired && context->poll_count == context->cancel_on_poll) {
        context->fired = true;
        return 1;
    }
    return 0;
}
#endif

void cleanup_and_cancellation_gates_fail_closed()
{
    check(fd::detail::floquet_eps_cleanup_allows_refill(true, false),
          "refill is allowed after complete teardown with no live EPS handle");
    check(!fd::detail::floquet_eps_cleanup_allows_refill(false, false),
          "a failed teardown cannot authorize another EPS attempt");
    check(!fd::detail::floquet_eps_cleanup_allows_refill(true, true),
          "a live EPS handle cannot be overwritten by another EPS attempt");
    check(!fd::detail::floquet_eps_cleanup_allows_refill(false, true),
          "a failed teardown with a live EPS handle is terminal");

    check(!fd::detail::floquet_cancellation_is_observed(false, false, false),
          "an unrequested cancellation remains clear");
    check(fd::detail::floquet_cancellation_is_observed(false, false, true),
          "a one-shot cancellation callback is observed when requested");
    check(fd::detail::floquet_cancellation_is_observed(true, false, false),
          "a one-shot post-solve cancellation remains sticky after the callback clears");
    check(fd::detail::floquet_cancellation_is_observed(false, true, false),
          "an EPS stopping-callback cancellation remains observed after solve");
}

void candidate_diagnostic_transaction_and_completeness_fail_closed()
{
#if FULLMAG_FEM_WITH_SLEPC
    using Comparison =
        fd::FloquetShiftedKspFailureProbe::CandidateOperatorDiagnostic::
            ShiftedLuPolicyComparison;
    using Outcome =
        fd::FloquetShiftedKspFailureProbe::CandidateOperatorDiagnostic::
            ShiftedLuPolicyOutcome;

    int push_calls = 0;
    int capture_calls = 0;
    int pop_calls = 0;
    const auto push_failure =
        fd::detail::run_floquet_candidate_diagnostic_capture_transaction(
            [&]() {
                ++push_calls;
                return PETSC_ERR_LIB;
            },
            [&]() {
                ++capture_calls;
                return PETSC_SUCCESS;
            },
            [&]() {
                ++pop_calls;
                return PETSC_SUCCESS;
            });
    check(push_calls == 1 && capture_calls == 0 && pop_calls == 0 &&
              push_failure.push_error == PETSC_ERR_LIB &&
              push_failure.fatal_error == PETSC_ERR_LIB,
          "a failed production-handler push returns before capture queries or handler pop");
    check(fd::detail::floquet_live_pc_capture_fatal_error(push_failure) ==
              PETSC_ERR_LIB,
          "live-PC transaction preserves a failed handler push as fatal");

    capture_calls = 0;
    pop_calls = 0;
    const auto measurement_failure =
        fd::detail::run_floquet_candidate_diagnostic_capture_transaction(
            []() { return PETSC_SUCCESS; },
            [&]() {
                ++capture_calls;
                return PETSC_ERR_FP;
            },
            [&]() {
                ++pop_calls;
                return PETSC_SUCCESS;
            });
    check(capture_calls == 1 && pop_calls == 1 &&
              measurement_failure.capture_error == PETSC_ERR_FP &&
              measurement_failure.fatal_error == PETSC_SUCCESS,
          "ordinary optional measurement failure still restores the error handler");

    int live_pc_apply_calls = 0;
    int live_pc_pmat_mult_calls = 0;
    int live_pc_repeat_apply_calls = 0;
    int live_pc_candidate_admissions = 0;
    int live_pc_pop_calls = 0;
    const auto live_pc_apply_failure =
        fd::detail::run_floquet_candidate_diagnostic_capture_transaction(
            []() { return PETSC_SUCCESS; },
            [&]() {
                ++live_pc_apply_calls;
                const PetscErrorCode apply_error = PETSC_ERR_LIB;
                if (apply_error != PETSC_SUCCESS) {
                    return apply_error;
                }
                ++live_pc_pmat_mult_calls;
                ++live_pc_repeat_apply_calls;
                ++live_pc_candidate_admissions;
                return PETSC_SUCCESS;
            },
            [&]() {
                ++live_pc_pop_calls;
                return PETSC_SUCCESS;
            });
    check(fd::detail::floquet_live_pc_capture_fatal_error(live_pc_apply_failure) ==
                  PETSC_ERR_LIB &&
              live_pc_apply_calls == 1 && live_pc_pmat_mult_calls == 0 &&
              live_pc_repeat_apply_calls == 0 && live_pc_candidate_admissions == 0 &&
              live_pc_pop_calls == 1,
          "a borrowed live-PC apply error stays fatal, pops the handler, and stops later measurements and candidate admission");
    int live_pc_restore_calls = 0;
    const auto live_pc_restore_failure =
        fd::detail::run_floquet_candidate_diagnostic_capture_transaction(
            []() { return PETSC_SUCCESS; },
            []() { return PETSC_ERR_LIB; },
            [&]() {
                ++live_pc_restore_calls;
                return PETSC_ERR_PLIB;
            });
    check(live_pc_restore_calls == 1 &&
              fd::detail::floquet_live_pc_capture_fatal_error(
                  live_pc_restore_failure) == PETSC_ERR_LIB,
          "the first live-PC failure remains authoritative while handler restoration still runs");
    int live_pc_restore_only_calls = 0;
    const auto live_pc_restore_only_failure =
        fd::detail::run_floquet_candidate_diagnostic_capture_transaction(
            []() { return PETSC_SUCCESS; },
            []() { return PETSC_SUCCESS; },
            [&]() {
                ++live_pc_restore_only_calls;
                return PETSC_ERR_PLIB;
            });
    check(live_pc_restore_only_calls == 1 &&
              fd::detail::floquet_live_pc_capture_fatal_error(
                  live_pc_restore_only_failure) == PETSC_ERR_PLIB,
          "a handler restoration error remains fatal after successful live-PC capture");
    check(!fd::detail::floquet_live_pc_observation_inputs_available(
              true, false, true, true, true) &&
              !fd::detail::floquet_live_pc_observation_inputs_available(
                  true, true, true, false, true) &&
              fd::detail::floquet_live_pc_observation_inputs_available(
                  true, true, true, true, true),
          "missing Pmat or candidate snapshot keeps live-PC application unavailable");

    const auto complete_outcome = []() {
        Outcome outcome{};
        outcome.factorization_setup_available = true;
        outcome.solve_available = true;
        outcome.solve_reason_available = true;
        outcome.repeat_solve_reason_available = true;
        outcome.preconditioner_solution_l2_norm_available = true;
        outcome.operator_solution_l2_norm_available = true;
        outcome.repeat_operator_solution_l2_norm_available = true;
        outcome.repeatability_relative_defect_available = true;
        outcome.preconditioner_residual_l2_norm_available = true;
        outcome.preconditioner_relative_residual_available = true;
        outcome.operator_residual_l2_norm_available = true;
        outcome.operator_relative_residual_available = true;
        outcome.operator_tolerance_ratio_available = true;
        return outcome;
    };
    Comparison comparison{};
    comparison.exact_shifted_matrix_available = true;
    comparison.rhs_available = true;
    comparison.rhs_l2_norm_available = true;
    comparison.true_residual_threshold_available = true;
    comparison.mat_shift_nonzero = complete_outcome();
    comparison.mat_shift_none = complete_outcome();
    check(fd::detail::floquet_candidate_shifted_lu_comparison_complete(
              comparison, true),
          "complete outcomes with exact matrix, RHS, threshold, and vectors can be measured");

    comparison.mat_shift_nonzero.preconditioner_solution_l2_norm_available = false;
    check(!fd::detail::floquet_candidate_shifted_lu_comparison_complete(
              comparison, true),
          "a missing preconditioner-solution norm keeps the LU comparison partial");
    comparison.mat_shift_nonzero.preconditioner_solution_l2_norm_available = true;
    comparison.mat_shift_none.solve_error_code = PETSC_ERR_FP;
    check(!fd::detail::floquet_candidate_shifted_lu_comparison_complete(
              comparison, true),
          "a nonzero LU solve error keeps the comparison partial even when other metrics exist");
    comparison.mat_shift_none.solve_error_code = PETSC_SUCCESS;
    check(!fd::detail::floquet_candidate_shifted_lu_workspace_ready(
              true, false, true, true) &&
              !fd::detail::floquet_candidate_shifted_lu_comparison_complete(
                  comparison, false),
          "factor-ready policies remain partial when shifted-LU work vectors are unavailable");
#endif
}

void floquet_complex_spectral_shift_distance_keeps_imaginary_offset()
{
    const auto imaginary_offset =
        fd::detail::floquet_complex_spectral_shift_distance(1.0, 1000.0, 1.0);
    const double expected_hz = 1000.0 / (2.0 * std::acos(-1.0));
    check(imaginary_offset.available &&
              imaginary_offset.rad_s == 1000.0 &&
              std::isfinite(imaginary_offset.hz) &&
              std::abs(imaginary_offset.hz - expected_hz) <=
                  std::numeric_limits<double>::epsilon() * expected_hz,
          "complex shift distance includes the rotated imaginary component and finite Hz conversion");

    const auto zero_offset =
        fd::detail::floquet_complex_spectral_shift_distance(1.0, 0.0, 1.0);
    check(zero_offset.available && zero_offset.rad_s == 0.0 &&
              zero_offset.hz == 0.0,
          "zero complex spectral shift distance remains available in both units");

    const auto overflow = fd::detail::floquet_complex_spectral_shift_distance(
        std::numeric_limits<double>::max(),
        0.0,
        -std::numeric_limits<double>::max());
    check(!overflow.available && std::isnan(overflow.rad_s) &&
              std::isnan(overflow.hz),
          "finite raw eigenvalue operands whose distance overflows remain unavailable");
}

int set_action_diagnostic_environment(const char *value)
{
#if defined(_WIN32)
    return _putenv_s("FULLMAG_FLOQUET_SCHUR_ACTION_DIAGNOSTIC", value);
#else
    return setenv("FULLMAG_FLOQUET_SCHUR_ACTION_DIAGNOSTIC", value, 1);
#endif
}

int clear_action_diagnostic_environment()
{
#if defined(_WIN32)
    return _putenv_s("FULLMAG_FLOQUET_SCHUR_ACTION_DIAGNOSTIC", "");
#else
    return unsetenv("FULLMAG_FLOQUET_SCHUR_ACTION_DIAGNOSTIC");
#endif
}

int set_floquet_diagnostic_environment_value(
    const char *name,
    const char *value)
{
#if defined(_WIN32)
    return _putenv_s(name, value);
#else
    return setenv(name, value, 1);
#endif
}

int clear_floquet_diagnostic_environment_value(const char *name)
{
#if defined(_WIN32)
    return _putenv_s(name, "");
#else
    return unsetenv(name);
#endif
}

struct SavedEnvironmentValue {
    const char *name = nullptr;
    bool was_present = false;
    std::string previous_value;

    explicit SavedEnvironmentValue(const char *environment_name)
        : name(environment_name)
    {
        const char *current = std::getenv(name);
        was_present = current != nullptr;
        if (was_present) {
            previous_value = current;
        }
    }

    void restore() const
    {
        if (was_present) {
            (void)set_floquet_diagnostic_environment_value(
                name,
                previous_value.c_str());
        } else {
            (void)clear_floquet_diagnostic_environment_value(name);
        }
    }
};

struct ScopedFloquetDiagnosticEnvironment {
    SavedEnvironmentValue dense_oracle{
        "FULLMAG_FLOQUET_DENSE_ORACLE"};
    SavedEnvironmentValue schur_action{
        "FULLMAG_FLOQUET_SCHUR_ACTION_DIAGNOSTIC"};
    SavedEnvironmentValue live_pc_fault{
        "FULLMAG_FLOQUET_LIVE_PC_DIAGNOSTIC_FAULT"};
    bool ready = false;

    ScopedFloquetDiagnosticEnvironment()
    {
        ready = set_floquet_diagnostic_environment_value(
                    dense_oracle.name, "1") == 0 &&
            set_floquet_diagnostic_environment_value(
                    schur_action.name, "1") == 0 &&
            set_floquet_diagnostic_environment_value(
                    live_pc_fault.name, "") == 0;
    }

    ~ScopedFloquetDiagnosticEnvironment()
    {
        dense_oracle.restore();
        schur_action.restore();
        live_pc_fault.restore();
    }
};

fd::ModalEigenRequest valid_request()
{
    static double k[3] = {1.0, 0.0, 0.0};
    static fd::FrequencyDomainFloquetPeriodicPair pair{};
    static const char diagnostics[] =
        "{\"payload_kind\":\"bloch_floquet_tangent_operator\"}";
    static double dynamic[4] = {0.25, 0.0, 0.0, 0.25};
    fd::ModalEigenRequest request{};
    request.operator_request.spin_wave_bc_kind = "floquet";
    request.operator_request.k_vector_rad_m = k;
    request.operator_request.k_vector_len = 3;
    request.operator_request.operator_diagnostics_json = diagnostics;
    request.operator_request.include_demag = 1;
    request.floquet_periodic_pairs = &pair;
    request.floquet_periodic_pair_count = 1;
    request.dynamic_demag_k_tangent_matrix_row_major = dynamic;
    request.dynamic_demag_k_tangent_matrix_value_count = 4;
    request.execution_target = fd::ModalExecutionTarget::production_cpu;
    return request;
}

fd::SLEPcTinyGyrotropicModalEigenRequest spectral_request()
{
    static double stiffness[4] = {2.0, 0.0, 0.0, 2.0};
    static double gyrotropic[4] = {0.0, -1.0, 1.0, 0.0};
    fd::SLEPcTinyGyrotropicModalEigenRequest request{};
    request.tangent_dof_count = 2;
    request.stiffness_matrix_row_major = stiffness;
    request.gyrotropic_matrix_row_major = gyrotropic;
    request.requested_mode_count = 1;
    return request;
}

fd::SLEPcSparseGyrotropicModalEigenRequest sparse_spectral_request()
{
    static std::uint32_t row_offsets[3] = {0u, 2u, 4u};
    static std::uint32_t column_indices[4] = {0u, 1u, 0u, 1u};
    static double values[4] = {2.0, 0.0, 0.0, 2.0};
    static double gyrotropic_values[4] = {0.0, -1.0, 1.0, 0.0};
    fd::SLEPcSparseGyrotropicModalEigenRequest request{};
    request.tangent_dof_count = 2;
    request.stiffness_csr = {2, 2, row_offsets, 3, column_indices, 4, values, 4};
    request.gyrotropic_csr = {
        2, 2, row_offsets, 3, column_indices, 4, gyrotropic_values, 4};
    request.requested_mode_count = 1;
    return request;
}

void accepts_finite_nonzero_k_cpu_contract()
{
    const fd::FloquetModalSolverAdmission admission =
        fd::admit_floquet_modal_request(valid_request(), spectral_request());
    check(admission.accepted, "valid Floquet modal request is admitted");
    check(admission.nonzero_k, "admission records a nonzero wavevector");
    check(admission.dynamic_demag_k, "admission records dynamic demag-k");
    check(std::strcmp(admission.reason, "accepted_floquet_cpu_slepc") == 0,
          "admission reason is stable");
    check(std::strcmp(fd::floquet_modal_solver_model(), "floquet_real_frequency_slepc") == 0,
          "Floquet solver model is stable");
}

void rejects_missing_dynamic_payload_and_gpu()
{
    fd::ModalEigenRequest request = valid_request();
    request.dynamic_demag_k_tangent_matrix_row_major = nullptr;
    request.dynamic_demag_k_tangent_matrix_value_count = 0;
    auto admission = fd::admit_floquet_modal_request(request, spectral_request());
    check(!admission.accepted, "demag Floquet request without k payload is rejected");
    check(std::strcmp(admission.reason, "floquet_modal_requires_dynamic_demag_k_payload") == 0,
          "missing dynamic demag reason is stable");

    request = valid_request();
    request.execution_target = fd::ModalExecutionTarget::production_gpu;
    admission = fd::admit_floquet_modal_request(request, spectral_request());
    check(!admission.accepted, "CPU Floquet owner rejects forced GPU");
    check(std::strcmp(admission.reason, "floquet_modal_gpu_lane_not_owned_by_cpu_solver") == 0,
          "forced GPU rejection reason is stable");

    const auto result = fd::solve_floquet_modal_spectrum(request, spectral_request());
    check(std::strcmp(result.status, "validation_error") == 0,
          "rejected Floquet request never reaches the spectral adapter");
    check(std::strcmp(result.unsupported_reason,
                      "floquet_modal_gpu_lane_not_owned_by_cpu_solver") == 0,
          "solver propagates the admission reason");

    request = valid_request();
    request.dynamic_demag_k_tangent_matrix_value_count = 3;
    admission = fd::admit_floquet_modal_request(request, spectral_request());
    check(!admission.accepted, "non-square dynamic demag payload is rejected");
    check(std::strcmp(
              admission.reason,
              "floquet_modal_requires_finite_square_dynamic_demag_k_payload") == 0,
          "dynamic demag shape rejection reason is stable");

    static double nan_dynamic[4] = {0.25, 0.0, 0.0, NAN};
    request = valid_request();
    request.dynamic_demag_k_tangent_matrix_row_major = nan_dynamic;
    admission = fd::admit_floquet_modal_request(request, spectral_request());
    check(!admission.accepted, "non-finite dynamic demag payload is rejected");
}

void rejects_zero_k_and_missing_pairs()
{
    fd::ModalEigenRequest request = valid_request();
    static double zero_k[3] = {0.0, 0.0, 0.0};
    request.operator_request.k_vector_rad_m = zero_k;
    auto admission = fd::admit_floquet_modal_request(request, spectral_request());
    check(!admission.accepted, "zero-k request is not admitted by Floquet owner");
    check(std::strcmp(admission.reason, "floquet_modal_requires_finite_nonzero_three_vector") == 0,
          "zero-k rejection reason is stable");

    request = valid_request();
    request.floquet_periodic_pairs = nullptr;
    request.floquet_periodic_pair_count = 0;
    admission = fd::admit_floquet_modal_request(request, spectral_request());
    check(!admission.accepted, "Floquet request without seam pairs is rejected");
    check(std::strcmp(admission.reason, "floquet_modal_requires_periodic_pair_payload") == 0,
          "missing seam-pair rejection reason is stable");
}

void accepts_raw_or_fixed_k_vectors()
{
    const auto set_fixed_vector = [](fd::ModalEigenRequest &request,
                                     double kx,
                                     double ky,
                                     double kz) {
        request.has_floquet_k_vector = true;
        request.floquet_k_vector_rad_per_m[0] = kx;
        request.floquet_k_vector_rad_per_m[1] = ky;
        request.floquet_k_vector_rad_per_m[2] = kz;
    };
    const auto check_both_admissions = [](
        fd::ModalEigenRequest request,
        bool expected,
        const char *expected_reason,
        const char *message) {
        const auto dense_admission =
            fd::admit_floquet_modal_request(request, spectral_request());
        check(dense_admission.accepted == expected &&
                  (expected || std::strcmp(dense_admission.reason, expected_reason) == 0),
              message);

        request.operator_request.include_demag = 0;
        const auto sparse_admission = fd::admit_floquet_modal_sparse_request(
            request, sparse_spectral_request());
        check(sparse_admission.accepted == expected &&
                  (expected || std::strcmp(sparse_admission.reason, expected_reason) == 0),
              message);
    };

    fd::ModalEigenRequest null_raw_with_length = valid_request();
    null_raw_with_length.operator_request.k_vector_rad_m = nullptr;
    null_raw_with_length.operator_request.k_vector_len = 3;
    set_fixed_vector(null_raw_with_length, 1.0, 0.0, 0.0);
    check_both_admissions(
        null_raw_with_length,
        true,
        nullptr,
        "a null raw pointer selects the valid fixed vector even with a positive raw length");

    const double ignored_raw = std::numeric_limits<double>::quiet_NaN();
    const int empty_raw_lengths[] = {0, -1};
    for (const int raw_length : empty_raw_lengths) {
        fd::ModalEigenRequest empty_raw_with_fixed = valid_request();
        empty_raw_with_fixed.operator_request.k_vector_rad_m = &ignored_raw;
        empty_raw_with_fixed.operator_request.k_vector_len = raw_length;
        set_fixed_vector(empty_raw_with_fixed, 2.0, 0.0, 0.0);
        check_both_admissions(
            empty_raw_with_fixed,
            true,
            nullptr,
            "a nonpositive raw length selects the fixed vector without reading raw storage");
    }

    fd::ModalEigenRequest raw_vector_wins = valid_request();
    set_fixed_vector(raw_vector_wins, 0.0, 0.0, 0.0);
    check_both_admissions(
        raw_vector_wins,
        true,
        nullptr,
        "a selected raw vector takes precedence over the unused fixed fallback");

    fd::ModalEigenRequest invalid_raw_with_fixed = valid_request();
    static double short_raw_vector[2] = {1.0, 0.0};
    invalid_raw_with_fixed.operator_request.k_vector_rad_m = short_raw_vector;
    invalid_raw_with_fixed.operator_request.k_vector_len = 2;
    set_fixed_vector(invalid_raw_with_fixed, 2.0, 0.0, 0.0);
    check_both_admissions(
        invalid_raw_with_fixed,
        false,
        "floquet_modal_k_vector_payload_mismatch",
        "a malformed selected raw vector cannot be masked by a valid fixed fallback");

    fd::ModalEigenRequest invalid_fixed_fallback = valid_request();
    invalid_fixed_fallback.operator_request.k_vector_rad_m = nullptr;
    invalid_fixed_fallback.operator_request.k_vector_len = 0;
    set_fixed_vector(
        invalid_fixed_fallback,
        std::numeric_limits<double>::quiet_NaN(),
        0.0,
        0.0);
    check_both_admissions(
        invalid_fixed_fallback,
        false,
        "floquet_modal_requires_finite_nonzero_three_vector",
        "a selected non-finite fixed fallback is still rejected");

    fd::ModalEigenRequest no_vector = valid_request();
    no_vector.operator_request.k_vector_rad_m = nullptr;
    no_vector.operator_request.k_vector_len = 0;
    check_both_admissions(
        no_vector,
        false,
        "floquet_modal_requires_finite_nonzero_three_vector",
        "a request with neither a raw vector nor a declared fixed fallback is rejected");
}

void floquet_admission_uses_rust_gamma_threshold()
{
    using fd::floquet_k::Classification;
    constexpr double threshold = fd::floquet_k::kGammaAdmissionThresholdRadPerM;
    const double immediately_above = std::nextafter(
        threshold, std::numeric_limits<double>::infinity());
    const auto expect_both_admissions = [](fd::ModalEigenRequest request,
                                           bool expected_accepted,
                                           const char *message) {
        const auto dense_admission =
            fd::admit_floquet_modal_request(request, spectral_request());
        check(dense_admission.accepted == expected_accepted &&
                  (expected_accepted || std::strcmp(
                      dense_admission.reason,
                      "floquet_modal_requires_finite_nonzero_three_vector") == 0),
              message);

        request.operator_request.include_demag = 0;
        const auto sparse_admission = fd::admit_floquet_modal_sparse_request(
            request, sparse_spectral_request());
        check(sparse_admission.accepted == expected_accepted &&
                  (expected_accepted || std::strcmp(
                      sparse_admission.reason,
                      "floquet_modal_requires_finite_nonzero_three_vector") == 0),
              message);
    };

    const double subthreshold = 0.9 * threshold;
    const std::array<std::array<double, 3>, 6> gamma_vectors = {{
        {{0.0, 0.0, 0.0}},
        {{5.0e-13, 0.0, 0.0}},
        {{-5.0e-13, 0.0, 0.0}},
        {{threshold, 0.0, 0.0}},
        {{-threshold, 0.0, 0.0}},
        {{subthreshold, subthreshold, subthreshold}},
    }};
    check(std::hypot(
              gamma_vectors.back()[0],
              gamma_vectors.back()[1],
              gamma_vectors.back()[2]) > threshold,
          "componentwise Gamma fixture has Euclidean norm above the threshold");
    for (const auto &k_vector : gamma_vectors) {
        check(fd::floquet_k::classify(k_vector) == Classification::gamma,
              "closed componentwise boundary and subthreshold vectors classify as Gamma");
        fd::ModalEigenRequest request = valid_request();
        request.operator_request.k_vector_rad_m = k_vector.data();
        request.operator_request.k_vector_len = 3;
        expect_both_admissions(
            request,
            false,
            "dense and sparse Floquet admissions reject the shared Gamma class");
    }

    const double nonfinite_components[] = {
        std::numeric_limits<double>::quiet_NaN(),
        std::numeric_limits<double>::infinity(),
        -std::numeric_limits<double>::infinity(),
    };
    for (double component : nonfinite_components) {
        const std::array<double, 3> raw_k{{component, 0.0, 0.0}};
        check(fd::floquet_k::classify(raw_k) == Classification::invalid,
              "NaN and both infinities remain invalid instead of Gamma");
        fd::ModalEigenRequest raw_request = valid_request();
        raw_request.operator_request.k_vector_rad_m = raw_k.data();
        raw_request.operator_request.k_vector_len = 3;
        expect_both_admissions(
            raw_request,
            false,
            "dense and sparse Floquet admissions reject non-finite raw vectors");

        fd::ModalEigenRequest fixed_request = valid_request();
        fixed_request.operator_request.k_vector_rad_m = nullptr;
        fixed_request.operator_request.k_vector_len = 0;
        fixed_request.has_floquet_k_vector = true;
        fixed_request.floquet_k_vector_rad_per_m[0] = component;
        fixed_request.floquet_k_vector_rad_per_m[1] = 0.0;
        fixed_request.floquet_k_vector_rad_per_m[2] = 0.0;
        expect_both_admissions(
            fixed_request,
            false,
            "dense and sparse Floquet admissions reject non-finite fixed fallbacks");
    }

    const double immediately_above_components[] = {
        immediately_above,
        -immediately_above,
    };
    for (double component : immediately_above_components) {
        const std::array<double, 3> k_vector{{component, 0.0, 0.0}};
        check(fd::floquet_k::classify(k_vector) == Classification::nonzero,
              "the next representable component above the boundary is nonzero");
        fd::ModalEigenRequest request = valid_request();
        request.operator_request.k_vector_rad_m = k_vector.data();
        request.operator_request.k_vector_len = 3;
        expect_both_admissions(
            request,
            true,
            "dense and sparse Floquet admissions accept the first components outside Gamma");
    }

    fd::ModalEigenRequest raw_precedence = valid_request();
    const std::array<double, 3> raw_gamma{{5.0e-13, 0.0, 0.0}};
    raw_precedence.operator_request.k_vector_rad_m = raw_gamma.data();
    raw_precedence.operator_request.k_vector_len = 3;
    raw_precedence.has_floquet_k_vector = true;
    raw_precedence.floquet_k_vector_rad_per_m[0] = immediately_above;
    raw_precedence.floquet_k_vector_rad_per_m[1] = 0.0;
    raw_precedence.floquet_k_vector_rad_per_m[2] = 0.0;
    check(fd::floquet_k::classify(raw_gamma) == Classification::gamma,
          "a selected raw vector is classified before the fixed fallback");
    expect_both_admissions(
        raw_precedence,
        false,
        "a selected raw Gamma vector takes precedence over a nonzero fixed fallback");

    fd::ModalEigenRequest fixed_boundary = valid_request();
    fixed_boundary.operator_request.k_vector_rad_m = nullptr;
    fixed_boundary.operator_request.k_vector_len = 0;
    fixed_boundary.has_floquet_k_vector = true;
    fixed_boundary.floquet_k_vector_rad_per_m[0] = -threshold;
    fixed_boundary.floquet_k_vector_rad_per_m[1] = threshold;
    fixed_boundary.floquet_k_vector_rad_per_m[2] = threshold;
    check(fd::floquet_k::classify_components(fixed_boundary.floquet_k_vector_rad_per_m, 3) ==
              Classification::gamma,
          "the fixed fallback uses the same closed componentwise Gamma boundary");
    expect_both_admissions(
        fixed_boundary,
        false,
        "dense and sparse admissions apply the Gamma threshold to fixed fallbacks");

    fd::ModalEigenRequest fixed_nonzero = valid_request();
    fixed_nonzero.operator_request.k_vector_rad_m = nullptr;
    fixed_nonzero.operator_request.k_vector_len = 0;
    fixed_nonzero.has_floquet_k_vector = true;
    fixed_nonzero.floquet_k_vector_rad_per_m[0] = -immediately_above;
    fixed_nonzero.floquet_k_vector_rad_per_m[1] = 0.0;
    fixed_nonzero.floquet_k_vector_rad_per_m[2] = 0.0;
    check(fd::floquet_k::classify_components(fixed_nonzero.floquet_k_vector_rad_per_m, 3) ==
              Classification::nonzero,
          "fixed fallback components just outside Gamma use the shared classifier");
    expect_both_admissions(
        fixed_nonzero,
        true,
        "dense and sparse admissions accept the fixed vector just outside Gamma");

    const std::array<double, 3> empty_raw_backing{{0.0, 0.0, 0.0}};
    fd::ModalEigenRequest empty_raw = valid_request();
    empty_raw.operator_request.k_vector_rad_m = empty_raw_backing.data();
    empty_raw.operator_request.k_vector_len = 0;
    expect_both_admissions(
        empty_raw,
        false,
        "a nonnull zero-count raw slice with no fixed fallback is implicit Gamma");

    fd::ModalEigenRequest empty_raw_with_fixed = empty_raw;
    empty_raw_with_fixed.has_floquet_k_vector = true;
    empty_raw_with_fixed.floquet_k_vector_rad_per_m[0] = immediately_above;
    empty_raw_with_fixed.floquet_k_vector_rad_per_m[1] = 0.0;
    empty_raw_with_fixed.floquet_k_vector_rad_per_m[2] = 0.0;
    expect_both_admissions(
        empty_raw_with_fixed,
        true,
        "a nonnull zero-count raw slice selects the declared fixed-vector fallback");

    const double short_k[2] = {1.0, 0.0};
    fd::ModalEigenRequest short_raw = valid_request();
    short_raw.operator_request.k_vector_rad_m = short_k;
    short_raw.operator_request.k_vector_len = 2;
    short_raw.has_floquet_k_vector = false;
    check(fd::floquet_k::classify_components(short_k, 2) == Classification::invalid,
          "a selected raw vector with the wrong length remains invalid");
    expect_both_admissions(
        short_raw,
        false,
        "dense and sparse admissions reject a wrong-length selected raw vector");

    fd::ModalEigenRequest null_raw_with_length = valid_request();
    null_raw_with_length.operator_request.k_vector_rad_m = nullptr;
    null_raw_with_length.operator_request.k_vector_len = 3;
    null_raw_with_length.has_floquet_k_vector = false;
    check(fd::floquet_k::classify_components(nullptr, 3) == Classification::invalid,
          "a null selected raw vector without a fixed fallback is invalid");
    expect_both_admissions(
        null_raw_with_length,
        false,
        "dense and sparse admissions reject null positive-length raw vectors without fallback");
}

void rejects_invalid_frequency_windows()
{
    fd::ModalEigenRequest request = valid_request();
    auto spectral = spectral_request();
    spectral.frequency_min_hz = 2.0;
    spectral.frequency_max_hz = 1.0;
    auto admission = fd::admit_floquet_modal_request(request, spectral);
    check(!admission.accepted, "reversed Floquet frequency window is rejected");
    check(std::strcmp(admission.reason,
                      "floquet_modal_requires_valid_frequency_window") == 0,
          "invalid frequency window reason is stable");

    spectral = spectral_request();
    spectral.frequency_min_hz = -1.0;
    spectral.frequency_max_hz = 1.0;
    admission = fd::admit_floquet_modal_request(request, spectral);
    check(!admission.accepted, "negative Floquet frequency window is rejected");

    spectral = spectral_request();
    spectral.frequency_min_hz = 1.0;
    spectral.frequency_max_hz = 2.0;
    admission = fd::admit_floquet_modal_request(request, spectral);
    check(admission.accepted, "finite positive Floquet frequency window is admitted");
    check(admission.frequency_window, "admission records a selected frequency window");
}

void admits_sparse_bloch_operator_without_demag()
{
    fd::ModalEigenRequest request = valid_request();
    request.operator_request.include_demag = 0;
    request.mfem_sparse_operator_enabled = 1;
    const auto admission = fd::admit_floquet_modal_sparse_request(
        request, sparse_spectral_request());
    check(admission.accepted, "sparse Floquet operator is admitted without demag");
    check(!admission.dynamic_demag_k, "sparse no-demag route has no demag-k term");
    check(std::strcmp(admission.reason, "accepted_floquet_cpu_sparse_slepc") == 0,
          "sparse admission reason is stable");

    request.operator_request.include_demag = 1;
    const auto demag_admission = fd::admit_floquet_modal_sparse_request(
        request, sparse_spectral_request());
    check(!demag_admission.accepted,
          "sparse Floquet owner rejects a dynamic demag request");
    check(std::strcmp(
              demag_admission.reason,
              "floquet_sparse_modal_requires_shared_domain_sparse_owner") == 0,
          "sparse dynamic demag rejection reason is stable");
}

fd::PoissonAirboxSharedDomainComplexCsrMatrix diagonal_complex_csr(
    std::size_t dimension,
    const std::vector<std::complex<double>> &diagonal)
{
    check(dimension == diagonal.size(), "diagonal fixture has matching dimensions");
    fd::PoissonAirboxSharedDomainComplexCsrMatrix matrix{};
    matrix.row_count = dimension;
    matrix.column_count = dimension;
    matrix.row_offsets.reserve(dimension + 1u);
    matrix.column_indices.reserve(dimension);
    matrix.values.reserve(dimension);
    matrix.row_offsets.push_back(0u);
    for (std::size_t row = 0u; row < dimension; ++row) {
        matrix.column_indices.push_back(static_cast<std::uint32_t>(row));
        matrix.values.push_back(diagonal[row]);
        matrix.row_offsets.push_back(static_cast<std::uint32_t>(matrix.values.size()));
    }
    return matrix;
}

#if FULLMAG_FEM_WITH_SLEPC
fd::PoissonAirboxSharedDomainComplexCsrMatrix correlated_mass_csr(
    std::size_t dimension,
    std::size_t correlated_prefix,
    double correlation)
{
    fd::PoissonAirboxSharedDomainComplexCsrMatrix matrix{};
    matrix.row_count = dimension;
    matrix.column_count = dimension;
    matrix.row_offsets.reserve(dimension + 1u);
    matrix.row_offsets.push_back(0u);
    for (std::size_t row = 0u; row < dimension; ++row) {
        for (std::size_t column = 0u; column < dimension; ++column) {
            const double value = row == column
                ? 1.0
                : (row < correlated_prefix && column < correlated_prefix
                    ? correlation : 0.0);
            if (value != 0.0) {
                matrix.column_indices.push_back(
                    static_cast<std::uint32_t>(column));
                matrix.values.emplace_back(value, 0.0);
            }
        }
        matrix.row_offsets.push_back(
            static_cast<std::uint32_t>(matrix.values.size()));
    }
    return matrix;
}
#endif

fd::PoissonAirboxSharedDomainComplexCsrMatrix q_to_phi_complex_csr(
    std::size_t q_dimension,
    std::complex<double> coupling)
{
    fd::PoissonAirboxSharedDomainComplexCsrMatrix matrix{};
    matrix.row_count = q_dimension;
    matrix.column_count = 1u;
    matrix.row_offsets.reserve(q_dimension + 1u);
    matrix.row_offsets.push_back(0u);
    for (std::size_t row = 0u; row < q_dimension; ++row) {
        if (row == 0u) {
            matrix.column_indices.push_back(0u);
            matrix.values.push_back(coupling);
        }
        matrix.row_offsets.push_back(static_cast<std::uint32_t>(matrix.values.size()));
    }
    return matrix;
}

fd::PoissonAirboxSharedDomainComplexCsrMatrix phi_to_q_complex_csr(
    std::size_t q_dimension,
    std::complex<double> coupling)
{
    fd::PoissonAirboxSharedDomainComplexCsrMatrix matrix{};
    matrix.row_count = 1u;
    matrix.column_count = q_dimension;
    matrix.row_offsets = {0u, 1u};
    matrix.column_indices = {0u};
    matrix.values = {coupling};
    return matrix;
}

std::vector<std::complex<double>> complex_csr_matvec_for_test(
    const fd::PoissonAirboxSharedDomainComplexCsrMatrix &matrix,
    const std::vector<std::complex<double>> &vector)
{
    check(matrix.column_count == vector.size(), "fixture CSR matvec dimensions match");
    std::vector<std::complex<double>> result(
        static_cast<std::size_t>(matrix.row_count), std::complex<double>{});
    for (std::uint64_t row = 0u; row < matrix.row_count; ++row) {
        for (std::uint32_t entry = matrix.row_offsets[static_cast<std::size_t>(row)];
             entry < matrix.row_offsets[static_cast<std::size_t>(row + 1u)];
             ++entry) {
            result[static_cast<std::size_t>(row)] +=
                matrix.values[entry] *
                vector[static_cast<std::size_t>(matrix.column_indices[entry])];
        }
    }
    return result;
}

double complex_norm_for_test(const std::vector<std::complex<double>> &vector)
{
    long double sum = 0.0L;
    for (const auto value : vector) {
        sum += static_cast<long double>(std::norm(value));
    }
    return std::sqrt(static_cast<double>(sum));
}

void admits_certified_shared_domain_sparse_operator()
{
    const auto a_qq = diagonal_complex_csr(2u, {2.0, 3.0});
    const auto b_qq = diagonal_complex_csr(2u, {1.0, 1.0});
    const auto positive_tangent_mass = diagonal_complex_csr(2u, {1.0, 1.0});
    const auto p = diagonal_complex_csr(1u, {1.0});
    const auto a_qphi = q_to_phi_complex_csr(2u, 0.25);
    const auto a_phiq = phi_to_q_complex_csr(2u, 0.25);
    fd::FloquetSharedDomainSparseModalOperator operator_view{};
    operator_view.a_qq = &a_qq;
    operator_view.b_qq = &b_qq;
    operator_view.positive_tangent_mass = &positive_tangent_mass;
    operator_view.p = &p;
    operator_view.a_qphi = &a_qphi;
    operator_view.a_phiq = &a_phiq;
    operator_view.q_complex_dof_count = 2u;
    operator_view.phi_dof_count = 1u;

    fd::ModalEigenRequest request = valid_request();
    request.operator_request.operator_diagnostics_json =
        "{\"payload_kind\":\"certified_shared_domain\"}";
    request.dynamic_demag_k_tangent_matrix_row_major = nullptr;
    request.dynamic_demag_k_tangent_matrix_value_count = 0u;
    request.floquet_shared_domain_operator = &operator_view;
    auto spectral = sparse_spectral_request();
    spectral.floquet_shared_domain_operator = &operator_view;

    auto admission = fd::admit_floquet_modal_sparse_request(request, spectral);
    check(admission.accepted,
          "certified shared-domain Floquet operator reaches sparse SLEPc admission");
    check(admission.dynamic_demag_k,
          "shared-domain Floquet admission retains dynamic demag-k");

    auto invalid_metric_operator = operator_view;
    invalid_metric_operator.positive_tangent_mass = nullptr;
    auto invalid_metric_spectral = spectral;
    invalid_metric_spectral.floquet_shared_domain_operator =
        &invalid_metric_operator;
    admission = fd::admit_floquet_modal_sparse_request(
        request, invalid_metric_spectral);
    check(!admission.accepted &&
              std::strcmp(
                  admission.reason,
                  "floquet_shared_domain_positive_tangent_mass_missing") == 0,
          "shared-domain Floquet rejects a missing positive tangent mass");

    const auto wrong_shape_mass = diagonal_complex_csr(1u, {1.0});
    invalid_metric_operator = operator_view;
    invalid_metric_operator.positive_tangent_mass = &wrong_shape_mass;
    invalid_metric_spectral.floquet_shared_domain_operator =
        &invalid_metric_operator;
    admission = fd::admit_floquet_modal_sparse_request(
        request, invalid_metric_spectral);
    check(!admission.accepted &&
              std::strcmp(
                  admission.reason,
                  "floquet_shared_domain_positive_tangent_mass_dimension_mismatch") == 0,
          "shared-domain Floquet rejects a positive tangent mass with the wrong shape");

    fd::PoissonAirboxSharedDomainComplexCsrMatrix nonhermitian_mass{};
    nonhermitian_mass.row_count = 2u;
    nonhermitian_mass.column_count = 2u;
    nonhermitian_mass.row_offsets = {0u, 2u, 3u};
    nonhermitian_mass.column_indices = {0u, 1u, 1u};
    nonhermitian_mass.values = {{1.0, 0.0}, {0.25, 0.0}, {1.0, 0.0}};
    invalid_metric_operator = operator_view;
    invalid_metric_operator.positive_tangent_mass = &nonhermitian_mass;
    invalid_metric_spectral.floquet_shared_domain_operator =
        &invalid_metric_operator;
    admission = fd::admit_floquet_modal_sparse_request(
        request, invalid_metric_spectral);
    check(!admission.accepted &&
              std::strcmp(
                  admission.reason,
                  "floquet_shared_domain_positive_tangent_mass_not_hermitian") == 0,
          "shared-domain Floquet rejects a non-Hermitian positive tangent mass");

    const auto nonfinite_mass = diagonal_complex_csr(
        2u,
        {std::complex<double>(std::numeric_limits<double>::quiet_NaN(), 0.0),
         std::complex<double>(1.0, 0.0)});
    invalid_metric_operator = operator_view;
    invalid_metric_operator.positive_tangent_mass = &nonfinite_mass;
    invalid_metric_spectral.floquet_shared_domain_operator =
        &invalid_metric_operator;
    admission = fd::admit_floquet_modal_sparse_request(
        request, invalid_metric_spectral);
    check(!admission.accepted &&
              std::strcmp(
                  admission.reason,
                  "floquet_shared_domain_positive_tangent_mass_csr_is_invalid") == 0,
          "shared-domain Floquet rejects a non-finite positive tangent mass CSR");

    request.operator_request.operator_diagnostics_json =
        "{\"payload_kind\":\"bloch_floquet_tangent_operator\"}";
    admission = fd::admit_floquet_modal_sparse_request(request, spectral);
    check(!admission.accepted,
          "shared-domain owner rejects a mismatched dense operator marker");

    request.operator_request.operator_diagnostics_json =
        "{\"payload_kind\":\"certified_shared_domain\"}";
    request.floquet_shared_domain_operator = nullptr;
    admission = fd::admit_floquet_modal_sparse_request(request, spectral);
    check(!admission.accepted,
          "shared-domain marker without its operator payload is rejected");
}

void reports_opt_in_action_diagnostic_unavailable_before_setup()
{
    const char *previous_action_diagnostic =
        std::getenv("FULLMAG_FLOQUET_SCHUR_ACTION_DIAGNOSTIC");
    const bool had_previous_action_diagnostic = previous_action_diagnostic != nullptr;
    const std::string previous_action_diagnostic_value =
        had_previous_action_diagnostic ? previous_action_diagnostic : "";
    check(set_action_diagnostic_environment("1") == 0,
          "action-only diagnostic opt-in can be enabled for early failure regression");

    // The invalid shared-domain view returns before PETSc/SLEPc setup. The
    // result must still report an active but unavailable probe so the
    // production serializer cannot confuse this path with disabled=null.
    fd::FloquetSharedDomainSparseModalOperator invalid_operator{};
    const auto result = fd::solve_floquet_shared_domain_sparse_modal_spectrum(
        invalid_operator, sparse_spectral_request());

    if (had_previous_action_diagnostic) {
        check(set_action_diagnostic_environment(
                  previous_action_diagnostic_value.c_str()) == 0,
              "action-only diagnostic environment is restored after early failure regression");
    } else {
        check(clear_action_diagnostic_environment() == 0,
              "action-only diagnostic environment is cleared after early failure regression");
    }

    const auto &diagnostic = result.floquet_schur_action_diagnostic;
    check(diagnostic.requested && !diagnostic.available &&
              std::strcmp(diagnostic.status, "unavailable") == 0 &&
              std::strcmp(
                  diagnostic.reason,
                  "diagnostic_not_reached_before_solver_setup_failure") == 0,
          "opt-in action diagnostic reports unavailable before shared-domain setup");
    check(diagnostic.action_count == 0 &&
              std::isnan(diagnostic.operator_normalization_scale) &&
              std::isnan(diagnostic.preconditioner_normalization_scale) &&
              std::isnan(diagnostic.max_potential_relative_residual) &&
              std::isnan(diagnostic.max_repeatability_relative_defect) &&
              std::isnan(diagnostic.additivity_relative_defect) &&
              std::isnan(diagnostic.mat_shell_reconstruction_relative_defect),
          "unavailable action diagnostic keeps all measurement scalars unset for JSON null");
}

void executes_native_sparse_matshell_above_dense_bound(bool force_inner_failure = false)
{
    constexpr std::size_t q_dimension = 514u;
    // Keep the synthetic fixture well away from exact zero; the 1 MHz
    // frequency makes shifted selection deterministic without encoding a
    // default zero-frequency threshold into this numerical fixture.
    constexpr double expected_frequency_hz = 1.0e6;
    // Keep the shift off the exact synthetic eigenvalue.  STSINVERT factors
    // (A - sigma B), which is singular when sigma equals the fixture's mode;
    // 100 Hz remains closer to row 0 than the 400 Hz row spacing and therefore
    // keeps mode selection deterministic while exercising the shifted solve.
    constexpr double target_frequency_hz = 1.0001e6;
    const double expected_omega = fd::omega_rad_s_from_frequency_hz(expected_frequency_hz);
    const std::complex<double> q_phi_coupling(force_inner_failure ? 1000.0 : 0.25, 0.0);
    const std::complex<double> phi_q_coupling(force_inner_failure ? 1000.0 : 0.25, 0.0);

    // a_qq models the Hermitian magnetic-Hessian block (K + D), which has a
    // REAL diagonal in production (see FIX H3's rotated_a_qq zero-diagonal
    // analysis).  The imaginary "rotate to a real target frequency" factor
    // therefore lives on b_qq's diagonal here instead of a_qq's: for a
    // decoupled diagonal row, (-i*phase_sign*A_eff)/b = mu, and choosing
    // b = -i makes mu = phase_sign*A_eff and lambda_imag = A_eff directly
    // (independent of phase_sign, since phase_sign^2 == 1), so a REAL
    // a_diagonal reproduces exactly the same expected eigenvalues as the
    // previous purely-imaginary construction did.
    std::vector<std::complex<double>> a_diagonal(q_dimension);
    std::vector<std::complex<double>> b_diagonal(
        q_dimension, std::complex<double>(0.0, -1.0));
    a_diagonal[0u] = q_phi_coupling * phi_q_coupling +
        std::complex<double>(expected_omega, 0.0);
    for (std::size_t row = 1u; row < q_dimension; ++row) {
        a_diagonal[row] = std::complex<double>(
            fd::omega_rad_s_from_frequency_hz(
                expected_frequency_hz + 400.0 * static_cast<double>(row)),
            0.0);
    }

    const auto a_qq = diagonal_complex_csr(q_dimension, a_diagonal);
    const auto b_qq = diagonal_complex_csr(q_dimension, b_diagonal);
    const auto positive_tangent_mass = diagonal_complex_csr(
        q_dimension,
        std::vector<std::complex<double>>(
            q_dimension, std::complex<double>(1.0, 0.0)));
    const auto p = diagonal_complex_csr(1u, {std::complex<double>(1.0, 0.0)});
    const auto a_qphi = q_to_phi_complex_csr(q_dimension, q_phi_coupling);
    const auto a_phiq = phi_to_q_complex_csr(q_dimension, phi_q_coupling);

    fd::FloquetSharedDomainSparseModalOperator operator_view{};
    operator_view.a_qq = &a_qq;
    operator_view.b_qq = &b_qq;
    operator_view.positive_tangent_mass = &positive_tangent_mass;
    operator_view.p = &p;
    operator_view.a_qphi = &a_qphi;
    operator_view.a_phiq = &a_phiq;
    operator_view.q_complex_dof_count = q_dimension;
    operator_view.phi_dof_count = 1u;
    operator_view.boundary_kind = "robin";
    operator_view.gauge_policy = "nonzero_k_invertible_poisson";

    fd::SLEPcSparseGyrotropicModalEigenRequest spectral{};
    spectral.tangent_dof_count = static_cast<int>(q_dimension);
    spectral.requested_mode_count = 1;
    spectral.target_frequency_hz = target_frequency_hz;
    spectral.residual_tolerance = 1.0e-8;
    spectral.max_outer_iterations = 160;
    spectral.max_linear_iterations = force_inner_failure ? 1 : 96;

    bool process_unsafe_before_solve = false;
    {
        const std::lock_guard<std::mutex> lock(
            fullmag::fem::runtime::petsc_slepc_process_mutex());
        process_unsafe_before_solve =
            fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked();
    }

    const char *previous_action_diagnostic =
        std::getenv("FULLMAG_FLOQUET_SCHUR_ACTION_DIAGNOSTIC");
    const bool had_previous_action_diagnostic = previous_action_diagnostic != nullptr;
    const std::string previous_action_diagnostic_value =
        had_previous_action_diagnostic ? previous_action_diagnostic : "";
    check(set_action_diagnostic_environment("1") == 0,
          "action-only diagnostic opt-in can be enabled for the prepared native regression");
    const char *previous_aug_shift =
        std::getenv("FULLMAG_FLOQUET_AUGMENTED_SHIFT");
    const bool had_previous_aug_shift = previous_aug_shift != nullptr;
    const std::string previous_aug_shift_value =
        had_previous_aug_shift ? previous_aug_shift : "";
    if (force_inner_failure) {
        // The forced-inner-failure contract tests magnetic-only GMRES
        // divergence at max_linear_iterations=1; exact augmented MUMPS solves
        // this fixture in one FGMRES iteration.
        check(setenv("FULLMAG_FLOQUET_AUGMENTED_SHIFT", "0", 1) == 0,
              "forced inner failure disables exact augmented MUMPS to exercise GMRES divergence");
    }
    const auto result = fd::solve_floquet_shared_domain_sparse_modal_spectrum(
        operator_view, spectral);
    if (force_inner_failure) {
        if (had_previous_aug_shift) {
            check(setenv("FULLMAG_FLOQUET_AUGMENTED_SHIFT",
                         previous_aug_shift_value.c_str(), 1) == 0,
                  "augmented shift environment is restored after forced inner failure");
        } else {
            check(unsetenv("FULLMAG_FLOQUET_AUGMENTED_SHIFT") == 0,
                  "augmented shift environment is cleared after forced inner failure");
        }
    }
    if (had_previous_action_diagnostic) {
        check(set_action_diagnostic_environment(
                  previous_action_diagnostic_value.c_str()) == 0,
              "action-only diagnostic environment is restored after the prepared regression");
    } else {
        check(clear_action_diagnostic_environment() == 0,
              "action-only diagnostic environment is cleared after the prepared regression");
    }
#if FULLMAG_FEM_WITH_SLEPC
    check(result.floquet_schur_action_diagnostic.requested,
          "native regression records that the action-only diagnostic was requested");
    check(result.floquet_schur_action_diagnostic.pre_eps_only &&
              !result.floquet_schur_action_diagnostic.dense_materialization &&
              std::strcmp(
                  result.floquet_schur_action_diagnostic.workspace_scope,
                  "isolated_clone_of_production_context") == 0 &&
              result.floquet_schur_action_diagnostic.expected_action_count == 9 &&
              result.floquet_schur_action_diagnostic.action_count <= 9,
          "action-only diagnostic is bounded, pre-EPS, and does not materialize a dense operator");
    if (force_inner_failure) {
        const auto &failure_probe = result.shifted_ksp_failure_probe;
        std::fprintf(
            stderr,
            "FORCED_INNER_FAILURE_DIAGNOSTIC status=%s failure_reason=%s "
            "process_unsafe_before_solve=%d "
            "eps_api_error_available=%d eps_api_error=%d "
            "eps_stop_reason_available=%d eps_stop_reason=%d "
            "ksp_diagnostics_available=%d ksp_reason_available=%d ksp_reason=%d "
            "ksp_true_residual_available=%d true_probe_attempts=%llu "
            "true_probes=%llu true_probe_measurement_failures=%llu "
            "true_probe_auxiliary_failures=%llu true_build_reason_available=%d "
            "true_build_reason=%d\n",
            result.status != nullptr ? result.status : "(null)",
            result.unsupported_reason != nullptr
                ? result.unsupported_reason
                : "(null)",
            process_unsafe_before_solve ? 1 : 0,
            result.eps_solve_error_available ? 1 : 0,
            result.eps_solve_error_code,
            result.eps_converged_reason_available ? 1 : 0,
            result.eps_converged_reason,
            result.ksp_diagnostics_available ? 1 : 0,
            result.ksp_converged_reason_available ? 1 : 0,
            result.ksp_converged_reason,
            result.ksp_last_true_residual_available ? 1 : 0,
            static_cast<unsigned long long>(failure_probe.true_probe_attempt_count),
            static_cast<unsigned long long>(failure_probe.true_probe_count),
            static_cast<unsigned long long>(
                failure_probe.true_probe_measurement_failure_count),
            static_cast<unsigned long long>(
                failure_probe.true_probe_auxiliary_measurement_failure_count),
            failure_probe.last_true_build_reason_available ? 1 : 0,
            failure_probe.last_true_build_reason);
        check(!process_unsafe_before_solve,
              "forced inner failure scenario must start before any process-unsafe solver state");
        check(!result.ok && result.accepted_modes.empty(),
              "inner KSP failure must remain fail-closed");
        check(!result.ksp_diagnostics_available &&
                  !result.ksp_converged_reason_available &&
                  !result.ksp_last_true_residual_available,
              "hard EPS error leaves final KSP queries and postsolve true residual unavailable");
        check(result.ksp_monitor_registered &&
                  result.ksp_monitor_observation_count > 0 &&
                  result.ksp_monitor_last_iteration_available &&
                  result.ksp_monitor_last_iteration > 0 &&
                  result.ksp_monitor_recursive_residual_available &&
                  std::isfinite(result.ksp_monitor_recursive_residual_norm) &&
                  result.ksp_monitor_last_reason_available,
              "hard EPS error retains the in-solve recursive residual and observed reason without promoting them to final diagnostics");
        check(std::strcmp(result.floquet_schur_action_diagnostic.status, "disabled") != 0,
              "pre-EPS action diagnostic remains observable on the hard EPS failure path");
        return;
    }
    check(result.ksp_monitor_registered &&
              result.ksp_monitor_observation_count > 0 &&
              result.ksp_monitor_last_iteration_available &&
              result.ksp_monitor_recursive_residual_available &&
              result.ksp_monitor_last_reason_available,
          "successful solve retains the distinct shifted-KSP monitor observation");
    check(result.floquet_schur_action_diagnostic.available &&
              std::strcmp(result.floquet_schur_action_diagnostic.status, "measured") == 0 &&
              result.floquet_schur_action_diagnostic.action_count == 9 &&
              std::isfinite(
                  result.floquet_schur_action_diagnostic.homogeneity_tiny_relative_defect) &&
              std::isfinite(
                  result.floquet_schur_action_diagnostic.mat_shell_reconstruction_relative_defect),
          "native regression measures the bounded action-only probe and MatShell callback before EPS");
#endif
    check(result.execution_policy != nullptr &&
              std::strcmp(result.execution_policy, "petsc_sequential_cpu") == 0,
          "native Floquet result exposes the sequential PETSc policy");
    check(result.execution_scope != nullptr &&
              std::strcmp(result.execution_scope, "single_process_shared_memory") == 0,
          "native Floquet result exposes its single-process execution scope");
    check(result.communicator != nullptr &&
              std::strcmp(result.communicator, "PETSC_COMM_SELF") == 0,
          "native Floquet result exposes the PETSc communicator");
    check(result.scalability_scope != nullptr &&
              std::strcmp(result.scalability_scope, "single_process_only") == 0,
          "native Floquet result does not claim distributed scalability");
    check(result.poisson_ksp_type != nullptr &&
              std::strcmp(result.poisson_ksp_type, "preonly") == 0 &&
              result.poisson_pc_type != nullptr &&
              std::strcmp(result.poisson_pc_type, "lu") == 0,
          "native Floquet result exposes the Poisson LU policy");
    check(result.poisson_factorization_shift_policy != nullptr &&
              std::strcmp(
                  result.poisson_factorization_shift_policy,
                  "MAT_SHIFT_NONE") == 0,
          "native Floquet Poisson inversion preserves the original operator");
    check(result.poisson_iteration_semantics != nullptr &&
              std::strcmp(
                  result.poisson_iteration_semantics,
                  "preonly_factorization_no_iterative_convergence") == 0,
          "native Floquet result distinguishes Poisson factorization from iteration");
    const bool uses_augmented_mumps =
        result.pc_type != nullptr &&
        std::strcmp(result.pc_type, "shell") == 0 &&
        result.factorization_package != nullptr &&
        std::strcmp(result.factorization_package, "mumps") == 0;
    const bool uses_magnetic_lu =
        result.pc_type != nullptr &&
        std::strcmp(result.pc_type, "lu") == 0 &&
        result.factorization_package != nullptr &&
        std::strcmp(result.factorization_package, "petsc_default_lu") == 0;
    check(result.ksp_type != nullptr &&
              (std::strcmp(result.ksp_type, "gmres") == 0 ||
               std::strcmp(result.ksp_type, "fgmres") == 0) &&
              (uses_augmented_mumps || uses_magnetic_lu),
          "native Floquet result exposes the shifted FGMRES/MUMPS or GMRES/LU policy");
#if FULLMAG_FEM_WITH_SLEPC
    const bool uses_gmres =
        result.ksp_type != nullptr && std::strcmp(result.ksp_type, "gmres") == 0;
    check(result.ksp_restart == 8 &&
              (!uses_gmres ||
               std::abs(result.ksp_breakdown_tolerance - 2.0) <=
                   std::numeric_limits<double>::epsilon()),
          "native Floquet result exposes the bounded GMRES/FGMRES restart policy");
    check(result.factorization_shift_policy != nullptr &&
              (std::strstr(result.factorization_shift_policy, "magnetic_only_") ==
                   result.factorization_shift_policy ||
               std::strstr(result.factorization_shift_policy, "augmented_exact_shift_mumps") ==
                   result.factorization_shift_policy),
          "large native Floquet systems use augmented MUMPS or magnetic-only preconditioner");
    check(result.ok, result.unsupported_reason);
    check(result.accepted_mode_count == 1,
          "native Floquet MatShell regression accepts one requested mode");
    check(result.solver_adapter != nullptr &&
              std::strcmp(result.solver_adapter, "floquet_airbox_cpu_schur_slepc") == 0,
          "native Floquet MatShell regression reports its native adapter");
    const fd::SLEPcModalAcceptedMode &mode = result.accepted_modes.front();
    check(mode.floquet_mode_vector_physical_complex,
          "native Floquet mode exposes a physical complex q vector");
    check(mode.mode_vector.size() == q_dimension,
          "native Floquet physical q vector has the original complex dimension");
    check(mode.floquet_potential_real_split.size() == 1u,
          "native Floquet mode exposes the physical scalar potential");
    check(std::abs(mode.frequency_hz - expected_frequency_hz) < 1.0e-4,
          "native Floquet mode uses the analytical frequency after rotation");
    check(std::abs(mode.lambda_real) < 1.0e-6 &&
              std::abs(mode.lambda_imag - expected_omega) < 1.0e-3,
          "native Floquet mode restores the canonical lambda=i*omega convention");
    check(!mode.floquet_descriptor_certified,
          "native reduced blocks do not claim full descriptor certification");
    check(std::abs(mode.floquet_potential_real_split[0]) > 1.0e-6,
          "native Floquet scalar potential remains nonzero under coupling");

    const auto a_q_q = complex_csr_matvec_for_test(a_qq, mode.mode_vector);
    const auto a_q_phi = complex_csr_matvec_for_test(
        a_qphi, mode.floquet_potential_real_split);
    const auto b_q = complex_csr_matvec_for_test(b_qq, mode.mode_vector);
    const auto p_phi = complex_csr_matvec_for_test(
        p, mode.floquet_potential_real_split);
    const auto a_phi_q = complex_csr_matvec_for_test(a_phiq, mode.mode_vector);
    std::vector<std::complex<double>> magnetic_residual(q_dimension);
    for (std::size_t index = 0u; index < q_dimension; ++index) {
        magnetic_residual[index] = a_q_q[index] + a_q_phi[index] -
            std::complex<double>(0.0, mode.lambda_imag) * b_q[index];
    }
    const double magnetic_denominator = complex_norm_for_test(a_q_q) +
        complex_norm_for_test(a_q_phi) +
        std::abs(mode.lambda_imag) * complex_norm_for_test(b_q);
    const double magnetic_relative_residual =
        complex_norm_for_test(magnetic_residual) /
        (magnetic_denominator + std::numeric_limits<double>::min());
    check(magnetic_relative_residual < 1.0e-7,
          "native Floquet physical q/phi satisfies the original magnetic block");
    std::vector<std::complex<double>> potential_residual(1u);
    potential_residual[0u] = p_phi[0u] + a_phi_q[0u];
    check(complex_norm_for_test(potential_residual) < 1.0e-7,
          "native Floquet physical q/phi satisfies the original Poisson block");
#else
    check(!result.ok, "native Floquet endpoint stays unavailable without SLEPc");
    check(result.status != nullptr && std::strcmp(result.status, "unavailable") == 0,
          "native Floquet endpoint reports unavailable without SLEPc");
    check(result.unsupported_reason != nullptr &&
              std::strcmp(result.unsupported_reason, "slepc_not_available") == 0,
          "native Floquet endpoint reports the SLEPc capability failure");
#endif
}

void finalizes_certified_candidates_by_tangent_mass_before_nearest_cap()
{
    constexpr std::size_t q_dimension = 4u;
    constexpr double base_frequency_hz = 1.0e6;
    const fd::PoissonAirboxSharedDomainComplexCsrMatrix positive_tangent_mass{
        4u,
        4u,
        {0u, 2u, 4u, 5u, 6u},
        {0u, 1u, 0u, 1u, 2u, 3u},
        {{1.0, 0.0}, {0.99, 0.0}, {0.99, 0.0},
         {1.0, 0.0}, {1.0, 0.0}, {1.0, 0.0}},
    };

    const auto make_candidate = [q_dimension](
        int eigenpair_index,
        double frequency_hz,
        double target_distance,
        double residual,
        std::complex<double> amplitude,
        std::size_t component) {
        fd::detail::CertifiedFloquetModalCandidate candidate{};
        candidate.mode.floquet_descriptor_certified = true;
        candidate.mode.floquet_seam_frame_certified = true;
        candidate.mode.floquet_gauge_policy_satisfied = true;
        candidate.mode.floquet_mode_vector_physical_complex = true;
        candidate.mode.floquet_magnetic_residual = residual;
        candidate.mode.floquet_potential_residual = residual * 2.0;
        candidate.mode.floquet_potential_real_split = {
            std::complex<double>(static_cast<double>(eigenpair_index), 0.5)};
        candidate.mode.eigenpair_index = eigenpair_index;
        candidate.mode.lambda_real = -static_cast<double>(eigenpair_index);
        candidate.mode.lambda_imag = static_cast<double>(eigenpair_index) * 3.0;
        candidate.mode.frequency_hz = frequency_hz;
        candidate.mode.relative_residual = residual;
        candidate.mode.mode_vector.assign(q_dimension, std::complex<double>{});
        candidate.mode.mode_vector[component] = amplitude;
        candidate.target_distance = target_distance;
        return candidate;
    };

    std::vector<fd::detail::CertifiedFloquetModalCandidate> certified_candidates;
    certified_candidates.push_back(make_candidate(
        101, base_frequency_hz, 0.0005, 1.0e-6, {2.0, 0.5}, 0u));
    certified_candidates.push_back(make_candidate(
        202, base_frequency_hz + 0.001, 0.0005, 2.0e-6, {5.0, -1.0}, 1u));
    certified_candidates.push_back(make_candidate(
        303, base_frequency_hz + 0.002, 0.0015, 3.0e-6, {7.0, 0.25}, 2u));
    certified_candidates.push_back(make_candidate(
        404, base_frequency_hz + 400.0, 399.9995, 4.0e-6, {11.0, 0.0}, 3u));

    const auto finalization = fd::detail::finalize_certified_floquet_candidates(
        certified_candidates,
        q_dimension,
        &positive_tangent_mass,
        2u);
    check(finalization.success && finalization.failure_reason == nullptr,
          "certified candidate finalizer accepts a valid positive tangent mass");
    check(finalization.accepted_candidates.size() == 2u,
          "mass deduplication precedes the requested nearest-mode publication cap");

    const auto &first = finalization.accepted_candidates[0].mode;
    const auto &second = finalization.accepted_candidates[1].mode;
    check(first.eigenpair_index == 101 && second.eigenpair_index == 303,
          "mass overlap collapses the duplicate cluster, preserves the mass-orthogonal mode, and caps out the farther mode");
    check(first.mode_vector[0] == std::complex<double>(2.0, 0.5) &&
              second.mode_vector[2] == std::complex<double>(7.0, 0.25) &&
              first.mode_vector[1] == std::complex<double>{} &&
              second.mode_vector[0] == std::complex<double>{},
          "comparison normalization does not alter original candidate amplitudes or vectors");
    check(first.floquet_potential_real_split[0] ==
                  std::complex<double>(101.0, 0.5) &&
              second.floquet_potential_real_split[0] ==
                  std::complex<double>(303.0, 0.5) &&
              first.floquet_magnetic_residual == 1.0e-6 &&
              second.floquet_magnetic_residual == 3.0e-6 &&
              first.floquet_descriptor_certified &&
              second.floquet_seam_frame_certified &&
              first.lambda_real == -101.0 && second.lambda_imag == 909.0,
          "finalization preserves each source mode's phi, certificates, residuals, and eigenpair provenance");
    check(first.positive_frequency_pair_index == 0 &&
              second.positive_frequency_pair_index == 1 &&
              first.frequency_hz < second.frequency_hz,
          "survivors receive local indices after nearest selection and frequency ordering");

    const auto missing_metric = fd::detail::finalize_certified_floquet_candidates(
        certified_candidates, q_dimension, nullptr, 2u);
    check(!missing_metric.success &&
              std::strcmp(
                  missing_metric.failure_reason,
                  "floquet_shared_domain_positive_tangent_mass_missing") == 0,
          "finalizer fails closed when the positive tangent mass is missing");
}

void normalizes_si_scale_floquet_pencil()
{
#if FULLMAG_FEM_WITH_SLEPC
    constexpr std::size_t q_dimension = 8u;
    constexpr double coefficient_scale = 1.0e-60;
    constexpr double frequency_hz = 1.0e6;
    std::vector<std::complex<double>> a_diagonal(q_dimension);
    std::vector<std::complex<double>> b_diagonal(
        q_dimension, std::complex<double>(0.0, -coefficient_scale));
    for (std::size_t row = 0u; row < q_dimension; ++row) {
        a_diagonal[row] = coefficient_scale * fd::omega_rad_s_from_frequency_hz(
            frequency_hz + 2.0e5 * static_cast<double>(row));
    }
    const auto a_qq = diagonal_complex_csr(q_dimension, a_diagonal);
    const auto b_qq = diagonal_complex_csr(q_dimension, b_diagonal);
    const auto positive_tangent_mass = diagonal_complex_csr(
        q_dimension,
        std::vector<std::complex<double>>(
            q_dimension, std::complex<double>(1.0, 0.0)));
    const auto p = diagonal_complex_csr(1u, {1.0});
    const auto a_qphi = q_to_phi_complex_csr(q_dimension, 0.0);
    const auto a_phiq = phi_to_q_complex_csr(q_dimension, 0.0);
    fd::FloquetSharedDomainSparseModalOperator operator_view{};
    operator_view.a_qq = &a_qq;
    operator_view.b_qq = &b_qq;
    operator_view.positive_tangent_mass = &positive_tangent_mass;
    operator_view.p = &p;
    operator_view.a_qphi = &a_qphi;
    operator_view.a_phiq = &a_phiq;
    operator_view.q_complex_dof_count = q_dimension;
    operator_view.phi_dof_count = 1u;

    fd::SLEPcSparseGyrotropicModalEigenRequest request{};
    request.tangent_dof_count = static_cast<int>(q_dimension);
    request.requested_mode_count = 1;
    request.target_frequency_hz = frequency_hz + 1.0e4;
    request.frequency_min_hz = 0.9 * frequency_hz;
    request.frequency_max_hz = 1.1 * frequency_hz;
    request.residual_tolerance = 1.0e-8;
    request.max_outer_iterations = 160;
    request.max_linear_iterations = 96;
    const auto result = fd::solve_floquet_shared_domain_sparse_modal_spectrum(
        operator_view, request);
    check(result.operator_normalization_scale > 1.0e40,
          "SI-scale generalized Floquet pencil is normalized before sparse LU");
    check(std::isfinite(result.preconditioner_normalization_scale) &&
              result.preconditioner_normalization_scale > 0.0,
          "shifted preconditioner reports a finite positive normalization");
    check(result.factorization_shift_policy != nullptr &&
              std::strstr(result.factorization_shift_policy,
                          "exact_schur_materialized_") ==
                  result.factorization_shift_policy,
          "small native Floquet systems precondition with the materialized exact Schur action");
    check(std::isfinite(result.factorization_shift_amount) &&
              result.factorization_shift_amount > 0.0,
          "preconditioner LU reports its resolved positive shift amount");
    check(result.ok, result.unsupported_reason);
    check(std::abs(result.frequency_hz - frequency_hz) < 1.0e-2,
          "pencil scaling preserves the physical eigenfrequency");
    check(result.positive_frequency_candidate_count > 0 &&
              result.frequency_window_candidate_count > 0,
          "native Floquet diagnostics count positive candidates in the target window");
    check(result.residual_evaluation_candidate_count > 0,
          "native Floquet diagnostics report evaluated residual candidates");
    check(std::isfinite(result.max_candidate_relative_residual) &&
              std::isfinite(result.max_eps_normalized_absolute_residual) &&
              std::isfinite(result.max_floquet_magnetic_relative_residual) &&
              std::isfinite(result.max_floquet_potential_relative_residual),
          "native Floquet diagnostics expose finite residual components");
    check(result.ksp_diagnostics_available &&
              result.ksp_converged_reason_available &&
              result.ksp_converged_reason > 0 &&
              result.linear_iterations_total > 0 &&
              result.ksp_last_iterations > 0 &&
              std::isfinite(result.ksp_final_residual),
          "Floquet diagnostics report the inner shift-invert KSP work and stop reason");
    check(result.shifted_ksp_configuration_before_eps_available &&
              result.shifted_ksp_pc_side_before_eps == static_cast<int>(PC_RIGHT) &&
              result.shifted_ksp_norm_type_before_eps ==
                  static_cast<int>(KSP_NORM_UNPRECONDITIONED),
          "Floquet diagnostics capture configured KSP settings before EPS independently of last-solve telemetry");
    check(result.ksp_last_true_residual_available &&
              std::isfinite(result.ksp_last_rhs_norm) &&
              result.ksp_last_rhs_norm > 0.0 &&
              std::isfinite(result.ksp_last_true_residual_norm) &&
              std::isfinite(result.ksp_last_true_relative_residual) &&
              result.ksp_last_true_relative_residual < 1.0e-8 &&
              result.ksp_true_residual_sample_count > 0 &&
              result.ksp_true_residual_measurement_failure_count == 0 &&
              std::isfinite(result.ksp_max_true_relative_residual) &&
              result.ksp_max_true_relative_residual >=
                  result.ksp_last_true_relative_residual &&
              result.ksp_pc_side == static_cast<int>(PC_RIGHT) &&
              result.ksp_norm_type == static_cast<int>(KSP_NORM_UNPRECONDITIONED),
          "Floquet diagnostics check the last solve against the original shifted shell");
    check(std::isfinite(result.worst_candidate_unprojected_magnetic_relative_residual) &&
              std::isfinite(result.worst_candidate_rotated_imaginary_rad_s) &&
              std::isfinite(result.worst_candidate_q_projection_ratio) &&
              result.worst_candidate_q_projection_ratio > 0.0,
          "Floquet diagnostics expose the unprojected candidate and reconstruction norm");
    check(result.eps_monitor_iteration > 0 &&
              result.eps_monitor_iteration <= result.outer_iterations,
          "Floquet EPS monitor records an iteration from the completed solve");
    check(result.eps_converged_reason_available && result.eps_converged_reason > 0,
          "converged Floquet fixture exposes the native EPS stop reason");
    check(result.eps_dimensions_available && result.eps_nev > 0 &&
              result.eps_ncv >= result.eps_nev,
          "Floquet diagnostics expose the resolved Krylov-Schur dimensions");
    check(result.max_candidate_relative_residual <= request.residual_tolerance,
          "native Floquet acceptance uses the requested physical block residual");
    const double expected_eps_tolerance = std::max(
        100.0 * std::numeric_limits<double>::epsilon(),
        1.0e-3 * request.residual_tolerance);
    check(std::abs(result.eps_normalized_absolute_tolerance - expected_eps_tolerance) <=
              std::numeric_limits<double>::epsilon() * expected_eps_tolerance,
          "SLEPc absolute true-residual prefilter uses the configured safety factor");
    check(result.max_eps_normalized_absolute_residual <=
              result.eps_normalized_absolute_tolerance,
          "converged EPS candidates satisfy the configured absolute true-residual cutoff");
#endif
}

void refills_native_floquet_nev_before_tangent_mass_cap()
{
#if FULLMAG_FEM_WITH_SLEPC
    constexpr std::size_t q_dimension = 8u;
    constexpr double coefficient_scale = 1.0e-60;
    constexpr double spectral_center_hz = 1.0e6;
    constexpr double shift_frequency_hz = spectral_center_hz - 1.0e4;
    // Preserve the original q=8 fixture for the dimension-limited and
    // cancellation cases below. Its real-split dimension caps NCV at 16, so
    // the separate q=32 operator is required to exercise a real NEV refill.
    const double frequency_offsets_hz[q_dimension] = {
        -0.003, -0.001, 0.001, 0.003, 0.2, 0.4, 0.6, 0.8};
    std::vector<std::complex<double>> a_diagonal(q_dimension);
    const std::vector<std::complex<double>> b_diagonal(
        q_dimension, std::complex<double>(0.0, -coefficient_scale));
    for (std::size_t row = 0u; row < q_dimension; ++row) {
        a_diagonal[row] = coefficient_scale * fd::omega_rad_s_from_frequency_hz(
            spectral_center_hz + frequency_offsets_hz[row]);
    }
    const auto a_qq = diagonal_complex_csr(q_dimension, a_diagonal);
    const auto b_qq = diagonal_complex_csr(q_dimension, b_diagonal);
    const auto positive_tangent_mass = correlated_mass_csr(
        q_dimension, 4u, 0.99);
    const auto p = diagonal_complex_csr(1u, {1.0});
    const auto a_qphi = q_to_phi_complex_csr(q_dimension, 0.0);
    const auto a_phiq = phi_to_q_complex_csr(q_dimension, 0.0);
    fd::FloquetSharedDomainSparseModalOperator operator_view{};
    operator_view.a_qq = &a_qq;
    operator_view.b_qq = &b_qq;
    operator_view.positive_tangent_mass = &positive_tangent_mass;
    operator_view.p = &p;
    operator_view.a_qphi = &a_qphi;
    operator_view.a_phiq = &a_phiq;
    operator_view.q_complex_dof_count = q_dimension;
    operator_view.phi_dof_count = 1u;

    const auto make_request = [=](int requested_count, int outer_budget) {
        fd::SLEPcSparseGyrotropicModalEigenRequest request{};
        request.tangent_dof_count = static_cast<int>(q_dimension);
        request.requested_mode_count = requested_count;
        request.target_frequency_hz = shift_frequency_hz;
        request.frequency_min_hz = spectral_center_hz - 1.0;
        request.frequency_max_hz = spectral_center_hz + 1.0;
        request.residual_tolerance = 1.0e-10;
        request.max_outer_iterations = outer_budget;
        request.max_linear_iterations = 96;
        return request;
    };

    constexpr std::size_t refill_q_dimension = 32u;
    constexpr double refill_spectral_center_hz = 1.0e6;
    constexpr double refill_window_half_width_hz = 1.0e5;
    constexpr double refill_shift_frequency_hz =
        refill_spectral_center_hz - 1.05e5;
    // EPS may converge more Ritz pairs than the requested NEV.  Put the
    // second in-window mode at physical distance rank 15, within the fixed
    // real-split NCV=32 refill ceiling but beyond the five physical modes
    // delivered by the old fixture's first NEV=4 solve.  Actual first-pool
    // telemetry below, rather than this ordering alone, proves the refill.
    std::vector<double> refill_frequency_offsets_hz{
        -1.1e5, -0.95e5, -1.3e5, -1.6e5, -0.35e5,
        -1.2e5, -1.25e5, -1.35e5, -1.4e5, -1.45e5,
        -1.5e5, -1.55e5, -1.65e5, -1.7e5, -1.74e5};
    for (std::size_t index = refill_frequency_offsets_hz.size();
         index < refill_q_dimension;
         ++index) {
        refill_frequency_offsets_hz.push_back(
            2.0e5 + 1.0e4 * static_cast<double>(index - 15u));
    }
    check(refill_frequency_offsets_hz.size() == refill_q_dimension,
          "provider refill fixture contains its full real-split spectral basis");
    int refill_fixture_window_mode_count = 0;
    for (std::size_t index = 0u;
         index < refill_frequency_offsets_hz.size();
         ++index) {
        const double frequency_hz =
            refill_spectral_center_hz + refill_frequency_offsets_hz[index];
        if (frequency_hz >= refill_spectral_center_hz -
                refill_window_half_width_hz &&
            frequency_hz <= refill_spectral_center_hz +
                refill_window_half_width_hz) {
            ++refill_fixture_window_mode_count;
        }
        if (index >= 5u && index < 15u) {
            check(frequency_hz < refill_spectral_center_hz -
                      refill_window_half_width_hz,
                  "closer refill competitors remain strictly below the requested window");
        }
        if (index >= 15u) {
            check(refill_frequency_offsets_hz[index] >= 2.0e5 &&
                      (index == 15u ||
                       refill_frequency_offsets_hz[index] -
                               refill_frequency_offsets_hz[index - 1u] >=
                           1.0e4),
                  "all added Floquet refill modes stay separated outside the requested window");
        }
    }
    check(refill_fixture_window_mode_count == 2,
          "only the two independently specified refill modes lie in the requested window");
    const double second_window_distance_hz = std::abs(
        refill_spectral_center_hz + refill_frequency_offsets_hz[4u] -
        refill_shift_frequency_hz);
    const auto closer_physical_mode_count = std::count_if(
        refill_frequency_offsets_hz.begin(),
        refill_frequency_offsets_hz.end(),
        [=](double offset_hz) {
            return std::abs(refill_spectral_center_hz + offset_hz -
                       refill_shift_frequency_hz) < second_window_distance_hz;
        });
    check(closer_physical_mode_count == 14,
          "the second in-window mode has physical distance rank fifteen");

    std::vector<std::complex<double>> refill_a_diagonal(refill_q_dimension);
    const std::vector<std::complex<double>> refill_b_diagonal(
        refill_q_dimension, std::complex<double>(0.0, -coefficient_scale));
    for (std::size_t row = 0u; row < refill_q_dimension; ++row) {
        refill_a_diagonal[row] = coefficient_scale *
            fd::omega_rad_s_from_frequency_hz(
                refill_spectral_center_hz + refill_frequency_offsets_hz[row]);
    }
    const auto refill_a_qq = diagonal_complex_csr(
        refill_q_dimension, refill_a_diagonal);
    const auto refill_b_qq = diagonal_complex_csr(
        refill_q_dimension, refill_b_diagonal);
    const auto refill_positive_tangent_mass = diagonal_complex_csr(
        refill_q_dimension,
        std::vector<std::complex<double>>(
            refill_q_dimension, std::complex<double>(1.0, 0.0)));
    const auto refill_p = diagonal_complex_csr(1u, {1.0});
    const auto refill_a_qphi = q_to_phi_complex_csr(refill_q_dimension, 0.0);
    const auto refill_a_phiq = phi_to_q_complex_csr(refill_q_dimension, 0.0);
    fd::FloquetSharedDomainSparseModalOperator refill_operator_view{};
    refill_operator_view.a_qq = &refill_a_qq;
    refill_operator_view.b_qq = &refill_b_qq;
    refill_operator_view.positive_tangent_mass = &refill_positive_tangent_mass;
    refill_operator_view.p = &refill_p;
    refill_operator_view.a_qphi = &refill_a_qphi;
    refill_operator_view.a_phiq = &refill_a_phiq;
    refill_operator_view.q_complex_dof_count = refill_q_dimension;
    refill_operator_view.phi_dof_count = 1u;

    const auto make_refill_request = [=](int requested_count, int outer_budget) {
        fd::SLEPcSparseGyrotropicModalEigenRequest request{};
        request.tangent_dof_count = static_cast<int>(refill_q_dimension);
        request.requested_mode_count = requested_count;
        request.target_frequency_hz = refill_shift_frequency_hz;
        request.frequency_min_hz = refill_spectral_center_hz -
            refill_window_half_width_hz;
        request.frequency_max_hz = refill_spectral_center_hz +
            refill_window_half_width_hz;
        request.residual_tolerance = 1.0e-10;
        request.max_outer_iterations = outer_budget;
        request.max_linear_iterations = 96;
        return request;
    };
    const auto report_refill_diagnostics = [](
        const char *label,
        const fd::SLEPcTinyGyrotropicModalEigenResult &result) {
        const auto &probe = result.shifted_ksp_failure_probe;
        std::fprintf(
            stderr,
            "DIAG: %s ok=%d status=%s reason=%s attempts=%d solved=%d "
            "finalized_attempt=%d first_pool_available=%d first_unique=%d "
            "initial_nev=%d current_nev=%d finalized_nev=%d "
            "initial_ncv=%d ncv=%d initial_mpd=%d mpd=%d "
            "positive=%d window=%d residual_eval=%d residual_rejected=%d "
            "unique=%d accepted=%d max_residual=%.17g outer=%d/%d "
            "converged=%d eps_reason_available=%d eps_reason=%d "
            "probe_attempt=%d probe_nev=%lld probe_ncv=%lld "
            "callback_count=%llu callback_available=%d callback_iteration=%lld "
            "default_reason=%d:%d post_gate_reason=%d:%d "
            "probe_attempts=%llu probes=%llu probe_measurement_failures=%llu\n",
            label,
            result.ok ? 1 : 0,
            result.status != nullptr ? result.status : "",
            result.unsupported_reason != nullptr ? result.unsupported_reason : "",
            result.eps_attempt_count,
            result.eps_solved_attempt_count,
            result.eps_finalized_attempt_number,
            result.eps_first_attempt_unique_certified_mode_count_available ? 1 : 0,
            result.eps_first_attempt_unique_certified_mode_count,
            result.eps_initial_nev,
            result.eps_nev,
            result.eps_finalized_nev,
            result.eps_initial_ncv,
            result.eps_ncv,
            result.eps_initial_mpd,
            result.eps_mpd,
            result.positive_frequency_candidate_count,
            result.frequency_window_candidate_count,
            result.residual_evaluation_candidate_count,
            result.residual_rejection_count,
            result.eps_unique_certified_mode_count,
            result.accepted_mode_count,
            result.max_candidate_relative_residual,
            result.outer_iterations,
            result.max_outer_iterations,
            result.converged_eigenpair_count,
            result.eps_converged_reason_available ? 1 : 0,
            result.eps_converged_reason,
            probe.eps_attempt_number,
            static_cast<long long>(probe.eps_nev_argument),
            static_cast<long long>(probe.eps_ncv_argument),
            static_cast<unsigned long long>(probe.callback_count),
            probe.callback_observation_available ? 1 : 0,
            static_cast<long long>(probe.last_callback_iteration),
            probe.last_default_reason_available ? 1 : 0,
            probe.last_default_reason,
            probe.last_reason_after_gate_available ? 1 : 0,
            probe.last_reason_after_gate,
            static_cast<unsigned long long>(probe.true_probe_attempt_count),
            static_cast<unsigned long long>(probe.true_probe_count),
            static_cast<unsigned long long>(
                probe.true_probe_measurement_failure_count));
    };

    const auto refill_request = make_refill_request(2, 160);
    const auto refill_result = fd::solve_floquet_shared_domain_sparse_modal_spectrum(
        refill_operator_view, refill_request);
    const double expected_first_refill_frequency_hz =
        refill_spectral_center_hz + refill_frequency_offsets_hz[1u];
    const double expected_second_refill_frequency_hz =
        refill_spectral_center_hz + refill_frequency_offsets_hz[4u];
    constexpr double expected_refill_frequency_tolerance_hz = 1.0e-3;
    bool saw_expected_first_refill_frequency = false;
    bool saw_expected_second_refill_frequency = false;
    bool refill_residuals_accepted = refill_result.accepted_modes.size() == 2u;
    for (const fd::SLEPcModalAcceptedMode &mode : refill_result.accepted_modes) {
        saw_expected_first_refill_frequency =
            saw_expected_first_refill_frequency ||
            std::abs(mode.frequency_hz - expected_first_refill_frequency_hz) <=
                expected_refill_frequency_tolerance_hz;
        saw_expected_second_refill_frequency =
            saw_expected_second_refill_frequency ||
            std::abs(mode.frequency_hz - expected_second_refill_frequency_hz) <=
                expected_refill_frequency_tolerance_hz;
        refill_residuals_accepted = refill_residuals_accepted &&
            mode.relative_residual <= refill_request.residual_tolerance;
    }
    const bool refill_expected_frequencies_present =
        refill_result.accepted_modes.size() == 2u &&
        saw_expected_first_refill_frequency &&
        saw_expected_second_refill_frequency;
    const bool refill_first_pool_observed_incomplete =
        refill_result.eps_first_attempt_unique_certified_mode_count_available &&
        refill_result.eps_first_attempt_unique_certified_mode_count == 1;
    const bool refill_attempt_telemetry_consistent =
        refill_result.eps_attempt_count >= 2 &&
        refill_result.eps_solved_attempt_count >= 2 &&
        refill_result.eps_finalized_attempt_number ==
            refill_result.eps_solved_attempt_count;
    const bool refill_dimensions_resolved_and_fixed =
        refill_result.eps_dimensions_available &&
        refill_result.eps_initial_nev == 4 &&
        refill_result.eps_nev > refill_result.eps_initial_nev &&
        refill_result.eps_initial_ncv == 32 &&
        refill_result.eps_ncv == refill_result.eps_initial_ncv &&
        refill_result.eps_initial_mpd > 0 &&
        refill_result.eps_mpd == refill_result.eps_initial_mpd &&
        refill_result.eps_nev < refill_result.eps_ncv;
    const bool refill_primary_contract =
        refill_result.ok && refill_result.accepted_mode_count == 2 &&
        refill_result.eps_unique_certified_mode_count == 2 &&
        refill_first_pool_observed_incomplete &&
        refill_attempt_telemetry_consistent &&
        refill_dimensions_resolved_and_fixed &&
        refill_expected_frequencies_present &&
        refill_residuals_accepted;
    if (!refill_primary_contract) {
        report_refill_diagnostics("native refill", refill_result);
    }
    check(refill_result.ok && refill_result.accepted_mode_count == 2,
          "native Floquet refill publishes the requested certified mode count");
    check(refill_attempt_telemetry_consistent,
          "native Floquet refill records attempts, safe solves, and the finalized pool identity");
    check(refill_first_pool_observed_incomplete,
          "the first finalized refill pool contains one certified mode before later attempts");
    check(refill_dimensions_resolved_and_fixed,
          "native Floquet refill grows NEV while holding the initial NCV and MPD fixed");
    check(refill_result.eps_unique_certified_mode_count == 2 &&
              refill_result.eps_cumulative_iterations_available &&
              refill_result.eps_iteration_budget_available &&
              refill_result.outer_iterations <= refill_result.max_outer_iterations &&
              refill_result.ksp_max_iterations == refill_request.max_linear_iterations,
          "native Floquet refill reports the unique certified pool within one cumulative EPS budget");
    check(refill_expected_frequencies_present,
          "refill returns both independently specified in-window eigenfrequencies");
    check(refill_residuals_accepted,
          "refilled modes retain the original descriptor residual gate");
    const auto first_mass_vector = complex_csr_matvec_for_test(
        refill_positive_tangent_mass, refill_result.accepted_modes[0].mode_vector);
    const auto second_mass_vector = complex_csr_matvec_for_test(
        refill_positive_tangent_mass, refill_result.accepted_modes[1].mode_vector);
    std::complex<double> mass_inner_product{};
    double first_mass_norm_squared = 0.0;
    double second_mass_norm_squared = 0.0;
    for (std::size_t index = 0u; index < refill_q_dimension; ++index) {
        mass_inner_product += std::conj(
            refill_result.accepted_modes[0].mode_vector[index]) *
            second_mass_vector[index];
        first_mass_norm_squared += std::real(
            std::conj(refill_result.accepted_modes[0].mode_vector[index]) *
            first_mass_vector[index]);
        second_mass_norm_squared += std::real(
            std::conj(refill_result.accepted_modes[1].mode_vector[index]) *
            second_mass_vector[index]);
    }
    const double normalized_mass_overlap = std::abs(mass_inner_product) /
        std::sqrt(first_mass_norm_squared * second_mass_norm_squared);
    check(std::isfinite(first_mass_norm_squared) && first_mass_norm_squared > 0.0 &&
              std::isfinite(second_mass_norm_squared) && second_mass_norm_squared > 0.0,
          "both returned Floquet modes have positive norm in the supplied tangent mass");
    check(std::isfinite(normalized_mass_overlap) &&
              normalized_mass_overlap < 0.90,
          "the returned nearest modes remain distinct in the positive tangent mass metric");

    const auto dimension_limited_request = make_request(9, 160);
    const auto dimension_limited_result =
        fd::solve_floquet_shared_domain_sparse_modal_spectrum(
            operator_view, dimension_limited_request);
    check(!dimension_limited_result.ok &&
              dimension_limited_result.status != nullptr &&
              std::strcmp(dimension_limited_result.status, "partial") == 0 &&
              dimension_limited_result.unsupported_reason != nullptr &&
              std::strcmp(
                  dimension_limited_result.unsupported_reason,
                  "floquet_nev_refill_dimension_limit_reached") == 0 &&
              dimension_limited_result.accepted_mode_count > 0 &&
              dimension_limited_result.accepted_mode_count < 9,
          "a dimension-limited refill returns only its certified partial pool");
    check(dimension_limited_result.eps_nev == 15 &&
              dimension_limited_result.eps_ncv == 16 &&
              dimension_limited_result.eps_mpd == 16,
          "the refill ceiling never exceeds the initially admitted Krylov dimensions");

    const auto budget_limited_request = make_refill_request(2, 1);
    const auto budget_limited_result =
        fd::solve_floquet_shared_domain_sparse_modal_spectrum(
            refill_operator_view, budget_limited_request);
    const bool budget_limit_is_an_actual_partial_refill =
        !budget_limited_result.ok &&
        budget_limited_result.status != nullptr &&
        std::strcmp(budget_limited_result.status, "partial") == 0 &&
        budget_limited_result.unsupported_reason != nullptr &&
        std::strcmp(
            budget_limited_result.unsupported_reason,
            "floquet_nev_refill_outer_iteration_budget_exhausted") == 0 &&
        budget_limited_result.accepted_mode_count == 1 &&
        budget_limited_result.eps_attempt_count == 1 &&
        budget_limited_result.eps_solved_attempt_count == 1 &&
        budget_limited_result.eps_first_attempt_unique_certified_mode_count_available &&
        budget_limited_result.eps_first_attempt_unique_certified_mode_count == 1 &&
        budget_limited_result.frequency_window_candidate_count > 0 &&
        budget_limited_result.residual_evaluation_candidate_count > 0 &&
        budget_limited_result.residual_rejection_count == 0;
    if (!budget_limit_is_an_actual_partial_refill) {
        report_refill_diagnostics("one-iteration budget", budget_limited_result);
    }
    check(!budget_limited_result.ok &&
              budget_limited_result.status != nullptr &&
              std::strcmp(budget_limited_result.status, "partial") == 0 &&
              budget_limited_result.unsupported_reason != nullptr &&
              std::strcmp(
                  budget_limited_result.unsupported_reason,
                  "floquet_nev_refill_outer_iteration_budget_exhausted") == 0 &&
              budget_limited_result.accepted_mode_count == 1,
          "one EPS iteration retains the one certified in-window mode and reports budget exhaustion");
    check(budget_limit_is_an_actual_partial_refill,
          "budget exhaustion is observed with a certified partial pool rather than residual rejection");
    check(budget_limited_result.eps_iteration_budget_available &&
              budget_limited_result.max_outer_iterations == 1 &&
              budget_limited_result.eps_cumulative_iterations_available &&
              budget_limited_result.outer_iterations == 1,
          "refill cannot reset or exceed the resolved total EPS iteration budget");

    CancelAfterPolls cancellation{};
    auto cancellation_request = make_request(2, 160);
    cancellation_request.cancel_user_data = &cancellation;
    cancellation_request.cancel_requested = cancel_after_polls;
    const auto cancelled_result =
        fd::solve_floquet_shared_domain_sparse_modal_spectrum(
            operator_view, cancellation_request);
    if (!cancelled_result.eps_converged_reason_available ||
        cancelled_result.eps_converged_reason != EPS_CONVERGED_USER ||
        !cancelled_result.eps_cancellation_observed) {
        std::fprintf(stderr,
                     "DIAG: EPS cancellation polls=%d attempts=%d solved=%d "
                     "observed=%d reason_available=%d reason=%d\n",
                     cancellation.poll_count,
                     cancelled_result.eps_attempt_count,
                     cancelled_result.eps_solved_attempt_count,
                     cancelled_result.eps_cancellation_observed ? 1 : 0,
                     cancelled_result.eps_converged_reason_available ? 1 : 0,
                     cancelled_result.eps_converged_reason);
    }
    check(!cancelled_result.ok &&
              cancelled_result.status != nullptr &&
              std::strcmp(cancelled_result.status, "cancelled") == 0 &&
              cancelled_result.eps_cancellation_observed &&
              cancelled_result.eps_attempt_count == 1 &&
              cancelled_result.eps_solved_attempt_count == 1 &&
              cancelled_result.eps_converged_reason_available &&
              cancelled_result.eps_converged_reason == EPS_CONVERGED_USER,
          "native EPS cancellation stops refill and remains distinct from convergence");

    CancelOnceOnPoll pre_solve_cancellation{};
    pre_solve_cancellation.cancel_on_poll = 1;
    auto pre_solve_request = make_request(2, 160);
    pre_solve_request.cancel_user_data = &pre_solve_cancellation;
    pre_solve_request.cancel_requested = cancel_once_on_poll;
    const auto pre_solve_result = fd::solve_floquet_shared_domain_sparse_modal_spectrum(
        operator_view, pre_solve_request);
    check(!pre_solve_result.ok &&
              pre_solve_result.status != nullptr &&
              std::strcmp(pre_solve_result.status, "cancelled") == 0 &&
              pre_solve_result.eps_cancellation_observed &&
              pre_solve_result.eps_attempt_count == 0 &&
              pre_solve_cancellation.fired,
          "one-shot cancellation before EPS setup remains a terminal cancellation");

    CancelOnceOnPoll one_shot_cancellation{};
    one_shot_cancellation.cancel_on_poll = 3;
    auto one_shot_request = make_request(2, 160);
    one_shot_request.cancel_user_data = &one_shot_cancellation;
    one_shot_request.cancel_requested = cancel_once_on_poll;
    const auto one_shot_result = fd::solve_floquet_shared_domain_sparse_modal_spectrum(
        operator_view, one_shot_request);
    check(!one_shot_result.ok &&
              one_shot_result.status != nullptr &&
              std::strcmp(one_shot_result.status, "cancelled") == 0 &&
              one_shot_result.eps_cancellation_observed &&
              one_shot_result.eps_attempt_count == 1 &&
              one_shot_result.eps_solved_attempt_count == 1 &&
              one_shot_result.eps_converged_reason_available &&
              one_shot_result.eps_converged_reason == EPS_CONVERGED_USER &&
              one_shot_cancellation.fired,
          "a one-shot cancellation after EPS starts remains terminal if later polls clear");
#endif
}

void captures_near_pole_failure_probe()
{
#if FULLMAG_FEM_WITH_SLEPC
    const ScopedFloquetDiagnosticEnvironment diagnostic_environment;
    check(diagnostic_environment.ready,
          "enable and later restore the existing opt-in Floquet diagnostics");
    constexpr std::size_t q_dimension = 8u;
    constexpr double coefficient_scale = 1.0e-60;
    constexpr double spectral_center_hz = 1.0e6;
    const double frequency_offsets_hz[q_dimension] = {
        -0.003, -0.001, 0.001, 0.003, 0.2, 0.4, 0.6, 0.8};
    std::vector<std::complex<double>> a_diagonal(q_dimension);
    const std::vector<std::complex<double>> b_diagonal(
        q_dimension, std::complex<double>(0.0, -coefficient_scale));
    for (std::size_t row = 0u; row < q_dimension; ++row) {
        a_diagonal[row] = coefficient_scale * fd::omega_rad_s_from_frequency_hz(
            spectral_center_hz + frequency_offsets_hz[row]);
    }
    const auto a_qq = diagonal_complex_csr(q_dimension, a_diagonal);
    const auto b_qq = diagonal_complex_csr(q_dimension, b_diagonal);
    const auto positive_tangent_mass = correlated_mass_csr(
        q_dimension, 4u, 0.99);
    const auto p = diagonal_complex_csr(1u, {1.0});
    const auto a_qphi = q_to_phi_complex_csr(q_dimension, 0.0);
    const auto a_phiq = phi_to_q_complex_csr(q_dimension, 0.0);
    fd::FloquetSharedDomainSparseModalOperator operator_view{};
    operator_view.a_qq = &a_qq;
    operator_view.b_qq = &b_qq;
    operator_view.positive_tangent_mass = &positive_tangent_mass;
    operator_view.p = &p;
    operator_view.a_qphi = &a_qphi;
    operator_view.a_phiq = &a_phiq;
    operator_view.q_complex_dof_count = q_dimension;
    operator_view.phi_dof_count = 1u;

    fd::SLEPcSparseGyrotropicModalEigenRequest request{};
    request.tangent_dof_count = static_cast<int>(q_dimension);
    request.requested_mode_count = 2;
    request.target_frequency_hz = spectral_center_hz;
    request.frequency_min_hz = spectral_center_hz - 1.0;
    request.frequency_max_hz = spectral_center_hz + 1.0;
    request.residual_tolerance = 1.0e-10;
    request.max_outer_iterations = 160;
    request.max_linear_iterations = 96;
    const auto result = fd::solve_floquet_shared_domain_sparse_modal_spectrum(
        operator_view, request);

    const bool pinned_petsc_3_24_6 =
        PETSC_VERSION_MAJOR == 3 && PETSC_VERSION_MINOR == 24 &&
        PETSC_VERSION_SUBMINOR == 6;
    if (pinned_petsc_3_24_6) {
        check(!result.ok && result.status != nullptr &&
                  std::strcmp(result.status, "solve_error") == 0 &&
                  result.unsupported_reason != nullptr &&
                  std::strcmp(result.unsupported_reason,
                              "floquet_slepc_solve_failed") == 0,
              "pinned PETSc 3.24.6 keeps the original near-pole KSP failure observable");
    }

    if (!result.ok && result.unsupported_reason != nullptr &&
        std::strcmp(result.unsupported_reason,
                    "floquet_slepc_solve_failed") == 0) {
        const auto &probe = result.shifted_ksp_failure_probe;
        const auto &candidate_diagnostic =
            probe.candidate_operator_diagnostic;
        check(result.eps_attempt_count >= 1 &&
                  probe.eps_attempt_number == result.eps_attempt_count &&
                  probe.eps_dimension_arguments_available &&
                  probe.eps_nev_argument >= result.eps_initial_nev &&
                  probe.eps_nev_argument < probe.eps_ncv_argument &&
                  probe.eps_ncv_argument == 16,
              "near-pole failure probe records the actual failing attempt dimensions");
        check(candidate_diagnostic.requested &&
                  candidate_diagnostic.workspace_available &&
                  candidate_diagnostic.preconditioner_normalization_scale ==
                      result.preconditioner_normalization_scale,
              "near-pole candidate diagnostics use the bounded isolated workspace and actual preconditioner scale");
        check(probe.callback_count > 0 &&
                  probe.last_recursive_residual_available &&
                  probe.last_default_reason_available &&
                  probe.last_reason_after_gate_available &&
                  probe.last_callback_iteration >= 0,
              "near-pole failure retains its latest independent callback observation");
        check(probe.true_probe_attempt_count ==
                  probe.true_probe_count +
                      probe.true_probe_measurement_failure_count,
              "near-pole true-probe counters distinguish completed and failed measurements");
        if (probe.true_probe_attempt_count > 0) {
            check(probe.last_true_probe_default_reason_available &&
                      probe.last_true_probe_reason_after_gate_available &&
                      probe.last_true_probe_iteration >= 0 &&
                      probe.last_true_probe_callback_ordinal > 0 &&
                      probe.last_true_probe_callback_ordinal <= probe.callback_count,
                  "near-pole true-probe reasons remain paired with their own callback iteration");
            if (probe.last_true_probe_callback_ordinal == probe.callback_count) {
                check(probe.last_true_probe_reason_after_gate ==
                          probe.last_reason_after_gate,
                      "same-event near-pole callback and true-probe reasons agree");
            }
            check(candidate_diagnostic.callback_ordinal ==
                          probe.last_true_probe_callback_ordinal &&
                      candidate_diagnostic.iteration ==
                          probe.last_true_probe_iteration &&
                      candidate_diagnostic.sample_available,
                  "candidate operator evidence is paired with the exact final true-probe callback");
            check(candidate_diagnostic.production_phi_rhs_norm_available &&
                      candidate_diagnostic.production_phi_norm_available &&
                      candidate_diagnostic.production_poisson_residual_available &&
                      candidate_diagnostic.production_poisson_relative_residual_available,
                  "candidate evidence captures the production phi RHS, solution, and Pphi minus RHS residual");
            check(candidate_diagnostic.production_vs_isolated_replay_available &&
                      candidate_diagnostic.isolated_repeatability_available &&
                      candidate_diagnostic.isolated_additivity_available &&
                      candidate_diagnostic.exact_shifted_matrix_comparison_available,
                  "isolated candidate replay, repeatability, additivity, and exact shifted-matrix comparisons are available");
            const auto &shifted_lu =
                candidate_diagnostic.shifted_lu_policy_comparison;
            check(shifted_lu.requested &&
                      shifted_lu.exact_shifted_matrix_available &&
                      shifted_lu.rhs_available &&
                      shifted_lu.rhs_l2_norm_available &&
                      shifted_lu.true_residual_threshold_available &&
                      shifted_lu.operator_normalization_scale ==
                          result.operator_normalization_scale &&
                      shifted_lu.preconditioner_normalization_scale ==
                          result.preconditioner_normalization_scale &&
                      shifted_lu.requested_factorization_shift_amount ==
                          result.factorization_shift_amount,
                  "near-pole LU comparison binds the live RHS, exact shifted matrix, both scales, and requested factor shift");
            check(shifted_lu.available &&
                      shifted_lu.mat_shift_nonzero.factorization_setup_available &&
                      shifted_lu.mat_shift_nonzero.solve_available &&
                      shifted_lu.mat_shift_none.factorization_setup_available &&
                      shifted_lu.mat_shift_none.solve_available,
                  "the actual callback RHS is solved by separate MAT_SHIFT_NONZERO and MAT_SHIFT_NONE LU factors");
            check(shifted_lu.mat_shift_nonzero.preconditioner_residual_l2_norm_available &&
                      shifted_lu.mat_shift_nonzero.operator_residual_l2_norm_available &&
                      shifted_lu.mat_shift_nonzero.operator_relative_residual_available &&
                      shifted_lu.mat_shift_nonzero.operator_tolerance_ratio_available &&
                      shifted_lu.mat_shift_none.preconditioner_residual_l2_norm_available &&
                      shifted_lu.mat_shift_none.operator_residual_l2_norm_available &&
                      shifted_lu.mat_shift_none.operator_relative_residual_available &&
                      shifted_lu.mat_shift_none.operator_tolerance_ratio_available &&
                      shifted_lu.mat_shift_nonzero.repeatability_relative_defect_available &&
                      shifted_lu.mat_shift_none.repeatability_relative_defect_available,
                  "both LU policies report direct-P and calibrated A_shift residuals, threshold ratios, and repeatability");
            const auto &live_pc = candidate_diagnostic.live_pc_observation;
            check(live_pc.requested && live_pc.available &&
                      live_pc.preconditioner_normalization_scale_available &&
                      live_pc.preconditioner_normalization_scale ==
                          result.preconditioner_normalization_scale &&
                      live_pc.pc_available && live_pc.pc_type_available &&
                      !live_pc.pc_type_overflow &&
                      live_pc.pmat_type_available && !live_pc.pmat_type_overflow &&
                      std::strcmp(live_pc.pc_type, "lu") == 0 &&
                      live_pc.pc_side_available && live_pc.pc_side == PC_RIGHT &&
                      live_pc.ksp_diagonal_scaling_available &&
                      live_pc.pc_pmat_available && live_pc.ksp_pmat_available &&
                      live_pc.pc_and_ksp_pmat_identity_available &&
                      live_pc.pc_pmat_matches_expected_available &&
                      live_pc.pc_pmat_matches_expected,
                  "live candidate probe records the configured PC, side, scaling, and actual expected Pmat identity");
            check(live_pc.expected_pmat_action_defect_available &&
                      std::isfinite(live_pc.expected_pmat_action_relative_defect) &&
                      live_pc.pc_apply_attempt_count == 1 &&
                      live_pc.pc_apply_success_count == 1 &&
                      live_pc.repeat_pc_apply_attempt_count == 1 &&
                      live_pc.repeat_pc_apply_success_count == 1 &&
                      live_pc.pmat_residual_l2_norm_available &&
                      live_pc.pmat_relative_residual_available &&
                      live_pc.shifted_operator_residual_l2_norm_available &&
                      live_pc.shifted_operator_relative_residual_available &&
                      live_pc.repeatability_relative_defect_available &&
                      live_pc.candidate_snapshot_available &&
                      live_pc.candidate_unchanged_after_first_apply_available &&
                      live_pc.candidate_unchanged_after_first_apply &&
                      live_pc.candidate_unchanged_after_repeat_apply_available &&
                      live_pc.candidate_unchanged_after_repeat_apply &&
                      live_pc.production_phi_rhs_unchanged_after_observation_available &&
                      live_pc.production_phi_rhs_unchanged_after_observation &&
                      live_pc.
                          production_phi_solution_unchanged_after_observation_available &&
                      live_pc.production_phi_solution_unchanged_after_observation &&
                      live_pc.mat_shift_nonzero_solution_defect_available &&
                      live_pc.mat_shift_none_solution_defect_available,
                  "live PCApply captures both residual equations, repeatability, candidate stability, production phi-workspace invariance, and isolated-LU differences");
            auto copied_live_pc_observation = live_pc;
            auto moved_live_pc_observation =
                std::move(copied_live_pc_observation);
            check(moved_live_pc_observation.pc_type_available &&
                      moved_live_pc_observation.pmat_type_available &&
                      std::strcmp(moved_live_pc_observation.pc_type, "lu") == 0 &&
                      std::strcmp(moved_live_pc_observation.pmat_type,
                                  live_pc.pmat_type) == 0,
                  "owned PETSc type names survive diagnostic cleanup and DTO copy/move");
            const double live_rhs_denominator = std::max(
                live_pc.rhs_l2_norm, std::numeric_limits<double>::min());
            const auto relative_residual_matches =
                [live_rhs_denominator](double relative, double residual) {
                    const double expected = residual / live_rhs_denominator;
                    return std::isfinite(expected) &&
                        std::abs(relative - expected) <=
                            16.0 * std::numeric_limits<double>::epsilon() *
                                std::max(1.0, std::abs(expected));
                };
            check(live_pc.rhs_l2_norm_available &&
                      relative_residual_matches(
                          live_pc.pmat_relative_residual,
                          live_pc.pmat_residual_l2_norm) &&
                      relative_residual_matches(
                          live_pc.shifted_operator_relative_residual,
                          live_pc.shifted_operator_residual_l2_norm),
                  "reported live-PC relative residuals use the same captured RHS norm as their L2 residuals");
            if (probe.last_true_probe_available) {
                const double expected_threshold = std::max(
                    probe.last_true_atol,
                    probe.last_true_rtol * probe.last_true_rhs_norm);
                check(std::isfinite(probe.last_true_rhs_norm) &&
                          std::isfinite(probe.last_true_residual_norm) &&
                          probe.last_true_residual_threshold == expected_threshold,
                      "near-pole probe threshold is the unchanged shifted-system criterion");
                if (probe.last_true_tolerance_ratio_available) {
                    check(probe.last_true_residual_threshold > 0.0 &&
                              probe.last_true_tolerance_ratio ==
                                  probe.last_true_residual_norm /
                                      probe.last_true_residual_threshold,
                          "near-pole probe ratio is paired with the same shifted-system norms");
                }
            }
        }
        const auto &raw_spectrum = result.floquet_dense_oracle;
        check(raw_spectrum.requested && raw_spectrum.raw_spectrum_count_available &&
                  raw_spectrum.raw_spectrum_total_count ==
                      raw_spectrum.eps_converged_count &&
                  raw_spectrum.raw_spectrum_entry_count == std::min(
                      raw_spectrum.raw_spectrum_total_count,
                      static_cast<int>(fd::FloquetDenseOracleDiagnostics::
                          kRawSpectrumCapacity)) &&
                  raw_spectrum.raw_spectrum_truncated ==
                      (raw_spectrum.raw_spectrum_total_count >
                       static_cast<int>(fd::FloquetDenseOracleDiagnostics::
                           kRawSpectrumCapacity)),
              "dense oracle retains the total and truncation count before mode filtering");
        for (int index = 0; index < raw_spectrum.raw_spectrum_entry_count; ++index) {
            const auto &entry = raw_spectrum.raw_spectrum[
                static_cast<std::size_t>(index)];
            check(entry.available && entry.eps_index == index &&
                      std::isfinite(entry.rotated_real_rad_s) &&
                      std::isfinite(entry.rotated_imaginary_rad_s) &&
                      std::isfinite(entry.raw_lambda_real_per_s) &&
                      std::isfinite(entry.raw_lambda_imag_rad_s) &&
                      entry.shift_distance_available &&
                      std::isfinite(entry.shift_distance_rad_s) &&
                      std::isfinite(entry.shift_distance_hz),
                  "each retained pre-filter raw EPS entry keeps its mapped pair and shift distance");
        }
        std::printf(
            "NEAR_POLE_SHIFTED_KSP_FAILURE attempt=%d nev=%lld ncv=%lld callback_count=%llu callback_iter=%lld recursive_available=%d recursive=%.17g default_reason_available=%d default_reason=%d post_gate_available=%d post_gate_reason=%d true_probe_attempts=%llu true_probes=%llu true_probe_failures=%llu true_probe_available=%d true_probe_iter=%lld rhs=%.17g true_residual=%.17g rtol=%.17g atol=%.17g threshold=%.17g ratio_available=%d ratio=%.17g\n",
            probe.eps_attempt_number,
            static_cast<long long>(probe.eps_nev_argument),
            static_cast<long long>(probe.eps_ncv_argument),
            static_cast<unsigned long long>(probe.callback_count),
            static_cast<long long>(probe.last_callback_iteration),
            probe.last_recursive_residual_available ? 1 : 0,
            probe.last_recursive_residual_norm,
            probe.last_default_reason_available ? 1 : 0,
            probe.last_default_reason,
            probe.last_reason_after_gate_available ? 1 : 0,
            probe.last_reason_after_gate,
            static_cast<unsigned long long>(probe.true_probe_attempt_count),
            static_cast<unsigned long long>(probe.true_probe_count),
            static_cast<unsigned long long>(
                probe.true_probe_measurement_failure_count),
            probe.last_true_probe_available ? 1 : 0,
            static_cast<long long>(probe.last_true_probe_iteration),
            probe.last_true_rhs_norm,
            probe.last_true_residual_norm,
            probe.last_true_rtol,
            probe.last_true_atol,
            probe.last_true_residual_threshold,
            probe.last_true_tolerance_ratio_available ? 1 : 0,
            probe.last_true_tolerance_ratio);
    } else {
        check(result.ok && result.accepted_mode_count > 0,
              "a provider that resolves the near-pole case must return a certified mode");
        for (const auto &mode : result.accepted_modes) {
            check(mode.relative_residual <= request.residual_tolerance,
                  "near-pole success retains the original physical residual gate");
        }
    }
#endif
}

void run_audit_floquet_physics_verification_suite()
{
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
    constexpr double kPi = 3.14159265358979323846;
    constexpr double kTwoPi = 2.0 * kPi;
    constexpr double kMu0 = fullmag::fem::kMu0;
    constexpr double kGamma0 = 2.2127615e5;
    constexpr double kMs = 800.0e3;
    constexpr double kAex = 13.0e-12;
    constexpr double kH0 = 100.0e3;

    // Build a 3D 2-axis periodic thin ferromagnetic slab with top/bottom airbox:
    // Lx = Ly = 20 nm, z planes = {-20 nm, 0, 5 nm, 25 nm} (t_mag = 5 nm, t_air = 20 nm).
    const double Lx = 20.0e-9;
    const double Ly = 20.0e-9;
    const double t_mag = 5.0e-9;
    const double t_air = 20.0e-9;
    const double z_levels[4] = {-t_air, 0.0, t_mag, t_mag + t_air};
    mfem::Mesh mesh = mfem::Mesh::MakeCartesian3D(1, 1, 3, mfem::Element::TETRAHEDRON, Lx, Ly, 3.0);
    for (int v = 0; v < mesh.GetNV(); ++v) {
        double *coord = mesh.GetVertex(v);
        const int iz = static_cast<int>(std::llround(coord[2]));
        check(iz >= 0 && iz <= 3, "slab z index must be in [0, 3]");
        coord[2] = z_levels[iz];
    }
    mesh.FinalizeTopology();
    mfem::H1_FECollection fec(1, 3);
    mfem::FiniteElementSpace fespace(&mesh, &fec);
    const std::uint64_t n_nodes = static_cast<std::uint64_t>(fespace.GetTrueVSize());

    std::vector<std::uint8_t> mag_mask(static_cast<std::size_t>(mesh.GetNE()), 0u);
    mfem::Vector center(3);
    for (int e = 0; e < mesh.GetNE(); ++e) {
        mesh.GetElementCenter(e, center);
        if (center[2] > 0.0 && center[2] < t_mag) {
            mag_mask[static_cast<std::size_t>(e)] = 1u;
        }
    }
    // Map each node to its (ix, iy, iz) grid slot: all 4 (ix, iy) corners at a given iz
    // belong to the SAME periodic equivalence class!
    std::vector<std::uint32_t> scalar_reduced(static_cast<std::size_t>(n_nodes), 0u);
    std::vector<std::uint32_t> mag_reduced(
        static_cast<std::size_t>(n_nodes), std::numeric_limits<std::uint32_t>::max());
    std::vector<std::uint64_t> rep_by_iz(4u, std::numeric_limits<std::uint64_t>::max());
    std::vector<std::array<int, 3>> grid_ijk(static_cast<std::size_t>(n_nodes));
    for (std::uint64_t n = 0u; n < n_nodes; ++n) {
        const double *c = mesh.GetVertex(static_cast<int>(n));
        const int ix = (c[0] > 0.5 * Lx) ? 1 : 0;
        const int iy = (c[1] > 0.5 * Ly) ? 1 : 0;
        int iz = 0;
        for (int k = 0; k < 4; ++k) {
            if (std::abs(c[2] - z_levels[k]) < 1.0e-12) iz = k;
        }
        grid_ijk[n] = {ix, iy, iz};
        scalar_reduced[n] = static_cast<std::uint32_t>(iz);
        if (iz == 1) mag_reduced[n] = 0u;
        if (iz == 2) mag_reduced[n] = 1u;
        if (ix == 0 && iy == 0) rep_by_iz[static_cast<std::size_t>(iz)] = n;
    }
    std::vector<fd::FrequencyDomainFloquetPeriodicPair> pairs;
    std::vector<std::string> pair_ids;
    for (std::uint64_t n = 0u; n < n_nodes; ++n) {
        const auto [ix, iy, iz] = grid_ijk[n];
        if (ix == 0 && iy == 0) continue;
        pair_ids.push_back("slab_p_" + std::to_string(n));
    }
    std::size_t pidx = 0u;
    for (std::uint64_t n = 0u; n < n_nodes; ++n) {
        const auto [ix, iy, iz] = grid_ijk[n];
        if (ix == 0 && iy == 0) continue;
        fd::FrequencyDomainFloquetPeriodicPair pair{};
        pair.pair_id = pair_ids[pidx++].c_str();
        pair.node_a = rep_by_iz[static_cast<std::size_t>(iz)];
        pair.node_b = n;
        pair.has_translation = true;
        pair.translation_m[0] = ix * Lx;
        pair.translation_m[1] = iy * Ly;
        pair.translation_m[2] = 0.0;
        pairs.push_back(pair);
    }
    // Mark only top (z = t_mag + t_air) and bottom (z = -t_air) open exterior faces for Robin/DtN.
    mfem::Array<int> open_z_marker(mesh.bdr_attributes.Max());
    open_z_marker = 0;
    for (int be = 0; be < mesh.GetNBE(); ++be) {
        mfem::Array<int> verts;
        mesh.GetBdrElementVertices(be, verts);
        bool all_top = true, all_bot = true;
        for (int k = 0; k < verts.Size(); ++k) {
            const double z = mesh.GetVertex(verts[k])[2];
            if (std::abs(z - z_levels[3]) > 1.0e-12) all_top = false;
            if (std::abs(z - z_levels[0]) > 1.0e-12) all_bot = false;
        }
        if (all_top || all_bot) {
            const int attr = mesh.GetBdrAttribute(be);
            if (attr >= 1 && attr <= open_z_marker.Size()) open_z_marker[attr - 1] = 1;
        }
    }

    auto solve_slab_floquet = [&](
        const std::array<double, 3> &m0_dir,
        const std::array<double, 3> &k_vec,
        fd::FloquetAirboxBoundaryKind bc_kind,
        double d_ind,
        bool include_damping,
        bool perturbative_damping,
        double alpha,
        double target_hz,
        fd::SLEPcTinyGyrotropicModalEigenResult *out_res) {
        std::vector<double> m0_xyz(3u * n_nodes, 0.0);
        std::vector<double> heff_xyz(3u * n_nodes, 0.0);
        for (std::uint64_t n = 0u; n < n_nodes; ++n) {
            for (int a = 0; a < 3; ++a) {
                m0_xyz[3u * n + a] = m0_dir[a];
                heff_xyz[3u * n + a] = kH0 * m0_dir[a];
            }
        }
        std::vector<fd::TangentFrameNode> frames(static_cast<std::size_t>(n_nodes));
        fd::TangentFrameDiagnostics fdiag{};
        check(fd::build_tangent_frame(m0_xyz.data(), n_nodes, frames.data(), &fdiag) ==
                  fd::FrequencyDomainStatus::ok,
              fdiag.error_message);
        std::vector<double> frame_buf(6u * n_nodes, 0.0);
        for (std::uint64_t n = 0u; n < n_nodes; ++n) {
            for (int a = 0; a < 3; ++a) {
                frame_buf[6u * n + a] = frames[n].e1[a];
                frame_buf[6u * n + 3u + a] = frames[n].e2[a];
            }
        }
        const char *digest =
            "sha256:2222222222222222222222222222222222222222222222222222222222222222";
        FullmagFemModalLinearizationDescriptor desc{};
        desc.abi_version = FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_V1_ABI_VERSION;
        desc.struct_size = sizeof(desc);
        desc.schema_version = FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_SCHEMA;
        desc.linearization_state_digest = digest;
        desc.equilibrium_digest = digest;
        desc.operator_input_digest = digest;
        desc.coordinate_unit = "m";
        desc.magnetisation_unit = "A/m";
        desc.time_unit = "s";
        desc.frequency_unit = "Hz";
        desc.angular_frequency_unit = "rad/s";
        desc.term_presence_mask =
            FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE |
            FULLMAG_FEM_MODAL_LINEARIZATION_TERM_FIELD;
        desc.exchange_term_digest = digest;
        desc.field_term_digest = digest;
        desc.node_count = n_nodes;
        desc.tangent_dof_count = 2u * n_nodes;
        desc.tangent_frame_xyz = frame_buf.data();
        desc.tangent_frame_xyz_count = frame_buf.size();
        desc.equilibrium_m0_xyz = m0_xyz.data();
        desc.equilibrium_m0_xyz_count = m0_xyz.size();
        desc.effective_field_h_eff0_xyz = heff_xyz.data();
        desc.effective_field_h_eff0_xyz_count = heff_xyz.size();
        desc.uniform_saturation_magnetisation_a_per_m = kMs;

        FullmagFemModalInteractionsExtensionV1 ext{};
        ext.abi_version = FULLMAG_FEM_MODAL_INTERACTIONS_EXTENSION_V1_ABI_VERSION;
        ext.struct_size = sizeof(ext);
        ext.schema_version = FULLMAG_FEM_MODAL_INTERACTIONS_EXTENSION_V1_SCHEMA;
        std::vector<double> aex_field(n_nodes, kAex);
        ext.exchange_stiffness_per_node_j_per_m = aex_field.data();
        ext.exchange_stiffness_per_node_count = aex_field.size();
        if (d_ind != 0.0) {
            desc.term_presence_mask |= FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DMI;
            desc.dmi_term_digest = digest;
            ext.uniform_interfacial_dmi_j_per_m2 = d_ind;
            ext.dmi_interface_normal_xyz[2] = 1.0;
        }
        fd::PoissonAirboxSharedDomainCsrMatrix a_qq_full{};
        char err[256]{};
        check(fd::assemble_native_magnetic_a_qq(
                  desc, &fespace, mag_mask.data(), mag_mask.size(), &a_qq_full, err,
                  nullptr, frames.data(), frames.size(), -1.0, nullptr, &ext) ==
                  fd::FrequencyDomainStatus::ok,
              err);

        fd::FloquetAirboxSharedDomainBlockRequest blk_req{};
        blk_req.scalar_space = &fespace;
        blk_req.tangent_frames = frames.data();
        blk_req.tangent_frame_count = frames.size();
        blk_req.magnetic_element_mask = mag_mask.data();
        blk_req.magnetic_element_count = mag_mask.size();
        blk_req.uniform_saturation_magnetization_a_per_m = kMs;
        blk_req.scalar_reduced_node = scalar_reduced.data();
        blk_req.scalar_reduced_node_count = 4u;
        blk_req.magnetic_reduced_node = mag_reduced.data();
        blk_req.magnetic_reduced_node_count = 2u;
        blk_req.periodic_pairs = pairs.data();
        blk_req.periodic_pair_count = pairs.size();
        blk_req.k_rad_per_m = k_vec;
        blk_req.boundary_kind = bc_kind;
        blk_req.robin_boundary_marker =
            bc_kind == fd::FloquetAirboxBoundaryKind::dtn_robin ? &open_z_marker : nullptr;
        fd::FloquetAirboxSharedDomainBlockResult blk_res{};
        check(fd::assemble_floquet_airbox_shared_domain_blocks(blk_req, &blk_res) ==
                  fd::FrequencyDomainStatus::ok,
              blk_res.error_message);

        fd::PoissonAirboxSharedDomainAssemblyRequest asm_req{};
        asm_req.scalar_space = &fespace;
        asm_req.tangent_frames = frames.data();
        asm_req.tangent_frame_count = frames.size();
        asm_req.magnetic_element_mask = mag_mask.data();
        asm_req.magnetic_element_count = mag_mask.size();
        asm_req.uniform_saturation_magnetization_a_per_m = kMs;
        asm_req.include_gilbert_damping = include_damping;
        asm_req.assemble_separate_damping_matrix = perturbative_damping;
        asm_req.uniform_alpha = alpha;
        asm_req.gamma0_m_per_a_s = kGamma0;
        asm_req.mu0_T_m_A = kMu0;
        fd::CsrMatrixView a_view = a_qq_full.view();
        asm_req.magnetic_a_qq_csr = &a_view;
        asm_req.magnetic_phase_constraint = blk_res.tangent_constraint.get();
        asm_req.skip_k0_blocks_for_floquet = true;
        asm_req.scalar_reduced_node = scalar_reduced.data();
        asm_req.scalar_reduced_node_count = 4u;
        asm_req.magnetic_reduced_node = mag_reduced.data();
        asm_req.magnetic_reduced_node_count = 2u;
        asm_req.equivalence_classes_complete = true;
        asm_req.boundary_kind = bc_kind == fd::FloquetAirboxBoundaryKind::dtn_robin
            ? fd::PoissonAirboxBoundaryKind::dtn_robin
            : fd::PoissonAirboxBoundaryKind::pure_neumann;
        asm_req.pure_neumann_gauge_policy =
            fd::PoissonAirboxPureNeumannGaugePolicy::require_invertible;
        asm_req.robin_beta =
            bc_kind == fd::FloquetAirboxBoundaryKind::dtn_robin ? std::hypot(k_vec[0], k_vec[1]) : 0.0;
        asm_req.robin_boundary_marker =
            bc_kind == fd::FloquetAirboxBoundaryKind::dtn_robin ? &open_z_marker : nullptr;

        fd::PoissonAirboxSharedDomainAssemblyResult asm_res{};
        check(fd::assemble_poisson_airbox_shared_domain(asm_req, &asm_res) ==
                  fd::FrequencyDomainStatus::ok,
              asm_res.error_message);

        // Project scalar P and coupling blocks with C_s(k) and C_q(k):
        auto mfem_complex_to_csr = [](const mfem::ComplexSparseMatrix &m) {
            fd::PoissonAirboxSharedDomainComplexCsrMatrix out{};
            const int nr = m.Height() / 2;
            const int nc = m.Width() / 2;
            out.row_count = static_cast<std::uint64_t>(nr);
            out.column_count = static_cast<std::uint64_t>(nc);
            out.row_offsets.push_back(0u);
            const mfem::SparseMatrix *re = m.hasRealPart() ? &m.real() : nullptr;
            const mfem::SparseMatrix *im = m.hasImagPart() ? &m.imag() : nullptr;
            for (int r = 0; r < nr; ++r) {
                std::map<std::uint32_t, std::complex<double>> row_map;
                if (re != nullptr && re->GetI() != nullptr && re->GetJ() != nullptr && re->GetData() != nullptr) {
                    for (int k = re->GetI()[r]; k < re->GetI()[r + 1]; ++k) {
                        row_map[static_cast<std::uint32_t>(re->GetJ()[k])] +=
                            std::complex<double>(re->GetData()[k], 0.0);
                    }
                }
                if (im != nullptr && im->GetI() != nullptr && im->GetJ() != nullptr && im->GetData() != nullptr) {
                    for (int k = im->GetI()[r]; k < im->GetI()[r + 1]; ++k) {
                        row_map[static_cast<std::uint32_t>(im->GetJ()[k])] +=
                            std::complex<double>(0.0, im->GetData()[k]);
                    }
                }
                for (const auto &[col, val] : row_map) {
                    if (val != std::complex<double>{}) {
                        out.column_indices.push_back(col);
                        out.values.push_back(val);
                    }
                }
                out.row_offsets.push_back(static_cast<std::uint32_t>(out.values.size()));
            }
            return out;
        };
        auto c_mul = [](const fd::PoissonAirboxSharedDomainComplexCsrMatrix &A,
                        const fd::PoissonAirboxSharedDomainComplexCsrMatrix &B) {
            fd::PoissonAirboxSharedDomainComplexCsrMatrix C{};
            C.row_count = A.row_count;
            C.column_count = B.column_count;
            C.row_offsets.push_back(0u);
            for (std::uint64_t r = 0u; r < A.row_count; ++r) {
                std::map<std::uint32_t, std::complex<double>> acc;
                for (std::uint32_t ea = A.row_offsets[r]; ea < A.row_offsets[r + 1u]; ++ea) {
                    const std::uint32_t mid = A.column_indices[ea];
                    const std::complex<double> va = A.values[ea];
                    for (std::uint32_t eb = B.row_offsets[mid]; eb < B.row_offsets[mid + 1u]; ++eb) {
                        acc[B.column_indices[eb]] += va * B.values[eb];
                    }
                }
                for (const auto &[col, val] : acc) {
                    if (val != std::complex<double>{}) {
                        C.column_indices.push_back(col);
                        C.values.push_back(val);
                    }
                }
                C.row_offsets.push_back(static_cast<std::uint32_t>(C.values.size()));
            }
            return C;
        };
        auto c_adj = [](const fd::PoissonAirboxSharedDomainComplexCsrMatrix &A, double scale = 1.0) {
            fd::PoissonAirboxSharedDomainComplexCsrMatrix T{};
            T.row_count = A.column_count;
            T.column_count = A.row_count;
            std::vector<std::map<std::uint32_t, std::complex<double>>> rows(
                static_cast<std::size_t>(T.row_count));
            for (std::uint64_t r = 0u; r < A.row_count; ++r) {
                for (std::uint32_t e = A.row_offsets[r]; e < A.row_offsets[r + 1u]; ++e) {
                    rows[A.column_indices[e]][static_cast<std::uint32_t>(r)] +=
                        scale * std::conj(A.values[e]);
                }
            }
            T.row_offsets.push_back(0u);
            for (const auto &row : rows) {
                for (const auto &[col, val] : row) {
                    if (val != std::complex<double>{}) {
                        T.column_indices.push_back(col);
                        T.values.push_back(val);
                    }
                }
                T.row_offsets.push_back(static_cast<std::uint32_t>(T.values.size()));
            }
            return T;
        };
        const auto Cs = mfem_complex_to_csr(*blk_res.scalar_constraint);
        const auto Cq = mfem_complex_to_csr(*blk_res.tangent_constraint);
        const auto CsH = c_adj(Cs);
        const auto P_full = mfem_complex_to_csr(*blk_res.scalar_operator);
        const auto S_full = mfem_complex_to_csr(*blk_res.tangent_source);
        const auto P_red = c_mul(CsH, c_mul(P_full, Cs));
        // Descriptor convention: A_phiq = -S, A_qphi = -mu0 * A_phiq^H
        const auto S_red = c_mul(CsH, c_mul(S_full, Cq));
        fd::PoissonAirboxSharedDomainComplexCsrMatrix A_phiq = S_red;
        for (auto &v : A_phiq.values) v = -v;
        const auto A_qphi = c_adj(A_phiq, -kMu0);

        // Attach Floquet periodic pairs for R-7 Bloch phase guard check.
        asm_res.floquet_periodic_pairs.clear();
        for (const auto &pair : pairs) {
            fd::FloquetDescriptorPeriodicPair dp{};
            dp.node_a = pair.node_a;
            dp.node_b = pair.node_b;
            dp.translation_m = {pair.translation_m[0], pair.translation_m[1], pair.translation_m[2]};
            dp.magnetic_active =
                mag_reduced[pair.node_a] != std::numeric_limits<std::uint32_t>::max();
            asm_res.floquet_periodic_pairs.push_back(dp);
        }

        fd::FloquetSharedDomainSparseModalOperator op{};
        op.a_qq = &asm_res.floquet_a_qq;
        op.b_qq = &asm_res.floquet_b_qq;
        op.d_qq = perturbative_damping ? &asm_res.floquet_d_qq : nullptr;
        op.perturbative_damping = perturbative_damping;
        op.p = &P_red;
        op.a_qphi = &A_qphi;
        op.a_phiq = &A_phiq;
        op.positive_tangent_mass = &asm_res.floquet_positive_tangent_mass;
        op.q_complex_dof_count = asm_res.floquet_a_qq.row_count;
        op.phi_dof_count = P_red.row_count;
        op.k_rad_per_m = k_vec;
        op.mu0_T_m_A = kMu0;
        op.boundary_kind = bc_kind == fd::FloquetAirboxBoundaryKind::dtn_robin
            ? "poisson_dtn_robin"
            : "pure_neumann";
        op.gauge_policy = bc_kind == fd::FloquetAirboxBoundaryKind::dtn_robin
            ? "none"
            : "require_invertible";
        // For trivial-phase guard test, provide full_descriptor_assembly so periodic pairs are inspected.
        if (bc_kind == fd::FloquetAirboxBoundaryKind::pure_neumann &&
            std::abs(std::remainder(k_vec[0] * Lx, kTwoPi)) < 1.0e-12 &&
            std::abs(std::remainder(k_vec[1] * Ly, kTwoPi)) < 1.0e-12) {
            op.full_descriptor_assembly = &asm_res;
        }

        fd::SLEPcSparseGyrotropicModalEigenRequest sreq{};
        sreq.tangent_dof_count = op.q_complex_dof_count;
        sreq.requested_mode_count = 1;
        sreq.target_frequency_hz = target_hz;
        sreq.residual_tolerance = 1.0e-7;
        sreq.max_outer_iterations = 200;
        sreq.max_linear_iterations = 200;
        sreq.phase_convention = fd::FrequencyDomainPhaseConvention::exp_i_omega_t;
        *out_res = fd::solve_floquet_shared_domain_sparse_modal_spectrum(op, sreq);
    };

    // 1) R-7: Trivial Bloch phase k.T == 2*pi on pure_neumann + require_invertible must fail closed!
    {
        fd::SLEPcTinyGyrotropicModalEigenResult guard_res{};
        solve_slab_floquet(
            {1.0, 0.0, 0.0},
            {kTwoPi / Lx, 0.0, 0.0},
            fd::FloquetAirboxBoundaryKind::pure_neumann,
            0.0, false, false, 0.0, 10.0e9, &guard_res);
        check(!guard_res.ok && guard_res.unsupported_reason != nullptr &&
                  std::strcmp(guard_res.unsupported_reason,
                              "floquet_pure_neumann_trivial_bloch_phase_singular") == 0,
              "R-7: pure_neumann + require_invertible with k.T == 2*pi must fail closed");
        std::printf("PASS: audit_r7_bloch_phase_trivial_guard_contract\n");
    }

    // 2) C-1: Kalinikos-Slavin continuity through Gamma (k -> 0+) with DtN Robin + DE > BVMS!
    {
        const double f_ks_gamma = (kGamma0 / kTwoPi) * std::sqrt(kH0 * (kH0 + kMs));
        fd::SLEPcTinyGyrotropicModalEigenResult res_dtn_small{}, res_neu_small{}, res_de{}, res_bvms{};
        solve_slab_floquet(
            {1.0, 0.0, 0.0}, {0.0, 1.0e4, 0.0},
            fd::FloquetAirboxBoundaryKind::dtn_robin,
            0.0, false, false, 0.0, f_ks_gamma, &res_dtn_small);
        check(res_dtn_small.ok && !res_dtn_small.accepted_modes.empty(),
              res_dtn_small.unsupported_reason);
        const double f_dtn_small = res_dtn_small.accepted_modes.front().frequency_hz;
        check(std::abs(f_dtn_small - f_ks_gamma) / f_ks_gamma < 0.01,
              "C-1: DtN Robin at k->0+ must match exact Kalinikos-Slavin Gamma frequency (no t/(t+2d) jump)");

        solve_slab_floquet(
            {1.0, 0.0, 0.0}, {0.0, 1.0e4, 0.0},
            fd::FloquetAirboxBoundaryKind::pure_neumann,
            0.0, false, false, 0.0, f_ks_gamma, &res_neu_small);
        check(res_neu_small.ok && !res_neu_small.accepted_modes.empty(),
              res_neu_small.unsupported_reason);
        const double f_neu_small = res_neu_small.accepted_modes.front().frequency_hz;
        // Finite airbox Neumann suffers the t/(t+2*t_air)=5/45=1/9 demag drop (~5% error);
        // DtN Robin must be dramatically closer to exact Kalinikos-Slavin than finite Neumann!
        check(std::abs(f_dtn_small - f_ks_gamma) < 0.2 * std::abs(f_neu_small - f_ks_gamma),
              "C-1: DtN Robin must eliminate the finite-airbox pure_neumann t/(t+2d) Gamma jump");

        solve_slab_floquet(
            {1.0, 0.0, 0.0}, {0.0, 2.0e7, 0.0},
            fd::FloquetAirboxBoundaryKind::dtn_robin,
            0.0, false, false, 0.0, f_ks_gamma * 1.1, &res_de);
        solve_slab_floquet(
            {1.0, 0.0, 0.0}, {2.0e7, 0.0, 0.0},
            fd::FloquetAirboxBoundaryKind::dtn_robin,
            0.0, false, false, 0.0, f_ks_gamma * 0.98, &res_bvms);
        check(res_de.ok && !res_de.accepted_modes.empty() &&
                  res_bvms.ok && !res_bvms.accepted_modes.empty(),
              "C-1: finite-k DE and BVMS solves with DtN Robin must succeed");
        const double f_de = res_de.accepted_modes.front().frequency_hz;
        const double f_bvms = res_bvms.accepted_modes.front().frequency_hz;
        check(f_de > f_ks_gamma && f_bvms < f_de,
              "C-1: Damon-Eshbach mode must stiffen above Gamma and exceed Backward-Volume mode");
        std::printf("PASS: audit_c1_kalinikos_slavin_dtn_robin_continuity_and_de_bvms "
                    "(f_KS=%.4f GHz, f_DtN=%.4f GHz, f_Neu=%.4f GHz, f_DE=%.4f GHz, f_BVMS=%.4f GHz)\n",
                    f_ks_gamma * 1e-9, f_dtn_small * 1e-9, f_neu_small * 1e-9,
                    f_de * 1e-9, f_bvms * 1e-9);
    }

    // 3) C-2: Moon et al. Interfacial DMI nonreciprocity + Exact & Perturbative Floquet Damping!
    {
        const double d_ind = 1.5e-3;
        const double kx = 2.0e7;
        const double f_ks_gamma = (kGamma0 / kTwoPi) * std::sqrt(kH0 * (kH0 + kMs));
        const double expected_delta_f =
            (2.0 * kGamma0 * d_ind / (kPi * kMu0 * kMs)) * kx;
        fd::SLEPcTinyGyrotropicModalEigenResult res_plus{}, res_minus{}, res_neg_dmi{};
        solve_slab_floquet(
            {0.0, 1.0, 0.0}, {+kx, 0.0, 0.0},
            fd::FloquetAirboxBoundaryKind::dtn_robin,
            d_ind, false, false, 0.0, f_ks_gamma, &res_plus);
        solve_slab_floquet(
            {0.0, 1.0, 0.0}, {-kx, 0.0, 0.0},
            fd::FloquetAirboxBoundaryKind::dtn_robin,
            d_ind, false, false, 0.0, f_ks_gamma, &res_minus);
        solve_slab_floquet(
            {0.0, 1.0, 0.0}, {+kx, 0.0, 0.0},
            fd::FloquetAirboxBoundaryKind::dtn_robin,
            -d_ind, false, false, 0.0, f_ks_gamma, &res_neg_dmi);
        check(res_plus.ok && !res_plus.accepted_modes.empty() &&
                  res_minus.ok && !res_minus.accepted_modes.empty() &&
                  res_neg_dmi.ok && !res_neg_dmi.accepted_modes.empty(),
              "C-2: Floquet interfacial DMI solves must succeed");
        const double f_plus = res_plus.accepted_modes.front().frequency_hz;
        const double f_minus = res_minus.accepted_modes.front().frequency_hz;
        const double f_neg_dmi = res_neg_dmi.accepted_modes.front().frequency_hz;
        const double measured_delta_f = std::abs(f_plus - f_minus);
        check(std::abs(measured_delta_f - expected_delta_f) / expected_delta_f < 0.03,
              "C-2: Floquet interfacial DMI |f(+k) - f(-k)| must match Moon et al. (2*gamma0*D/(pi*mu0*Ms))*k");
        check(std::abs(f_neg_dmi - f_minus) / f_minus < 1.0e-5,
              "C-2: flipping D_ind -> -D_ind must invert +k <-> -k nonreciprocity identically");
        std::printf("PASS: audit_c2_floquet_moon_interfacial_dmi_nonreciprocity "
                    "(|df|_FEM=%.4f GHz, |df|_Moon=%.4f GHz)\n",
                    measured_delta_f * 1e-9, expected_delta_f * 1e-9);

        // Exact & 1st-order perturbative Gilbert damping on 3D Floquet thin slab (with ellipticity!)
        const double alpha = 0.02;
        fd::SLEPcTinyGyrotropicModalEigenResult res_exact_damp{}, res_pert_damp{};
        solve_slab_floquet(
            {1.0, 0.0, 0.0}, {0.0, 1.0e4, 0.0},
            fd::FloquetAirboxBoundaryKind::dtn_robin,
            0.0, true, false, alpha, f_ks_gamma, &res_exact_damp);
        solve_slab_floquet(
            {1.0, 0.0, 0.0}, {0.0, 1.0e4, 0.0},
            fd::FloquetAirboxBoundaryKind::dtn_robin,
            0.0, false, true, alpha, f_ks_gamma, &res_pert_damp);
        check(res_exact_damp.ok && !res_exact_damp.accepted_modes.empty() &&
                  res_pert_damp.ok && !res_pert_damp.accepted_modes.empty(),
              "C-2: exact and perturbative damped Floquet CPU solves must succeed");
        const double omega1 = kGamma0 * kH0;
        const double omega2 = kGamma0 * (kH0 + kMs);
        const double expected_gamma_pert = alpha * 0.5 * (omega1 + omega2);
        const double expected_gamma_exact = expected_gamma_pert / (1.0 + alpha * alpha);
        const double got_exact = -res_exact_damp.accepted_modes.front().lambda_real;
        const double got_pert = -res_pert_damp.accepted_modes.front().lambda_real;
        check(got_exact > 0.0 && got_pert > 0.0 &&
                  std::abs(got_exact - expected_gamma_exact) / expected_gamma_exact < 0.02 &&
                  std::abs(got_pert - expected_gamma_pert) / expected_gamma_pert < 0.02,
              "C-2: exact and perturbative Floquet linewidths must match analytical ellipticity-enhanced alpha*(w1+w2)/2");
        std::printf("PASS: audit_c2_floquet_exact_and_perturbative_damping_linewidth "
                    "(Gamma_exact=%.4e, Gamma_pert=%.4e, Gamma_analytic=%.4e rad/s)\n",
                    got_exact, got_pert, expected_gamma_pert);
    }
#endif
}

void verifies_floquet_sylvester_inertia_and_mumps_symbolic_reuse()
{
#if FULLMAG_FEM_WITH_SLEPC && !defined(PETSC_USE_COMPLEX)
    // Build a 4-DOF complex Hermitian reciprocal Floquet operator with known
    // positive eigenfrequencies via two decoupled 2x2 gyrotropic blocks coupled
    // to a 2-DOF Hermitian positive-definite scalar potential block P.
    // Block 0: a_qq = diag(4, 9), b_qq = [[0, 1], [-1, 0]], a_qphi = [[-1, 0], [0, 0]],
    //   p_00 = 2, a_phiq = [[1/mu0, 0], [0, 0]] -> S_00 = 4 - (-1)*(1/2)*(1/mu0)
    //   Choose mu0 = 1.0 so A_qphi = -A_phiq^H cleanly:
    //   S_0 = diag(4 + 0.5, 9) = diag(4.5, 9) -> omega_0 = sqrt(4.5 * 9) = sqrt(40.5) ~ 6.36396 rad/s
    // Block 1: a_qq = diag(16, 25), b_qq = [[0, 1], [-1, 0]], a_qphi = [[0, 0], [0, i]],
    //   p_11 = 1, a_phiq = [[0, 0], [0, i]] (-a_phiq^H = [[0, 0], [0, +i]] = a_qphi!)
    //   S_1 = diag(16, 25 - (i)*(1)*(i)) = diag(16, 26) -> omega_1 = sqrt(16 * 26) = sqrt(416) ~ 20.39608 rad/s
    auto make_csr = [](std::uint32_t rows, std::uint32_t cols,
                       const std::vector<std::tuple<std::uint32_t, std::uint32_t, std::complex<double>>> &entries) {
        fd::PoissonAirboxSharedDomainComplexCsrMatrix m{};
        m.row_count = rows;
        m.column_count = cols;
        m.row_offsets.assign(rows + 1u, 0u);
        for (const auto &e : entries) {
            ++m.row_offsets[std::get<0>(e) + 1u];
        }
        for (std::uint32_t r = 0u; r < rows; ++r) {
            m.row_offsets[r + 1u] += m.row_offsets[r];
        }
        m.column_indices.resize(entries.size());
        m.values.resize(entries.size());
        std::vector<std::uint32_t> cursor = m.row_offsets;
        for (const auto &e : entries) {
            const std::uint32_t pos = cursor[std::get<0>(e)]++;
            m.column_indices[pos] = std::get<1>(e);
            m.values[pos] = std::get<2>(e);
        }
        return m;
    };
    using C = std::complex<double>;
    const auto a_qq = make_csr(4u, 4u, {
        {0u, 0u, C(4.0, 0.0)}, {1u, 1u, C(9.0, 0.0)},
        {2u, 2u, C(16.0, 0.0)}, {3u, 3u, C(25.0, 0.0)},
    });
    const auto b_qq = make_csr(4u, 4u, {
        {0u, 1u, C(1.0, 0.0)}, {1u, 0u, C(-1.0, 0.0)},
        {2u, 3u, C(1.0, 0.0)}, {3u, 2u, C(-1.0, 0.0)},
    });
    const auto p = make_csr(2u, 2u, {
        {0u, 0u, C(2.0, 0.0)}, {1u, 1u, C(1.0, 0.0)},
    });
    const auto a_qphi = make_csr(4u, 2u, {
        {0u, 0u, C(-1.0, 0.0)},
        {3u, 1u, C(0.0, 1.0)},
    });
    const auto a_phiq = make_csr(2u, 4u, {
        {0u, 0u, C(1.0, 0.0)},
        {1u, 3u, C(0.0, 1.0)},
    });

    fd::FloquetSharedDomainSparseModalOperator op{};
    op.a_qq = &a_qq;
    op.b_qq = &b_qq;
    op.p = &p;
    op.a_qphi = &a_qphi;
    op.a_phiq = &a_phiq;
    op.q_complex_dof_count = 4u;
    op.phi_dof_count = 2u;
    op.mu0_T_m_A = 1.0;

    constexpr double kTwoPi = 6.283185307179586476925286766559;
    const double f0 = std::sqrt(40.5) / kTwoPi;   // ~ 1.01286 Hz
    const double f1 = std::sqrt(416.0) / kTwoPi;  // ~ 3.24614 Hz

    for (const auto conv : {
             fd::FrequencyDomainPhaseConvention::exp_i_omega_t,
             fd::FrequencyDomainPhaseConvention::exp_minus_i_omega_t}) {
        fd::FloquetSharedDomainSparseModalSolveContext ctx{};
        std::int64_t n_below = 0, n_mid = 0, n_above = 0, n_far = 0;
        std::uint64_t sym = 0u, num = 0u;
        check(fd::query_floquet_shared_domain_sylvester_inertia(
                  op, conv, 0.5 * f0, &ctx, &n_below, &sym, &num),
              "Floquet Sylvester inertia probe below f0 succeeds");
        check(sym == 1u && num == 1u,
              "first Floquet inertia probe performs 1 symbolic and 1 numeric factorization");
        check(fd::query_floquet_shared_domain_sylvester_inertia(
                  op, conv, 0.5 * (f0 + f1), &ctx, &n_mid, &sym, &num),
              "Floquet Sylvester inertia probe between f0 and f1 succeeds");
        check(sym == 1u && num == 2u,
              "second Floquet inertia probe reuses MUMPS METIS symbolic ordering");
        check(fd::query_floquet_shared_domain_sylvester_inertia(
                  op, conv, 1.5 * f1, &ctx, &n_above, &sym, &num),
              "Floquet Sylvester inertia probe above f1 succeeds");
        check(fd::query_floquet_shared_domain_sylvester_inertia(
                  op, conv, 5.0 * f1, &ctx, &n_far, &sym, &num),
              "Floquet Sylvester inertia probe far above f1 succeeds");
        check(sym == 1u && num == 4u,
              "four distinct shifts share 1 symbolic analysis and 4 numeric factorizations");
        check(n_mid - n_below == 1,
              "Sylvester inertia counts exactly 1 positive Floquet mode in (0.5*f0, mid)");
        check(n_above - n_mid == 1,
              "Sylvester inertia counts exactly 1 positive Floquet mode in (mid, 1.5*f1)");
        check(n_far - n_above == 0,
              "Sylvester inertia certifies 0 modes in empty high-frequency band");
        // The first default jitter is wider than this interval. A BDMM
        // endpoint must be factored exactly once, on its own side of f0.
        std::int64_t left = 0, right = 0;
        const auto first_numeric = num;
        check(fd::query_floquet_shared_domain_sylvester_inertia(
                  op, conv, f0 * (1. - 5.e-10), &ctx, &left, &sym, &num, false) &&
              fd::query_floquet_shared_domain_sylvester_inertia(
                  op, conv, f0 * (1. + 5.e-10), &ctx, &right, &sym, &num, false) &&
              right - left == 1 && num == first_numeric + 2,
              "exact BDMM probes count a mode near the boundary without jitter");
        check(ctx.close(), "Floquet inertia reuse context closes cleanly");
    }
    std::printf("PASS: verifies_floquet_sylvester_inertia_and_mumps_symbolic_reuse\n");
#endif
}

} // namespace

int main(int argc, char **argv)
{
    if (argc == 2 &&
        std::strcmp(argv[1], "--forced-inner-failure") == 0) {
        executes_native_sparse_matshell_above_dense_bound(true);
        std::printf("PASS: fem_floquet_forced_inner_failure_contract\n");
        return 0;
    }
    if (argc != 1) {
        std::fprintf(stderr, "unknown fem_floquet_modal_solver_contract argument\n");
        return 2;
    }
    cleanup_and_cancellation_gates_fail_closed();
    candidate_diagnostic_transaction_and_completeness_fail_closed();
    floquet_complex_spectral_shift_distance_keeps_imaginary_offset();
    accepts_finite_nonzero_k_cpu_contract();
    rejects_missing_dynamic_payload_and_gpu();
    rejects_zero_k_and_missing_pairs();
    accepts_raw_or_fixed_k_vectors();
    floquet_admission_uses_rust_gamma_threshold();
    rejects_invalid_frequency_windows();
    admits_sparse_bloch_operator_without_demag();
    admits_certified_shared_domain_sparse_operator();
    reports_opt_in_action_diagnostic_unavailable_before_setup();
    executes_native_sparse_matshell_above_dense_bound();
    finalizes_certified_candidates_by_tangent_mass_before_nearest_cap();
    normalizes_si_scale_floquet_pencil();
    refills_native_floquet_nev_before_tangent_mass_cap();
    run_audit_floquet_physics_verification_suite();
    verifies_floquet_sylvester_inertia_and_mumps_symbolic_reuse();
    captures_near_pole_failure_probe();
    std::printf("PASS: fem_floquet_modal_solver_contract\n");
    return 0;
}
