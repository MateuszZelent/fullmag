#include "cpu/frequency_domain/mfem_modal_operator_payload.hpp"
#include "cpu/frequency_domain/contour_interval_solver.hpp"
#include "cpu/frequency_domain/poisson_airbox_modal_eigen.hpp"
#include "cpu/frequency_domain/floquet_airbox_operator.hpp"
#include "cpu/frequency_domain/modal/floquet_modal_solver.hpp"
#include "cpu/frequency_domain/modal_shared_domain_provider_status.hpp"
#include "cpu/frequency_domain/operators/poisson_airbox_shared_domain.hpp"
#include "frequency_domain/linearized_dynamic_pencil.hpp"
#include "frequency_domain/linearization_state.hpp"
#include "frequency_domain/floquet_dynamic_demag_k.hpp"
#include "frequency_domain/mesh_symmetry_certificate.hpp"
#include "frequency_domain/modal_eigen_solver.hpp"
#include "frequency_domain/nonfinite_json_sanitizer.hpp"
#include "frequency_domain/canonical_digest.hpp"
#include "cpu/frequency_domain/slepc_modal_eigen.hpp"
#include "context.hpp"
#include "core/fem_mesh.hpp"
#include "core/petsc_slepc_runtime.hpp"
#include "cpu/mfem/interactions/demag_poisson_lifecycle.hpp"
#include "cpu/mfem/interactions/demag_poisson_solve.hpp"
#include "cpu/mfem/runtime/mfem_mesh_builder.hpp"
#include "fullmag_fem.h"

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
#include "cpu/frequency_domain/modal/shifted_ksp_certified_recovery.hpp"
#endif

#include <algorithm>
#include <array>
#include <cmath>
#include <complex>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iterator>
#include <limits>
#include <memory>
#include <mutex>
#include <string>
#include <string_view>
#include <type_traits>
#include <utility>
#include <vector>

#if defined(__unix__) || defined(__APPLE__)
#include <pthread.h>
#endif

namespace fullmag::fem::frequency_domain::detail {
double resolve_native_floquet_residual_tolerance(
    double requested_residual_tolerance) noexcept;
bool native_floquet_best_effort_budget_partials_are_publishable(
    bool native_floquet_sparse,
    int completeness_policy,
    int requested_mode_count,
    std::size_t unique_accepted_mode_count_before_cap,
    bool has_hard_failure_or_cancellation,
    std::size_t partial_count,
    const char *const *partial_reasons,
    const std::uint8_t *partial_has_global_window_certified_mode) noexcept;
}

namespace {

namespace fd = fullmag::fem::frequency_domain;

static_assert(
    std::is_same<decltype(FullmagFemModalEigenRequest::spectral_transform_kind),
                 fullmag_fem_modal_spectral_transform_kind>::value,
    "modal request spectral_transform_kind preserves the named enum ABI field");
static_assert(
    std::is_same<decltype(FullmagFemFrequencyDomainResult::resolved_spectral_transform_kind),
                 fullmag_fem_modal_spectral_transform_kind>::value,
    "modal result resolved_spectral_transform_kind preserves the named enum ABI field");
static_assert(
    std::is_same<decltype(FullmagFemFrequencyDomainResult::resolved_certificate_binding_status),
                 std::uint32_t>::value,
    "modal result certificate binding status is a uint32_t ABI field");

void check(bool condition, const char *message)
{
    if (!condition) {
        std::fprintf(stderr, "FAIL: %s\n", message);
        std::exit(1);
    }
}

void print_bounded_cabi_modal_result(
    const char *label,
    const FullmagFemFrequencyDomainResult &result)
{
    constexpr std::size_t error_limit = 8192u;
    constexpr std::size_t diagnostics_limit = 131072u;
    constexpr std::size_t result_limit = 8192u;
    std::fprintf(
        stderr,
        "INFO: %s status=%u\n",
        label,
        static_cast<unsigned int>(result.status));
    const auto print_field = [label](
                                 const char *field_name,
                                 const char *value,
                                 std::size_t limit) {
        const bool present = value != nullptr;
        const char *text = present ? value : "";
        std::size_t observed = 0u;
        while (observed <= limit && text[observed] != '\0') {
            ++observed;
        }
        const bool truncated = observed > limit;
        const std::size_t printed = truncated ? limit : observed;
        std::fprintf(
            stderr,
            "INFO: %s %s_present=%s %s_bytes_observed=%s%zu "
            "%s_bytes_printed=%zu %s_truncated=%s\n",
            label,
            field_name,
            present ? "true" : "false",
            field_name,
            truncated ? "at_least_" : "",
            truncated ? limit + 1u : observed,
            field_name,
            printed,
            field_name,
            truncated ? "true" : "false");
        std::fprintf(stderr, "INFO: %s %s_begin\n", label, field_name);
        if (printed > 0u) {
            std::fprintf(stderr, "%.*s\n", static_cast<int>(printed), text);
        }
        std::fprintf(stderr, "INFO: %s %s_end\n", label, field_name);
    };
    print_field("error", result.error_message, error_limit);
    print_field("diagnostics", result.diagnostics_json, diagnostics_limit);
    print_field("result", result.result_json, result_limit);
}

int set_floquet_diagnostic_environment(const char *name, const char *value)
{
#if defined(_WIN32)
    return _putenv_s(name, value);
#else
    return setenv(name, value, 1);
#endif
}

int clear_floquet_diagnostic_environment(const char *name)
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
            (void)set_floquet_diagnostic_environment(
                name,
                previous_value.c_str());
        } else {
            (void)clear_floquet_diagnostic_environment(name);
        }
    }
};

struct ScopedFloquetDiagnosticEnvironment {
    SavedEnvironmentValue dense_oracle{"FULLMAG_FLOQUET_DENSE_ORACLE"};
    SavedEnvironmentValue schur_action{
        "FULLMAG_FLOQUET_SCHUR_ACTION_DIAGNOSTIC"};
    SavedEnvironmentValue live_pc_fault{
        "FULLMAG_FLOQUET_LIVE_PC_DIAGNOSTIC_FAULT"};
    bool ready = false;

    ScopedFloquetDiagnosticEnvironment()
    {
        ready = set_floquet_diagnostic_environment(
                    dense_oracle.name, "1") == 0 &&
            set_floquet_diagnostic_environment(
                    schur_action.name, "1") == 0 &&
            set_floquet_diagnostic_environment(
                    live_pc_fault.name, "") == 0;
    }

    ~ScopedFloquetDiagnosticEnvironment()
    {
        dense_oracle.restore();
        schur_action.restore();
        live_pc_fault.restore();
    }
};

void modal_shared_domain_provider_terminal_status_fails_closed()
{
    constexpr std::array<fd::FrequencyDomainStatus, 6> provider_failures = {
        fd::FrequencyDomainStatus::unavailable,
        fd::FrequencyDomainStatus::validation_error,
        fd::FrequencyDomainStatus::operator_error,
        fd::FrequencyDomainStatus::solve_error,
        fd::FrequencyDomainStatus::artifact_error,
        fd::FrequencyDomainStatus::interrupted};
    for (fd::FrequencyDomainStatus provider_status : provider_failures) {
        check(
            fd::resolve_shared_domain_provider_terminal_status(
                provider_status, true) == provider_status,
            "shared-domain provider terminal transition preserves each non-ok status");
        check(
            fd::resolve_shared_domain_provider_terminal_status(
                provider_status, false) == provider_status,
            "shared-domain provider failure status takes precedence over missing output");
    }
    check(
        fd::resolve_shared_domain_provider_terminal_status(
            fd::FrequencyDomainStatus::ok, true) == fd::FrequencyDomainStatus::ok,
        "shared-domain provider accepts complete successful output");
    check(
        fd::resolve_shared_domain_provider_terminal_status(
            fd::FrequencyDomainStatus::ok, false) ==
            fd::FrequencyDomainStatus::operator_error,
        "shared-domain provider success without required output fails closed");
}

void nonfinite_json_sanitizer_has_bounded_fail_closed_semantics()
{
    constexpr char input[] = R"json({"nan_key":"nan inf -nan -inf",
        "escaped \"nan\" key":"value has \"inf\" and nan",
        "plain_nan":nan,"negative_nan":-nan,
        "positive_inf":inf,"negative_inf":-inf,
        "partial":"infinity nanometer xinf"})json";
    constexpr char expected[] = R"json({"nan_key":"nan inf -nan -inf",
        "escaped \"nan\" key":"value has \"inf\" and nan",
        "plain_nan":null,"negative_nan":null,
        "positive_inf":null,"negative_inf":null,
        "partial":"infinity nanometer xinf"})json";
    std::array<char, sizeof(input) + 8u> buffer{};
    std::memcpy(buffer.data(), input, sizeof(input));
    check(
        fd::sanitize_nonfinite_json(buffer.data(), buffer.size()),
        "bounded nonfinite JSON sanitizer accepts sufficient capacity");
    check(
        std::strcmp(buffer.data(), expected) == 0,
        "bounded nonfinite JSON sanitizer preserves quoted bytes and rewrites only value tokens");

    char partial_tokens[] = "nanometer infix xnan";
    check(
        fd::sanitize_nonfinite_json(partial_tokens, sizeof(partial_tokens)),
        "bounded nonfinite JSON sanitizer accepts terminated text");
    check(
        std::strcmp(partial_tokens, "nanometer infix xnan") == 0,
        "bounded nonfinite JSON sanitizer requires complete token boundaries");

    char exact_capacity[] = "{\"value\":inf}";
    char exact_capacity_before[sizeof(exact_capacity)]{};
    std::memcpy(exact_capacity_before, exact_capacity, sizeof(exact_capacity));
    check(
        !fd::sanitize_nonfinite_json(exact_capacity, sizeof(exact_capacity)),
        "bounded nonfinite JSON sanitizer rejects expansion without spare capacity");
    check(
        std::memcmp(exact_capacity, exact_capacity_before, sizeof(exact_capacity)) == 0,
        "capacity failure leaves JSON bytes unchanged instead of substituting zero");

    std::array<char, sizeof(exact_capacity) + 1u> spare_capacity{};
    std::memcpy(spare_capacity.data(), exact_capacity_before, sizeof(exact_capacity));
    check(
        fd::sanitize_nonfinite_json(spare_capacity.data(), spare_capacity.size()),
        "bounded nonfinite JSON sanitizer uses available expansion capacity");
    check(
        std::strcmp(spare_capacity.data(), "{\"value\":null}") == 0,
        "bounded nonfinite JSON sanitizer emits null for a complete token");

    char unterminated[] = {'n', 'a', 'n'};
    const char unterminated_before[] = {'n', 'a', 'n'};
    check(
        !fd::sanitize_nonfinite_json(unterminated, sizeof(unterminated)),
        "bounded nonfinite JSON sanitizer rejects missing terminator");
    check(
        std::memcmp(unterminated, unterminated_before, sizeof(unterminated)) == 0,
        "unterminated buffer remains unchanged");
    char malformed_quoted_json[] = "{\"text\":\"nan";
    char malformed_quoted_json_before[sizeof(malformed_quoted_json)]{};
    std::memcpy(
        malformed_quoted_json_before,
        malformed_quoted_json,
        sizeof(malformed_quoted_json));
    check(
        !fd::sanitize_nonfinite_json(
            malformed_quoted_json,
            sizeof(malformed_quoted_json)),
        "bounded nonfinite JSON sanitizer rejects an unterminated quoted string");
    check(
        std::memcmp(
            malformed_quoted_json,
            malformed_quoted_json_before,
            sizeof(malformed_quoted_json)) == 0,
        "unterminated quoted buffer remains unchanged");
    check(
        !fd::sanitize_nonfinite_json(nullptr, 1u),
        "bounded nonfinite JSON sanitizer rejects a null pointer");

    std::printf("PASS: bounded nonfinite JSON sanitizer contract\n");
}

bool contains(const char *haystack, const char *needle)
{
    return haystack != nullptr && std::strstr(haystack, needle) != nullptr;
}

void print_bounded_hard_ksp_opt_out_failure(
    const FullmagFemFrequencyDomainResult &result,
    bool failure_probe_present,
    bool borrowed_pmat_present)
{
    // Keep the combined JSON excerpt at or below 16 KiB while retaining the
    // scalar C ABI status and mode counts without truncation.
    constexpr std::size_t diagnostics_limit = 12u * 1024u;
    constexpr std::size_t result_limit = 4u * 1024u;
    constexpr std::size_t error_limit = 512u;
    std::fprintf(
        stderr,
        "INFO: hard-KSP opt-out failure status=%u mode_count=%llu "
        "q_dof_count=%llu phi_dof_count=%llu shifted_ksp_failure_probe=%s "
        "borrowed_pmat_copy=%s\n",
        static_cast<unsigned int>(result.status),
        static_cast<unsigned long long>(result.mode_count),
        static_cast<unsigned long long>(result.q_dof_count),
        static_cast<unsigned long long>(result.phi_dof_count),
        failure_probe_present ? "present" : "absent",
        borrowed_pmat_present ? "present" : "absent");

    const auto print_field = [](const char *name, const char *value, std::size_t limit) {
        const bool present = value != nullptr;
        const char *text = present ? value : "";
        std::size_t observed = 0u;
        while (observed <= limit && text[observed] != '\0') {
            ++observed;
        }
        const bool truncated = observed > limit;
        const std::size_t printed = truncated ? limit : observed;
        std::fprintf(
            stderr,
            "INFO: hard-KSP opt-out %s_present=%s %s_bytes_observed=%s%zu "
            "%s_bytes_printed=%zu %s_truncated=%s\n",
            name,
            present ? "true" : "false",
            name,
            truncated ? "at_least_" : "",
            truncated ? limit + 1u : observed,
            name,
            printed,
            name,
            truncated ? "true" : "false");
        std::fprintf(stderr, "INFO: hard-KSP opt-out %s_begin\n", name);
        if (printed > 0u) {
            std::fprintf(stderr, "%.*s\n", static_cast<int>(printed), text);
        }
        std::fprintf(stderr, "INFO: hard-KSP opt-out %s_end\n", name);
    };
    print_field("error", result.error_message, error_limit);
    print_field("diagnostics_json", result.diagnostics_json, diagnostics_limit);
    print_field("result_json", result.result_json, result_limit);
}

void borrowed_pmat_copy_serializer_optional_shift_fields()
{
    using Observation = fd::FloquetShiftedKspFailureProbe::
        CandidateOperatorDiagnostic::BorrowedPmatCopyObservation;

    Observation observation{};
    check(
        fd::detail::serialize_borrowed_pmat_copy_observation_json(observation) ==
            "null",
        "unrequested borrowed-Pmat observation remains JSON null");

    observation.requested = true;
    const std::string unavailable =
        fd::detail::serialize_borrowed_pmat_copy_observation_json(observation);
    check(
        contains(
            unavailable.c_str(),
            "\"actual_factorization_shift_type_available\":false,\"actual_factorization_shift_type\":null") &&
            contains(
                unavailable.c_str(),
                "\"actual_factorization_shift_amount_available\":false,\"actual_factorization_shift_amount\":null") &&
            contains(
                unavailable.c_str(),
                "\"actual_factorization_shift_type_query_error_code_available\":false,\"actual_factorization_shift_type_query_error_code\":null") &&
            contains(
                unavailable.c_str(),
                "\"actual_factorization_shift_amount_query_error_code_available\":false,\"actual_factorization_shift_amount_query_error_code\":null") &&
            contains(
                unavailable.c_str(),
                "\"actual_factorization_perturbation_measured\":false"),
        "default shift observation serializes nullable values and does not claim perturbation measurement");

    observation.live_shift_query_attempted = true;
    observation.live_shift_query_status = "measured";
    observation.live_shift_query_reason = "mock_live_pclu_configuration";
    observation.actual_factorization_shift_type_available = true;
    observation.actual_factorization_shift_type = "MAT_SHIFT_NONZERO";
    observation.actual_factorization_shift_type_enum_value_available = true;
    observation.actual_factorization_shift_type_enum_value = 1;
    observation.actual_factorization_shift_type_query_error_code_available = true;
    observation.actual_factorization_shift_type_query_error_code = 0;
    observation.actual_factorization_shift_amount_available = true;
    observation.actual_factorization_shift_amount = 0.125;
    observation.actual_factorization_shift_amount_query_error_code_available = true;
    observation.actual_factorization_shift_amount_query_error_code = 0;
    observation.actual_factorization_shift_amount_nonfinite_available = true;
    const std::string measured =
        fd::detail::serialize_borrowed_pmat_copy_observation_json(observation);
    check(
        contains(measured.c_str(),
                 "\"live_shift_query_status_available\":true,\"live_shift_query_status\":\"measured\"") &&
            contains(measured.c_str(),
                     "\"actual_factorization_shift_type_available\":true,\"actual_factorization_shift_type\":\"MAT_SHIFT_NONZERO\"") &&
            contains(measured.c_str(),
                     "\"actual_factorization_shift_type_enum_value_available\":true,\"actual_factorization_shift_type_enum_value\":1") &&
            contains(measured.c_str(),
                     "\"actual_factorization_shift_amount_available\":true,\"actual_factorization_shift_amount\":0.125") &&
            contains(measured.c_str(),
                     "\"actual_factorization_shift_amount_nonfinite_available\":true,\"actual_factorization_shift_amount_nonfinite\":false") &&
            contains(measured.c_str(),
                     "\"actual_factorization_perturbation_measured\":false"),
        "observed mock serializes mapped configured shift values separately from factor perturbation");

    observation.live_shift_query_status = "partial";
    observation.live_shift_query_reason = "one_or_more_live_factor_shift_getters_failed";
    observation.actual_factorization_shift_type_available = false;
    observation.actual_factorization_shift_type = nullptr;
    observation.actual_factorization_shift_type_enum_value_available = false;
    observation.actual_factorization_shift_type_query_error_code = 101;
    observation.actual_factorization_shift_amount_available = false;
    observation.actual_factorization_shift_amount =
        std::numeric_limits<double>::quiet_NaN();
    observation.actual_factorization_shift_amount_query_error_code = 202;
    observation.actual_factorization_shift_amount_nonfinite_available = false;
    const std::string partial =
        fd::detail::serialize_borrowed_pmat_copy_observation_json(observation);
    check(
        contains(partial.c_str(),
                 "\"actual_factorization_shift_type_available\":false,\"actual_factorization_shift_type\":null") &&
            contains(partial.c_str(),
                     "\"actual_factorization_shift_type_query_error_code_available\":true,\"actual_factorization_shift_type_query_error_code\":101") &&
            contains(partial.c_str(),
                     "\"actual_factorization_shift_amount_available\":false,\"actual_factorization_shift_amount\":null") &&
            contains(partial.c_str(),
                     "\"actual_factorization_shift_amount_query_error_code_available\":true,\"actual_factorization_shift_amount_query_error_code\":202") &&
            contains(partial.c_str(),
                     "\"actual_factorization_perturbation_measured\":false"),
        "partial mock preserves separate getter errors and nulls without fabricating shift values");
}

void live_pclu_monitor_observation_serializer_states()
{
    using Observation = fd::LivePcluMonitorObservation;
    const std::string not_attempted =
        fd::detail::serialize_live_pclu_monitor_observation_json(Observation{});
    check(contains(not_attempted.c_str(),
                   "\"schema_version\":\"floquet_live_pclu_monitor_observation.v1\"") &&
              contains(not_attempted.c_str(),
                       "\"requested\":false,\"query_count\":0") &&
              contains(not_attempted.c_str(),
                       "\"status\":\"not_attempted\",\"reason\":\"live_pclu_shift_configuration_query_not_started\"") &&
              contains(not_attempted.c_str(),
                       "\"shift_type_name_available\":false,\"shift_type_name\":null") &&
              contains(not_attempted.c_str(),
                       "\"shift_amount_available\":false,\"shift_amount\":null"),
          "unrequested monitor observation serializes a not-attempted record with nullable getter data");

    Observation none{};
    none.requested = true;
    none.query_count = 1u;
    none.callback_ordinal_available = true;
    none.callback_ordinal = 1u;
    none.iteration_available = true;
    none.iteration = 8;
    none.eps_attempt_number_available = true;
    none.eps_attempt_number = 1;
    none.ksp_get_pc_error_code_available = true;
    none.ksp_get_pc_error_code = 0;
    none.configuration.status = "measured";
    none.configuration.reason = "live_pclu_shift_configuration_observed";
    none.configuration.pc_type_available = true;
    none.configuration.pc_type_is_exact_pclu = true;
    none.configuration.pc_type_query_error_code_available = true;
    none.configuration.pc_type_query_error_code = 0;
    none.configuration.factor_getters_attempted = true;
    none.configuration.shift_type_query_error_code_available = true;
    none.configuration.shift_type_query_error_code = 0;
    none.configuration.shift_type_enum_value_available = true;
    none.configuration.shift_type_enum_value = 0;
    none.configuration.shift_type_name_available = true;
    none.configuration.shift_type_name = "MAT_SHIFT_NONE";
    none.configuration.shift_amount_query_error_code_available = true;
    none.configuration.shift_amount_query_error_code = 0;
    none.configuration.shift_amount_available = true;
    none.configuration.shift_amount = 0.0;
    none.configuration.shift_amount_nonfinite_available = true;
    none.configuration.shift_amount_nonfinite = false;
    const std::string none_json =
        fd::detail::serialize_live_pclu_monitor_observation_json(none);
    check(contains(none_json.c_str(),
                   "\"callback_ordinal_available\":true,\"callback_ordinal\":1") &&
              contains(none_json.c_str(),
                       "\"iteration_available\":true,\"iteration\":8") &&
              contains(none_json.c_str(),
                       "\"eps_attempt_number_available\":true,\"eps_attempt_number\":1") &&
              contains(none_json.c_str(),
                       "\"ksp_get_pc_error_code_available\":true,\"ksp_get_pc_error_code\":0") &&
              contains(none_json.c_str(),
                       "\"shift_type_enum_value_available\":true,\"shift_type_enum_value\":0") &&
              contains(none_json.c_str(),
                       "\"shift_type_name_available\":true,\"shift_type_name\":\"MAT_SHIFT_NONE\"") &&
              contains(none_json.c_str(),
                       "\"shift_amount_available\":true,\"shift_amount\":0") &&
              contains(none_json.c_str(),
                       "\"actual_factorization_perturbation_measured\":false"),
          "monitor serializer retains callback provenance and a finite MAT_SHIFT_NONE configuration");

    Observation nonzero = none;
    nonzero.configuration.shift_type_enum_value = 1;
    nonzero.configuration.shift_type_name = "MAT_SHIFT_NONZERO";
    nonzero.configuration.shift_amount = 0.125;
    const std::string nonzero_json =
        fd::detail::serialize_live_pclu_monitor_observation_json(nonzero);
    check(contains(nonzero_json.c_str(),
                   "\"shift_type_enum_value\":1") &&
              contains(nonzero_json.c_str(),
                       "\"shift_type_name\":\"MAT_SHIFT_NONZERO\"") &&
              contains(nonzero_json.c_str(), "\"shift_amount\":0.125"),
          "monitor serializer retains a finite MAT_SHIFT_NONZERO configuration");

    Observation ksp_pc_error = none;
    ksp_pc_error.configuration = {};
    ksp_pc_error.ksp_get_pc_error_code = 41;
    ksp_pc_error.configuration.status = "unavailable";
    ksp_pc_error.configuration.reason = "live_ksp_pc_query_failed";
    ksp_pc_error.configuration.pc_type_available = false;
    ksp_pc_error.configuration.pc_type_query_error_code_available = false;
    ksp_pc_error.configuration.factor_getters_attempted = false;
    const std::string ksp_pc_error_json =
        fd::detail::serialize_live_pclu_monitor_observation_json(ksp_pc_error);
    check(contains(ksp_pc_error_json.c_str(),
                   "\"ksp_get_pc_error_code_available\":true,\"ksp_get_pc_error_code\":41") &&
              contains(ksp_pc_error_json.c_str(),
                       "\"pc_type_available\":false,\"pc_type_is_exact_pclu\":null") &&
              contains(ksp_pc_error_json.c_str(),
                       "\"pc_type_query_error_code_available\":false,\"pc_type_query_error_code\":null") &&
              contains(ksp_pc_error_json.c_str(),
                       "\"factor_getters_attempted\":false") &&
              contains(ksp_pc_error_json.c_str(),
                       "\"shift_type_query_error_code_available\":false,\"shift_type_query_error_code\":null") &&
              contains(ksp_pc_error_json.c_str(),
                       "\"shift_type_enum_value_available\":false,\"shift_type_enum_value\":null") &&
              contains(ksp_pc_error_json.c_str(),
                       "\"shift_type_name_available\":false,\"shift_type_name\":null") &&
              contains(ksp_pc_error_json.c_str(),
                       "\"shift_amount_query_error_code_available\":false,\"shift_amount_query_error_code\":null") &&
              contains(ksp_pc_error_json.c_str(),
                       "\"shift_amount_available\":false,\"shift_amount\":null") &&
              contains(ksp_pc_error_json.c_str(),
                       "\"shift_amount_nonfinite_available\":false,\"shift_amount_nonfinite\":null"),
          "monitor serializer emits fresh empty PC configuration after KSPGetPC failure");

    Observation pc_type_error = none;
    pc_type_error.configuration = {};
    pc_type_error.configuration.status = "unavailable";
    pc_type_error.configuration.reason = "live_pc_type_query_failed";
    pc_type_error.configuration.pc_type_available = false;
    pc_type_error.configuration.pc_type_is_exact_pclu = false;
    pc_type_error.configuration.pc_type_query_error_code_available = true;
    pc_type_error.configuration.pc_type_query_error_code = 43;
    pc_type_error.configuration.factor_getters_attempted = false;
    const std::string pc_type_error_json =
        fd::detail::serialize_live_pclu_monitor_observation_json(pc_type_error);
    check(contains(pc_type_error_json.c_str(),
                   "\"pc_type_available\":false,\"pc_type_is_exact_pclu\":null") &&
              contains(pc_type_error_json.c_str(),
                       "\"pc_type_query_error_code_available\":true,\"pc_type_query_error_code\":43") &&
              contains(pc_type_error_json.c_str(),
                       "\"factor_getters_attempted\":false") &&
              contains(pc_type_error_json.c_str(),
                       "\"shift_type_query_error_code_available\":false,\"shift_type_query_error_code\":null") &&
              contains(pc_type_error_json.c_str(),
                       "\"shift_type_enum_value_available\":false,\"shift_type_enum_value\":null") &&
              contains(pc_type_error_json.c_str(),
                       "\"shift_type_name_available\":false,\"shift_type_name\":null") &&
              contains(pc_type_error_json.c_str(),
                       "\"shift_amount_query_error_code_available\":false,\"shift_amount_query_error_code\":null") &&
              contains(pc_type_error_json.c_str(),
                       "\"shift_amount_available\":false,\"shift_amount\":null") &&
              contains(pc_type_error_json.c_str(),
                       "\"shift_amount_nonfinite_available\":false,\"shift_amount_nonfinite\":null"),
          "monitor serializer distinguishes PCGetType failure from fresh unattempted factor getters");

    Observation getter_error = none;
    getter_error.configuration.status = "partial";
    getter_error.configuration.reason = "one_or_more_live_factor_shift_getters_failed";
    getter_error.configuration.shift_type_query_error_code = 101;
    getter_error.configuration.shift_type_enum_value_available = false;
    getter_error.configuration.shift_type_name_available = false;
    getter_error.configuration.shift_type_name = nullptr;
    getter_error.configuration.shift_amount_query_error_code = 202;
    getter_error.configuration.shift_amount_available = false;
    getter_error.configuration.shift_amount =
        std::numeric_limits<double>::quiet_NaN();
    getter_error.configuration.shift_amount_nonfinite_available = false;
    const std::string getter_error_json =
        fd::detail::serialize_live_pclu_monitor_observation_json(getter_error);
    check(contains(getter_error_json.c_str(),
                   "\"shift_type_query_error_code_available\":true,\"shift_type_query_error_code\":101") &&
              contains(getter_error_json.c_str(),
                       "\"shift_amount_query_error_code_available\":true,\"shift_amount_query_error_code\":202") &&
              contains(getter_error_json.c_str(),
                       "\"shift_type_name_available\":false,\"shift_type_name\":null") &&
              contains(getter_error_json.c_str(),
                       "\"shift_amount_available\":false,\"shift_amount\":null"),
          "monitor serializer preserves independent factor getter errors without stale values");

    Observation unknown_enum = none;
    unknown_enum.configuration.status = "partial";
    unknown_enum.configuration.reason = "live_factor_shift_type_unrecognized";
    unknown_enum.configuration.shift_type_enum_value = 91;
    unknown_enum.configuration.shift_type_name_available = false;
    unknown_enum.configuration.shift_type_name = nullptr;
    const std::string unknown_enum_json =
        fd::detail::serialize_live_pclu_monitor_observation_json(unknown_enum);
    check(contains(unknown_enum_json.c_str(),
                   "\"shift_type_enum_value_available\":true,\"shift_type_enum_value\":91") &&
              contains(unknown_enum_json.c_str(),
                       "\"shift_type_name_available\":false,\"shift_type_name\":null"),
          "monitor serializer retains unknown raw shift enums while leaving the mapped name null");

    Observation nonfinite = none;
    nonfinite.configuration.status = "partial";
    nonfinite.configuration.reason = "live_factor_shift_amount_nonfinite";
    nonfinite.configuration.shift_amount_available = false;
    nonfinite.configuration.shift_amount =
        std::numeric_limits<double>::quiet_NaN();
    nonfinite.configuration.shift_amount_nonfinite_available = true;
    nonfinite.configuration.shift_amount_nonfinite = true;
    const std::string nonfinite_json =
        fd::detail::serialize_live_pclu_monitor_observation_json(nonfinite);
    check(contains(nonfinite_json.c_str(),
                   "\"shift_amount_available\":false,\"shift_amount\":null") &&
              contains(nonfinite_json.c_str(),
                       "\"shift_amount_nonfinite_available\":true,\"shift_amount_nonfinite\":true") &&
              nonfinite_json.find("NaN") == std::string::npos &&
              nonfinite_json.find("nan") == std::string::npos,
          "monitor serializer emits null for non-finite configured shift amounts");
}

std::size_t count_occurrences(const char *haystack, const char *needle)
{
    if (haystack == nullptr || needle == nullptr || needle[0] == '\0') {
        return 0u;
    }
    std::size_t count = 0u;
    const std::size_t needle_size = std::strlen(needle);
    for (const char *match = std::strstr(haystack, needle);
         match != nullptr;
         match = std::strstr(match + needle_size, needle)) {
        ++count;
    }
    return count;
}

std::string read_text(const std::filesystem::path &path)
{
    std::ifstream input(path);
    check(input.good(), "expected modal C ABI artifact file must be readable");
    return std::string(
        std::istreambuf_iterator<char>(input),
        std::istreambuf_iterator<char>());
}

struct CsrOwned {
    std::uint64_t rows = 0;
    std::uint64_t columns = 0;
    std::vector<std::uint32_t> row_offsets{};
    std::vector<std::uint32_t> column_indices{};
    std::vector<double> values{};

    FullmagFemCsrMatrixView view() const
    {
        return FullmagFemCsrMatrixView{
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

CsrOwned dense_to_csr(
    std::uint64_t rows,
    std::uint64_t columns,
    const double *row_major_values)
{
    CsrOwned csr{};
    csr.rows = rows;
    csr.columns = columns;
    csr.row_offsets.reserve(static_cast<std::size_t>(rows + 1));
    csr.row_offsets.push_back(0);
    for (std::uint64_t row = 0; row < rows; ++row) {
        for (std::uint64_t column = 0; column < columns; ++column) {
            const double value =
                row_major_values[static_cast<std::size_t>(row * columns + column)];
            if (value != 0.0) {
                csr.column_indices.push_back(static_cast<std::uint32_t>(column));
                csr.values.push_back(value);
            }
        }
        csr.row_offsets.push_back(static_cast<std::uint32_t>(csr.values.size()));
    }
    return csr;
}

fd::CsrMatrixView native_csr_view(const CsrOwned &csr)
{
    return fd::CsrMatrixView{
        csr.rows,
        csr.columns,
        csr.row_offsets.data(),
        static_cast<std::uint64_t>(csr.row_offsets.size()),
        csr.column_indices.data(),
        static_cast<std::uint64_t>(csr.column_indices.size()),
        csr.values.data(),
        static_cast<std::uint64_t>(csr.values.size())};
}

#if defined(__unix__) || defined(__APPLE__)
struct BoundedStackModalValidationObservation {
    bool valid_evaluation = false;
    bool valid_shift_action = false;
    bool invalid_evaluation = false;
    bool invalid_shift_action = false;
    bool exception = false;
};

void *run_bounded_stack_modal_validation(void *opaque)
{
    auto *observation =
        static_cast<BoundedStackModalValidationObservation *>(opaque);
    try {
        constexpr double omega0 =
            6.283185307179586476925286766559 * 2.0e9;
        const double a_qq_values[4] = {0.0, -omega0, omega0, 0.0};
        const double a_qphi_values[4] = {-1.5e8, 1.5e8, 0.0, 0.0};
        const double a_phiq_values[4] = {0.0, -1.0, 0.0, 1.0};
        const double a_phiphi_values[4] = {1.0, -1.0, -1.0, 1.0};
        const double b_qq_values[4] = {1.0, 0.0, 0.0, 1.0};
        const CsrOwned a_qq = dense_to_csr(2, 2, a_qq_values);
        const CsrOwned a_qphi = dense_to_csr(2, 2, a_qphi_values);
        const CsrOwned a_phiq = dense_to_csr(2, 2, a_phiq_values);
        const CsrOwned a_phiphi = dense_to_csr(2, 2, a_phiphi_values);
        const CsrOwned b_qq = dense_to_csr(2, 2, b_qq_values);
        const double phi_mean_weights[2] = {0.5, 0.5};

        fd::PoissonAirboxEigenBlockProblem problem{};
        problem.q_dof_count = 2;
        problem.phi_dof_count = 2;
        problem.A_qq = native_csr_view(a_qq);
        problem.A_qphi = native_csr_view(a_qphi);
        problem.A_phiq = native_csr_view(a_phiq);
        problem.A_phiphi = native_csr_view(a_phiphi);
        problem.B_qq = native_csr_view(b_qq);
        problem.phi_mean_weights = phi_mean_weights;
        problem.phi_mean_weights_count = 2;
        // Match the native sparse fixture's admissible shift placement.
        problem.target_frequency_hz = 1.5e9;
        problem.outer_boundary_kind = "pure_neumann";
        problem.gauge_policy = "mean_zero_augmented";
        problem.gauge_reason = "pure_neumann_nullspace";
        problem.assembly_kind = "synthetic_algebraic_oracle";
        problem.magnetic_pair_count = 1;
        problem.airbox_pair_count = 1;
        const double nonzero_full_vector[5] = {1.0, 0.0, 0.0, 0.0, 0.0};

        fd::PoissonAirboxModalResidualMetrics residual_metrics{};
        observation->valid_evaluation =
            fd::evaluate_poisson_airbox_modal_residuals(
                problem,
                nonzero_full_vector,
                nullptr,
                5,
                0.0,
                0.0,
                0.0,
                &residual_metrics) == fd::FrequencyDomainStatus::ok &&
            std::isfinite(
                residual_metrics.reconstructed_full_descriptor_backward_error);

        const double vector_real[2] = {1.0, -0.5};
        const double vector_imag[2] = {0.25, 0.75};
        double output_real[2]{};
        double output_imag[2]{};
        fd::PoissonAirboxModalShiftInvertActionResult action_result{};
        observation->valid_shift_action =
            fd::apply_poisson_airbox_modal_shift_invert_action_cpu_reference(
                problem,
                0.0,
                6.283185307179586476925286766559 * 1.25e9,
                vector_real,
                vector_imag,
                2,
                output_real,
                output_imag,
                2,
                &action_result) == fd::FrequencyDomainStatus::ok &&
            std::isfinite(output_real[0]) &&
            std::isfinite(output_imag[0]);

        problem.requested_mode_count = 0;
        residual_metrics = fd::PoissonAirboxModalResidualMetrics{};
        observation->invalid_evaluation =
            fd::evaluate_poisson_airbox_modal_residuals(
                problem,
                nonzero_full_vector,
                nullptr,
                5,
                0.0,
                0.0,
                0.0,
                &residual_metrics) ==
            fd::FrequencyDomainStatus::validation_error;

        action_result = fd::PoissonAirboxModalShiftInvertActionResult{};
        observation->invalid_shift_action =
            fd::apply_poisson_airbox_modal_shift_invert_action_cpu_reference(
                problem,
                0.0,
                1.0,
                vector_real,
                vector_imag,
                2,
                output_real,
                output_imag,
                2,
                &action_result) ==
            fd::FrequencyDomainStatus::validation_error;
    } catch (...) {
        observation->exception = true;
    }
    return nullptr;
}
#endif

void modal_poisson_airbox_validation_fits_bounded_thread_stack()
{
#if defined(__unix__) || defined(__APPLE__)
    constexpr std::size_t kBoundedThreadStackBytes = 512u * 1024u;
    pthread_attr_t attributes{};
    check(pthread_attr_init(&attributes) == 0,
          "bounded modal validation thread attributes must initialize");
    check(pthread_attr_setstacksize(&attributes, kBoundedThreadStackBytes) == 0,
          "bounded modal validation thread must accept a 512 KiB stack");
    BoundedStackModalValidationObservation observation{};
    pthread_t thread{};
    const int create_status = pthread_create(
        &thread,
        &attributes,
        run_bounded_stack_modal_validation,
        &observation);
    check(pthread_attr_destroy(&attributes) == 0,
          "bounded modal validation thread attributes must be released");
    check(create_status == 0,
          "bounded modal validation thread must start");
    check(pthread_join(thread, nullptr) == 0,
          "bounded modal validation thread must join");
    check(!observation.exception &&
              observation.valid_evaluation &&
              observation.valid_shift_action &&
              observation.invalid_evaluation &&
              observation.invalid_shift_action,
          "valid and invalid modal validation must fit a 512 KiB native thread stack");
    std::printf(
        "PASS: modal_poisson_airbox_validation_fits_bounded_thread_stack\n");
#else
    std::printf(
        "SKIP: bounded modal validation pthread stack regression is POSIX-only\n");
#endif
}

double extract_json_number(
    const char *json,
    const char *key,
    const char *test_context)
{
    check(json != nullptr, "JSON buffer must be present");
    const char *start = std::strstr(json, key);
    if (start == nullptr) {
        std::fprintf(
            stderr,
            "FAIL: JSON key must be present: test=%s key=%s\n",
            test_context,
            key);
        std::fprintf(stderr, "JSON prefix: %.2048s\n", json);
        std::exit(1);
    }
    start += std::strlen(key);
    char *end = nullptr;
    const double value = std::strtod(start, &end);
    check(end != start, "JSON numeric value must parse");
    return value;
}

char g_last_progress_json[2048]{};
int g_progress_event_count = 0;

void reset_progress_capture()
{
    g_last_progress_json[0] = '\0';
    g_progress_event_count = 0;
}

void capture_progress(void *, const char *progress_json)
{
    ++g_progress_event_count;
    if (progress_json == nullptr) {
        g_last_progress_json[0] = '\0';
        return;
    }
    std::snprintf(
        g_last_progress_json,
        sizeof(g_last_progress_json),
        "%s",
        progress_json);
}

int always_cancel(void *)
{
    return 1;
}

FullmagFemModalEigenRequest base_request()
{
    FullmagFemModalEigenRequest request{};
    request.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION;
    request.operator_request.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION;
    request.operator_request.mesh_asset_id = "macrospin_validation";
    request.operator_request.equilibrium_source_kind = "provided";
    request.operator_request.gamma_rad_s_T = 1.760859e11;
    request.operator_request.mu0_T_m_A = 1.25663706212e-6;
    request.operator_request.alpha = 0.0;
    request.requested_mode_count = 1;
    request.target_kind = "nearest_frequency";
    request.target_frequency_hz = 0.16;
    request.frequency_min_hz = 0.0;
    request.frequency_max_hz = 1.0;
    request.residual_tolerance = 1.0e-12;
    request.max_outer_iterations = 32;
    request.max_linear_iterations = 128;
    request.struct_size = sizeof(request);
    return request;
}

void modal_damping_policy_tokens_and_nonshared_matrices()
{
    const auto same_text = [](const char *left, const char *right) {
        if (left == nullptr || right == nullptr) {
            return left == right;
        }
        return std::strcmp(left, right) == 0;
    };

    FullmagFemModalEigenRequest legacy_request = base_request();
    legacy_request.operator_request.alpha = 0.025;
    FullmagFemFrequencyDomainResult legacy_result =
        fullmag_fem_modal_eigen_solve(&legacy_request);
    FullmagFemModalEigenRequest ignore_request = legacy_request;
    ignore_request.operator_request.damping_policy = "ignore";
    FullmagFemFrequencyDomainResult ignore_result =
        fullmag_fem_modal_eigen_solve(&ignore_request);
    check(legacy_result.status == ignore_result.status &&
              legacy_result.mode_count == ignore_result.mode_count &&
              same_text(legacy_result.diagnostics_json, ignore_result.diagnostics_json) &&
              same_text(legacy_result.result_json, ignore_result.result_json),
          "null damping_policy preserves the explicit Ignore baseline");
    fullmag_fem_frequency_domain_result_destroy(&legacy_result);
    fullmag_fem_frequency_domain_result_destroy(&ignore_result);

    const char *invalid_policies[] = {"", "include_typo"};
    for (const char *policy : invalid_policies) {
        FullmagFemModalEigenRequest invalid_request = base_request();
        invalid_request.operator_request.damping_policy = policy;
        FullmagFemFrequencyDomainResult invalid_result =
            fullmag_fem_modal_eigen_solve(&invalid_request);
        check(invalid_result.status == FULLMAG_FEM_FD_VALIDATION_ERROR &&
                  contains(invalid_result.diagnostics_json,
                           "\"reason\":\"invalid_modal_damping_policy\""),
              "empty and unknown damping_policy tokens fail with the stable validation reason");
        check(invalid_result.mode_count == 0u,
              "invalid damping_policy tokens accept no modal outputs");
        fullmag_fem_frequency_domain_result_destroy(&invalid_result);
    }

    constexpr double tiny_stiffness[] = {1.0, 0.0, 0.0, 1.0};
    constexpr double tiny_gyrotropic[] = {0.0, -1.0, 1.0, 0.0};
    FullmagFemModalEigenRequest tiny_request = base_request();
    tiny_request.operator_request.alpha = 0.025;
    tiny_request.operator_request.damping_policy = "include";
    tiny_request.tiny_validation_enabled = 1;
    tiny_request.tiny_validation_tangent_dof_count = 2;
    tiny_request.tiny_validation_stiffness_matrix_row_major = tiny_stiffness;
    tiny_request.tiny_validation_mass_matrix_row_major = tiny_gyrotropic;
    FullmagFemFrequencyDomainResult tiny_result =
        fullmag_fem_modal_eigen_solve(&tiny_request);
    const bool tiny_matrix_accepted =
        tiny_result.status == FULLMAG_FEM_FD_OK &&
        contains(tiny_result.result_json, "\"accepted_mode_count\":1");
    if (!tiny_matrix_accepted) {
        std::fprintf(stderr,
                     "TINY DAMPING ADMISSION FAILURE: status=%d typed_count=%llu result=%.*s\n",
                     static_cast<int>(tiny_result.status),
                     static_cast<unsigned long long>(tiny_result.mode_count),
                     1024, tiny_result.result_json != nullptr ? tiny_result.result_json : "<null>");
    }
    check(tiny_matrix_accepted,
          "Include does not reject a caller-provided tiny matrix outside shared-domain assembly");
    check(!contains(tiny_result.diagnostics_json,
                    "shared_domain_exact_damping_unavailable"),
          "tiny validation remains outside the shared-domain damping admission gate");
    fullmag_fem_frequency_domain_result_destroy(&tiny_result);

    constexpr double dense_stiffness[] = {1.0, 0.0, 0.0, 1.0};
    constexpr double dense_gyrotropic[] = {0.0, -1.0, 1.0, 0.0};
    constexpr double dense_mass[] = {1.0, 0.0, 0.0, 1.0};
    FullmagFemModalEigenRequest dense_request = base_request();
    dense_request.target_kind = "frequency_window";
    dense_request.frequency_min_hz = 0.01;
    dense_request.frequency_max_hz = 1.0;
    dense_request.mfem_operator_enabled = 1;
    dense_request.mfem_tangent_dof_count = 2u;
    dense_request.mfem_stiffness_matrix_row_major = dense_stiffness;
    dense_request.mfem_gyrotropic_matrix_row_major = dense_gyrotropic;
    dense_request.mfem_mass_matrix_row_major = dense_mass;
    dense_request.operator_request.operator_diagnostics_json =
        "{\"operator_family\":\"rust_full_2x2_dense_operator\","
        "\"payload_kind\":\"rust_full_2x2_dense_operator\"}";
    dense_request.operator_request.alpha = 0.025;
    FullmagFemFrequencyDomainResult dense_legacy_result =
        fullmag_fem_modal_eigen_solve(&dense_request);
    dense_request.operator_request.damping_policy = "include";
    FullmagFemFrequencyDomainResult dense_include_result =
        fullmag_fem_modal_eigen_solve(&dense_request);
    check(dense_include_result.status == dense_legacy_result.status &&
              dense_include_result.mode_count == dense_legacy_result.mode_count &&
              !contains(dense_include_result.diagnostics_json,
                        "shared_domain_exact_damping_unavailable"),
          "Include does not globally reject caller-owned dense modal matrices");
    fullmag_fem_frequency_domain_result_destroy(&dense_legacy_result);
    fullmag_fem_frequency_domain_result_destroy(&dense_include_result);
}

void modal_dependency_info_is_reported()
{
    fullmag_fem_frequency_domain_dependency_info dependency_info{};
    check(
        fullmag_fem_get_frequency_domain_dependency_info(&dependency_info) ==
            FULLMAG_FEM_OK,
        "frequency-domain dependency info query succeeds");
    check(
        contains(
            dependency_info.diagnostics_json,
            "modal_eigen_native_cpu_slepc_available"),
        "dependency diagnostics expose modal_eigen_native_cpu_slepc_available");
#if FULLMAG_FEM_WITH_SLEPC
    check(dependency_info.petsc_available == 1, "PETSc dependency is available");
    check(dependency_info.slepc_available == 1, "SLEPc dependency is available");
    check(
        dependency_info.modal_eigen_native_cpu_slepc_available == 1,
        "modal_eigen native CPU SLEPc capability is available");
    check(std::strlen(dependency_info.petsc_version) > 0, "PETSc version is populated");
    check(std::strlen(dependency_info.slepc_version) > 0, "SLEPc version is populated");
#else
    check(dependency_info.slepc_available == 0, "SLEPc dependency is not available");
    check(
        dependency_info.modal_eigen_native_cpu_slepc_available == 0,
        "modal_eigen native CPU SLEPc capability is unavailable");
#endif
}

void modal_invalid_abi_returns_validation_error()
{
    FullmagFemModalEigenRequest invalid{};
    invalid.abi_version = 999u;
    invalid.operator_request.abi_version = 0u;
    invalid.struct_size = 0u;
    FullmagFemFrequencyDomainResult invalid_result =
        fullmag_fem_modal_eigen_solve(&invalid);
    check(invalid_result.abi_version == FULLMAG_FEM_FREQUENCY_DOMAIN_RESULT_ABI_VERSION,
          "legacy by-value modal result remains frozen at result ABI v18");
    check(invalid_result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "invalid modal ABI must return validation_error");
    check(contains(invalid_result.diagnostics_json, "unknown_abi"),
          "unknown modal ABI is rejected before optional tail dereference");
    fullmag_fem_frequency_domain_result_destroy(&invalid_result);

    FullmagFemModalEigenRequest short_prefix{};
    short_prefix.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION;
    short_prefix.struct_size =
        static_cast<std::uint64_t>(offsetof(FullmagFemModalEigenRequest, operator_request));
    short_prefix.operator_request.abi_version = 999u;
    FullmagFemFrequencyDomainResult short_result =
        fullmag_fem_modal_eigen_solve(&short_prefix);
    check(short_result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "known modal ABI with a short prefix must return validation_error");
    check(contains(short_result.diagnostics_json, "struct_size_too_small"),
          "short modal prefix is rejected before reading the operator ABI tail");
    fullmag_fem_frequency_domain_result_destroy(&short_result);
}

void modal_v13_extension_rejects_unknown_enum_and_releases_zero_result()
{
    FullmagFemModalEigenRequest invalid = base_request();
    invalid.execution_target = static_cast<fullmag_fem_modal_execution_target>(99);
    FullmagFemFrequencyDomainResult invalid_result =
        fullmag_fem_modal_eigen_solve(&invalid);
    check(invalid_result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "modal v13 rejects an unknown execution target");
    check(invalid_result.resolved_execution_target ==
              FULLMAG_FEM_MODAL_EXECUTION_VALIDATION,
          "modal v13 rejects an unknown execution target with resolved validation provenance");
    check(invalid_result.resolved_scalar_representation ==
              FULLMAG_FEM_MODAL_SCALAR_COMPLEX_DOUBLE &&
              invalid_result.resolved_spectral_transform_kind ==
                  FULLMAG_FEM_MODAL_SPECTRAL_TRANSFORM_AUTO,
          "modal v13 validation provenance has explicit scalar and transform defaults");
    check(contains(invalid_result.diagnostics_json, "unknown_execution_target"),
          "modal v13 reports the unknown execution target reason");
    fullmag_fem_frequency_domain_result_destroy(&invalid_result);

    invalid = base_request();
    invalid.execution_target = FULLMAG_FEM_MODAL_EXECUTION_VALIDATION;
    invalid_result = fullmag_fem_modal_eigen_solve(&invalid);
    check(invalid_result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "validation is a resolved-only modal lane and cannot be requested");
    check(contains(invalid_result.diagnostics_json, "unknown_execution_target"),
          "resolved-only validation lane request reports a stable reason");
    fullmag_fem_frequency_domain_result_destroy(&invalid_result);

    invalid = base_request();
    invalid.scalar_representation =
        static_cast<fullmag_fem_modal_scalar_representation>(99);
    invalid_result = fullmag_fem_modal_eigen_solve(&invalid);
    check(invalid_result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "modal typed tail rejects an unknown scalar representation");
    check(invalid_result.resolved_execution_target ==
              FULLMAG_FEM_MODAL_EXECUTION_VALIDATION,
          "unknown scalar representation reports resolved validation provenance");
    check(contains(invalid_result.diagnostics_json, "unknown_scalar_representation"),
          "modal typed tail reports the unknown scalar representation reason");
    fullmag_fem_frequency_domain_result_destroy(&invalid_result);

    invalid = base_request();
    invalid.result_field_representation =
        static_cast<fullmag_fem_modal_result_field_representation>(99);
    invalid_result = fullmag_fem_modal_eigen_solve(&invalid);
    check(invalid_result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "modal typed tail rejects an unknown result field representation");
    check(invalid_result.resolved_execution_target ==
              FULLMAG_FEM_MODAL_EXECUTION_VALIDATION,
          "unknown result field representation reports resolved validation provenance");
    check(contains(invalid_result.diagnostics_json,
                   "unknown_result_field_representation"),
          "modal typed tail reports the unknown result field representation reason");
    fullmag_fem_frequency_domain_result_destroy(&invalid_result);

    FullmagFemFrequencyDomainResult zeroed{};
    fullmag_fem_frequency_domain_result_destroy(&zeroed);
    fullmag_fem_frequency_domain_result_destroy(&zeroed);
}

void modal_v16_extension_rejects_unknown_spectral_transform_and_short_prefix()
{
    FullmagFemModalEigenRequest unknown_transform = base_request();
    unknown_transform.struct_size = sizeof(FullmagFemModalEigenRequest);
    unknown_transform.spectral_transform_kind =
        static_cast<fullmag_fem_modal_spectral_transform_kind>(99);
    FullmagFemFrequencyDomainResult unknown_result =
        fullmag_fem_modal_eigen_solve(&unknown_transform);
    check(unknown_result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "modal v16 rejects an unknown spectral transform kind");
    check(contains(unknown_result.diagnostics_json, "unknown_spectral_transform_kind"),
          "modal v16 reports the unknown spectral transform reason");
    fullmag_fem_frequency_domain_result_destroy(&unknown_result);

    FullmagFemModalEigenRequest short_prefix = base_request();
    short_prefix.struct_size =
        offsetof(FullmagFemModalEigenRequest, result_field_representation);
    FullmagFemFrequencyDomainResult short_result =
        fullmag_fem_modal_eigen_solve(&short_prefix);
    check(short_result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "modal v16 rejects a struct prefix shorter than its typed tail");
    check(contains(short_result.diagnostics_json, "struct_size_too_small"),
          "modal v16 reports the short struct prefix reason");
    fullmag_fem_frequency_domain_result_destroy(&short_result);

    FullmagFemModalEigenRequest absent_size = base_request();
    absent_size.struct_size = 0;
    FullmagFemFrequencyDomainResult absent_size_result =
        fullmag_fem_modal_eigen_solve(&absent_size);
    check(absent_size_result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "modal v16 rejects an absent struct_size instead of reading typed tails");
    check(absent_size_result.resolved_execution_target ==
              FULLMAG_FEM_MODAL_EXECUTION_VALIDATION,
          "modal v16 absent struct_size reports resolved validation provenance");
    check(contains(absent_size_result.diagnostics_json, "struct_size_too_small"),
          "modal v16 reports the absent struct_size reason");
    fullmag_fem_frequency_domain_result_destroy(&absent_size_result);
}

void modal_abi_layout_publishes_versioned_modal_structs()
{
    fullmag_fem_frequency_domain_abi_layout legacy{};
    check(fullmag_fem_get_frequency_domain_abi_layout(&legacy) == FULLMAG_FEM_OK,
          "legacy frequency-domain ABI layout query succeeds");
    check(legacy.solve_result_size == sizeof(fullmag_fem_frequency_domain_solve_result),
          "legacy v1 layout retains its baseline tail");
    check(legacy.modal_abi_schema == 1u &&
              legacy.modal_abi_version == FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION,
          "legacy v1 layout publishes its modal schema and ABI version");
    check(legacy.modal_eigen_request_size == sizeof(FullmagFemModalEigenRequest) &&
              legacy.modal_shared_domain_payload_size ==
                  offsetof(FullmagFemModalSharedDomainPayload, linearization_descriptor) &&
              legacy.modal_frequency_domain_result_size ==
                  sizeof(FullmagFemFrequencyDomainResult) &&
              legacy.modal_csr_matrix_view_size == sizeof(FullmagFemCsrMatrixView),
          "legacy v1 layout publishes all modal envelope sizes");
    check(legacy.modal_eigen_request_struct_size_offset ==
                  offsetof(FullmagFemModalEigenRequest, struct_size) &&
              legacy.modal_eigen_request_shared_domain_payload_offset ==
                  offsetof(FullmagFemModalEigenRequest, shared_domain_payload) &&
              legacy.modal_shared_domain_payload_struct_size_offset ==
                  offsetof(FullmagFemModalSharedDomainPayload, struct_size) &&
              legacy.modal_frequency_domain_result_struct_size_offset ==
                  offsetof(FullmagFemFrequencyDomainResult, struct_size) &&
              legacy.modal_csr_matrix_view_values_len_offset ==
                  offsetof(FullmagFemCsrMatrixView, values_len),
          "legacy v1 layout publishes modal prefix and payload offsets");

    fullmag_fem_frequency_domain_modal_abi_layout_v2 short_modal{};
    short_modal.struct_size = sizeof(short_modal) - 1u;
    check(fullmag_fem_get_frequency_domain_modal_abi_layout_v2(&short_modal) ==
              FULLMAG_FEM_ERR_INVALID,
          "modal v2 ABI query rejects a short caller prefix");

    fullmag_fem_frequency_domain_modal_abi_layout_v2 absent_size_modal{};
    check(fullmag_fem_get_frequency_domain_modal_abi_layout_v2(&absent_size_modal) ==
              FULLMAG_FEM_ERR_INVALID,
          "modal v2 ABI query rejects an absent caller struct_size");

    fullmag_fem_frequency_domain_modal_abi_layout_v2 modal{};
    modal.struct_size = sizeof(modal);
    check(fullmag_fem_get_frequency_domain_modal_abi_layout_v2(&modal) == FULLMAG_FEM_OK,
          "versioned modal ABI layout query succeeds");
    check(modal.abi_version == FULLMAG_FEM_FREQUENCY_DOMAIN_MODAL_ABI_LAYOUT_V2,
          "modal ABI layout publishes v2 ABI version");
    check(modal.modal_abi_schema == 2u, "modal ABI layout publishes schema v2");
    check(modal.modal_eigen_request_size == sizeof(FullmagFemModalEigenRequest) &&
              modal.modal_linearized_operator_request_size ==
                  sizeof(FullmagFemLinearizedOperatorRequest) &&
              modal.modal_shared_domain_payload_size ==
                  offsetof(FullmagFemModalSharedDomainPayload, linearization_descriptor) &&
              modal.modal_frequency_domain_result_size ==
                  sizeof(FullmagFemFrequencyDomainResult) &&
              modal.modal_csr_matrix_view_size == sizeof(FullmagFemCsrMatrixView),
          "modal v2 manifest publishes all cross-language struct sizes");
    check(legacy.modal_eigen_request_size == modal.modal_eigen_request_size &&
              legacy.modal_shared_domain_payload_size == modal.modal_shared_domain_payload_size &&
              legacy.modal_frequency_domain_result_size ==
                  modal.modal_frequency_domain_result_size &&
              legacy.modal_csr_matrix_view_size == modal.modal_csr_matrix_view_size,
          "legacy v1 and modal v2 manifests agree on envelope sizes");
    check(modal.modal_eigen_request_field_count == 78u &&
              modal.modal_linearized_operator_request_field_count == 14u &&
              modal.modal_shared_domain_payload_field_count == 57u &&
              modal.modal_frequency_domain_result_field_count == 32u &&
              modal.modal_csr_matrix_view_field_count == 8u,
          "modal v2 manifest publishes complete field counts");
#define FULLMAG_FEM_V2_TEST_V6_RELATION(member) \
    offsetof(FullmagFemModalCertificateV6Relation, member),
    constexpr std::uint64_t v6_relation_offsets[] = {
        FULLMAG_FEM_MODAL_CERTIFICATE_V6_RELATION_FIELD_LIST(
            FULLMAG_FEM_V2_TEST_V6_RELATION)
    };
#undef FULLMAG_FEM_V2_TEST_V6_RELATION
#define FULLMAG_FEM_V2_TEST_V6_REGION_ROLE(member) \
    offsetof(FullmagFemModalCertificateV6RegionRole, member),
    constexpr std::uint64_t v6_region_role_offsets[] = {
        FULLMAG_FEM_MODAL_CERTIFICATE_V6_REGION_ROLE_FIELD_LIST(
            FULLMAG_FEM_V2_TEST_V6_REGION_ROLE)
    };
#undef FULLMAG_FEM_V2_TEST_V6_REGION_ROLE
#define FULLMAG_FEM_V2_TEST_V6_CLASS_DIGEST(member) \
    offsetof(FullmagFemModalCertificateV6ClassDigest, member),
    constexpr std::uint64_t v6_class_digest_offsets[] = {
        FULLMAG_FEM_MODAL_CERTIFICATE_V6_CLASS_DIGEST_FIELD_LIST(
            FULLMAG_FEM_V2_TEST_V6_CLASS_DIGEST)
    };
#undef FULLMAG_FEM_V2_TEST_V6_CLASS_DIGEST
#define FULLMAG_FEM_V2_TEST_V6_VIEW(member) \
    offsetof(FullmagFemModalCertificateV6View, member),
    constexpr std::uint64_t v6_view_offsets[] = {
        FULLMAG_FEM_MODAL_CERTIFICATE_V6_VIEW_FIELD_LIST(FULLMAG_FEM_V2_TEST_V6_VIEW)
    };
#undef FULLMAG_FEM_V2_TEST_V6_VIEW
#define FULLMAG_FEM_V2_TEST_V6_BINDING_REQUEST(member) \
    offsetof(FullmagFemModalCertificateV6BindingRequest, member),
    constexpr std::uint64_t v6_binding_request_offsets[] = {
        FULLMAG_FEM_MODAL_CERTIFICATE_V6_BINDING_REQUEST_FIELD_LIST(
            FULLMAG_FEM_V2_TEST_V6_BINDING_REQUEST)
    };
#undef FULLMAG_FEM_V2_TEST_V6_BINDING_REQUEST
    check(modal.modal_certificate_v6_relation_size ==
                  sizeof(FullmagFemModalCertificateV6Relation) &&
              modal.modal_certificate_v6_region_role_size ==
                  sizeof(FullmagFemModalCertificateV6RegionRole) &&
              modal.modal_certificate_v6_class_digest_size ==
                  sizeof(FullmagFemModalCertificateV6ClassDigest) &&
              modal.modal_certificate_v6_view_size == sizeof(FullmagFemModalCertificateV6View) &&
              modal.modal_certificate_v6_binding_request_size ==
                  sizeof(FullmagFemModalCertificateV6BindingRequest),
          "modal v2 manifest publishes nested v6 certificate sizes");
    check(modal.modal_certificate_v6_relation_field_count ==
                  FULLMAG_FEM_MODAL_CERTIFICATE_V6_RELATION_FIELD_COUNT &&
              modal.modal_certificate_v6_region_role_field_count ==
                  FULLMAG_FEM_MODAL_CERTIFICATE_V6_REGION_ROLE_FIELD_COUNT &&
              modal.modal_certificate_v6_class_digest_field_count ==
                  FULLMAG_FEM_MODAL_CERTIFICATE_V6_CLASS_DIGEST_FIELD_COUNT &&
              modal.modal_certificate_v6_view_field_count ==
                  FULLMAG_FEM_MODAL_CERTIFICATE_V6_VIEW_FIELD_COUNT &&
              modal.modal_certificate_v6_binding_request_field_count ==
                  FULLMAG_FEM_MODAL_CERTIFICATE_V6_BINDING_REQUEST_FIELD_COUNT,
          "modal v2 manifest publishes nested v6 certificate field counts");
    for (std::size_t i = 0; i < FULLMAG_FEM_MODAL_CERTIFICATE_V6_RELATION_FIELD_COUNT; ++i) {
        check(modal.modal_certificate_v6_relation_field_offsets[i] == v6_relation_offsets[i],
              "modal v2 relation offset mismatch");
    }
    for (std::size_t i = 0; i < FULLMAG_FEM_MODAL_CERTIFICATE_V6_REGION_ROLE_FIELD_COUNT; ++i) {
        check(modal.modal_certificate_v6_region_role_field_offsets[i] == v6_region_role_offsets[i],
              "modal v2 region-role offset mismatch");
    }
    for (std::size_t i = 0; i < FULLMAG_FEM_MODAL_CERTIFICATE_V6_CLASS_DIGEST_FIELD_COUNT; ++i) {
        check(modal.modal_certificate_v6_class_digest_field_offsets[i] == v6_class_digest_offsets[i],
              "modal v2 class-digest offset mismatch");
    }
    for (std::size_t i = 0; i < FULLMAG_FEM_MODAL_CERTIFICATE_V6_VIEW_FIELD_COUNT; ++i) {
        check(modal.modal_certificate_v6_view_field_offsets[i] == v6_view_offsets[i],
              "modal v2 view offset mismatch");
    }
    for (std::size_t i = 0; i < FULLMAG_FEM_MODAL_CERTIFICATE_V6_BINDING_REQUEST_FIELD_COUNT; ++i) {
        check(modal.modal_certificate_v6_binding_request_field_offsets[i] ==
                  v6_binding_request_offsets[i],
              "modal v2 binding-request offset mismatch");
    }
#define FULLMAG_FEM_V2_TEST_OPERATOR(member) offsetof(FullmagFemLinearizedOperatorRequest, member),
    constexpr std::uint64_t operator_offsets[] = {
        FULLMAG_FEM_MODAL_LINEARIZED_OPERATOR_REQUEST_FIELD_LIST(FULLMAG_FEM_V2_TEST_OPERATOR)
    };
#undef FULLMAG_FEM_V2_TEST_OPERATOR
#define FULLMAG_FEM_V2_TEST_REQUEST(member) offsetof(FullmagFemModalEigenRequest, member),
    constexpr std::uint64_t request_offsets[] = {
        FULLMAG_FEM_MODAL_EIGEN_REQUEST_FIELD_LIST(FULLMAG_FEM_V2_TEST_REQUEST)
    };
#undef FULLMAG_FEM_V2_TEST_REQUEST
#define FULLMAG_FEM_V2_TEST_PAYLOAD(member) offsetof(FullmagFemModalSharedDomainPayload, member),
    constexpr std::uint64_t payload_offsets[] = {
        FULLMAG_FEM_MODAL_SHARED_DOMAIN_PAYLOAD_FIELD_LIST(FULLMAG_FEM_V2_TEST_PAYLOAD)
    };
#undef FULLMAG_FEM_V2_TEST_PAYLOAD
#define FULLMAG_FEM_V2_TEST_RESULT(member) offsetof(FullmagFemFrequencyDomainResult, member),
    constexpr std::uint64_t result_offsets[] = {
        FULLMAG_FEM_MODAL_FREQUENCY_DOMAIN_RESULT_FIELD_LIST(FULLMAG_FEM_V2_TEST_RESULT)
    };
#undef FULLMAG_FEM_V2_TEST_RESULT
#define FULLMAG_FEM_V2_TEST_CSR(member) offsetof(FullmagFemCsrMatrixView, member),
    constexpr std::uint64_t csr_offsets[] = {
        FULLMAG_FEM_MODAL_CSR_MATRIX_VIEW_FIELD_LIST(FULLMAG_FEM_V2_TEST_CSR)
    };
#undef FULLMAG_FEM_V2_TEST_CSR
    check(modal.modal_eigen_request_field_offsets[70] ==
                  legacy.modal_eigen_request_struct_size_offset &&
              modal.modal_eigen_request_field_offsets[75] ==
                  legacy.modal_eigen_request_shared_domain_payload_offset &&
              modal.modal_shared_domain_payload_field_offsets[1] ==
                  legacy.modal_shared_domain_payload_struct_size_offset &&
              modal.modal_shared_domain_payload_field_offsets[20] ==
                  legacy.modal_shared_domain_payload_mesh_certificate_digest_offset &&
              modal.modal_shared_domain_payload_field_offsets[41] ==
                  legacy.modal_shared_domain_payload_map_binding_digest_offset &&
              modal.modal_shared_domain_payload_field_offsets[44] ==
                  legacy.modal_shared_domain_payload_bias_field_sample_id_offset &&
              modal.modal_frequency_domain_result_field_offsets[25] ==
                  legacy.modal_frequency_domain_result_struct_size_offset &&
              modal.modal_frequency_domain_result_field_offsets[27] ==
                  legacy.modal_frequency_domain_result_resolved_engine_id_offset &&
              modal.modal_csr_matrix_view_field_offsets[7] ==
                  legacy.modal_csr_matrix_view_values_len_offset,
          "legacy v1 offsets agree with modal v2 manifest offsets");
    check(modal.modal_eigen_request_field_offsets[76] ==
                  offsetof(FullmagFemModalEigenRequest, mesh_generation_identity) &&
              modal.modal_eigen_request_field_offsets[77] ==
                  offsetof(FullmagFemModalEigenRequest, canonical_preimage_sha256) &&
              modal.modal_shared_domain_payload_field_offsets[48] ==
                  offsetof(FullmagFemModalSharedDomainPayload, mesh_generation_identity) &&
              modal.modal_shared_domain_payload_field_offsets[55] ==
                  offsetof(FullmagFemModalSharedDomainPayload, certificate_binding_reason) &&
              modal.modal_shared_domain_payload_field_offsets[56] ==
                  offsetof(FullmagFemModalSharedDomainPayload, certificate_binding_v6) &&
              modal.modal_frequency_domain_result_field_offsets[29] ==
                  offsetof(FullmagFemFrequencyDomainResult,
                           resolved_canonical_preimage_sha256) &&
              modal.modal_frequency_domain_result_field_offsets[31] ==
                  offsetof(FullmagFemFrequencyDomainResult,
                           resolved_certificate_binding_reason),
          "modal v2 manifest publishes v17 certificate binding offsets");
    for (std::size_t i = 0; i < FULLMAG_FEM_MODAL_LINEARIZED_OPERATOR_REQUEST_FIELD_COUNT; ++i) {
        check(modal.modal_linearized_operator_request_field_offsets[i] == operator_offsets[i],
              "modal v2 operator offset mismatch");
    }
    for (std::size_t i = 0; i < FULLMAG_FEM_MODAL_EIGEN_REQUEST_FIELD_COUNT; ++i) {
        check(modal.modal_eigen_request_field_offsets[i] == request_offsets[i],
              "modal v2 request offset mismatch");
    }
    for (std::size_t i = 0; i < FULLMAG_FEM_MODAL_SHARED_DOMAIN_PAYLOAD_FIELD_COUNT; ++i) {
        check(modal.modal_shared_domain_payload_field_offsets[i] == payload_offsets[i],
              "modal v2 payload offset mismatch");
    }
    for (std::size_t i = 0; i < FULLMAG_FEM_MODAL_FREQUENCY_DOMAIN_RESULT_FIELD_COUNT; ++i) {
        check(modal.modal_frequency_domain_result_field_offsets[i] == result_offsets[i],
              "modal v2 result offset mismatch");
    }
    for (std::size_t i = 0; i < FULLMAG_FEM_MODAL_CSR_MATRIX_VIEW_FIELD_COUNT; ++i) {
        check(modal.modal_csr_matrix_view_field_offsets[i] == csr_offsets[i],
              "modal v2 CSR offset mismatch");
    }
    check(modal.modal_eigen_request_field_offsets[78] == 0u &&
              modal.modal_shared_domain_payload_field_offsets[57] == 0u &&
              modal.modal_frequency_domain_result_field_offsets[32] == 0u,
          "modal v2 manifest zero-fills unused capacity");
    check(modal.modal_linearized_operator_request_field_offsets[14] == 0u &&
              modal.modal_csr_matrix_view_field_offsets[7] == csr_offsets[7],
          "modal v2 manifest preserves operator tail and full CSR capacity");

    fullmag_fem_frequency_domain_modal_abi_layout_v3 short_v3{};
    short_v3.v2.struct_size = sizeof(short_v3) - 1u;
    check(fullmag_fem_get_frequency_domain_modal_abi_layout_v3(&short_v3) ==
              FULLMAG_FEM_ERR_INVALID,
          "modal v3 ABI layout query rejects a short caller struct_size");

    fullmag_fem_frequency_domain_modal_abi_layout_v3 v3{};
    v3.v2.struct_size = sizeof(v3);
    check(fullmag_fem_get_frequency_domain_modal_abi_layout_v3(&v3) == FULLMAG_FEM_OK,
          "modal v3 ABI layout query succeeds");
    check(v3.v2.abi_version == FULLMAG_FEM_FREQUENCY_DOMAIN_MODAL_ABI_LAYOUT_V3 &&
              v3.v2.modal_shared_domain_payload_size ==
                  offsetof(FullmagFemModalSharedDomainPayload, exchange_material_view) +
                      sizeof(const FullmagFemModalExchangeMaterialView *) &&
              v3.v2.modal_shared_domain_payload_field_count ==
                  FULLMAG_FEM_MODAL_SHARED_DOMAIN_PAYLOAD_FIELD_COUNT + 2u &&
              v3.v2.modal_shared_domain_payload_field_offsets[
                  FULLMAG_FEM_MODAL_SHARED_DOMAIN_PAYLOAD_FIELD_COUNT] ==
                  offsetof(FullmagFemModalSharedDomainPayload, linearization_descriptor) &&
              v3.v2.modal_shared_domain_payload_field_offsets[
                  FULLMAG_FEM_MODAL_SHARED_DOMAIN_PAYLOAD_FIELD_COUNT + 1u] ==
                  offsetof(FullmagFemModalSharedDomainPayload, exchange_material_view),
          "modal v3 manifest publishes the V18 payload tail");
    check(v3.modal_linearization_descriptor_size ==
                  sizeof(FullmagFemModalLinearizationDescriptor) &&
              v3.modal_linearization_descriptor_field_count ==
                  FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_FIELD_COUNT,
          "modal v3 manifest publishes descriptor size and field count");
#define FULLMAG_FEM_V3_TEST_DESCRIPTOR(member) \
    offsetof(FullmagFemModalLinearizationDescriptor, member),
    constexpr std::uint64_t descriptor_offsets[] = {
        FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_FIELD_LIST(
            FULLMAG_FEM_V3_TEST_DESCRIPTOR)
    };
#undef FULLMAG_FEM_V3_TEST_DESCRIPTOR
    for (std::size_t i = 0; i < FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_FIELD_COUNT; ++i) {
        check(v3.modal_linearization_descriptor_field_offsets[i] == descriptor_offsets[i],
              "modal v3 descriptor offset mismatch");
    }
    check(v3.modal_linearization_descriptor_field_offsets[
                  FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_FIELD_COUNT] == 0u,
          "modal v3 descriptor manifest zero-fills unused capacity");
    check(v3.modal_exchange_material_view_size ==
                  sizeof(FullmagFemModalExchangeMaterialView) &&
              v3.modal_exchange_material_view_field_count ==
                  FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_FIELD_COUNT,
          "modal v3 manifest publishes scalar exchange material view");
#define FULLMAG_FEM_V3_TEST_MATERIAL(member) \
    offsetof(FullmagFemModalExchangeMaterialView, member),
    constexpr std::uint64_t material_offsets[] = {
        FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_FIELD_LIST(
            FULLMAG_FEM_V3_TEST_MATERIAL)
    };
#undef FULLMAG_FEM_V3_TEST_MATERIAL
    for (std::size_t i = 0; i < FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_FIELD_COUNT; ++i) {
        check(v3.modal_exchange_material_view_field_offsets[i] == material_offsets[i],
              "modal v3 scalar exchange material offset mismatch");
    }
    check(v3.modal_exchange_material_view_field_offsets[
                  FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_FIELD_COUNT] == 0u,
          "modal v3 scalar exchange material manifest zero-fills unused capacity");

    fullmag_fem_frequency_domain_modal_abi_layout_v4 short_v4{};
    short_v4.v3.v2.struct_size = sizeof(short_v4) - 1u;
    check(fullmag_fem_get_frequency_domain_modal_abi_layout_v4(&short_v4) ==
              FULLMAG_FEM_ERR_INVALID,
          "modal v4 ABI layout query rejects a short caller struct_size");

    fullmag_fem_frequency_domain_modal_abi_layout_v4 v4{};
    v4.v3.v2.struct_size = sizeof(v4);
    check(fullmag_fem_get_frequency_domain_modal_abi_layout_v4(&v4) == FULLMAG_FEM_OK,
          "modal v4 ABI layout query succeeds");
    constexpr std::uint64_t acceptance_offsets[] = {
        offsetof(FullmagFemModalSharedDomainPayload, acceptance_criterion),
        offsetof(FullmagFemModalSharedDomainPayload, acceptance_metric_kind),
        offsetof(FullmagFemModalSharedDomainPayload, acceptance_unit),
        offsetof(FullmagFemModalSharedDomainPayload, acceptance_metric_value),
        offsetof(FullmagFemModalSharedDomainPayload, acceptance_threshold),
        offsetof(FullmagFemModalSharedDomainPayload, acceptance_certificate_sha256),
    };
    constexpr std::uint64_t v19_payload_size =
        offsetof(FullmagFemModalSharedDomainPayload, acceptance_certificate_sha256) +
        sizeof(const char *);
    check(v4.v3.v2.abi_version == FULLMAG_FEM_FREQUENCY_DOMAIN_MODAL_ABI_LAYOUT_V4 &&
              v4.v3.v2.modal_abi_schema == 4u &&
              v4.v3.v2.modal_shared_domain_payload_size == v19_payload_size &&
              v4.v3.v2.modal_shared_domain_payload_field_count == 65u &&
              v4.modal_acceptance_certificate_field_count == 6u,
          "modal v4 manifest publishes the complete ABI v19 payload");
    for (std::size_t i = 0u; i < 6u; ++i) {
        check(v4.modal_acceptance_certificate_field_offsets[i] == acceptance_offsets[i] &&
                  v4.v3.v2.modal_shared_domain_payload_field_offsets[59u + i] ==
                      acceptance_offsets[i],
              "modal v4 manifest publishes acceptance-certificate offsets");
    }
    check(v4.modal_acceptance_certificate_field_offsets[6] == 0u,
          "modal v4 acceptance manifest zero-fills unused capacity");

    fullmag_fem_frequency_domain_modal_abi_layout_v6 short_v6{};
    short_v6.v5.v4.v3.v2.struct_size = sizeof(short_v6) - 1u;
    check(fullmag_fem_get_frequency_domain_modal_abi_layout_v6(&short_v6) ==
              FULLMAG_FEM_ERR_INVALID,
          "modal v6 ABI layout query rejects a short caller struct_size");

    fullmag_fem_frequency_domain_modal_abi_layout_v6 v6{};
    v6.v5.v4.v3.v2.struct_size = sizeof(v6);
    check(fullmag_fem_get_frequency_domain_modal_abi_layout_v6(&v6) == FULLMAG_FEM_OK,
          "modal v6 ABI layout query succeeds");
    check(v6.v5.v4.v3.v2.abi_version == FULLMAG_FEM_FREQUENCY_DOMAIN_MODAL_ABI_LAYOUT_V6 &&
              v6.v5.v4.v3.v2.modal_abi_schema == 6u &&
              v6.modal_shared_domain_payload_full_size ==
                  sizeof(FullmagFemModalSharedDomainPayload) &&
              v6.modal_shared_domain_payload_interactions_extension_offset ==
                  offsetof(FullmagFemModalSharedDomainPayload, interactions_extension) &&
              v6.modal_iec_pair_size == sizeof(FullmagFemModalIecPair) &&
              v6.modal_iec_pair_align == alignof(FullmagFemModalIecPair) &&
              v6.modal_iec_pair_field_count == FULLMAG_FEM_MODAL_IEC_PAIR_FIELD_COUNT &&
              v6.modal_interactions_extension_v1_size ==
                  sizeof(FullmagFemModalInteractionsExtensionV1) &&
              v6.modal_interactions_extension_v1_align ==
                  alignof(FullmagFemModalInteractionsExtensionV1) &&
              v6.modal_interactions_extension_v1_field_count ==
                  FULLMAG_FEM_MODAL_INTERACTIONS_EXTENSION_V1_FIELD_COUNT,
          "modal v6 manifest publishes FullmagFemModalInteractionsExtensionV1 layout");
}

FullmagFemModalSharedDomainPayload certificate_payload()
{
    static constexpr char kCanonicalPreimage[] =
        "periodic_modal_equivalence_map_binding.v1\n"
        "schema=periodic_mesh_certificate.v6\n";
    FullmagFemModalSharedDomainPayload payload{};
    /* This golden fixture deliberately exercises the preserved V17 prefix;
       V18 descriptor cases are tested separately below. */
    payload.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_V17_ABI_VERSION;
    payload.struct_size =
        static_cast<std::uint32_t>(offsetof(FullmagFemModalSharedDomainPayload,
                                             linearization_descriptor));
    payload.magnetic_pair_count = 1;
    payload.airbox_pair_count = 1;
    payload.boundary_kind = "periodic";
    payload.boundary_marker = 1;
    payload.equilibrium_digest =
        "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    payload.mesh_certificate_digest =
        "sha256:1123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    payload.mesh_certificate_schema = "periodic_mesh_certificate.v6";
    payload.linearization_state_digest =
        "sha256:2123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    payload.mesh_certificate_map_binding_digest =
        "sha256:3123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    payload.boundary_gauge_digest =
        "sha256:4123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    payload.bias_field_sample_index = 0;
    payload.bias_field_sample_id = "bias_sample:0";
    payload.bias_field_sample_signature =
        "sha256:5123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    payload.magnetic_part_identity = "part:magnetic";
    payload.airbox_part_identity = "part:airbox";
    payload.mesh_generation_identity = "mesh-generation:fixture";
    payload.canonical_preimage = kCanonicalPreimage;
    payload.canonical_preimage_len = std::strlen(kCanonicalPreimage);
    payload.canonical_preimage_sha256 =
        "sha256:5c4867e34716043a16db534f5ffca90613cff84119573b5da0afdb2f1aafb6d2";
    payload.magnetic_class_digest_sha256 =
        "sha256:6123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    payload.scalar_class_digest_sha256 =
        "sha256:7123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    payload.certificate_binding_status =
        FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_UNSPECIFIED;
    payload.certificate_binding_reason = "canonical_certificate_binding_unverifiable";
    return payload;
}

struct ModalLinearizationDescriptorFixture {
    static constexpr char kDigest[] =
        "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    double tangent_frames[12] = {
        1.0, 0.0, 0.0, 0.0, 1.0, 0.0,
        1.0, 0.0, 0.0, 0.0, 1.0, 0.0};
    double equilibrium[6] = {0.0, 0.0, 1.0, 0.0, 0.0, 1.0};
    double effective_field[6] = {0.0, 0.0, 1.0, 0.0, 0.0, 1.0};
    double external_field[6] = {0.0, 0.0, 0.0, 0.0, 0.0, 0.0};
    double alpha[2] = {0.01, 0.01};
    FullmagFemModalLinearizationDescriptor descriptor{};

    ModalLinearizationDescriptorFixture()
    {
        descriptor.abi_version = FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_V1_ABI_VERSION;
        descriptor.struct_size = sizeof(descriptor);
        descriptor.schema_version = FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_SCHEMA;
        descriptor.node_count = 2;
        descriptor.tangent_dof_count = 4;
        descriptor.coordinate_unit = "m";
        descriptor.magnetisation_unit = "A/m";
        descriptor.time_unit = "s";
        descriptor.frequency_unit = "Hz";
        descriptor.angular_frequency_unit = "rad/s";
        descriptor.linearization_state_digest = kDigest;
        descriptor.equilibrium_digest = kDigest;
        descriptor.operator_input_digest = kDigest;
        descriptor.term_presence_mask = 0;
        descriptor.tangent_frame_xyz = tangent_frames;
        descriptor.tangent_frame_xyz_count = 12;
        descriptor.equilibrium_m0_xyz = equilibrium;
        descriptor.equilibrium_m0_xyz_count = 6;
        descriptor.effective_field_h_eff0_xyz = effective_field;
        descriptor.effective_field_h_eff0_xyz_count = 6;
        descriptor.external_field_h_ext0_xyz = external_field;
        descriptor.external_field_h_ext0_xyz_count = 6;
        descriptor.alpha_per_node = alpha;
        descriptor.alpha_per_node_count = 2;
        descriptor.uniform_saturation_magnetisation_a_per_m = 1.0;
    }
};

constexpr char ModalLinearizationDescriptorFixture::kDigest[];

struct ModalCertificateV6CAbiGoldenFixture {
    std::uint32_t magnetic_regions[4] = {7, 7, 7, 7};
    std::uint32_t scalar_regions[4] = {100, 100, 100, 100};
    std::uint32_t boundary_axes[4] = {0, 1, 2, 3};
    fd::MeshSymmetryCertificateRegionRole magnetic_roles[1] = {
        {7, fd::MeshSymmetryCertificatePartRole::magnetic},
    };
    fd::MeshSymmetryCertificateRegionRole scalar_roles[1] = {
        {100, fd::MeshSymmetryCertificatePartRole::scalar_airbox},
    };
    fd::MeshSymmetryCertificateV6Relation generators[4] = {
        {0, 1, 1, fd::MeshSymmetryCertificateRelationKind::face},
        {2, 3, 1, fd::MeshSymmetryCertificateRelationKind::face},
        {0, 2, 2, fd::MeshSymmetryCertificateRelationKind::face},
        {1, 3, 2, fd::MeshSymmetryCertificateRelationKind::face},
    };
    fd::MeshSymmetryCertificateV6Relation closure[6] = {
        {0, 1, 1, fd::MeshSymmetryCertificateRelationKind::face},
        {2, 3, 1, fd::MeshSymmetryCertificateRelationKind::face},
        {0, 2, 2, fd::MeshSymmetryCertificateRelationKind::face},
        {1, 3, 2, fd::MeshSymmetryCertificateRelationKind::face},
        {0, 3, 3, fd::MeshSymmetryCertificateRelationKind::edge},
        {1, 2, 3, fd::MeshSymmetryCertificateRelationKind::edge},
    };
    std::uint64_t class_ids[4] = {0, 0, 0, 0};
    fd::MeshSymmetryCertificateV6ClassDigest magnetic_class_digest[1] = {
        {0, 4, "sha256:88feeb3b3663fbb296e50c8f7793b69577d882945f921a5d296cbbd0d93cebac"},
    };
    fd::MeshSymmetryCertificateV6ClassDigest scalar_class_digest[1] = {
        {0, 4, "sha256:7ff33f86d0dc4a728a5beaf03ef9b05fb20ee1821b92218d846272a01db7366c"},
    };
    std::string magnetic_class_digest_sha256{};
    std::string scalar_class_digest_sha256{};
    FullmagFemModalCertificateV6Relation c_generators[4] = {
        {0, 1, 1, 1}, {2, 3, 1, 1}, {0, 2, 2, 1}, {1, 3, 2, 1},
    };
    FullmagFemModalCertificateV6Relation c_closure[6] = {
        {0, 1, 1, 1}, {2, 3, 1, 1}, {0, 2, 2, 1}, {1, 3, 2, 1},
        {0, 3, 3, 2}, {1, 2, 3, 2},
    };
    FullmagFemModalCertificateV6RegionRole c_magnetic_roles[1] = {{7, 1}};
    FullmagFemModalCertificateV6RegionRole c_scalar_roles[1] = {{100, 2}};
    FullmagFemModalCertificateV6ClassDigest c_magnetic_class_digest[1] = {
        {0, 4, "sha256:88feeb3b3663fbb296e50c8f7793b69577d882945f921a5d296cbbd0d93cebac"},
    };
    FullmagFemModalCertificateV6ClassDigest c_scalar_class_digest[1] = {
        {0, 4, "sha256:7ff33f86d0dc4a728a5beaf03ef9b05fb20ee1821b92218d846272a01db7366c"},
    };
    FullmagFemModalCertificateV6View c_views[4]{};
    FullmagFemModalCertificateV6BindingRequest c_binding{};
    fd::MeshSymmetryCertificateV6Binding native_binding{};

    fd::MeshSymmetryCertificateV6View native_view(
        fd::MeshSymmetryCertificateV6ViewKind view_kind,
        fd::MeshSymmetryCertificatePartRole part_role,
        const char *part_identity,
        const char *topology_fingerprint,
        const std::uint32_t *regions,
        const fd::MeshSymmetryCertificateRegionRole *roles,
        const fd::MeshSymmetryCertificateV6ClassDigest *digests)
    {
        fd::MeshSymmetryCertificateV6View view{};
        view.schema_version = "periodic_mesh_certificate.v6";
        view.view_kind = view_kind;
        view.part_role = part_role;
        view.part_identity = part_identity;
        view.topology_fingerprint = topology_fingerprint;
        view.node_count = 4;
        view.region_ids = regions;
        view.boundary_axis_masks = boundary_axes;
        view.region_roles = roles;
        view.region_role_count = 1;
        view.generator_relations = generators;
        view.generator_relation_count = 4;
        view.closure_relations = closure;
        view.closure_relation_count = 6;
        view.require_complete_closure = true;
        view.expected_class_ids = class_ids;
        view.expected_class_id_count = 4;
        view.expected_class_digests = digests;
        view.expected_class_digest_count = 1;
        return view;
    }

    FullmagFemModalCertificateV6View c_view(
        std::uint32_t view_kind,
        std::uint32_t part_role,
        const char *part_identity,
        const char *topology_fingerprint,
        const std::uint32_t *regions,
        const FullmagFemModalCertificateV6RegionRole *roles,
        const FullmagFemModalCertificateV6ClassDigest *digests)
    {
        FullmagFemModalCertificateV6View view{};
        view.view_kind = view_kind;
        view.part_role = part_role;
        view.part_identity = part_identity;
        view.topology_fingerprint = topology_fingerprint;
        view.node_count = 4;
        view.region_ids = regions;
        view.boundary_axis_masks = boundary_axes;
        view.region_roles = roles;
        view.region_role_count = 1;
        view.generator_relations = c_generators;
        view.generator_relation_count = 4;
        view.closure_relations = c_closure;
        view.closure_relation_count = 6;
        view.require_complete_closure = 1;
        view.expected_class_ids = class_ids;
        view.expected_class_id_count = 4;
        view.expected_class_digests = digests;
        view.expected_class_digest_count = 1;
        return view;
    }

    void initialize()
    {
        fd::MeshSymmetryCertificateV6BindingRequest native_request{};
        native_request.schema_version = "periodic_mesh_certificate.v6";
        native_request.mesh_generation_identity = "mesh-generation:fixture";
        native_request.mesh_magnetic = native_view(
            fd::MeshSymmetryCertificateV6ViewKind::authoritative_mesh,
            fd::MeshSymmetryCertificatePartRole::magnetic,
            "magnetic:fixture",
            "sha256:1111111111111111111111111111111111111111111111111111111111111111",
            magnetic_regions,
            magnetic_roles,
            magnetic_class_digest);
        native_request.payload_magnetic = native_view(
            fd::MeshSymmetryCertificateV6ViewKind::compact_payload,
            fd::MeshSymmetryCertificatePartRole::magnetic,
            "magnetic:fixture",
            "sha256:1111111111111111111111111111111111111111111111111111111111111111",
            magnetic_regions,
            magnetic_roles,
            magnetic_class_digest);
        native_request.mesh_scalar = native_view(
            fd::MeshSymmetryCertificateV6ViewKind::authoritative_mesh,
            fd::MeshSymmetryCertificatePartRole::scalar_airbox,
            "airbox:fixture",
            "sha256:2222222222222222222222222222222222222222222222222222222222222222",
            scalar_regions,
            scalar_roles,
            scalar_class_digest);
        native_request.payload_scalar = native_view(
            fd::MeshSymmetryCertificateV6ViewKind::compact_payload,
            fd::MeshSymmetryCertificatePartRole::scalar_airbox,
            "airbox:fixture",
            "sha256:2222222222222222222222222222222222222222222222222222222222222222",
            scalar_regions,
            scalar_roles,
            scalar_class_digest);
        fd::verify_mesh_symmetry_certificate_v6(native_request, native_binding);
        check(native_binding.magnetic_class_digests.size() == 1u &&
                  native_binding.scalar_class_digests.size() == 1u,
              "v6 golden fixture bootstrap must compute one digest per class");
        magnetic_class_digest_sha256 = native_binding.magnetic_class_digests[0];
        scalar_class_digest_sha256 = native_binding.scalar_class_digests[0];
        magnetic_class_digest[0].sha256 = magnetic_class_digest_sha256.c_str();
        scalar_class_digest[0].sha256 = scalar_class_digest_sha256.c_str();
        fd::verify_mesh_symmetry_certificate_v6(native_request, native_binding);
        const std::string canonical_preimage_sha256 =
            native_binding.canonical_preimage_sha256;
        native_request.payload_binding_digest = canonical_preimage_sha256.c_str();
        fd::verify_mesh_symmetry_certificate_v6(native_request, native_binding);
        check(native_binding.accepted,
              "v6 golden fixture native relation binding must be accepted");

        c_magnetic_class_digest[0].sha256 =
            magnetic_class_digest_sha256.c_str();
        c_scalar_class_digest[0].sha256 =
            scalar_class_digest_sha256.c_str();

        c_views[0] = c_view(
            1,
            1,
            "magnetic:fixture",
            "sha256:1111111111111111111111111111111111111111111111111111111111111111",
            magnetic_regions,
            c_magnetic_roles,
            c_magnetic_class_digest);
        c_views[1] = c_view(
            2,
            1,
            "magnetic:fixture",
            "sha256:1111111111111111111111111111111111111111111111111111111111111111",
            magnetic_regions,
            c_magnetic_roles,
            c_magnetic_class_digest);
        c_views[2] = c_view(
            1,
            2,
            "airbox:fixture",
            "sha256:2222222222222222222222222222222222222222222222222222222222222222",
            scalar_regions,
            c_scalar_roles,
            c_scalar_class_digest);
        c_views[3] = c_view(
            2,
            2,
            "airbox:fixture",
            "sha256:2222222222222222222222222222222222222222222222222222222222222222",
            scalar_regions,
            c_scalar_roles,
            c_scalar_class_digest);
        c_binding.schema_version = "periodic_mesh_certificate.v6";
        c_binding.mesh_magnetic = c_views[0];
        c_binding.payload_magnetic = c_views[1];
        c_binding.mesh_scalar = c_views[2];
        c_binding.payload_scalar = c_views[3];
    }
};

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC

/*
 * The contour adapter must be exercised with the same bounded shared-domain
 * provider that production_cpu uses.  Keep this fixture deliberately small:
 * two tetrahedra provide four magnetic nodes and one airbox node, while the
 * v6 views bind the exact seam/corner topology used by the importer.
 */
struct FloquetContourSharedDomainFixture {
    std::vector<double> nodes = {
        0.0, 0.0, 0.0,
        1.0, 0.0, 0.0,
        0.0, 1.0, 0.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, -1.0};
    std::vector<std::uint32_t> cell_types = {
        FULLMAG_FEM_CELL_TET4, FULLMAG_FEM_CELL_TET4};
    std::vector<std::uint32_t> cell_offsets = {0u, 4u, 8u};
    std::vector<std::uint32_t> cell_nodes = {
        0u, 1u, 2u, 3u,
        0u, 2u, 1u, 4u};
    std::vector<std::uint64_t> cell_ordinals = {0u, 1u};
    std::vector<std::uint32_t> cell_markers = {1u, 0u};
    std::vector<std::uint32_t> facet_types =
        std::vector<std::uint32_t>(6u, FULLMAG_FEM_FACET_TRI3);
    std::vector<std::uint32_t> facet_roles = {
        FULLMAG_FEM_FACET_ROLE_PERIODIC_SEAM,
        FULLMAG_FEM_FACET_ROLE_PERIODIC_SEAM,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR};
    std::vector<std::uint32_t> facet_offsets = {0u, 3u, 6u, 9u, 12u, 15u, 18u};
    std::vector<std::uint32_t> facet_nodes = {
        1u, 2u, 3u,
        0u, 3u, 2u,
        0u, 1u, 3u,
        1u, 4u, 2u,
        0u, 2u, 4u,
        0u, 1u, 4u};
    std::vector<std::uint64_t> facet_ordinals = {0u, 1u, 2u, 3u, 4u, 5u};
    std::vector<std::uint32_t> facet_markers = {7u, 8u, 1u, 1u, 1u, 1u};
    std::vector<std::uint32_t> mesh_periodic_node_pairs = {
        0u, 1u, 0u, 2u, 0u, 3u, 1u, 2u, 1u, 3u, 2u, 3u};
    std::vector<std::uint32_t> periodic_boundary_markers = {7u, 8u, 9u, 10u};
    fullmag_fem_mesh_desc mesh{};

    std::vector<double> equilibrium = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0};
    std::vector<double> h_eff = equilibrium;
    std::vector<double> h_demag = std::vector<double>(15u, 0.0);
    std::vector<double> phi0 = std::vector<double>(5u, 0.0);
    std::vector<std::uint32_t> scalar_classes = {0u, 0u, 0u, 0u, 1u};
    std::vector<std::uint32_t> magnetic_classes = {
        0u, 0u, 0u, 0u, std::numeric_limits<std::uint32_t>::max()};
    std::vector<std::uint32_t> a_qq_offsets =
        std::vector<std::uint32_t>(11u, 0u);
    std::vector<double> descriptor_frames = std::vector<double>(30u, 0.0);
    std::vector<double> descriptor_external = std::vector<double>(15u, 0.0);
    std::vector<double> descriptor_alpha = std::vector<double>(5u, 0.01);
    FullmagFemModalLinearizationDescriptor descriptor{};

    std::vector<std::uint32_t> magnetic_certificate_regions{1u, 1u, 1u, 1u};
    std::vector<std::uint32_t> scalar_certificate_regions{2u, 2u, 2u, 2u, 2u};
    std::vector<std::uint32_t> magnetic_boundary_axes{0u, 1u, 2u, 7u};
    std::vector<std::uint32_t> scalar_boundary_axes{0u, 1u, 2u, 7u, 4u};
    std::uint64_t magnetic_reduced_node_count = 1u;
    std::uint64_t scalar_reduced_node_count = 2u;
    FullmagFemModalCertificateV6RegionRole magnetic_roles[1]{{1u, 1u}};
    FullmagFemModalCertificateV6RegionRole scalar_roles[1]{{2u, 2u}};
    FullmagFemModalCertificateV6Relation magnetic_generators[3]{
        {0u, 1u, 1u, 1u}, {0u, 2u, 2u, 1u}, {0u, 3u, 7u, 3u}};
    FullmagFemModalCertificateV6Relation magnetic_closure[6]{
        {0u, 1u, 1u, 1u}, {0u, 2u, 2u, 1u}, {0u, 3u, 7u, 3u},
        {1u, 2u, 3u, 2u}, {1u, 3u, 6u, 2u}, {2u, 3u, 5u, 2u}};
    FullmagFemModalCertificateV6Relation scalar_generators[3]{
        {0u, 1u, 1u, 1u}, {0u, 2u, 2u, 1u}, {0u, 3u, 7u, 3u}};
    FullmagFemModalCertificateV6Relation scalar_closure[6]{
        {0u, 1u, 1u, 1u}, {0u, 2u, 2u, 1u}, {0u, 3u, 7u, 3u},
        {1u, 2u, 3u, 2u}, {1u, 3u, 6u, 2u}, {2u, 3u, 5u, 2u}};
    FullmagFemModalCertificateV6View c_views[4]{};
    FullmagFemModalCertificateV6BindingRequest c_certificate{};
    fd::MeshSymmetryCertificateV6Binding accepted_certificate{};
    std::vector<std::uint64_t> magnetic_expected_class_ids{};
    std::vector<std::uint64_t> scalar_expected_class_ids{};
    std::vector<std::string> magnetic_expected_class_digest_strings{};
    std::vector<std::string> scalar_expected_class_digest_strings{};
    std::vector<FullmagFemModalCertificateV6ClassDigest> magnetic_expected_class_digests{};
    std::vector<FullmagFemModalCertificateV6ClassDigest> scalar_expected_class_digests{};
    std::string canonical_preimage{};
    std::string canonical_preimage_digest{};
    std::string magnetic_class_digest{};
    std::string scalar_class_digest{};
    std::string map_binding_digest{};
    std::array<fullmag_fem_frequency_domain_floquet_periodic_pair, 3> c_pairs{};
    std::array<fd::FrequencyDomainFloquetPeriodicPair, 3> native_pairs{};
    std::array<double, 3> k_vector{{1.0, 0.0, 0.0}};
    FullmagFemModalSharedDomainPayload payload{};
    std::string magnetic_topology_fingerprint{};
    std::string scalar_topology_fingerprint{};
    std::string equilibrium_content_digest{};
    std::string equilibrium_digest{};
    std::string linearization_state_digest{};
    std::string operator_input_digest{};
    std::string field_term_digest{};
    std::string demag_term_digest{};
    std::string acceptance_certificate_digest{};
    std::string boundary_gauge_digest{};
    std::string bias_field_sample_signature{};
    double reference_frequency_hz = 0.0;
    std::vector<double> static_reduced_poisson_matrix{};
    std::uint64_t static_reduced_phi_dof_count = 0u;
    std::vector<std::uint32_t> static_scalar_class_representatives{};
    std::vector<std::uint32_t> static_scalar_raw_ids_by_canonical{};
    std::vector<std::uint32_t> static_scalar_raw_node_classes{};
    FullmagFemModalInteractionsExtensionV1 p2_interactions_ext{};
    int static_scalar_order = 0;
    double static_robin_beta = 0.0;

    FullmagFemModalCertificateV6View make_c_view(
        std::uint32_t view_kind,
        std::uint32_t part_role,
        const char *part_identity,
        const char *topology_fingerprint,
        std::uint64_t node_count,
        const std::uint32_t *regions,
        const std::uint32_t *boundary_axes,
        const FullmagFemModalCertificateV6RegionRole *roles,
        std::uint64_t role_count,
        const FullmagFemModalCertificateV6Relation *generators,
        std::uint64_t generator_count,
        const FullmagFemModalCertificateV6Relation *closure,
        std::uint64_t closure_count)
    {
        FullmagFemModalCertificateV6View view{};
        view.view_kind = view_kind;
        view.part_role = part_role;
        view.part_identity = part_identity;
        view.topology_fingerprint = topology_fingerprint;
        view.node_count = node_count;
        view.region_ids = regions;
        view.boundary_axis_masks = boundary_axes;
        view.region_roles = roles;
        view.region_role_count = role_count;
        view.generator_relations = generators;
        view.generator_relation_count = generator_count;
        view.closure_relations = closure;
        view.closure_relation_count = closure_count;
        view.require_complete_closure = 1u;
        return view;
    }

    fd::MeshSymmetryCertificateV6View typed_view(
        const FullmagFemModalCertificateV6View &source) const
    {
        fd::MeshSymmetryCertificateV6View view{};
        view.schema_version = c_certificate.schema_version;
        view.view_kind = static_cast<fd::MeshSymmetryCertificateV6ViewKind>(source.view_kind);
        view.part_role = static_cast<fd::MeshSymmetryCertificatePartRole>(source.part_role);
        view.part_identity = source.part_identity;
        view.topology_fingerprint = source.topology_fingerprint;
        view.node_count = source.node_count;
        view.region_ids = source.region_ids;
        view.boundary_axis_masks = source.boundary_axis_masks;
        view.region_roles = reinterpret_cast<const fd::MeshSymmetryCertificateRegionRole *>(
            source.region_roles);
        view.region_role_count = source.region_role_count;
        view.generator_relations = reinterpret_cast<const fd::MeshSymmetryCertificateV6Relation *>(
            source.generator_relations);
        view.generator_relation_count = source.generator_relation_count;
        view.closure_relations = reinterpret_cast<const fd::MeshSymmetryCertificateV6Relation *>(
            source.closure_relations);
        view.closure_relation_count = source.closure_relation_count;
        view.require_complete_closure = source.require_complete_closure != 0u;
        view.expected_class_ids = source.expected_class_ids;
        view.expected_class_id_count = source.expected_class_id_count;
        view.expected_class_digests = reinterpret_cast<
            const fd::MeshSymmetryCertificateV6ClassDigest *>(source.expected_class_digests);
        view.expected_class_digest_count = source.expected_class_digest_count;
        return view;
    }

    std::string mesh_topology_fingerprint(std::string_view scope) const
    {
        fd::CanonicalDigestBuilder digest("modal_count_fixture.mesh_topology.v1");
        digest.add_string("scope", scope);
        digest.add_u64("node_count", nodes.size() / 3u);
        for (double coordinate : nodes) {
            digest.add_double("node_xyz", coordinate);
        }
        digest.add_u64("cell_type_count", cell_types.size());
        for (std::uint32_t value : cell_types) {
            digest.add_u64("cell_type", value);
        }
        digest.add_u64("cell_offset_count", cell_offsets.size());
        for (std::uint32_t value : cell_offsets) {
            digest.add_u64("cell_offset", value);
        }
        digest.add_u64("cell_node_count", cell_nodes.size());
        for (std::uint32_t value : cell_nodes) {
            digest.add_u64("cell_node", value);
        }
        digest.add_u64("cell_ordinal_count", cell_ordinals.size());
        for (std::uint64_t value : cell_ordinals) {
            digest.add_u64("cell_ordinal", value);
        }
        digest.add_u64("cell_marker_count", cell_markers.size());
        for (std::uint32_t value : cell_markers) {
            digest.add_u64("cell_marker", value);
        }
        digest.add_u64("facet_type_count", facet_types.size());
        for (std::uint32_t value : facet_types) {
            digest.add_u64("facet_type", value);
        }
        digest.add_u64("facet_role_count", facet_roles.size());
        for (std::uint32_t value : facet_roles) {
            digest.add_u64("facet_role", value);
        }
        digest.add_u64("facet_offset_count", facet_offsets.size());
        for (std::uint32_t value : facet_offsets) {
            digest.add_u64("facet_offset", value);
        }
        digest.add_u64("facet_node_count", facet_nodes.size());
        for (std::uint32_t value : facet_nodes) {
            digest.add_u64("facet_node", value);
        }
        digest.add_u64("facet_ordinal_count", facet_ordinals.size());
        for (std::uint64_t value : facet_ordinals) {
            digest.add_u64("facet_ordinal", value);
        }
        digest.add_u64("facet_marker_count", facet_markers.size());
        for (std::uint32_t value : facet_markers) {
            digest.add_u64("facet_marker", value);
        }
        digest.add_u64("periodic_pair_value_count", mesh_periodic_node_pairs.size());
        for (std::uint32_t value : mesh_periodic_node_pairs) {
            digest.add_u64("periodic_node_pair", value);
        }
        digest.add_u64("periodic_boundary_marker_count", periodic_boundary_markers.size());
        for (std::uint32_t value : periodic_boundary_markers) {
            digest.add_u64("periodic_boundary_marker", value);
        }
        return "sha256:" + digest.sha256_hex();
    }

    void expand_with_internal_magnetic_nodes(std::size_t internal_node_count)
    {
        if (internal_node_count == 0u) {
            return;
        }

        const std::array<double, 3> airbox_vertex{{
            nodes[12u], nodes[13u], nodes[14u]}};
        nodes.resize(12u);
        std::vector<std::array<std::uint32_t, 4>> magnetic_cells{{
            {{0u, 1u, 2u, 3u}}}};
        const auto coordinate = [this](
                                   std::uint32_t node,
                                   std::size_t axis) {
            return nodes[3u * static_cast<std::size_t>(node) + axis];
        };
        const auto signed_determinant = [&coordinate](
                                            const std::array<std::uint32_t, 4> &cell) {
            const double ax = coordinate(cell[1], 0u) - coordinate(cell[0], 0u);
            const double ay = coordinate(cell[1], 1u) - coordinate(cell[0], 1u);
            const double az = coordinate(cell[1], 2u) - coordinate(cell[0], 2u);
            const double bx = coordinate(cell[2], 0u) - coordinate(cell[0], 0u);
            const double by = coordinate(cell[2], 1u) - coordinate(cell[0], 1u);
            const double bz = coordinate(cell[2], 2u) - coordinate(cell[0], 2u);
            const double cx = coordinate(cell[3], 0u) - coordinate(cell[0], 0u);
            const double cy = coordinate(cell[3], 1u) - coordinate(cell[0], 1u);
            const double cz = coordinate(cell[3], 2u) - coordinate(cell[0], 2u);
            return ax * (by * cz - bz * cy) -
                ay * (bx * cz - bz * cx) +
                az * (bx * cy - by * cx);
        };

        for (std::size_t index = 0u; index < internal_node_count; ++index) {
            const std::array<std::uint32_t, 4> parent = magnetic_cells.front();
            magnetic_cells.erase(magnetic_cells.begin());
            const std::uint32_t center =
                static_cast<std::uint32_t>(nodes.size() / 3u);
            for (std::size_t axis = 0u; axis < 3u; ++axis) {
                nodes.push_back(0.25 * (
                    coordinate(parent[0], axis) + coordinate(parent[1], axis) +
                    coordinate(parent[2], axis) + coordinate(parent[3], axis)));
            }
            std::array<std::array<std::uint32_t, 4>, 4> children{{
                {{parent[0], parent[1], parent[2], center}},
                {{parent[0], center, parent[1], parent[3]}},
                {{parent[0], center, parent[2], parent[3]}},
                {{center, parent[1], parent[2], parent[3]}}}};
            for (std::array<std::uint32_t, 4> child : children) {
                if (signed_determinant(child) < 0.0) {
                    std::swap(child[0], child[1]);
                }
                check(
                    signed_determinant(child) > 0.0,
                    "expanded Floquet fixture subdivision must have positive tetrahedra");
                magnetic_cells.push_back(child);
            }
        }

        const std::uint32_t airbox_node =
            static_cast<std::uint32_t>(nodes.size() / 3u);
        nodes.insert(nodes.end(), airbox_vertex.begin(), airbox_vertex.end());
        cell_types.clear();
        cell_offsets.assign(1u, 0u);
        cell_nodes.clear();
        cell_ordinals.clear();
        cell_markers.clear();
        const auto append_cell = [this](
                                     const std::array<std::uint32_t, 4> &cell,
                                     std::uint32_t marker) {
            cell_types.push_back(FULLMAG_FEM_CELL_TET4);
            cell_nodes.insert(cell_nodes.end(), cell.begin(), cell.end());
            cell_offsets.push_back(static_cast<std::uint32_t>(cell_nodes.size()));
            cell_ordinals.push_back(static_cast<std::uint64_t>(cell_ordinals.size()));
            cell_markers.push_back(marker);
        };
        for (const auto &cell : magnetic_cells) {
            append_cell(cell, 1u);
        }
        append_cell({{0u, 2u, 1u, airbox_node}}, 0u);
        std::replace(facet_nodes.begin(), facet_nodes.end(), 4u, airbox_node);

        const std::size_t node_count = nodes.size() / 3u;
        const std::size_t magnetic_node_count = node_count - 1u;
        equilibrium.assign(3u * node_count, 0.0);
        for (std::size_t node = 0u; node < node_count; ++node) {
            equilibrium[3u * node + 2u] = 1.0;
        }
        h_eff = equilibrium;
        h_demag.assign(3u * node_count, 0.0);
        phi0.assign(node_count, 0.0);
        scalar_classes.assign(node_count, 0u);
        magnetic_classes.assign(
            node_count, std::numeric_limits<std::uint32_t>::max());
        for (std::size_t node = 0u; node < 4u; ++node) {
            magnetic_classes[node] = 0u;
        }
        for (std::size_t node = 4u; node < magnetic_node_count; ++node) {
            magnetic_classes[node] = static_cast<std::uint32_t>(node - 3u);
            scalar_classes[node] = static_cast<std::uint32_t>(node - 3u);
        }
        scalar_classes[airbox_node] =
            static_cast<std::uint32_t>(internal_node_count + 1u);
        magnetic_reduced_node_count =
            static_cast<std::uint64_t>(internal_node_count + 1u);
        scalar_reduced_node_count =
            static_cast<std::uint64_t>(internal_node_count + 2u);
        a_qq_offsets.assign(2u * node_count + 1u, 0u);

        descriptor_frames.assign(6u * node_count, 0.0);
        descriptor_external.assign(3u * node_count, 0.0);
        descriptor_alpha.assign(node_count, 0.01);
        for (std::size_t node = 0u; node < node_count; ++node) {
            descriptor_frames[6u * node] = 1.0;
            descriptor_frames[6u * node + 4u] = 1.0;
        }

        magnetic_certificate_regions.assign(magnetic_node_count, 1u);
        scalar_certificate_regions.assign(node_count, 2u);
        magnetic_boundary_axes.assign(magnetic_node_count, 0u);
        magnetic_boundary_axes[0] = 0u;
        magnetic_boundary_axes[1] = 1u;
        magnetic_boundary_axes[2] = 2u;
        magnetic_boundary_axes[3] = 7u;
        scalar_boundary_axes.assign(node_count, 0u);
        scalar_boundary_axes[0] = 0u;
        scalar_boundary_axes[1] = 1u;
        scalar_boundary_axes[2] = 2u;
        scalar_boundary_axes[3] = 7u;
        scalar_boundary_axes[airbox_node] = 4u;
    }

    void initialize(
        std::size_t internal_magnetic_nodes = 0u,
        bool bind_topology_fingerprints_to_mesh = false)
    {
        expand_with_internal_magnetic_nodes(internal_magnetic_nodes);
        const std::uint64_t mesh_node_count =
            static_cast<std::uint64_t>(nodes.size() / 3u);
        const std::uint64_t full_tangent_dof_count = 2u * mesh_node_count;

        mesh = fullmag_fem_mesh_desc{
            FULLMAG_FEM_MESH_DESC_ABI_VERSION,
            sizeof(fullmag_fem_mesh_desc),
            nodes.data(), nodes.size(),
            cell_types.data(), cell_types.size(),
            cell_offsets.data(), cell_offsets.size(),
            cell_nodes.data(), cell_nodes.size(),
            cell_ordinals.data(), cell_ordinals.size(),
            cell_markers.data(), cell_markers.size(),
            facet_types.data(), facet_types.size(),
            facet_roles.data(), facet_roles.size(),
            facet_offsets.data(), facet_offsets.size(),
            facet_nodes.data(), facet_nodes.size(),
            facet_ordinals.data(), facet_ordinals.size(),
            facet_markers.data(), facet_markers.size(),
            mesh_periodic_node_pairs.data(), mesh_periodic_node_pairs.size(),
            periodic_boundary_markers.data(), periodic_boundary_markers.size()};
        magnetic_topology_fingerprint = bind_topology_fingerprints_to_mesh
            ? mesh_topology_fingerprint("magnetic:film")
            : "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        scalar_topology_fingerprint = bind_topology_fingerprints_to_mesh
            ? mesh_topology_fingerprint("airbox:shared")
            : "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        for (std::uint64_t node = 0u; node < mesh_node_count; ++node) {
            descriptor_frames[6u * node] = 1.0;
            descriptor_frames[6u * node + 4u] = 1.0;
        }
        descriptor.abi_version = FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_V1_ABI_VERSION;
        descriptor.struct_size = sizeof(descriptor);
        descriptor.schema_version = FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_SCHEMA;
        descriptor.node_count = mesh_node_count;
        descriptor.tangent_dof_count = full_tangent_dof_count;
        descriptor.coordinate_unit = "m";
        descriptor.magnetisation_unit = "A/m";
        descriptor.time_unit = "s";
        descriptor.frequency_unit = "Hz";
        descriptor.angular_frequency_unit = "rad/s";
        descriptor.linearization_state_digest = bind_topology_fingerprints_to_mesh
            ? magnetic_topology_fingerprint.c_str()
            : "sha256:1111111111111111111111111111111111111111111111111111111111111111";
        descriptor.equilibrium_digest = descriptor.linearization_state_digest;
        descriptor.operator_input_digest = descriptor.linearization_state_digest;
        descriptor.term_presence_mask = 0u;
        descriptor.tangent_frame_xyz = descriptor_frames.data();
        descriptor.tangent_frame_xyz_count = descriptor_frames.size();
        descriptor.equilibrium_m0_xyz = equilibrium.data();
        descriptor.equilibrium_m0_xyz_count = equilibrium.size();
        descriptor.effective_field_h_eff0_xyz = h_eff.data();
        descriptor.effective_field_h_eff0_xyz_count = h_eff.size();
        descriptor.external_field_h_ext0_xyz = descriptor_external.data();
        descriptor.external_field_h_ext0_xyz_count = descriptor_external.size();
        descriptor.alpha_per_node = descriptor_alpha.data();
        descriptor.alpha_per_node_count = descriptor_alpha.size();
        descriptor.uniform_saturation_magnetisation_a_per_m = 2.0;

        c_certificate.schema_version = "periodic_mesh_certificate.v6";
        c_certificate.mesh_magnetic = make_c_view(
            1u, 1u, "magnetic:film",
            magnetic_topology_fingerprint.c_str(),
            static_cast<std::uint64_t>(magnetic_certificate_regions.size()),
            magnetic_certificate_regions.data(), magnetic_boundary_axes.data(),
            magnetic_roles, 1u, magnetic_generators, 3u, magnetic_closure, 6u);
        c_certificate.payload_magnetic = make_c_view(
            2u, 1u, "magnetic:film",
            magnetic_topology_fingerprint.c_str(),
            static_cast<std::uint64_t>(magnetic_certificate_regions.size()),
            magnetic_certificate_regions.data(), magnetic_boundary_axes.data(),
            magnetic_roles, 1u, magnetic_generators, 3u, magnetic_closure, 6u);
        c_certificate.mesh_scalar = make_c_view(
            1u, 2u, "airbox:shared",
            scalar_topology_fingerprint.c_str(),
            static_cast<std::uint64_t>(scalar_certificate_regions.size()),
            scalar_certificate_regions.data(), scalar_boundary_axes.data(),
            scalar_roles, 1u, scalar_generators, 3u, scalar_closure, 6u);
        c_certificate.payload_scalar = make_c_view(
            2u, 2u, "airbox:shared",
            scalar_topology_fingerprint.c_str(),
            static_cast<std::uint64_t>(scalar_certificate_regions.size()),
            scalar_certificate_regions.data(), scalar_boundary_axes.data(),
            scalar_roles, 1u, scalar_generators, 3u, scalar_closure, 6u);
        c_views[0] = c_certificate.mesh_magnetic;
        c_views[1] = c_certificate.payload_magnetic;
        c_views[2] = c_certificate.mesh_scalar;
        c_views[3] = c_certificate.payload_scalar;

        fd::MeshSymmetryCertificateV6BindingRequest binding_request{};
        binding_request.schema_version = c_certificate.schema_version;
        binding_request.mesh_generation_identity = "mesh-generation:fixture";
        binding_request.mesh_magnetic = typed_view(c_views[0]);
        binding_request.payload_magnetic = typed_view(c_views[1]);
        binding_request.mesh_scalar = typed_view(c_views[2]);
        binding_request.payload_scalar = typed_view(c_views[3]);
        binding_request.payload_binding_digest = bind_topology_fingerprints_to_mesh
            ? magnetic_topology_fingerprint.c_str()
            : "sha256:0000000000000000000000000000000000000000000000000000000000000000";
        fd::MeshSymmetryCertificateV6Binding bootstrap{};
        check(fd::verify_mesh_symmetry_certificate_v6(binding_request, bootstrap) !=
                  fd::FrequencyDomainStatus::ok,
              "contour fixture bootstrap must reject missing payload class metadata");
        check(bootstrap.magnetic_canonical_class_ids.size() ==
                      magnetic_certificate_regions.size() &&
                  bootstrap.scalar_canonical_class_ids.size() ==
                      scalar_certificate_regions.size(),
              "contour fixture bootstrap must derive both canonical class maps");
        magnetic_expected_class_ids = bootstrap.magnetic_canonical_class_ids;
        scalar_expected_class_ids = bootstrap.scalar_canonical_class_ids;
        magnetic_expected_class_digest_strings = bootstrap.magnetic_class_digests;
        scalar_expected_class_digest_strings = bootstrap.scalar_class_digests;
        /* Class digests are ordered by canonical first-node IDs, which may have gaps. */
        const auto populate_expected_class_digests = [](
                                                        const std::vector<std::uint64_t> &ids,
                                                        const std::vector<std::string> &digests,
                                                        std::vector<FullmagFemModalCertificateV6ClassDigest> &out) {
            std::vector<std::uint64_t> canonical_ids = ids;
            std::sort(canonical_ids.begin(), canonical_ids.end());
            canonical_ids.erase(
                std::unique(canonical_ids.begin(), canonical_ids.end()),
                canonical_ids.end());
            check(canonical_ids.size() == digests.size(),
                  "expanded certificate must have one digest per canonical class");
            out.clear();
            out.reserve(digests.size());
            for (std::size_t index = 0u; index < canonical_ids.size(); ++index) {
                const std::uint64_t canonical_id = canonical_ids[index];
                check(canonical_id < ids.size() && ids[canonical_id] == canonical_id,
                      "each expanded certificate class must identify its first node");
                const std::uint64_t count = static_cast<std::uint64_t>(
                    std::count(ids.begin(), ids.end(), canonical_id));
                out.push_back({canonical_id, count, digests[index].c_str()});
            }
        };
        populate_expected_class_digests(
            magnetic_expected_class_ids,
            magnetic_expected_class_digest_strings,
            magnetic_expected_class_digests);
        populate_expected_class_digests(
            scalar_expected_class_ids,
            scalar_expected_class_digest_strings,
            scalar_expected_class_digests);
        c_certificate.payload_magnetic.expected_class_ids = magnetic_expected_class_ids.data();
        c_certificate.payload_magnetic.expected_class_id_count = magnetic_expected_class_ids.size();
        c_certificate.payload_magnetic.expected_class_digests =
            magnetic_expected_class_digests.data();
        c_certificate.payload_magnetic.expected_class_digest_count =
            magnetic_expected_class_digests.size();
        c_certificate.payload_scalar.expected_class_ids = scalar_expected_class_ids.data();
        c_certificate.payload_scalar.expected_class_id_count = scalar_expected_class_ids.size();
        c_certificate.payload_scalar.expected_class_digests = scalar_expected_class_digests.data();
        c_certificate.payload_scalar.expected_class_digest_count = scalar_expected_class_digests.size();
        c_views[1] = c_certificate.payload_magnetic;
        c_views[3] = c_certificate.payload_scalar;
        binding_request.payload_magnetic = typed_view(c_views[1]);
        binding_request.payload_scalar = typed_view(c_views[3]);
        fd::MeshSymmetryCertificateV6Binding final_binding{};
        check(fd::verify_mesh_symmetry_certificate_v6(binding_request, final_binding) !=
                  fd::FrequencyDomainStatus::ok &&
                  !final_binding.canonical_preimage.empty(),
              "contour fixture must expose the canonical preimage before digest binding");
        canonical_preimage = final_binding.canonical_preimage;
        canonical_preimage_digest = final_binding.canonical_preimage_sha256;
        magnetic_class_digest = final_binding.magnetic_class_digest_sha256;
        scalar_class_digest = final_binding.scalar_class_digest_sha256;
        binding_request.payload_binding_digest = canonical_preimage_digest.c_str();
        check(fd::verify_mesh_symmetry_certificate_v6(
                  binding_request, accepted_certificate) == fd::FrequencyDomainStatus::ok &&
                  accepted_certificate.accepted,
              "contour fixture must produce an accepted v6 binding");

        payload.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION;
        payload.struct_size = sizeof(payload);
        payload.mesh = &mesh;
        payload.equilibrium_m0_xyz = equilibrium.data();
        payload.equilibrium_m0_xyz_count = equilibrium.size();
        payload.linearization_m0_xyz = equilibrium.data();
        payload.linearization_m0_xyz_count = equilibrium.size();
        payload.linearization_h_eff0_xyz = h_eff.data();
        payload.linearization_h_eff0_xyz_count = h_eff.size();
        payload.linearization_h_demag0_xyz = h_demag.data();
        payload.linearization_h_demag0_xyz_count = h_demag.size();
        payload.linearization_phi0 = phi0.data();
        payload.linearization_phi0_count = phi0.size();
        payload.uniform_saturation_magnetisation_a_per_m = 2.0;
        payload.gamma0_m_per_a_s = 3.0;
        payload.magnetic_a_qq_csr = FullmagFemCsrMatrixView{
            full_tangent_dof_count, full_tangent_dof_count,
            a_qq_offsets.data(), a_qq_offsets.size(),
            nullptr, 0u, nullptr, 0u};
        payload.scalar_reduced_node = scalar_classes.data();
        payload.scalar_reduced_node_count = scalar_reduced_node_count;
        payload.magnetic_reduced_node = magnetic_classes.data();
        payload.magnetic_reduced_node_count = magnetic_reduced_node_count;
        payload.magnetic_pair_count = 6u;
        payload.airbox_pair_count = 6u;
        payload.boundary_kind = "robin";
        payload.robin_beta = 1.0;
        payload.boundary_marker = 1u;
        payload.mesh_certificate_schema = c_certificate.schema_version;
        payload.equilibrium_digest = bind_topology_fingerprints_to_mesh
            ? magnetic_topology_fingerprint.c_str()
            : "sha256:1111111111111111111111111111111111111111111111111111111111111111";
        payload.mesh_certificate_digest = bind_topology_fingerprints_to_mesh
            ? canonical_preimage_digest.c_str()
            : payload.equilibrium_digest;
        payload.linearization_state_digest = bind_topology_fingerprints_to_mesh
            ? scalar_topology_fingerprint.c_str()
            : payload.equilibrium_digest;
        payload.equilibrium_id = "equilibrium_artifact.v7:contour-fixture";
        payload.mesh_snapshot_id = "mesh-snapshot:contour-fixture";
        payload.material_snapshot_id = "material-snapshot:contour-fixture";
        payload.physics_snapshot_id = "physics-snapshot:contour-fixture";
        payload.boundary_snapshot_id = "boundary-snapshot:contour-fixture";
        payload.producer_run_id = "producer-run:contour-fixture";
        payload.equilibrium_content_sha256 = payload.equilibrium_digest;
        payload.demag_model = "floquet_airbox";
        payload.m0_norm_tolerance = 1.0e-8;
        payload.equilibrium_torque_relative_tolerance = 0.0;
        payload.boundary_gauge_digest = bind_topology_fingerprints_to_mesh
            ? scalar_topology_fingerprint.c_str()
            : payload.equilibrium_digest;
        payload.bias_field_sample_id = "bias-field-sample:contour-fixture";
        payload.bias_field_sample_signature = bind_topology_fingerprints_to_mesh
            ? magnetic_topology_fingerprint.c_str()
            : payload.equilibrium_digest;
        payload.magnetic_part_identity = "magnetic:film";
        payload.airbox_part_identity = "airbox:shared";
        payload.mesh_generation_identity = "mesh-generation:fixture";
        payload.canonical_preimage = canonical_preimage.c_str();
        payload.canonical_preimage_len = canonical_preimage.size();
        payload.canonical_preimage_sha256 = canonical_preimage_digest.c_str();
        payload.magnetic_class_digest_sha256 = magnetic_class_digest.c_str();
        payload.scalar_class_digest_sha256 = scalar_class_digest.c_str();
        payload.certificate_binding_status = FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_ACCEPTED;
        payload.certificate_binding_reason = "none";
        payload.certificate_binding_v6 = &c_certificate;
        payload.linearization_descriptor = &descriptor;
        payload.acceptance_criterion = "energy";
        payload.acceptance_metric_kind = "total_energy_plateau_range_j";
        payload.acceptance_unit = "J";
        payload.acceptance_metric_value = 2.5e-19;
        payload.acceptance_threshold = 1.0e-18;
        payload.acceptance_certificate_sha256 = bind_topology_fingerprints_to_mesh
            ? canonical_preimage_digest.c_str()
            : "sha256:2222222222222222222222222222222222222222222222222222222222222222";
        char map_error[256]{};
        check(fd::compute_modal_shared_domain_map_binding_digest(
                  payload, accepted_certificate,
                  static_cast<std::uint64_t>(magnetic_certificate_regions.size()),
                  map_binding_digest, map_error) ==
                  fd::FrequencyDomainStatus::ok,
              map_error);
        payload.mesh_certificate_map_binding_digest = map_binding_digest.c_str();

        const std::array<std::array<double, 3>, 3> translations{{
            {{1.0, 0.0, 0.0}}, {{0.0, 1.0, 0.0}}, {{0.0, 0.0, 1.0}}}};
        const std::array<std::pair<std::uint64_t, std::uint64_t>, 3> endpoints{{
            {0u, 1u}, {0u, 2u}, {0u, 3u}}};
        const char *pair_ids[3] = {
            "x_periodic_pair_0", "y_periodic_pair_0", "z_periodic_pair_0"};
        for (std::size_t index = 0u; index < 3u; ++index) {
            c_pairs[index].pair_id = pair_ids[index];
            c_pairs[index].node_a = endpoints[index].first;
            c_pairs[index].node_b = endpoints[index].second;
            c_pairs[index].has_translation = 1;
            for (std::size_t axis = 0u; axis < 3u; ++axis) {
                c_pairs[index].translation_m[axis] = translations[index][axis];
            }
            native_pairs[index].pair_id = pair_ids[index];
            native_pairs[index].node_a = endpoints[index].first;
            native_pairs[index].node_b = endpoints[index].second;
            native_pairs[index].has_translation = true;
            for (std::size_t axis = 0u; axis < 3u; ++axis) {
                native_pairs[index].translation_m[axis] = translations[index][axis];
            }
        }
    }
};

constexpr std::uint32_t kFixtureInactiveClass =
    std::numeric_limits<std::uint32_t>::max();

struct CanonicalFixturePartition {
    std::vector<std::uint32_t> node_class{};
    std::vector<std::uint32_t> class_representatives{};
    std::vector<std::uint32_t> raw_class_ids_by_canonical{};
};

CanonicalFixturePartition canonical_fixture_partition(
    const std::vector<std::uint32_t> &raw_classes,
    std::uint32_t inactive_class = kFixtureInactiveClass)
{
    CanonicalFixturePartition result{};
    result.node_class.assign(raw_classes.size(), inactive_class);
    std::uint32_t maximum_class = 0u;
    bool has_active_class = false;
    for (std::uint32_t class_id : raw_classes) {
        if (class_id == inactive_class) {
            continue;
        }
        maximum_class = std::max(maximum_class, class_id);
        has_active_class = true;
    }
    if (!has_active_class) {
        return result;
    }

    std::vector<std::uint32_t> representative_by_raw(
        static_cast<std::size_t>(maximum_class) + 1u,
        inactive_class);
    for (std::size_t node = 0u; node < raw_classes.size(); ++node) {
        const std::uint32_t class_id = raw_classes[node];
        if (class_id == inactive_class) {
            continue;
        }
        std::uint32_t &representative = representative_by_raw[class_id];
        representative = representative == inactive_class
            ? static_cast<std::uint32_t>(node)
            : std::min(representative, static_cast<std::uint32_t>(node));
    }

    std::vector<std::pair<std::uint32_t, std::uint32_t>> ordered_classes;
    for (std::uint32_t class_id = 0u;
         class_id < representative_by_raw.size();
         ++class_id) {
        if (representative_by_raw[class_id] != inactive_class) {
            ordered_classes.emplace_back(representative_by_raw[class_id], class_id);
        }
    }
    std::sort(ordered_classes.begin(), ordered_classes.end());
    std::vector<std::uint32_t> canonical_by_raw(representative_by_raw.size(), inactive_class);
    for (std::size_t canonical = 0u; canonical < ordered_classes.size(); ++canonical) {
        result.class_representatives.push_back(ordered_classes[canonical].first);
        result.raw_class_ids_by_canonical.push_back(ordered_classes[canonical].second);
        canonical_by_raw[ordered_classes[canonical].second] =
            static_cast<std::uint32_t>(canonical);
    }
    for (std::size_t node = 0u; node < raw_classes.size(); ++node) {
        if (raw_classes[node] != inactive_class) {
            result.node_class[node] = canonical_by_raw[raw_classes[node]];
        }
    }
    return result;
}

void add_digest_doubles(
    fd::CanonicalDigestBuilder &digest,
    std::string_view field,
    const std::vector<double> &values)
{
    const std::string count_field = std::string(field) + ".count";
    digest.add_u64(count_field, values.size());
    for (double value : values) {
        digest.add_double(field, value);
    }
}

void add_digest_u32s(
    fd::CanonicalDigestBuilder &digest,
    std::string_view field,
    const std::vector<std::uint32_t> &values)
{
    const std::string count_field = std::string(field) + ".count";
    digest.add_u64(count_field, values.size());
    for (std::uint32_t value : values) {
        digest.add_u64(field, value);
    }
}

std::vector<double> dense_real_csr(
    const fd::PoissonAirboxSharedDomainCsrMatrix &matrix)
{
    std::vector<double> dense(
        static_cast<std::size_t>(matrix.row_count * matrix.column_count), 0.0);
    if (matrix.row_offsets.size() != static_cast<std::size_t>(matrix.row_count + 1u)) {
        return {};
    }
    for (std::uint64_t row = 0u; row < matrix.row_count; ++row) {
        for (std::uint32_t entry = matrix.row_offsets[static_cast<std::size_t>(row)];
             entry < matrix.row_offsets[static_cast<std::size_t>(row + 1u)];
             ++entry) {
            if (entry >= matrix.values.size() || entry >= matrix.column_indices.size() ||
                matrix.column_indices[entry] >= matrix.column_count) {
                return {};
            }
            dense[static_cast<std::size_t>(
                row * matrix.column_count + matrix.column_indices[entry])] =
                matrix.values[entry];
        }
    }
    return dense;
}

std::complex<double> complex_csr_value(
    const fd::PoissonAirboxSharedDomainComplexCsrMatrix &matrix,
    std::uint64_t row,
    std::uint64_t column)
{
    if (row >= matrix.row_count || column >= matrix.column_count ||
        matrix.row_offsets.size() != static_cast<std::size_t>(matrix.row_count + 1u)) {
        return {};
    }
    for (std::uint32_t entry = matrix.row_offsets[static_cast<std::size_t>(row)];
         entry < matrix.row_offsets[static_cast<std::size_t>(row + 1u)];
         ++entry) {
        if (entry >= matrix.values.size() || entry >= matrix.column_indices.size()) {
            return {};
        }
        if (matrix.column_indices[entry] == column) {
            return matrix.values[entry];
        }
    }
    return {};
}

std::vector<double> complex_csr_to_real_split(
    const fd::PoissonAirboxSharedDomainComplexCsrMatrix &matrix)
{
    if (matrix.row_count == 0u || matrix.row_count != matrix.column_count ||
        matrix.row_count > std::numeric_limits<std::size_t>::max() / 2u) {
        return {};
    }
    const std::size_t complex_dimension = static_cast<std::size_t>(matrix.row_count);
    const std::size_t dimension = 2u * complex_dimension;
    std::vector<double> real_split(dimension * dimension, 0.0);
    for (std::size_t row = 0u; row < complex_dimension; ++row) {
        for (std::size_t column = 0u; column < complex_dimension; ++column) {
            const std::complex<double> value = complex_csr_value(
                matrix, row, column);
            real_split[row * dimension + column] = value.real();
            real_split[row * dimension + complex_dimension + column] = -value.imag();
            real_split[(complex_dimension + row) * dimension + column] = value.imag();
            real_split[(complex_dimension + row) * dimension + complex_dimension + column] =
                value.real();
        }
    }
    return real_split;
}

bool symmetric_min_eigenvalue(
    std::vector<double> matrix,
    std::size_t dimension,
    double &out_minimum,
    double &out_scale,
    double &out_asymmetry)
{
    if (dimension == 0u || matrix.size() != dimension * dimension) {
        return false;
    }
    out_scale = 0.0;
    out_asymmetry = 0.0;
    for (std::size_t row = 0u; row < dimension; ++row) {
        for (std::size_t column = 0u; column < dimension; ++column) {
            const double value = matrix[row * dimension + column];
            if (!std::isfinite(value)) {
                return false;
            }
            out_scale = std::max(out_scale, std::abs(value));
        }
    }
    for (std::size_t row = 0u; row < dimension; ++row) {
        for (std::size_t column = row + 1u; column < dimension; ++column) {
            double &upper = matrix[row * dimension + column];
            double &lower = matrix[column * dimension + row];
            out_asymmetry = std::max(out_asymmetry, std::abs(upper - lower));
            upper = lower = 0.5 * (upper + lower);
        }
    }

    if (out_scale == 0.0) {
        out_minimum = 0.0;
        return true;
    }
    const double stopping_tolerance = 1.0e-14 * out_scale;
    const std::size_t iteration_limit = 100u * dimension * dimension;
    bool converged = false;
    for (std::size_t iteration = 0u; iteration < iteration_limit; ++iteration) {
        std::size_t p = 0u;
        std::size_t q = 0u;
        double largest_off_diagonal = 0.0;
        for (std::size_t row = 0u; row < dimension; ++row) {
            for (std::size_t column = row + 1u; column < dimension; ++column) {
                const double magnitude =
                    std::abs(matrix[row * dimension + column]);
                if (magnitude > largest_off_diagonal) {
                    largest_off_diagonal = magnitude;
                    p = row;
                    q = column;
                }
            }
        }
        if (largest_off_diagonal <= stopping_tolerance) {
            converged = true;
            break;
        }
        const double app = matrix[p * dimension + p];
        const double aqq = matrix[q * dimension + q];
        const double apq = matrix[p * dimension + q];
        const double tau = (aqq - app) / (2.0 * apq);
        const double t = std::copysign(
            1.0 / (std::abs(tau) + std::sqrt(1.0 + tau * tau)), tau);
        const double cosine = 1.0 / std::sqrt(1.0 + t * t);
        const double sine = t * cosine;
        matrix[p * dimension + p] = app - t * apq;
        matrix[q * dimension + q] = aqq + t * apq;
        matrix[p * dimension + q] = 0.0;
        matrix[q * dimension + p] = 0.0;
        for (std::size_t index = 0u; index < dimension; ++index) {
            if (index == p || index == q) {
                continue;
            }
            const double aip = matrix[index * dimension + p];
            const double aiq = matrix[index * dimension + q];
            const double rotated_p = cosine * aip - sine * aiq;
            const double rotated_q = sine * aip + cosine * aiq;
            matrix[index * dimension + p] = rotated_p;
            matrix[p * dimension + index] = rotated_p;
            matrix[index * dimension + q] = rotated_q;
            matrix[q * dimension + index] = rotated_q;
        }
    }
    if (!converged) {
        return false;
    }
    out_minimum = matrix[0];
    for (std::size_t index = 1u; index < dimension; ++index) {
        out_minimum = std::min(out_minimum, matrix[index * dimension + index]);
    }
    return std::isfinite(out_minimum);
}

void initialize_native_count_fixture(FloquetContourSharedDomainFixture &fixture)
{
    constexpr double saturation_a_per_m = 2.0;
    constexpr double gamma0_m_per_a_s = 3.0;
    constexpr double bias_a_per_m = 100.0;
    constexpr double mu0_t_m_a = 4.0e-7 * 3.14159265358979323846;
    const std::size_t node_count = fixture.nodes.size() / 3u;
    const std::size_t magnetic_node_count = node_count - 1u;

    fullmag::fem::Context context{};
    std::string error;
    check(
        fullmag::fem::initialize_mesh_plan_fields(context, fixture.mesh, error),
        error.c_str());
    check(context.mesh.n_nodes == node_count &&
              context.mesh.n_elements == fixture.cell_markers.size() &&
              context.mesh.periodic_reduced_node.size() == node_count,
          "native static fixture imports the exact shared-domain mesh and periodic classes");

    context.mesh.magnetic_element_mask.assign(context.mesh.n_elements, 0u);
    context.mesh.magnetic_node_mask.assign(context.mesh.n_nodes, 0u);
    for (std::size_t element = 0u; element < context.mesh.cell_markers.size(); ++element) {
        if (context.mesh.cell_markers[element] != 1u) {
            continue;
        }
        context.mesh.magnetic_element_mask[element] = 1u;
        const std::uint32_t begin = context.mesh.cell_offsets[element];
        const std::uint32_t end = context.mesh.cell_offsets[element + 1u];
        for (std::uint32_t cursor = begin; cursor < end; ++cursor) {
            context.mesh.magnetic_node_mask[context.mesh.cell_nodes[cursor]] = 1u;
        }
    }
    check(
        std::count(
            context.mesh.magnetic_node_mask.begin(),
            context.mesh.magnetic_node_mask.end(),
            static_cast<std::uint8_t>(1u)) ==
            static_cast<std::ptrdiff_t>(magnetic_node_count),
        "native static fixture marks the same magnetic node prefix as the payload");

    const CanonicalFixturePartition static_partition =
        canonical_fixture_partition(context.mesh.periodic_reduced_node);
    const CanonicalFixturePartition payload_partition =
        canonical_fixture_partition(fixture.scalar_classes);
    const CanonicalFixturePartition magnetic_partition =
        canonical_fixture_partition(fixture.magnetic_classes);
    check(static_partition.node_class == payload_partition.node_class &&
              static_partition.class_representatives ==
                  payload_partition.class_representatives,
          "static Context and modal payload share the same canonical scalar equivalence partition");
    check(static_partition.class_representatives.size() == 7u &&
              magnetic_partition.class_representatives.size() == 6u,
          "physical count fixture preserves six magnetic and seven scalar classes");
    for (std::size_t node = 0u; node < magnetic_node_count; ++node) {
        check(static_partition.node_class[node] == magnetic_partition.node_class[node],
              "static scalar and magnetic partitions agree on every magnetic node");
    }
    fixture.static_scalar_class_representatives =
        static_partition.class_representatives;
    fixture.static_scalar_raw_ids_by_canonical =
        static_partition.raw_class_ids_by_canonical;
    fixture.static_scalar_raw_node_classes = context.mesh.periodic_reduced_node;

    std::unique_ptr<mfem::Mesh> native_mesh;
    check(
        fullmag::fem::build_mfem_mesh(context.mesh, native_mesh, error, &context.mfem_context.marker_maps),
        error.c_str());
    check(native_mesh != nullptr && native_mesh->GetNV() == static_cast<int>(node_count),
          "native static Poisson uses the same expanded MFEM mesh as the modal importer");

    const int maximum_boundary_attribute = native_mesh->bdr_attributes.Max();
    check(maximum_boundary_attribute == 3,
          "physical fixture contains the explicit Robin and periodic seam attributes");
    std::vector<int> static_robin_marker(
        static_cast<std::size_t>(maximum_boundary_attribute), 0);
    std::vector<int> dynamic_robin_marker(
        static_cast<std::size_t>(maximum_boundary_attribute), 0);
    static_robin_marker[context.mfem_context.marker_maps.boundary.attribute(1u)-1] = 1;
    dynamic_robin_marker[context.mfem_context.marker_maps.boundary.attribute(1u)-1] = 1;
    for (std::uint32_t periodic_marker : context.mesh.periodic_boundary_marker_set) {
        const int attribute = context.mfem_context.marker_maps.boundary.attribute(periodic_marker);
        if (attribute == 0) continue;
        static_robin_marker[attribute - 1] = 0;
        dynamic_robin_marker[attribute - 1] = 0;
    }
    check(static_robin_marker == dynamic_robin_marker,
          "static and shared-domain owners select Robin boundaries with the same marker policy");

    std::vector<std::array<std::uint32_t, 3>> expected_active_faces;
    for (std::size_t facet = 0u; facet < fixture.facet_markers.size(); ++facet) {
        if (fixture.facet_roles[facet] != FULLMAG_FEM_FACET_ROLE_EXTERIOR ||
            fixture.facet_markers[facet] != 1u) {
            continue;
        }
        std::array<std::uint32_t, 3> vertices{};
        const std::size_t offset = fixture.facet_offsets[facet];
        std::copy_n(fixture.facet_nodes.begin() +
                        static_cast<std::ptrdiff_t>(offset),
                    3u,
                    vertices.begin());
        std::sort(vertices.begin(), vertices.end());
        expected_active_faces.push_back(vertices);
    }
    std::vector<std::array<std::uint32_t, 3>> actual_active_faces;
    std::size_t marker1_face_count = 0u;
    std::size_t marker7_face_count = 0u;
    std::size_t marker8_face_count = 0u;
    for (int boundary = 0; boundary < native_mesh->GetNBE(); ++boundary) {
        const int attribute = native_mesh->GetBdrAttribute(boundary);
        marker1_face_count += attribute == context.mfem_context.marker_maps.boundary.attribute(1u) ? 1u : 0u;
        marker7_face_count += attribute == context.mfem_context.marker_maps.boundary.attribute(7u) ? 1u : 0u;
        marker8_face_count += attribute == context.mfem_context.marker_maps.boundary.attribute(8u) ? 1u : 0u;
        if (attribute <= 0 ||
            static_robin_marker[static_cast<std::size_t>(attribute - 1)] == 0) {
            continue;
        }
        mfem::Array<int> vertices;
        native_mesh->GetBdrElementVertices(boundary, vertices);
        check(vertices.Size() == 3,
              "physical Robin boundary contains only the fixture's triangular facets");
        std::array<std::uint32_t, 3> face{{
            static_cast<std::uint32_t>(vertices[0]),
            static_cast<std::uint32_t>(vertices[1]),
            static_cast<std::uint32_t>(vertices[2])}};
        std::sort(face.begin(), face.end());
        actual_active_faces.push_back(face);
    }
    std::sort(expected_active_faces.begin(), expected_active_faces.end());
    std::sort(actual_active_faces.begin(), actual_active_faces.end());
    check(marker1_face_count == 4u && marker7_face_count == 1u &&
              marker8_face_count == 1u &&
              actual_active_faces == expected_active_faces,
          "Robin marker 1 selects exactly the four exterior faces and excludes seam markers 7/8");

    context.base_plan.fe_order = 1u;
    context.mfem_context.mesh = native_mesh.get();
    std::unique_ptr<mfem::H1_FECollection> state_fec =
        std::make_unique<mfem::H1_FECollection>(1, native_mesh->Dimension());
    std::unique_ptr<mfem::FiniteElementSpace> state_fes =
        std::make_unique<mfem::FiniteElementSpace>(native_mesh.get(), state_fec.get());
    context.mfem_context.fec = state_fec.get();
    context.mfem_context.fes = state_fes.get();
    check(state_fes->GetNDofs() == static_cast<int>(node_count),
          "native static magnetization space remains global-node P1");
    context.demag.enabled = true;
    context.demag.realization = FULLMAG_FEM_DEMAG_AIRBOX_ROBIN;
    context.demag.solver.solver = FULLMAG_FEM_LINEAR_SOLVER_CG;
    context.demag.solver.preconditioner = FULLMAG_FEM_PRECONDITIONER_NONE;
    context.demag.solver.relative_tolerance = 1.0e-12;
    context.demag.solver.max_iterations = 500;
    context.material_fields.material.saturation_magnetisation = saturation_a_per_m;
    context.poisson_demag.boundary_marker = 1;
    context.poisson_demag.robin_beta_mode = 0;
    context.poisson_demag.robin_beta_factor = 1.0;
    context.cpu_threads.effective_omp_threads = 1;
    const bool initialized = fullmag::fem::context_initialize_poisson(context, error);
    if (!initialized) {
        std::fprintf(stderr, "FAIL: native static Poisson initialization: %s\n", error.c_str());
    }
    check(initialized, "native static Poisson owner initializes for the count mesh");
    fixture.static_scalar_order = context.poisson_demag.potential_order;
    fixture.static_robin_beta = context.poisson_demag.robin_effective_beta;
    check(context.poisson_demag.potential_order == 2 &&
              context.poisson_demag.periodic_reduced_ready &&
              std::abs(context.poisson_demag.robin_effective_beta - 1.0) <= 1.0e-14,
          "static Poisson uses P2 periodic reduction on all-tet meshes and the shared Robin beta without a gauge pin");

    auto *full_robin_matrix =
        static_cast<mfem::SparseMatrix *>(context.poisson_demag.poisson_bc_op);
    auto *diffusion_form =
        static_cast<mfem::BilinearForm *>(context.poisson_demag.poisson_bilinear);
    auto *potential_fes =
        static_cast<mfem::FiniteElementSpace *>(context.poisson_demag.potential_fes);
    check(full_robin_matrix != nullptr && diffusion_form != nullptr &&
              potential_fes != nullptr &&
              node_count == 10u &&
              full_robin_matrix->Height() == potential_fes->GetTrueVSize() &&
              full_robin_matrix->Width() == potential_fes->GetTrueVSize() &&
              full_robin_matrix->Height() > static_cast<int>(node_count),
          "native Robin fixture retains the full P2 Poisson operator");
    const auto matrix_entry = [](const mfem::SparseMatrix &matrix, int row, int column) {
        mfem::Array<int> columns;
        mfem::Vector values;
        matrix.GetRow(row, columns, values);
        for (int entry = 0; entry < columns.Size(); ++entry) {
            if (columns[entry] == column) {
                return static_cast<double>(values[entry]);
            }
        }
        return 0.0;
    };
    const mfem::SparseMatrix &diffusion_matrix = diffusion_form->SpMat();
    const int air_node_index = static_cast<int>(node_count - 1u);
    constexpr int magnetic_node_index_1 = 1;
    constexpr int magnetic_node_index_2 = 2;
    const double diffusion_9_1 =
        matrix_entry(diffusion_matrix, air_node_index, magnetic_node_index_1);
    const double diffusion_1_9 =
        matrix_entry(diffusion_matrix, magnetic_node_index_1, air_node_index);
    const double diffusion_9_2 =
        matrix_entry(diffusion_matrix, air_node_index, magnetic_node_index_2);
    const double diffusion_2_9 =
        matrix_entry(diffusion_matrix, magnetic_node_index_2, air_node_index);
    if (!(std::abs(diffusion_9_1) <= 1.0e-14 && std::abs(diffusion_1_9) <= 1.0e-14 &&
          std::abs(diffusion_9_2) <= 1.0e-14 && std::abs(diffusion_2_9) <= 1.0e-14)) {
        std::fprintf(stderr, "DEBUG P2 diffusion: 9_1=%.17g 1_9=%.17g 9_2=%.17g 2_9=%.17g\n",
                     diffusion_9_1, diffusion_1_9, diffusion_9_2, diffusion_2_9);
    }
    check(std::abs(diffusion_9_1) <= 1.0e-14 && std::abs(diffusion_1_9) <= 1.0e-14 &&
              std::abs(diffusion_9_2) <= 1.0e-14 && std::abs(diffusion_2_9) <= 1.0e-14,
          "zero-based air node 9 has no volume-diffusion coupling to magnetic nodes 1 or 2");

    // On a P2 triangle of area A, int_T phi_i phi_j dS = -A/180 for distinct vertices i != j.
    const double expected_robin_coupling =
        -context.poisson_demag.robin_effective_beta *
        (1.0 + std::sqrt(3.0)) / 360.0;
    const double robin_entry_tolerance =
        1.0e-12 * std::max(1.0, std::abs(expected_robin_coupling));
    const double robin_9_1 =
        matrix_entry(*full_robin_matrix, air_node_index, magnetic_node_index_1);
    const double robin_1_9 =
        matrix_entry(*full_robin_matrix, magnetic_node_index_1, air_node_index);
    const double robin_9_2 =
        matrix_entry(*full_robin_matrix, air_node_index, magnetic_node_index_2);
    const double robin_2_9 =
        matrix_entry(*full_robin_matrix, magnetic_node_index_2, air_node_index);
    const auto matches_robin_integral = [&](double value) {
        return std::abs(value - expected_robin_coupling) <= robin_entry_tolerance;
    };
    check(matches_robin_integral(robin_9_1) &&
              matches_robin_integral(robin_1_9) &&
              matches_robin_integral(robin_9_2) &&
              matches_robin_integral(robin_2_9) &&
              std::abs(robin_9_1 - robin_1_9) <= robin_entry_tolerance &&
              std::abs(robin_9_2 - robin_2_9) <= robin_entry_tolerance,
          "full P2 Robin operator retains exact symmetric vertex-vertex fill-in at air index 9 and magnetic indices 1 and 2");

    const std::size_t scalar_class_count =
        context.mesh.periodic_reduced_node_count;
    const std::size_t reduced_phi_count =
        static_cast<std::size_t>(context.poisson_demag.periodic_potential_reduced_dof_count);
    fixture.static_reduced_phi_dof_count = reduced_phi_count;
    auto *static_poisson_matrix =
        static_cast<mfem::SparseMatrix *>(context.poisson_demag.periodic_matrix);
    check(static_poisson_matrix != nullptr &&
              reduced_phi_count > scalar_class_count &&
              static_poisson_matrix->Height() == static_cast<int>(reduced_phi_count) &&
              static_poisson_matrix->Width() == static_cast<int>(reduced_phi_count),
          "static Poisson owner exposes the actual periodic-reduced P2 Robin operator");
    std::vector<double> static_poisson_raw(
        reduced_phi_count * reduced_phi_count, 0.0);
    mfem::Array<int> row_columns;
    mfem::Vector row_values;
    for (int row = 0; row < static_poisson_matrix->Height(); ++row) {
        static_poisson_matrix->GetRow(row, row_columns, row_values);
        for (int entry = 0; entry < row_columns.Size(); ++entry) {
            static_poisson_raw[static_cast<std::size_t>(
                row * static_poisson_matrix->Width() + row_columns[entry])] =
                row_values[entry];
        }
    }
    const auto static_raw_index = [&](std::size_t canonical_idx) -> std::size_t {
        return canonical_idx < scalar_class_count
            ? static_cast<std::size_t>(static_partition.raw_class_ids_by_canonical[canonical_idx])
            : canonical_idx;
    };
    fixture.static_reduced_poisson_matrix.assign(
        reduced_phi_count * reduced_phi_count, 0.0);
    for (std::size_t row = 0u; row < reduced_phi_count; ++row) {
        const std::size_t raw_row = static_raw_index(row);
        for (std::size_t column = 0u; column < reduced_phi_count; ++column) {
            const std::size_t raw_column = static_raw_index(column);
            fixture.static_reduced_poisson_matrix[
                row * reduced_phi_count + column] = static_poisson_raw[
                    raw_row * reduced_phi_count + raw_column];
        }
    }

    mfem::Array<int> magnetic_attributes(native_mesh->attributes.Max());
    check(magnetic_attributes.Size() >= 1,
          "native static fixture has the magnetic MFEM volume attribute");
    magnetic_attributes = 0;
    magnetic_attributes[0] = 1;
    mfem::BilinearForm lumped_mass_form(state_fes.get());
    lumped_mass_form.AddDomainIntegrator(
        new mfem::MassIntegrator(), magnetic_attributes);
    lumped_mass_form.Assemble();
    lumped_mass_form.Finalize();
    mfem::Vector mass_ones(static_cast<int>(node_count));
    mfem::Vector lumped_mass_weights(static_cast<int>(node_count));
    mass_ones = 1.0;
    lumped_mass_form.Mult(mass_ones, lumped_mass_weights);
    lumped_mass_weights.HostRead();
    check(lumped_mass_weights.Size() == static_cast<int>(node_count),
          "native static state produces a full-node geometric P1 lumped mass on the same mesh");
    context.integration_weights.mfem_lumped_mass.assign(
        node_count, 0.0);
    std::vector<double> magnetic_lumped_mass(magnetic_node_count, 0.0);
    for (std::size_t node = 0u; node < node_count; ++node) {
        const double weight = lumped_mass_weights[static_cast<int>(node)];
        check(std::isfinite(weight) && weight >= 0.0,
              "native geometric P1 lumped-mass row sum is finite and non-negative");
        context.integration_weights.mfem_lumped_mass[node] = weight;
        if (node < magnetic_node_count) {
            magnetic_lumped_mass[node] = weight;
            check(weight > 0.0,
                  "native magnetic P1 lumped-mass weight is positive");
        } else {
            check(weight == 0.0,
                  "air-only node has no magnetic mass row sum");
        }
    }
    check(context.integration_weights.mfem_lumped_mass.size() == node_count,
          "static Poisson energy owner receives full-node MFEM magnetic lumped mass");
    context.mesh.node_volumes = context.integration_weights.mfem_lumped_mass;

    std::vector<double> unit_magnetization(3u * node_count, 0.0);
    for (std::size_t node = 0u; node < magnetic_node_count; ++node) {
        unit_magnetization[3u * node + 2u] = 1.0;
    }
    std::vector<double> static_h_demag;
    double static_demag_energy_j = 0.0;
    const bool solved = fullmag::fem::context_compute_demag_poisson(
        context,
        unit_magnetization,
        static_h_demag,
        static_demag_energy_j,
        false,
        nullptr,
        error);
    if (!solved) {
        std::fprintf(stderr, "FAIL: native static Poisson solve: %s\n", error.c_str());
    }
    const auto max_abs_field = [](const std::vector<double> &field) {
        double largest = 0.0;
        for (const double value : field) {
            check(std::isfinite(value), "native static H_demag contains only finite values");
            largest = std::max(largest, std::abs(value));
        }
        return largest;
    };
    check(solved && static_h_demag.size() == 3u * node_count,
          "native static Poisson owner returns the full-node field");
    // Under H1(P2), the six non-parallel exterior edges of the single magnetic
    // tetrahedron carry independent quadratic edge bubbles that are non-constant
    // on the faces, so uniform M resolves genuine nonzero demag energy/field.
    constexpr double field_zero_tolerance = 1.0e-12 * saturation_a_per_m;
    constexpr double energy_zero_tolerance =
        1.0e-12 * mu0_t_m_a * saturation_a_per_m * saturation_a_per_m;
    check(max_abs_field(static_h_demag) > field_zero_tolerance &&
              std::isfinite(static_demag_energy_j) &&
              static_demag_energy_j > energy_zero_tolerance,
          "uniform magnetization in the P2 count fixture resolves nonzero static field and positive energy");
    auto *potential_grid =
        static_cast<mfem::GridFunction *>(context.poisson_demag.gf_potential);
    check(potential_grid != nullptr,
          "native static Poisson owner retains the solved phi0 grid function");
    mfem::Vector potential_true_dofs;
    potential_grid->GetTrueDofs(potential_true_dofs);
    check(potential_true_dofs.Size() > static_cast<int>(node_count),
          "native static periodic P2 phi0 retains full P2 DOFs beyond global vertex count");

    std::copy(static_h_demag.begin(), static_h_demag.end(), fixture.h_demag.begin());
    for (std::size_t node = 0u; node < node_count; ++node) {
        fixture.h_eff[3u * node] = 0.0;
        fixture.h_eff[3u * node + 1u] = 0.0;
        fixture.h_eff[3u * node + 2u] = bias_a_per_m;
        fixture.descriptor_external[3u * node] = -fixture.h_demag[3u * node];
        fixture.descriptor_external[3u * node + 1u] =
            -fixture.h_demag[3u * node + 1u];
        fixture.descriptor_external[3u * node + 2u] =
            bias_a_per_m - fixture.h_demag[3u * node + 2u];
        for (std::size_t axis = 0u; axis < 3u; ++axis) {
            const std::size_t index = 3u * node + axis;
            check(std::abs(
                      fixture.descriptor_external[index] + fixture.h_demag[index] -
                      fixture.h_eff[index]) <= 1.0e-12 * bias_a_per_m,
                  "compensating H_ext and native H_demag reproduce the prescribed H_eff");
        }
    }
    fixture.phi0.resize(node_count);
    double max_abs_phi0 = 0.0;
    for (std::size_t node = 0u; node < node_count; ++node) {
        fixture.phi0[node] = potential_true_dofs[static_cast<int>(node)];
        check(std::isfinite(fixture.phi0[node]),
              "native static phi0 contains only finite nodal values");
        max_abs_phi0 = std::max(max_abs_phi0, std::abs(fixture.phi0[node]));
    }
    check(max_abs_phi0 > field_zero_tolerance,
          "uniform magnetization resolves nonzero P2 vertex trace potential in the ungauged Robin solve");

    // Positive control on the same operator: reverse one interior unit spin.
    // The source is then nonzero. Record only the preceding uniform
    // equilibrium in the modal payload, never this intentionally perturbed state.
    constexpr std::size_t interior_node = 4;
    check(interior_node < magnetic_node_count,
          "native count fixture has an interior node for the Poisson control");
    unit_magnetization[3u * interior_node + 2u] = -1.0;
    std::vector<double> control_field;
    double control_energy_j = 0.0;
    const bool control_solved = fullmag::fem::context_compute_demag_poisson(
        context, unit_magnetization, control_field, control_energy_j,
        false, nullptr, error);
    if (!control_solved) {
        std::fprintf(stderr, "FAIL: native static Poisson positive control: %s\n",
                     error.c_str());
    }
    check(control_solved && control_field.size() == 3u * node_count &&
              max_abs_field(control_field) > field_zero_tolerance &&
              std::isfinite(control_energy_j) && control_energy_j > energy_zero_tolerance,
          "the same native static Poisson owner produces a nonzero field and positive energy for a nonuniform source");
    std::fill(fixture.descriptor_alpha.begin(), fixture.descriptor_alpha.end(), 0.0);
    context_destroy_poisson(context);

    fd::CanonicalDigestBuilder content_digest(
        "modal_count_fixture.equilibrium_content.v1");
    content_digest.add_string("source", "context_compute_demag_poisson");
    content_digest.add_string("mesh_topology", fixture.scalar_topology_fingerprint);
    content_digest.add_u64("magnetic_node_count", magnetic_node_count);
    content_digest.add_u64("global_node_count", node_count);
    content_digest.add_double("saturation_magnetisation_a_per_m", saturation_a_per_m);
    content_digest.add_double("gamma0_m_per_a_s", gamma0_m_per_a_s);
    content_digest.add_double("prescribed_total_bias_a_per_m", bias_a_per_m);
    content_digest.add_double("robin_beta_m_inv", 1.0);
    content_digest.add_double("m0_norm_tolerance", fixture.payload.m0_norm_tolerance);
    content_digest.add_double("equilibrium_torque_relative_tolerance", 0.0);
    add_digest_doubles(content_digest, "m0_unit_xyz", fixture.equilibrium);
    add_digest_doubles(content_digest, "h_eff0_apm_xyz", fixture.h_eff);
    add_digest_doubles(content_digest, "h_demag0_apm_xyz", fixture.h_demag);
    add_digest_doubles(content_digest, "h_ext0_apm_xyz", fixture.descriptor_external);
    add_digest_doubles(content_digest, "phi0_a", fixture.phi0);
    add_digest_doubles(content_digest, "alpha_per_node", fixture.descriptor_alpha);
    add_digest_doubles(content_digest, "magnetic_lumped_mass_m3", magnetic_lumped_mass);
    content_digest.add_double("static_demag_energy_j", static_demag_energy_j);
    fixture.equilibrium_content_digest = "sha256:" + content_digest.sha256_hex();

    const char *equilibrium_id = "equilibrium_artifact.v7:native-count-fixture";
    const char *mesh_snapshot_id = "mesh-snapshot:native-count-fixture";
    const char *material_snapshot_id = "material-snapshot:Ms-2-apm";
    const char *physics_snapshot_id = "physics-snapshot:field-demag-alpha-zero";
    const char *boundary_snapshot_id = "boundary-snapshot:robin-1-periodic";
    const char *producer_run_id = "native-static-poisson-count-fixture";
    fixture.payload.equilibrium_id = equilibrium_id;
    fixture.payload.mesh_snapshot_id = mesh_snapshot_id;
    fixture.payload.material_snapshot_id = material_snapshot_id;
    fixture.payload.physics_snapshot_id = physics_snapshot_id;
    fixture.payload.boundary_snapshot_id = boundary_snapshot_id;
    fixture.payload.producer_run_id = producer_run_id;
    fixture.payload.bias_field_sample_id =
        "bias-field-sample:native-count-fixture";
    const char *acceptance_criterion = "torque";
    const char *acceptance_metric_kind = "max_torque_apm";
    const char *acceptance_unit = "A/m";
    constexpr double acceptance_metric_value = 0.0;
    constexpr double acceptance_threshold = 0.0;
    fd::CanonicalDigestBuilder acceptance_digest(
        "modal_count_fixture.acceptance_certificate.v1");
    acceptance_digest.add_string("criterion", acceptance_criterion);
    acceptance_digest.add_string("metric_kind", acceptance_metric_kind);
    acceptance_digest.add_string("unit", acceptance_unit);
    acceptance_digest.add_double("metric_value", acceptance_metric_value);
    acceptance_digest.add_double("threshold", acceptance_threshold);
    acceptance_digest.add_string(
        "equilibrium_content_sha256", fixture.equilibrium_content_digest);
    fixture.acceptance_certificate_digest =
        "sha256:" + acceptance_digest.sha256_hex();

    fd::CanonicalDigestBuilder equilibrium_binding_digest(
        "modal_count_fixture.equilibrium_binding.v1");
    equilibrium_binding_digest.add_string("equilibrium_id", equilibrium_id);
    equilibrium_binding_digest.add_string("mesh_snapshot_id", mesh_snapshot_id);
    equilibrium_binding_digest.add_string("material_snapshot_id", material_snapshot_id);
    equilibrium_binding_digest.add_string("physics_snapshot_id", physics_snapshot_id);
    equilibrium_binding_digest.add_string("boundary_snapshot_id", boundary_snapshot_id);
    equilibrium_binding_digest.add_string("producer_run_id", producer_run_id);
    equilibrium_binding_digest.add_string(
        "equilibrium_content_sha256", fixture.equilibrium_content_digest);
    equilibrium_binding_digest.add_string(
        "acceptance_certificate_sha256", fixture.acceptance_certificate_digest);
    fixture.equilibrium_digest =
        "sha256:" + equilibrium_binding_digest.sha256_hex();

    fd::CanonicalDigestBuilder boundary_digest(
        "modal_count_fixture.boundary_gauge.v1");
    boundary_digest.add_string("boundary_kind", "robin");
    boundary_digest.add_u64("boundary_marker", 1u);
    boundary_digest.add_double("robin_beta_m_inv", 1.0);
    boundary_digest.add_string("gauge_policy", "none_robin_is_invertible");
    boundary_digest.add_string("mesh_topology", fixture.scalar_topology_fingerprint);
    add_digest_u32s(boundary_digest, "periodic_boundary_markers", fixture.periodic_boundary_markers);
    add_digest_u32s(boundary_digest, "facet_roles", fixture.facet_roles);
    add_digest_u32s(boundary_digest, "facet_markers", fixture.facet_markers);
    add_digest_u32s(boundary_digest, "scalar_reduced_node", fixture.scalar_classes);
    fixture.boundary_gauge_digest = "sha256:" + boundary_digest.sha256_hex();

    fd::CanonicalDigestBuilder bias_digest("modal_count_fixture.bias_field_sample.v1");
    bias_digest.add_string("sample_id", "bias-field-sample:native-count-fixture");
    bias_digest.add_string("equilibrium_digest", fixture.equilibrium_digest);
    bias_digest.add_double("prescribed_total_bias_a_per_m", bias_a_per_m);
    add_digest_doubles(bias_digest, "h_ext0_apm_xyz", fixture.descriptor_external);
    add_digest_doubles(bias_digest, "h_eff0_apm_xyz", fixture.h_eff);
    fixture.bias_field_sample_signature = "sha256:" + bias_digest.sha256_hex();

    constexpr std::uint32_t physical_terms =
        FULLMAG_FEM_MODAL_LINEARIZATION_TERM_FIELD |
        FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DEMAG;
    fd::CanonicalDigestBuilder field_digest("modal_count_fixture.field_term.v1");
    field_digest.add_u64("term_presence_mask", physical_terms);
    field_digest.add_double("uniform_saturation_magnetisation_a_per_m", saturation_a_per_m);
    add_digest_doubles(field_digest, "m0_unit_xyz", fixture.equilibrium);
    add_digest_doubles(field_digest, "h_ext0_apm_xyz", fixture.descriptor_external);
    add_digest_doubles(field_digest, "h_eff0_apm_xyz", fixture.h_eff);
    fixture.field_term_digest = "sha256:" + field_digest.sha256_hex();

    fd::CanonicalDigestBuilder demag_digest("modal_count_fixture.demag_term.v1");
    demag_digest.add_u64("term_presence_mask", physical_terms);
    demag_digest.add_string("demag_model", "floquet_airbox");
    demag_digest.add_string("mesh_topology", fixture.scalar_topology_fingerprint);
    demag_digest.add_string("boundary_gauge_digest", fixture.boundary_gauge_digest);
    demag_digest.add_double("uniform_saturation_magnetisation_a_per_m", saturation_a_per_m);
    add_digest_doubles(demag_digest, "h_demag0_apm_xyz", fixture.h_demag);
    add_digest_doubles(demag_digest, "phi0_a", fixture.phi0);
    fixture.demag_term_digest = "sha256:" + demag_digest.sha256_hex();

    fd::CanonicalDigestBuilder operator_digest("modal_count_fixture.operator_input.v1");
    operator_digest.add_u64("term_presence_mask", physical_terms);
    operator_digest.add_string("mesh_topology", fixture.scalar_topology_fingerprint);
    operator_digest.add_string("equilibrium_digest", fixture.equilibrium_digest);
    operator_digest.add_string("field_term_digest", fixture.field_term_digest);
    operator_digest.add_string("demag_term_digest", fixture.demag_term_digest);
    operator_digest.add_string("boundary_gauge_digest", fixture.boundary_gauge_digest);
    operator_digest.add_double("uniform_saturation_magnetisation_a_per_m", saturation_a_per_m);
    operator_digest.add_double("gamma0_m_per_a_s", gamma0_m_per_a_s);
    operator_digest.add_double("mu0_T_m_A", mu0_t_m_a);
    operator_digest.add_double("robin_beta_m_inv", 1.0);
    add_digest_doubles(operator_digest, "alpha_per_node", fixture.descriptor_alpha);
    add_digest_doubles(operator_digest, "tangent_frame_xyz", fixture.descriptor_frames);
    for (double value : fixture.k_vector) {
        operator_digest.add_double("floquet_k_rad_per_m", value);
    }
    for (const auto &pair : fixture.native_pairs) {
        operator_digest.add_u64("floquet_pair_node_a", pair.node_a);
        operator_digest.add_u64("floquet_pair_node_b", pair.node_b);
        for (double value : pair.translation_m) {
            operator_digest.add_double("floquet_pair_translation_m", value);
        }
    }
    fixture.operator_input_digest = "sha256:" + operator_digest.sha256_hex();

    std::vector<double> m0_x(magnetic_node_count, 0.0);
    std::vector<double> m0_y(magnetic_node_count, 0.0);
    std::vector<double> m0_z(magnetic_node_count, 0.0);
    std::vector<double> h_eff_x(magnetic_node_count, 0.0);
    std::vector<double> h_eff_y(magnetic_node_count, 0.0);
    std::vector<double> h_eff_z(magnetic_node_count, 0.0);
    std::vector<double> h_demag_x(magnetic_node_count, 0.0);
    std::vector<double> h_demag_y(magnetic_node_count, 0.0);
    std::vector<double> h_demag_z(magnetic_node_count, 0.0);
    for (std::size_t node = 0u; node < magnetic_node_count; ++node) {
        const std::size_t source = 3u * node;
        m0_x[node] = fixture.equilibrium[source];
        m0_y[node] = fixture.equilibrium[source + 1u];
        m0_z[node] = fixture.equilibrium[source + 2u];
        h_eff_x[node] = fixture.h_eff[source];
        h_eff_y[node] = fixture.h_eff[source + 1u];
        h_eff_z[node] = fixture.h_eff[source + 2u];
        h_demag_x[node] = fixture.h_demag[source];
        h_demag_y[node] = fixture.h_demag[source + 1u];
        h_demag_z[node] = fixture.h_demag[source + 2u];
    }

    fd::EquilibriumArtifactDescriptor artifact{};
    artifact.equilibrium_id = equilibrium_id;
    artifact.mesh_snapshot_id = mesh_snapshot_id;
    artifact.material_snapshot_id = material_snapshot_id;
    artifact.physics_snapshot_id = physics_snapshot_id;
    artifact.boundary_snapshot_id = boundary_snapshot_id;
    artifact.producer_run_id = producer_run_id;
    artifact.content_sha256 = fixture.equilibrium_content_digest.c_str();
    artifact.m0_unit = {m0_x.data(), m0_y.data(), m0_z.data(), magnetic_node_count};
    artifact.h_eff0_a_per_m = {
        h_eff_x.data(), h_eff_y.data(), h_eff_z.data(), magnetic_node_count};
    artifact.h_demag0_a_per_m = {
        h_demag_x.data(), h_demag_y.data(), h_demag_z.data(), magnetic_node_count};
    artifact.phi0 = fixture.phi0.data();
    artifact.tangent_lumped_mass = magnetic_lumped_mass.data();
    artifact.magnetic_node_count = magnetic_node_count;
    artifact.airbox_node_count = node_count;
    artifact.tangent_lumped_mass_count = magnetic_lumped_mass.size();
    artifact.accepted_for_linearization = true;
    artifact.acceptance = {
        acceptance_criterion,
        acceptance_metric_kind,
        acceptance_unit,
        acceptance_metric_value,
        acceptance_threshold,
        fixture.acceptance_certificate_digest.c_str()};
    artifact.demag_model = "floquet_airbox";
    fd::LinearizationBuildOptions build_options{};
    build_options.m0_norm_tolerance = fixture.payload.m0_norm_tolerance;
    build_options.allow_m0_renormalization = false;
    fd::LinearizationStateNative linearization_state{};
    fd::LinearizationDiagnostics linearization_diagnostics{};
    const fd::FrequencyDomainStatus linearization_status =
        fd::build_linearization_state_from_equilibrium(
            artifact,
            build_options,
            linearization_state,
            linearization_diagnostics);
    if (linearization_status != fd::FrequencyDomainStatus::ok) {
        std::fprintf(stderr,
                     "FAIL: native count linearization state: reject=%s error=%s\n",
                     linearization_diagnostics.reject_reason,
                     linearization_diagnostics.error_message);
    }
    check(linearization_status == fd::FrequencyDomainStatus::ok &&
              linearization_state.tangent_frames.size() == magnetic_node_count,
          "canonical linearization builder accepts the owner-produced static state");
    for (std::size_t node = 0u; node < magnetic_node_count; ++node) {
        const auto &frame = linearization_state.tangent_frames[node];
        check(std::abs(frame.e1[0] - 1.0) <= 1.0e-14 &&
                  std::abs(frame.e1[1]) <= 1.0e-14 &&
                  std::abs(frame.e1[2]) <= 1.0e-14 &&
                  std::abs(frame.e2[0]) <= 1.0e-14 &&
                  std::abs(frame.e2[1] - 1.0) <= 1.0e-14 &&
                  std::abs(frame.e2[2]) <= 1.0e-14,
              "native m0=z tangent basis is e1=x and e2=y");
        for (std::size_t axis = 0u; axis < 3u; ++axis) {
            fixture.descriptor_frames[6u * node + axis] = frame.e1[axis];
            fixture.descriptor_frames[6u * node + 3u + axis] = frame.e2[axis];
        }
    }
    fixture.linearization_state_digest =
        linearization_state.linearization_signature_hash;
    fixture.reference_frequency_hz =
        gamma0_m_per_a_s * bias_a_per_m / (2.0 * 3.14159265358979323846);

    fixture.descriptor.linearization_state_digest =
        fixture.linearization_state_digest.c_str();
    fixture.descriptor.equilibrium_digest = fixture.equilibrium_digest.c_str();
    fixture.descriptor.operator_input_digest = fixture.operator_input_digest.c_str();
    fixture.descriptor.term_presence_mask = physical_terms;
    fixture.descriptor.field_term_digest = fixture.field_term_digest.c_str();
    fixture.descriptor.demag_term_digest = fixture.demag_term_digest.c_str();
    fixture.descriptor.demag_provider_signature =
        fixture.operator_input_digest.c_str();
    fixture.descriptor.uniform_saturation_magnetisation_a_per_m = saturation_a_per_m;
    std::fill(fixture.descriptor_alpha.begin(), fixture.descriptor_alpha.end(), 0.0);

    fixture.payload.magnetic_a_qq_csr = FullmagFemCsrMatrixView{};
    fixture.payload.equilibrium_digest = fixture.equilibrium_digest.c_str();
    fixture.payload.mesh_certificate_digest = fixture.canonical_preimage_digest.c_str();
    fixture.payload.linearization_state_digest =
        fixture.linearization_state_digest.c_str();
    fixture.payload.equilibrium_content_sha256 =
        fixture.equilibrium_content_digest.c_str();
    fixture.payload.boundary_gauge_digest = fixture.boundary_gauge_digest.c_str();
    fixture.payload.bias_field_sample_signature =
        fixture.bias_field_sample_signature.c_str();
    fixture.payload.acceptance_criterion = acceptance_criterion;
    fixture.payload.acceptance_metric_kind = acceptance_metric_kind;
    fixture.payload.acceptance_unit = acceptance_unit;
    fixture.payload.acceptance_metric_value = acceptance_metric_value;
    fixture.payload.acceptance_threshold = acceptance_threshold;
    fixture.payload.acceptance_certificate_sha256 =
        fixture.acceptance_certificate_digest.c_str();
    fixture.p2_interactions_ext = FullmagFemModalInteractionsExtensionV1{};
    fixture.p2_interactions_ext.abi_version =
        FULLMAG_FEM_MODAL_INTERACTIONS_EXTENSION_V1_ABI_VERSION;
    fixture.p2_interactions_ext.struct_size =
        static_cast<std::uint32_t>(sizeof(FullmagFemModalInteractionsExtensionV1));
    fixture.p2_interactions_ext.flags =
        FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_POTENTIAL_ORDER_P2;
    fixture.payload.interactions_extension = &fixture.p2_interactions_ext;
}

void verify_native_count_fixture_composed_operator(
    const FloquetContourSharedDomainFixture &fixture)
{
    fd::PoissonAirboxSharedDomainAssemblyResult assembled{};
    fd::FloquetAirboxDynamicDemagKResult dynamic_demag{};
    const fd::FrequencyDomainStatus status =
        fd::assemble_poisson_airbox_shared_domain_payload(
            fixture.payload,
            &assembled,
            fixture.native_pairs.data(),
            fixture.native_pairs.size(),
            &fixture.k_vector,
            &dynamic_demag,
            true);
    if (status != fd::FrequencyDomainStatus::ok) {
        std::fprintf(stderr,
                     "FAIL: physical count shared-domain assembly: %s; demag: %s\n",
                     assembled.error_message,
                     dynamic_demag.diagnostics.error_message);
    }
    check(status == fd::FrequencyDomainStatus::ok &&
              assembled.floquet_sparse_operator_ready &&
              dynamic_demag.diagnostics.potential_solve_certified &&
              dynamic_demag.reconstruction.gauge_policy ==
                  fd::FloquetDynamicDemagKGaugePolicy::require_invertible,
          "physical count oracle uses the native composed shared-domain and Schur owners");
    check(std::strcmp(assembled.boundary_kind, "poisson_robin") == 0 &&
              std::strcmp(assembled.gauge_policy, "none") == 0 &&
              assembled.floquet_full_field_blocks.scalar_robin_coefficient != nullptr,
          "dynamic k0 and Floquet blocks retain the same ungauged Robin form as static phi0");

    const CanonicalFixturePartition payload_partition =
        canonical_fixture_partition(fixture.scalar_classes);
    const std::size_t scalar_class_count =
        fixture.static_scalar_class_representatives.size();
    const std::size_t reduced_phi_count =
        static_cast<std::size_t>(fixture.static_reduced_phi_dof_count);
    check(assembled.potential_order == 2u &&
              payload_partition.class_representatives ==
                  fixture.static_scalar_class_representatives &&
              reduced_phi_count > scalar_class_count &&
              assembled.p.row_count == reduced_phi_count &&
              assembled.p.column_count == reduced_phi_count &&
              fixture.static_reduced_poisson_matrix.size() ==
                  reduced_phi_count * reduced_phi_count,
          "static and shared-domain Poisson owners use the same canonical P2 periodic scalar partition");
    const std::vector<double> shared_p = dense_real_csr(assembled.p);
    check(shared_p.size() == reduced_phi_count * reduced_phi_count,
          "shared-domain Poisson block is valid CSR on the reduced P2 scalar classes");
    const auto payload_raw_index = [&](std::size_t canonical_idx) -> std::size_t {
        return canonical_idx < scalar_class_count
            ? static_cast<std::size_t>(payload_partition.raw_class_ids_by_canonical[canonical_idx])
            : canonical_idx;
    };
    double poisson_scale = 0.0;
    double poisson_error = 0.0;
    for (std::size_t row = 0u; row < reduced_phi_count; ++row) {
        const std::size_t raw_row = payload_raw_index(row);
        for (std::size_t column = 0u; column < reduced_phi_count; ++column) {
            const std::size_t raw_column = payload_raw_index(column);
            const double actual = shared_p[
                raw_row * reduced_phi_count + raw_column];
            const double expected =
                fixture.static_reduced_poisson_matrix[row * reduced_phi_count + column];
            poisson_scale = std::max(poisson_scale, std::abs(expected));
            poisson_error = std::max(poisson_error, std::abs(actual - expected));
        }
    }
    if (!(poisson_scale > 0.0 && poisson_error <= 1.0e-10 * poisson_scale)) {
        std::fprintf(stderr,
                     "count Poisson mismatch: reduced_phi=%zu scale=%.17g max_error=%.17g "
                     "static_scalar_order=%d static_beta=%.17g marker=1 "
                     "dynamic_boundary=%s dynamic_gauge=%s\n",
                     reduced_phi_count, poisson_scale, poisson_error,
                     fixture.static_scalar_order, fixture.static_robin_beta,
                     assembled.boundary_kind, assembled.gauge_policy);
    }
    check(poisson_scale > 0.0 && poisson_error <= 1.0e-10 * poisson_scale,
          "native static and dynamic k0 Poisson owners assemble the same P2 Robin weak form and gauge");
    double poisson_minimum = 0.0;
    double poisson_eigen_scale = 0.0;
    double poisson_asymmetry = 0.0;
    check(symmetric_min_eigenvalue(
              shared_p,
              reduced_phi_count,
              poisson_minimum,
              poisson_eigen_scale,
              poisson_asymmetry) &&
              poisson_asymmetry <= 1.0e-10 * poisson_eigen_scale &&
              poisson_minimum > 0.0,
          "positive Robin boundary removes the periodic P2 Poisson constant nullspace without a pin");

    const auto &positive_mass = assembled.floquet_positive_tangent_mass;
    const std::size_t q_dimension = static_cast<std::size_t>(positive_mass.row_count);
    const std::size_t real_dimension = 2u * q_dimension;
    const std::vector<double> mass_real_split =
        complex_csr_to_real_split(positive_mass);
    const std::vector<double> &demag_real_split = dynamic_demag.real_split_row_major;
    check(q_dimension == 2u * fixture.magnetic_reduced_node_count &&
              real_dimension * real_dimension == demag_real_split.size() &&
              mass_real_split.size() == demag_real_split.size() &&
              assembled.floquet_a_qq.row_count == q_dimension &&
              assembled.floquet_b_qq.row_count == q_dimension,
          "composed Schur, geometric mass, FIELD, and gyrotropic blocks share one reduced basis");

    double mass_minimum = 0.0;
    double mass_scale = 0.0;
    double mass_asymmetry = 0.0;
    check(symmetric_min_eigenvalue(
              mass_real_split,
              real_dimension,
              mass_minimum,
              mass_scale,
              mass_asymmetry) &&
              mass_scale > 0.0 && mass_asymmetry <= 1.0e-10 * mass_scale &&
              mass_minimum > 0.0,
          "composed phase-reduced geometric tangent mass is positive definite");

    double demag_minimum = 0.0;
    double demag_scale = 0.0;
    double demag_asymmetry = 0.0;
    check(symmetric_min_eigenvalue(
              demag_real_split,
              real_dimension,
              demag_minimum,
              demag_scale,
              demag_asymmetry) &&
              demag_scale > 0.0 && demag_asymmetry <= 1.0e-8 * demag_scale &&
              demag_minimum >= -1.0e-8 * demag_scale,
          "native dynamic-demag Schur block is a positive semidefinite energy contribution");
    constexpr double mu0_t_m_a = 4.0e-7 * 3.14159265358979323846;
    constexpr double saturation_a_per_m = 2.0;
    const double upper_coefficient =
        mu0_t_m_a * saturation_a_per_m * saturation_a_per_m;
    std::vector<double> upper_minus_demag(mass_real_split.size(), 0.0);
    for (std::size_t entry = 0u; entry < mass_real_split.size(); ++entry) {
        upper_minus_demag[entry] =
            upper_coefficient * mass_real_split[entry] - demag_real_split[entry];
    }
    double upper_minimum = 0.0;
    double upper_scale = 0.0;
    double upper_asymmetry = 0.0;
    check(symmetric_min_eigenvalue(
              upper_minus_demag,
              real_dimension,
              upper_minimum,
              upper_scale,
              upper_asymmetry) &&
              upper_scale > 0.0 && upper_asymmetry <= 1.0e-8 * upper_scale &&
              upper_minimum >= -1.0e-8 * upper_scale,
          "native Schur block obeys D <= mu0 Ms^2 times the composed geometric mass");

    constexpr double bias_a_per_m = 100.0;
    constexpr double gamma0_m_per_a_s = 3.0;
    const double field_curvature =
        mu0_t_m_a * saturation_a_per_m * bias_a_per_m;
    const double gyrotropic_scale =
        mu0_t_m_a * saturation_a_per_m / gamma0_m_per_a_s;
    double field_error = 0.0;
    double field_scale = 0.0;
    double gyrotropic_error = 0.0;
    double gyrotropic_matrix_scale = 0.0;
    for (std::size_t row = 0u; row < q_dimension; ++row) {
        for (std::size_t column = 0u; column < q_dimension; ++column) {
            const std::complex<double> mass_entry =
                complex_csr_value(positive_mass, row, column);
            const std::complex<double> expected_field =
                field_curvature * mass_entry;
            const std::complex<double> actual_field =
                complex_csr_value(assembled.floquet_a_qq, row, column);
            field_error = std::max(field_error,
                                   std::abs(actual_field - expected_field));
            field_scale = std::max(field_scale, std::abs(expected_field));

            const std::size_t column_component = column % 2u;
            std::complex<double> expected_gyro{};
            for (std::size_t inner_component = 0u;
                 inner_component < 2u;
                 ++inner_component) {
                double rotation = 0.0;
                if (inner_component == 0u && column_component == 1u) {
                    rotation = 1.0;
                } else if (inner_component == 1u && column_component == 0u) {
                    rotation = -1.0;
                }
                expected_gyro += gyrotropic_scale * rotation * complex_csr_value(
                    positive_mass,
                    row,
                    (column / 2u) * 2u + inner_component);
            }
            const std::complex<double> actual_gyro =
                complex_csr_value(assembled.floquet_b_qq, row, column);
            gyrotropic_error = std::max(
                gyrotropic_error,
                std::abs(actual_gyro - expected_gyro));
            gyrotropic_matrix_scale = std::max(
                gyrotropic_matrix_scale,
                std::abs(expected_gyro));
        }
    }
    check(field_scale > 0.0 && field_error <= 1.0e-10 * field_scale,
          "native FIELD block matches the independent mu0 Ms H0 geometric-mass baseline");
    check(gyrotropic_matrix_scale > 0.0 &&
              gyrotropic_error <= 1.0e-10 * gyrotropic_matrix_scale,
          "native zero-damping gyrotropic block matches mu0 Ms/gamma0 times M_T J");
    const double upper_frequency_hz =
        gamma0_m_per_a_s * (bias_a_per_m + saturation_a_per_m) /
        (2.0 * 3.14159265358979323846);
    check(fixture.reference_frequency_hz > 0.0 &&
              upper_frequency_hz > fixture.reference_frequency_hz,
          "independent positive Kittel baseline and demag energetic frequency bound are ordered");
}

FullmagFemModalEigenRequest make_floquet_contour_request(
    const FloquetContourSharedDomainFixture &fixture,
    const double *stiffness,
    const double *gyrotropic,
    std::uint64_t tangent_dof_count = 0u)
{
    FullmagFemModalEigenRequest request = base_request();
    request.target_kind = "frequency_window";
    request.frequency_min_hz = 0.01;
    request.frequency_max_hz = 1.0;
    request.requested_mode_count = 1;
    request.residual_tolerance = 1.0e-10;
    request.eigensolver_family = 2;
    request.completeness_policy = 1;
    request.execution_target = FULLMAG_FEM_MODAL_EXECUTION_PRODUCTION_CPU;
    const bool has_dense_descriptor =
        stiffness != nullptr && gyrotropic != nullptr;
    request.mfem_operator_enabled = has_dense_descriptor ? 1 : 0;
    request.mfem_tangent_dof_count =
        has_dense_descriptor ? tangent_dof_count : 0u;
    request.mfem_stiffness_matrix_row_major = stiffness;
    request.mfem_gyrotropic_matrix_row_major = gyrotropic;
    request.operator_request.include_demag = 1;
    request.operator_request.demag_realization = "floquet_airbox";
    request.operator_request.spin_wave_bc_kind = "floquet";
    request.operator_request.operator_diagnostics_json = has_dense_descriptor
        ? "{\"operator_family\":\"mfem_linearized_llg\","
          "\"payload_kind\":\"bloch_floquet_tangent_operator\"}"
        : "{\"operator_family\":\"mfem_linearized_llg\","
          "\"payload_kind\":\"certified_shared_domain\"}";
    request.has_floquet_k_vector = 1;
    request.floquet_k_vector_rad_per_m[0] = fixture.k_vector[0];
    request.floquet_k_vector_rad_per_m[1] = fixture.k_vector[1];
    request.floquet_k_vector_rad_per_m[2] = fixture.k_vector[2];
    request.phase_convention = FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T;
    request.mfem_floquet_periodic_pairs = fixture.c_pairs.data();
    request.mfem_floquet_periodic_pair_count = fixture.c_pairs.size();
    request.poisson_airbox_periodic_mesh_certificate_schema =
        fixture.payload.mesh_certificate_schema;
    request.poisson_airbox_magnetic_pair_count = fixture.payload.magnetic_pair_count;
    request.poisson_airbox_airbox_pair_count = fixture.payload.airbox_pair_count;
    request.shared_domain_payload = &fixture.payload;
    request.mesh_generation_identity = fixture.payload.mesh_generation_identity;
    request.canonical_preimage_sha256 = fixture.payload.canonical_preimage_sha256;
    return request;
}

#endif

void modal_shared_domain_provider_failure_status_is_consistent()
{
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
    FloquetContourSharedDomainFixture fixture{};
    fixture.initialize();
    fixture.descriptor.term_presence_mask =
        FULLMAG_FEM_MODAL_LINEARIZATION_TERM_FIELD;
    fixture.descriptor.field_term_digest =
        fixture.descriptor.linearization_state_digest;

    CsrOwned magnetic_stiffness{};
    // Keep a positive synthetic total A_qq in the minimal payload so the
    // shared-domain sparse Floquet pencil has a spectrum. The descriptor
    // advertises its supplied collinear static field but no Ku/anisotropy
    // term; the production owner separately assembles geometric tangent mass
    // from this mesh and its periodic classes.
    magnetic_stiffness.rows = 10u;
    magnetic_stiffness.columns = 10u;
    magnetic_stiffness.row_offsets.push_back(0u);
    for (std::uint32_t row = 0u; row < 10u; ++row) {
        magnetic_stiffness.column_indices.push_back(row);
        magnetic_stiffness.values.push_back(1.0);
        magnetic_stiffness.row_offsets.push_back(
            static_cast<std::uint32_t>(magnetic_stiffness.values.size()));
    }
    fixture.payload.magnetic_a_qq_csr = magnetic_stiffness.view();

    // DMI without interactions_extension v1 passes descriptor validation when
    // valid legacy DMI spans are supplied, and fails closed as unavailable.
    fullmag_fem_frequency_domain_dmi_element legacy_dmi_element{};
    legacy_dmi_element.node_indices[0] = 0u;
    legacy_dmi_element.node_indices[1] = 1u;
    legacy_dmi_element.node_indices[2] = 2u;
    legacy_dmi_element.node_indices[3] = 3u;
    legacy_dmi_element.weight = 1.0;
    legacy_dmi_element.d = 1.0e-3;
    legacy_dmi_element.normal[2] = 1.0;
    const std::vector<double> legacy_dmi_lumped_mass(fixture.nodes.size() / 3u, 1.0);
    fixture.descriptor.term_presence_mask |=
        FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DMI;
    fixture.descriptor.dmi_term_digest =
        fixture.descriptor.linearization_state_digest;
    fixture.descriptor.dmi_elements = &legacy_dmi_element;
    fixture.descriptor.dmi_element_count = 1u;
    fixture.descriptor.dmi_lumped_mass = legacy_dmi_lumped_mass.data();
    fixture.descriptor.dmi_lumped_mass_count = legacy_dmi_lumped_mass.size();
    fixture.descriptor.dmi_uniform_ms = 8.0e5;

    constexpr std::array<double, 16> stiffness{{
        1.0, 0.0, 0.0, 0.0,
        0.0, 1.0, 0.0, 0.0,
        0.0, 0.0, 1.0, 0.0,
        0.0, 0.0, 0.0, 1.0,
    }};
    constexpr std::array<double, 16> gyrotropic{{
        0.0, -1.0, 0.0, 0.0,
        1.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, -1.0,
        0.0, 0.0, 1.0, 0.0,
    }};
    FullmagFemModalEigenRequest sparse_provider_failure_request =
        make_floquet_contour_request(fixture, nullptr, nullptr);
    sparse_provider_failure_request.target_kind = "nearest_frequency";
    sparse_provider_failure_request.target_frequency_hz = 0.16;
    sparse_provider_failure_request.frequency_min_hz = 0.0;
    sparse_provider_failure_request.frequency_max_hz = 0.0;
    sparse_provider_failure_request.eigensolver_family = 1;
    sparse_provider_failure_request.mfem_operator_enabled = 0;
    sparse_provider_failure_request.mfem_tangent_dof_count = 0u;
    sparse_provider_failure_request.mfem_stiffness_matrix_row_major = nullptr;
    sparse_provider_failure_request.mfem_gyrotropic_matrix_row_major = nullptr;
    FullmagFemFrequencyDomainResult result =
        fullmag_fem_modal_eigen_solve(&sparse_provider_failure_request);
    check(result.status == FULLMAG_FEM_FD_UNAVAILABLE &&
              contains(result.diagnostics_json,
                       "\"reason\":\"floquet_shared_domain_sparse_assembly_failed\""),
          "C ABI sparse shared-domain provider propagates its unsupported-term status");
    check(contains(result.diagnostics_json,
                   "\"schema_version\":\"frequency_domain_contract_diagnostics.v1\","
                   "\"study_product\":\"modal_eigen\",\"status\":\"unavailable\"") &&
              contains(result.result_json,
                       "\"schema_version\":\"frequency_domain_contract_result.v1\","
                       "\"study_product\":\"modal_eigen\",\"status\":\"unavailable\""),
          "C ABI sparse provider failure serializes matching diagnostics and result statuses");
    fullmag_fem_frequency_domain_result_destroy(&result);

    FullmagFemModalEigenRequest dense_provider_failure_request =
        make_floquet_contour_request(
            fixture, stiffness.data(), gyrotropic.data(), 4u);
    dense_provider_failure_request.target_kind = "nearest_frequency";
    dense_provider_failure_request.target_frequency_hz = 0.16;
    dense_provider_failure_request.frequency_min_hz = 0.0;
    dense_provider_failure_request.frequency_max_hz = 0.0;
    dense_provider_failure_request.eigensolver_family = 1;
    result = fullmag_fem_modal_eigen_solve(&dense_provider_failure_request);
    check(result.status == FULLMAG_FEM_FD_UNAVAILABLE &&
              contains(result.diagnostics_json,
                       "\"reason\":\"floquet_airbox_dynamic_demag_k_assembly_failed\""),
          "C ABI dense shared-domain provider propagates its unsupported-term status");
    check(contains(result.diagnostics_json,
                   "\"schema_version\":\"frequency_domain_contract_diagnostics.v1\","
                   "\"study_product\":\"modal_eigen\",\"status\":\"unavailable\"") &&
              contains(result.result_json,
                       "\"schema_version\":\"frequency_domain_contract_result.v1\","
                       "\"study_product\":\"modal_eigen\",\"status\":\"unavailable\""),
          "C ABI dense provider failure serializes matching diagnostics and result statuses");
    fullmag_fem_frequency_domain_result_destroy(&result);
    std::printf("PASS: modal_shared_domain_provider_failure_status_contract\n");
#else
    std::printf("SKIP: modal_shared_domain_provider_failure_status_requires_mfem_slepc\n");
#endif
}

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
void initialize_floquet_original_descriptor_fixture(
    FloquetContourSharedDomainFixture &fixture,
    CsrOwned &magnetic_stiffness)
{
    fixture.initialize();
    fixture.descriptor.term_presence_mask =
        FULLMAG_FEM_MODAL_LINEARIZATION_TERM_FIELD;
    fixture.descriptor.field_term_digest =
        fixture.descriptor.linearization_state_digest;
    // Keep a positive synthetic total A_qq in the minimal payload so the
    // shared-domain sparse Floquet pencil has a spectrum. The descriptor
    // advertises its supplied collinear static field but no Ku/anisotropy
    // term; the production owner separately assembles geometric tangent mass
    // from this mesh and its periodic classes.
    magnetic_stiffness.rows = 10u;
    magnetic_stiffness.columns = 10u;
    magnetic_stiffness.row_offsets.push_back(0u);
    for (std::uint32_t row = 0u; row < 10u; ++row) {
        magnetic_stiffness.column_indices.push_back(row);
        magnetic_stiffness.values.push_back(1.0);
        magnetic_stiffness.row_offsets.push_back(
            static_cast<std::uint32_t>(magnetic_stiffness.values.size()));
    }
    fixture.payload.magnetic_a_qq_csr = magnetic_stiffness.view();
}

void check_shared_domain_damping_unavailable(
    const FullmagFemFrequencyDomainResult &result,
    std::uint32_t expected_execution_target,
    const char *route)
{
    char message[256]{};
    std::snprintf(message, sizeof(message), "%s Include returns unavailable", route);
    check(result.status == FULLMAG_FEM_FD_UNAVAILABLE, message);
    std::snprintf(
        message, sizeof(message),
        "%s reports the exact damping-unavailable reason", route);
    check(contains(result.diagnostics_json,
                   "\"reason\":\"shared_domain_exact_damping_unavailable\""),
          message);
    std::snprintf(
        message, sizeof(message), "%s diagnostics remain incomplete", route);
    check(contains(result.diagnostics_json, "\"complete\":false"), message);
    std::snprintf(message, sizeof(message), "%s accepts no modes", route);
    check(result.mode_count == 0u, message);
    std::snprintf(
        message, sizeof(message),
        "%s preserves the requested execution target", route);
    check(result.resolved_execution_target == expected_execution_target, message);
    std::snprintf(message, sizeof(message), "%s reports no execution fallback", route);
    check(result.resolved_fallback_state == 0u &&
              contains(result.resolved_fallback_reason, "none"),
          message);
}

void modal_shared_domain_damping_policy_fails_before_all_aliases()
{
    FloquetContourSharedDomainFixture fixture{};
    CsrOwned magnetic_stiffness{};
    initialize_floquet_original_descriptor_fixture(fixture, magnetic_stiffness);

    constexpr std::array<double, 16> dense_stiffness{{
        1.0, 0.0, 0.0, 0.0,
        0.0, 1.0, 0.0, 0.0,
        0.0, 0.0, 1.0, 0.0,
        0.0, 0.0, 0.0, 1.0,
    }};
    constexpr std::array<double, 16> dense_gyrotropic{{
        0.0, -1.0, 0.0, 0.0,
        1.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, -1.0,
        0.0, 0.0, 1.0, 0.0,
    }};

    fixture.payload.magnetic_a_qq_csr = magnetic_stiffness.view();

    // DMI without interactions_extension v1 passes descriptor validation when
    // valid legacy DMI spans are supplied, and fails closed as unavailable.
    fullmag_fem_frequency_domain_dmi_element legacy_dmi_element{};
    legacy_dmi_element.node_indices[0] = 0u;
    legacy_dmi_element.node_indices[1] = 1u;
    legacy_dmi_element.node_indices[2] = 2u;
    legacy_dmi_element.node_indices[3] = 3u;
    legacy_dmi_element.weight = 1.0;
    legacy_dmi_element.d = 1.0e-3;
    legacy_dmi_element.normal[2] = 1.0;
    const std::vector<double> legacy_dmi_lumped_mass(fixture.nodes.size() / 3u, 1.0);
    fixture.descriptor.term_presence_mask |=
        FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DMI;
    fixture.descriptor.dmi_term_digest =
        fixture.descriptor.linearization_state_digest;
    fixture.descriptor.dmi_elements = &legacy_dmi_element;
    fixture.descriptor.dmi_element_count = 1u;
    fixture.descriptor.dmi_lumped_mass = legacy_dmi_lumped_mass.data();
    fixture.descriptor.dmi_lumped_mass_count = legacy_dmi_lumped_mass.size();
    fixture.descriptor.dmi_uniform_ms = 8.0e5;
    FullmagFemModalEigenRequest shared_legacy_request =
        make_floquet_contour_request(fixture, nullptr, nullptr);
    shared_legacy_request.target_kind = "nearest_frequency";
    shared_legacy_request.target_frequency_hz = 0.16;
    shared_legacy_request.frequency_min_hz = 0.0;
    shared_legacy_request.frequency_max_hz = 0.0;
    shared_legacy_request.eigensolver_family = 1;
    FullmagFemFrequencyDomainResult shared_legacy_result =
        fullmag_fem_modal_eigen_solve(&shared_legacy_request);
    FullmagFemModalEigenRequest shared_ignore_request = shared_legacy_request;
    shared_ignore_request.operator_request.damping_policy = "ignore";
    FullmagFemFrequencyDomainResult shared_ignore_result =
        fullmag_fem_modal_eigen_solve(&shared_ignore_request);
    check(shared_legacy_result.status == FULLMAG_FEM_FD_UNAVAILABLE &&
              shared_ignore_result.status == shared_legacy_result.status &&
              shared_ignore_result.mode_count == shared_legacy_result.mode_count &&
              shared_legacy_result.diagnostics_json != nullptr &&
              shared_ignore_result.diagnostics_json != nullptr &&
              std::strcmp(shared_legacy_result.diagnostics_json,
                          shared_ignore_result.diagnostics_json) == 0 &&
              shared_legacy_result.result_json != nullptr &&
              shared_ignore_result.result_json != nullptr &&
              std::strcmp(shared_legacy_result.result_json,
                          shared_ignore_result.result_json) == 0,
          "null and explicit Ignore preserve the same shared-domain provider outcome");
    check(contains(shared_legacy_result.diagnostics_json,
                   "\"reason\":\"floquet_shared_domain_sparse_assembly_failed\""),
          "shared-domain Ignore comparison reaches the expected unsupported-term provider result");
    fullmag_fem_frequency_domain_result_destroy(&shared_legacy_result);
    fullmag_fem_frequency_domain_result_destroy(&shared_ignore_result);
    fixture.descriptor.term_presence_mask =
        FULLMAG_FEM_MODAL_LINEARIZATION_TERM_FIELD;
    fixture.descriptor.dmi_term_digest = nullptr;
    fixture.descriptor.dmi_elements = nullptr;
    fixture.descriptor.dmi_element_count = 0u;
    fixture.descriptor.dmi_lumped_mass = nullptr;
    fixture.descriptor.dmi_lumped_mass_count = 0u;
    fixture.descriptor.dmi_uniform_ms = 0.0;

    // C-2: Exact damping on CPU shared-domain operators is now admitted (not
    // rejected as unavailable), while GPU cuDSS without the first-order
    // perturbative flag remains fail-closed unavailable.
    {
        FullmagFemModalEigenRequest k0_request =
            make_floquet_contour_request(fixture, nullptr, nullptr);
        k0_request.floquet_k_vector_rad_per_m[0] = 0.0;
        k0_request.floquet_k_vector_rad_per_m[1] = 0.0;
        k0_request.floquet_k_vector_rad_per_m[2] = 0.0;
        k0_request.operator_request.alpha = 0.025;
        k0_request.operator_request.damping_policy = "include";
        FullmagFemFrequencyDomainResult k0_result =
            fullmag_fem_modal_eigen_solve(&k0_request);
        check(k0_result.status != FULLMAG_FEM_FD_UNAVAILABLE &&
                  !contains(k0_result.diagnostics_json,
                            "\"reason\":\"shared_domain_exact_damping_unavailable\""),
              "CPU K0 shared-domain Include damping is admitted");
        fullmag_fem_frequency_domain_result_destroy(&k0_result);

        FullmagFemModalEigenRequest sparse_request =
            make_floquet_contour_request(fixture, nullptr, nullptr);
        sparse_request.target_kind = "nearest_frequency";
        sparse_request.target_frequency_hz = 0.16;
        sparse_request.frequency_min_hz = 0.0;
        sparse_request.frequency_max_hz = 0.0;
        sparse_request.eigensolver_family = 1;
        sparse_request.operator_request.alpha = 0.025;
        sparse_request.operator_request.damping_policy = "include";
        FullmagFemFrequencyDomainResult sparse_result =
            fullmag_fem_modal_eigen_solve(&sparse_request);
        check(sparse_result.status != FULLMAG_FEM_FD_UNAVAILABLE &&
                  !contains(sparse_result.diagnostics_json,
                            "\"reason\":\"shared_domain_exact_damping_unavailable\""),
              "CPU Floquet sparse shared-domain Include damping is admitted");
        fullmag_fem_frequency_domain_result_destroy(&sparse_result);

        // Phase 3 E2E #2: C ABI api.cpp must accept new ABI v6 term flags
        // (TERM_SURFACE_ANISOTROPY | TERM_IEC | TERM_DAMPING) and interactions_extension
        // DMI/anisotropy terms without rejecting with linearization_descriptor_*_invalid.
        FullmagFemModalInteractionsExtensionV1 ext_v6{};
        ext_v6.abi_version = FULLMAG_FEM_MODAL_INTERACTIONS_EXTENSION_V1_ABI_VERSION;
        ext_v6.struct_size = sizeof(ext_v6);
        ext_v6.schema_version = FULLMAG_FEM_MODAL_INTERACTIONS_EXTENSION_V1_SCHEMA;
        ext_v6.uniform_kc1_j_per_m3 = 2.0e4;
        ext_v6.cubic_axis1_xyz[0] = 1.0;
        ext_v6.cubic_axis2_xyz[1] = 1.0;
        ext_v6.uniform_interfacial_dmi_j_per_m2 = 1.5e-3;
        ext_v6.dmi_interface_normal_xyz[2] = 1.0;
        ext_v6.surface_anisotropy_ks_j_per_m2 = 1.0e-4;
        ext_v6.surface_anisotropy_axis_xyz[2] = 1.0;

        FullmagFemModalLinearizationDescriptor v6_desc = fixture.descriptor;
        v6_desc.term_presence_mask =
            FULLMAG_FEM_MODAL_LINEARIZATION_TERM_FIELD |
            FULLMAG_FEM_MODAL_LINEARIZATION_TERM_ANISOTROPY |
            FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DMI |
            FULLMAG_FEM_MODAL_LINEARIZATION_TERM_SURFACE_ANISOTROPY |
            FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DAMPING;
        v6_desc.anisotropy_term_digest = v6_desc.linearization_state_digest;
        v6_desc.dmi_term_digest = v6_desc.linearization_state_digest;
        v6_desc.uniaxial_axis_xyz = nullptr;
        v6_desc.uniaxial_axis_xyz_count = 0u;
        v6_desc.uniaxial_anisotropy_field_a_per_m = nullptr;
        v6_desc.uniaxial_anisotropy_field_count = 0u;
        v6_desc.dmi_elements = nullptr;
        v6_desc.dmi_element_count = 0u;
        v6_desc.dmi_lumped_mass = nullptr;
        v6_desc.dmi_lumped_mass_count = 0u;

        FullmagFemModalSharedDomainPayload v6_payload = fixture.payload;
        v6_payload.struct_size = sizeof(FullmagFemModalSharedDomainPayload);
        v6_payload.linearization_descriptor = &v6_desc;
        v6_payload.interactions_extension = &ext_v6;

        FullmagFemModalEigenRequest v6_req =
            make_floquet_contour_request(fixture, nullptr, nullptr);
        v6_req.shared_domain_payload = &v6_payload;
        v6_req.floquet_k_vector_rad_per_m[0] = 0.0;
        v6_req.floquet_k_vector_rad_per_m[1] = 0.0;
        v6_req.floquet_k_vector_rad_per_m[2] = 0.0;
        v6_req.operator_request.alpha = 0.025;
        v6_req.operator_request.damping_policy = "include";
        FullmagFemFrequencyDomainResult v6_res =
            fullmag_fem_modal_eigen_solve(&v6_req);
        check(v6_res.status != FULLMAG_FEM_FD_VALIDATION_ERROR &&
                  !contains(v6_res.diagnostics_json, "linearization_descriptor_term_mask_invalid") &&
                  !contains(v6_res.diagnostics_json, "linearization_descriptor_anisotropy_invalid") &&
                  !contains(v6_res.diagnostics_json, "linearization_descriptor_dmi_invalid") &&
                  !contains(v6_res.diagnostics_json, "linearization_descriptor_contract_invalid"),
              "C ABI api.cpp must accept ABI v6 TERM_DAMPING|SURFACE_ANISOTROPY|DMI|ANISOTROPY with interactions_extension");
        fullmag_fem_frequency_domain_result_destroy(&v6_res);
    }

    FullmagFemModalEigenRequest gpu_floquet_request =
        make_floquet_contour_request(fixture, nullptr, nullptr);
    gpu_floquet_request.target_kind = "nearest_frequency";
    gpu_floquet_request.target_frequency_hz = 0.16;
    gpu_floquet_request.frequency_min_hz = 0.0;
    gpu_floquet_request.frequency_max_hz = 0.0;
    gpu_floquet_request.eigensolver_family = 1;
    gpu_floquet_request.execution_target = FULLMAG_FEM_MODAL_EXECUTION_PRODUCTION_GPU;
    gpu_floquet_request.operator_request.alpha = 0.025;
    gpu_floquet_request.operator_request.damping_policy = "include";
    FullmagFemFrequencyDomainResultV20 gpu_floquet_envelope{};
    gpu_floquet_envelope.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_RESULT_V20_ABI_VERSION;
    gpu_floquet_envelope.struct_size = sizeof(gpu_floquet_envelope);
    check(fullmag_fem_modal_eigen_solve_v20(&gpu_floquet_request, &gpu_floquet_envelope) ==
              FULLMAG_FEM_OK,
          "v20 accepts a GPU Floquet shared-domain Include request for an unavailable result");
    check_shared_domain_damping_unavailable(
        gpu_floquet_envelope.scientific_result_v18,
        FULLMAG_FEM_MODAL_EXECUTION_PRODUCTION_GPU,
        "GPU Floquet exact Include");
    fullmag_fem_frequency_domain_result_v20_destroy(&gpu_floquet_envelope);
    (void)dense_stiffness;
    (void)dense_gyrotropic;

    FullmagFemModalEigenRequest gpu_request =
        make_floquet_contour_request(fixture, nullptr, nullptr);
    gpu_request.floquet_k_vector_rad_per_m[0] = 0.0;
    gpu_request.floquet_k_vector_rad_per_m[1] = 0.0;
    gpu_request.floquet_k_vector_rad_per_m[2] = 0.0;
    gpu_request.execution_target = FULLMAG_FEM_MODAL_EXECUTION_PRODUCTION_GPU;
    gpu_request.operator_request.alpha = 0.025;
    gpu_request.operator_request.damping_policy = "include";
    FullmagFemFrequencyDomainResultV20 gpu_envelope{};
    gpu_envelope.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_RESULT_V20_ABI_VERSION;
    gpu_envelope.struct_size = sizeof(gpu_envelope);
    check(fullmag_fem_modal_eigen_solve_v20(&gpu_request, &gpu_envelope) ==
              FULLMAG_FEM_OK,
          "v20 accepts a GPU shared-domain Include request for an unavailable result");
    check_shared_domain_damping_unavailable(
        gpu_envelope.scientific_result_v18,
        FULLMAG_FEM_MODAL_EXECUTION_PRODUCTION_GPU,
        "GPU K0");
    fullmag_fem_frequency_domain_result_v20_destroy(&gpu_envelope);
    std::printf("PASS: modal_shared_domain_damping_policy_admission_contract\n");
}

void modal_floquet_shared_domain_contour_original_k_certification(
    FloquetContourSharedDomainFixture &fixture,
    CsrOwned &magnetic_stiffness)
{
    // Rebind the view while its owning CSR buffer remains alive in the caller.
    fixture.payload.magnetic_a_qq_csr = magnetic_stiffness.view();
    constexpr std::array<double, 16> phase_rejection_stiffness{{
        1.0, 0.0, 0.0, 0.0,
        0.0, 1.0, 0.0, 0.0,
        0.0, 0.0, 1.0, 0.0,
        0.0, 0.0, 0.0, 1.0,
    }};
    constexpr std::array<double, 16> phase_rejection_gyrotropic{{
        0.0, -1.0, 0.0, 0.0,
        1.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, -1.0,
        0.0, 0.0, 1.0, 0.0,
    }};
    static constexpr char kContourOperatorDiagnostics[] =
        "{\"operator_family\":\"mfem_linearized_llg\","
        "\"payload_kind\":\"bloch_floquet_tangent_operator\"}";
    FullmagFemFrequencyDomainResult result{};
    FullmagFemModalEigenRequest contour_phase_request =
        make_floquet_contour_request(
            fixture,
            phase_rejection_stiffness.data(),
            phase_rejection_gyrotropic.data(),
            4u);
    contour_phase_request.operator_request.operator_diagnostics_json =
        kContourOperatorDiagnostics;
    contour_phase_request.phase_convention =
        FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_MINUS_I_OMEGA_T;
    reset_progress_capture();
    contour_phase_request.progress_callback = capture_progress;
    result = fullmag_fem_modal_eigen_solve(&contour_phase_request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "Floquet contour must reject the unsupported negative-i omega phase convention");
    check(contains(result.diagnostics_json,
                   "contour_interval_phase_convention_unsupported"),
          "Floquet contour phase rejection must expose a stable reason");
    check(contains(result.result_json, "\"accepted_mode_count\":0"),
          "Floquet contour phase rejection must publish no accepted modes");
    check(g_progress_event_count == 0,
          "Floquet contour phase rejection must publish no progress events");
    fullmag_fem_frequency_domain_result_destroy(&result);

    fd::PoissonAirboxSharedDomainAssemblyResult provider_assembly{};
    fd::FloquetAirboxDynamicDemagKResult provider_result{};
    check(fd::assemble_poisson_airbox_shared_domain_payload(
              fixture.payload,
              &provider_assembly,
              fixture.native_pairs.data(),
              fixture.native_pairs.size(),
              &fixture.k_vector,
              &provider_result) == fd::FrequencyDomainStatus::ok,
          "Floquet contour regression provider assembly must succeed");
    check(provider_result.reconstruction.q_count == 2u &&
              provider_result.reconstruction.phi_count > 0u &&
              provider_result.reconstruction.magnetic_stiffness_real_split_value_count == 16u,
          "Floquet contour provider must bind the bounded original K dimension");

    const std::vector<double> caller_stiffness =
        complex_csr_to_real_split(provider_assembly.floquet_a_qq);
    const std::vector<double> caller_gyrotropic =
        complex_csr_to_real_split(provider_assembly.floquet_b_qq);
    const std::vector<double> caller_tangent_mass =
        complex_csr_to_real_split(
            provider_assembly.floquet_positive_tangent_mass);
    check(caller_stiffness.size() == 16u &&
              caller_gyrotropic.size() == 16u &&
              caller_tangent_mass.size() == 16u,
          "Floquet contour regression caller K/G/M use owned 4-by-4 real-split buffers");
    double caller_stiffness_max_abs = 0.0;
    for (double value : caller_stiffness) {
        check(std::isfinite(value),
              "Floquet contour regression caller K has finite real-split values");
        caller_stiffness_max_abs =
            std::max(caller_stiffness_max_abs, std::abs(value));
    }
    check(std::isfinite(caller_stiffness_max_abs) &&
              caller_stiffness_max_abs > 0.0,
          "Floquet contour regression caller K has a finite nonzero physical scale");
    std::vector<double> effective_stiffness = caller_stiffness;
    for (std::size_t index = 0u; index < effective_stiffness.size(); ++index) {
        effective_stiffness[index] += provider_result.real_split_row_major[index];
    }
    constexpr double contour_two_pi = 2.0 * 3.14159265358979323846;
    const double contour_kittel_reference_hz =
        fixture.payload.gamma0_m_per_a_s * fixture.h_eff[2] /
        contour_two_pi;
    const double contour_energy_upper_hz =
        fixture.payload.gamma0_m_per_a_s *
        (fixture.h_eff[2] +
         fixture.payload.uniform_saturation_magnetisation_a_per_m) /
        contour_two_pi;
    const double contour_frequency_min_hz =
        0.90 * contour_kittel_reference_hz;
    const double contour_frequency_max_hz =
        1.03 * contour_energy_upper_hz;
    check(std::isfinite(contour_kittel_reference_hz) &&
              std::isfinite(contour_energy_upper_hz) &&
              contour_frequency_min_hz < contour_kittel_reference_hz &&
              contour_kittel_reference_hz < contour_energy_upper_hz &&
              contour_energy_upper_hz < contour_frequency_max_hz,
          "Floquet contour regression uses the fixture's independent Kittel-to-energy frequency bracket");
    fd::ContourIntervalSolverRequest contour_request{};
    contour_request.frequency_min_hz = contour_frequency_min_hz;
    contour_request.frequency_max_hz = contour_frequency_max_hz;
    contour_request.requested_mode_count = 1;
    contour_request.residual_tolerance = 1.0e-10;
    contour_request.max_outer_iterations = 32;
    contour_request.max_linear_iterations = 128;
    contour_request.eigensolver_family = fd::kModalEigensolverFamilyContourInterval;
    contour_request.completeness_policy = 1;
    contour_request.contour_point_count = 16;
    contour_request.tangent_dof_count = 4u;
    contour_request.stiffness_matrix_row_major = effective_stiffness.data();
    contour_request.gyrotropic_mass_matrix_row_major = caller_gyrotropic.data();
    const fd::ContourIntervalSolveResult contour_result =
        fd::solve_tiny_contour_interval(contour_request);
    check(contour_result.ok && !contour_result.modes.empty(),
          "Floquet contour regression must obtain a mode from the provider Schur pencil");

    fd::FloquetPotentialReconstruction reconstruction = provider_result.reconstruction;
    reconstruction.magnetic_stiffness_real_split = caller_stiffness.data();
    reconstruction.magnetic_stiffness_real_split_value_count =
        caller_stiffness.size();
    fd::FloquetModalResidual accepted{};
    check(fd::certify_floquet_realified_mode(
              reconstruction,
              caller_stiffness.data(),
              caller_gyrotropic.data(),
              contour_result.modes.front().mode_vector,
              contour_result.modes.front().eigenvalue,
              &accepted) == fd::FrequencyDomainStatus::ok &&
              accepted.certified && !accepted.potential_real_split.empty(),
          "the contour mode must pass against the original magnetic descriptor");
    check(std::isfinite(accepted.magnetic_relative_residual) &&
              accepted.magnetic_relative_residual <= 1.0e-8 &&
              std::isfinite(accepted.potential_relative_residual) &&
              accepted.potential_relative_residual <= 1.0e-8,
          "the original magnetic and potential descriptor residuals meet the 1e-8 gate");

    std::vector<double> perturbed_stiffness = caller_stiffness;
    for (double &value : perturbed_stiffness) {
        value *= 1.05;
    }
    fd::FloquetModalResidual rejected{};
    const fd::FrequencyDomainStatus perturbed_status =
        fd::certify_floquet_realified_mode(
            reconstruction,
            perturbed_stiffness.data(),
            caller_gyrotropic.data(),
            contour_result.modes.front().mode_vector,
            contour_result.modes.front().eigenvalue,
            &rejected);
    check(perturbed_status != fd::FrequencyDomainStatus::ok || !rejected.certified,
          "perturbing original K must reject the Floquet descriptor certificate");
    check(rejected.potential_real_split.empty(),
          "a rejected original-K certificate must publish no potential payload");

    fd::ModalEigenRequest mismatched_request{};
    mismatched_request.target_kind = "frequency_window";
    mismatched_request.frequency_min_hz = contour_frequency_min_hz;
    mismatched_request.frequency_max_hz = contour_frequency_max_hz;
    mismatched_request.requested_mode_count = 1;
    mismatched_request.residual_tolerance = 1.0e-10;
    mismatched_request.max_outer_iterations = 32;
    mismatched_request.max_linear_iterations = 128;
    mismatched_request.eigensolver_family = fd::kModalEigensolverFamilyContourInterval;
    mismatched_request.completeness_policy = 1;
    mismatched_request.execution_target = fd::ModalExecutionTarget::production_cpu;
    mismatched_request.mfem_operator_enabled = 1;
    mismatched_request.mfem_tangent_dof_count = 4u;
    mismatched_request.mfem_stiffness_matrix_row_major = caller_stiffness.data();
    mismatched_request.mfem_gyrotropic_matrix_row_major = caller_gyrotropic.data();
    mismatched_request.mfem_mass_matrix_row_major = caller_tangent_mass.data();
    mismatched_request.dynamic_demag_k_tangent_matrix_row_major =
        provider_result.real_split_row_major.data();
    mismatched_request.dynamic_demag_k_tangent_matrix_value_count =
        provider_result.real_split_row_major.size();
    mismatched_request.operator_request.include_demag = 1;
    mismatched_request.operator_request.demag_realization = "floquet_airbox";
    mismatched_request.operator_request.spin_wave_bc_kind = "floquet";
    mismatched_request.operator_request.k_vector_rad_m = fixture.k_vector.data();
    mismatched_request.operator_request.k_vector_len = 3;
    mismatched_request.operator_request.operator_diagnostics_json =
        kContourOperatorDiagnostics;
    mismatched_request.floquet_periodic_pairs = fixture.native_pairs.data();
    mismatched_request.floquet_periodic_pair_count = fixture.native_pairs.size();
    mismatched_request.phase_convention =
        fd::FrequencyDomainPhaseConvention::exp_i_omega_t;
    reset_progress_capture();
    mismatched_request.progress_callback = capture_progress;
    const fd::FrequencyDomainContractResult original_adapter_result =
        fd::production_cpu_modal_eigen_unavailable(
            mismatched_request,
            &reconstruction);
    const std::string original_adapter_diagnostics =
        original_adapter_result.diagnostics_json.substr(0u, 512u);
    const std::string original_adapter_failure =
        "the contour adapter must first solve and certify the original K; status=" +
        std::to_string(static_cast<int>(original_adapter_result.status)) +
        " diagnostics=" + original_adapter_diagnostics;
    check(original_adapter_result.status == fd::FrequencyDomainStatus::ok,
          original_adapter_failure.c_str());
    check(!contains(original_adapter_result.result_json.c_str(),
                    "\"accepted_mode_count\":0") &&
              contains(original_adapter_result.result_json.c_str(),
                      "\"floquet_descriptor_certified\":true") &&
              contains(original_adapter_result.result_json.c_str(),
                      "\"mode_vector_transport\":\"typed_abi_v18\"") &&
              contains(original_adapter_result.result_json.c_str(),
                      "\"phi_layout\":\"doubled_real_split_complex_coefficients\"") &&
              !contains(original_adapter_result.result_json.c_str(),
                        "\"mode_vector_real\":[") &&
              !contains(original_adapter_result.result_json.c_str(),
                        "\"mode_vector_imag\":[") &&
              !contains(original_adapter_result.result_json.c_str(),
                        "\"potential_vector_real\":"),
          "the contour adapter baseline must publish certified metadata without numeric JSON arrays");
    check(original_adapter_result.modal_eigen.mode_lambda.size() == 1 &&
              original_adapter_result.modal_eigen.mode_residuals.size() == 1 &&
              original_adapter_result.modal_eigen.q_dof_count ==
                  contour_result.modes.front().mode_vector.size() &&
              original_adapter_result.modal_eigen.mode_phi_complex.size() ==
                  accepted.potential_real_split.size() &&
              original_adapter_result.modal_eigen.mode_cluster_ids.empty(),
          "the contour adapter baseline transports q and certified phi through typed buffers");
    check(g_progress_event_count > 0,
          "the successful contour adapter baseline must publish progress");

    fd::FloquetPotentialReconstruction mismatched_reconstruction = reconstruction;
    mismatched_reconstruction.magnetic_stiffness_real_split =
        perturbed_stiffness.data();
    reset_progress_capture();
    mismatched_request.progress_callback = capture_progress;
    const fd::FrequencyDomainContractResult mismatched_result =
        fd::production_cpu_modal_eigen_unavailable(
            mismatched_request,
            &mismatched_reconstruction);
    check(mismatched_result.status == fd::FrequencyDomainStatus::solve_error,
          "the contour adapter must fail when its original K certificate is perturbed");
    check(contains(mismatched_result.diagnostics_json.c_str(),
                   "\"unsupported_reason\":\"floquet_original_descriptor_residual_failed\""),
          "the wrong-K contour adapter failure must come from original descriptor certification");
    check(contains(mismatched_result.result_json.c_str(), "\"accepted_mode_count\":0"),
          "a failed original-K contour certificate must publish no accepted modes");
    check(contains(mismatched_result.result_json.c_str(),
                   "\"floquet_descriptor_certified\":false"),
          "a failed original-K contour certificate must publish an explicit false marker");
    check(!contains(mismatched_result.result_json.c_str(), "\"potential_vector_real\":"),
          "a failed original-K contour certificate must publish no potential payload");
    check(g_progress_event_count == 0,
          "a failed original-K contour certificate must publish no progress events");

    fd::FloquetPotentialReconstruction malformed = reconstruction;
    malformed.magnetic_stiffness_real_split_value_count -= 1u;
    fd::FloquetModalResidual malformed_result{};
    check(fd::certify_floquet_realified_mode(
              malformed,
              caller_stiffness.data(),
              caller_gyrotropic.data(),
              contour_result.modes.front().mode_vector,
              contour_result.modes.front().eigenvalue,
              &malformed_result) == fd::FrequencyDomainStatus::validation_error &&
              !malformed_result.certified && malformed_result.potential_real_split.empty(),
          "a mismatched original-K bound must fail before publishing a potential");

    fd::FloquetPotentialReconstruction malformed_adapter = reconstruction;
    malformed_adapter.magnetic_stiffness_real_split_value_count -= 1u;
    reset_progress_capture();
    mismatched_request.progress_callback = capture_progress;
    const fd::FrequencyDomainContractResult malformed_adapter_result =
        fd::production_cpu_modal_eigen_unavailable(
            mismatched_request,
            &malformed_adapter);
    check(malformed_adapter_result.status == fd::FrequencyDomainStatus::solve_error,
          "the contour adapter must reject a mismatched original-K bound");
    check(contains(malformed_adapter_result.result_json.c_str(),
                   "\"accepted_mode_count\":0") &&
              contains(malformed_adapter_result.result_json.c_str(),
                       "\"floquet_descriptor_certified\":false"),
          "a mismatched original-K bound must publish no accepted modes and an explicit false marker");
    check(!contains(malformed_adapter_result.result_json.c_str(),
                    "\"potential_vector_real\":"),
          "a mismatched original-K bound must publish no potential payload");
    check(g_progress_event_count == 0,
          "a mismatched original-K bound must publish no progress events");
}
#endif

void modal_floquet_shared_domain_original_descriptor_certification_is_fail_closed()
{
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
    FloquetContourSharedDomainFixture fixture{};
    CsrOwned magnetic_stiffness{};
    initialize_floquet_original_descriptor_fixture(
        fixture, magnetic_stiffness);

    reset_progress_capture();
    FullmagFemModalEigenRequest request =
        make_floquet_contour_request(fixture, nullptr, nullptr);
    request.target_frequency_hz = 0.16;
    request.eigensolver_family = 1;
    request.completeness_policy = 0;
    request.mfem_operator_enabled = 0;
    request.mfem_tangent_dof_count = 0u;
    request.mfem_stiffness_matrix_row_major = nullptr;
    request.mfem_gyrotropic_matrix_row_major = nullptr;
    static constexpr char kNestedOperatorDiagnostics[] =
        "{\"operator_family\":\"mfem_linearized_llg\","
        "\"payload_kind\":\"certified_shared_domain\","
        "\"operator_diagnostics\":{\"shared_domain_operator_provenance\":"
        "{\"scope\":\"nested-only\"}}}";
    fd::ModalEigenRequest native_request{};
    native_request.abi_version = fd::kFrequencyDomainAbiVersion;
    native_request.struct_size = sizeof(native_request);
    native_request.operator_request.abi_version = fd::kFrequencyDomainAbiVersion;
    native_request.operator_request.mesh_asset_id = "modal-quadrature-provenance-fixture";
    native_request.operator_request.equilibrium_source_kind = "provided";
    native_request.operator_request.gamma_rad_s_T = 1.760859e11;
    native_request.operator_request.mu0_T_m_A = 1.25663706212e-6;
    native_request.operator_request.include_demag = 1;
    native_request.operator_request.demag_realization = "floquet_airbox";
    native_request.operator_request.spin_wave_bc_kind = "floquet";
    native_request.operator_request.operator_diagnostics_json =
        kNestedOperatorDiagnostics;
    native_request.requested_mode_count = 1;
    native_request.target_kind = "frequency_window";
    native_request.target_frequency_hz = 0.16;
    native_request.frequency_min_hz = 0.01;
    native_request.frequency_max_hz = 1.0;
    native_request.residual_tolerance = 1.0e-10;
    native_request.max_outer_iterations = 32;
    native_request.max_linear_iterations = 128;
    native_request.eigensolver_family = 1;
    native_request.completeness_policy = 0;
    native_request.execution_target = fd::ModalExecutionTarget::production_cpu;
    native_request.mfem_operator_enabled = 0;
    native_request.mfem_tangent_dof_count = 0u;
    native_request.mfem_stiffness_matrix_row_major = nullptr;
    native_request.mfem_gyrotropic_matrix_row_major = nullptr;
    native_request.has_floquet_k_vector = true;
    native_request.floquet_k_vector_rad_per_m[0] = fixture.k_vector[0];
    native_request.floquet_k_vector_rad_per_m[1] = fixture.k_vector[1];
    native_request.floquet_k_vector_rad_per_m[2] = fixture.k_vector[2];
    native_request.phase_convention = fd::FrequencyDomainPhaseConvention::exp_i_omega_t;
    native_request.floquet_periodic_pairs = fixture.native_pairs.data();
    native_request.floquet_periodic_pair_count = fixture.native_pairs.size();
    native_request.poisson_airbox_periodic_mesh_certificate_schema =
        fixture.payload.mesh_certificate_schema;
    native_request.poisson_airbox_magnetic_pair_count = fixture.payload.magnetic_pair_count;
    native_request.poisson_airbox_airbox_pair_count = fixture.payload.airbox_pair_count;
    native_request.poisson_airbox_shared_domain_enabled = 1;
    native_request.poisson_airbox_shared_domain_payload = &fixture.payload;
    const fd::FrequencyDomainContractResult native_result =
        fd::solve_modal_eigen_contract(native_request);
    if (native_result.status != fd::FrequencyDomainStatus::ok) {
        std::fprintf(
            stderr,
            "INFO: native Floquet provenance fixture status=%u\n"
            "INFO: native Floquet provenance fixture error=%s\n"
            "INFO: native Floquet provenance fixture diagnostics=%s\n"
            "INFO: native Floquet provenance fixture result=%s\n",
            static_cast<unsigned int>(native_result.status),
            native_result.error_message.c_str(),
            native_result.diagnostics_json.c_str(),
            native_result.result_json.c_str());
        if (contains(
                native_result.diagnostics_json.c_str(),
                "\"unsupported_reason\":\"floquet_slepc_solve_failed\"")) {
            const char *diagnostics = native_result.diagnostics_json.c_str();
            const double true_probe_count = extract_json_number(
                diagnostics,
                "\"true_probe_count\":",
                "native_floquet_hard_ksp_failure_probe");
            if (true_probe_count > 0.0) {
                check(contains(
                          diagnostics,
                          "\"solution_l2_norm_available\":true") &&
                          contains(
                              diagnostics,
                              "\"shifted_operator_action_l2_norm_available\":true"),
                      "native hard KSP failure preserves cached solution and operator-action norm availability");
                const double solution_norm = extract_json_number(
                    diagnostics,
                    "\"solution_l2_norm\":",
                    "native_floquet_hard_ksp_solution_norm");
                const double operator_action_norm = extract_json_number(
                    diagnostics,
                    "\"shifted_operator_action_l2_norm\":",
                    "native_floquet_hard_ksp_operator_action_norm");
                check(std::isfinite(solution_norm) && solution_norm >= 0.0 &&
                          std::isfinite(operator_action_norm) &&
                          operator_action_norm >= 0.0,
                      "native hard KSP failure norm cache serializes finite Euclidean measurements");
            }
        }
    }
    check(native_result.status == fd::FrequencyDomainStatus::ok,
          "native shared-domain modal contract provenance fixture must reach the Floquet solver");
    const auto best_effort_window_status =
        [](const char *diagnostics_json, int requested_mode_count) {
            const double accepted_modes_before_cap = extract_json_number(
                diagnostics_json,
                "\"accepted_modes_before_cap\":",
                "floquet_shared_domain_window_modes_before_cap");
            return accepted_modes_before_cap >
                    static_cast<double>(requested_mode_count)
                ? "truncated_by_requested_count"
                : "partial_convergence";
        };
    const char *native_window_status = best_effort_window_status(
        native_result.diagnostics_json.c_str(),
        native_request.requested_mode_count);
    const std::string native_result_window_status =
        "\"window_completeness\":\"" +
        std::string(native_window_status) + "\"";
    const std::string native_diagnostics_window_status =
        "\"window_completeness\":{\"policy\":\"best_effort\",\"status\":\"" +
        std::string(native_window_status) +
        "\",\"certification_method\":\"none\"";
    check(native_result.diagnostics_json.find(
                  "\"complete\":false,\"execution_lane\":\"production_cpu\"") !=
                  std::string::npos &&
              native_result.diagnostics_json.find(
                  "\"unsupported_reason\":\"floquet_nev_refill_dimension_limit_reached\"") !=
                  std::string::npos &&
              native_result.diagnostics_json.find(
                  native_diagnostics_window_status) != std::string::npos &&
              native_result.result_json.find(native_result_window_status) !=
                  std::string::npos,
          "native best_effort result preserves incomplete coverage and the actual refill reason");
    check(native_result.diagnostics_json.find(
              "\"operator_diagnostics\":{\"operator_family\":\"mfem_linearized_llg\","
              "\"payload_kind\":\"certified_shared_domain\","
              "\"operator_diagnostics\":{\"shared_domain_operator_provenance\":"
              "{\"scope\":\"nested-only\"}}}") != std::string::npos,
          "native modal contract must retain nested operator diagnostics");
    check(native_result.diagnostics_json.find(
              "\"deduplication_inner_product\":\"floquet_positive_tangent_mass\"") !=
                  std::string::npos &&
              native_result.diagnostics_json.find(
                  "\"deduplication_mass_matrix\":\"provided_complex_csr\"") !=
                  std::string::npos,
          "native shared-domain Floquet provenance must use the producer-owned geometric tangent mass");
    check(native_result.diagnostics_json.find(
              ",\"shared_domain_operator_provenance\":{\"schema_version\":\"poisson_airbox_shared_domain_operator_provenance.v1\"") !=
              std::string::npos,
          "native modal contract must append provenance at diagnostics top level");
    check(native_result.result_json.find(
              ",\"shared_domain_operator_provenance\":{\"schema_version\":\"poisson_airbox_shared_domain_operator_provenance.v1\"") !=
              std::string::npos,
          "native modal contract must append provenance at result top level");
    request.operator_request.operator_diagnostics_json =
        kNestedOperatorDiagnostics;
    request.progress_callback = capture_progress;
    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
    if (result.status != FULLMAG_FEM_FD_OK) {
        std::fprintf(
            stderr,
            "INFO: C ABI shared-domain Floquet fixture status=%u\n"
            "INFO: C ABI shared-domain Floquet fixture error=%s\n"
            "INFO: C ABI shared-domain Floquet fixture diagnostics=%s\n"
            "INFO: C ABI shared-domain Floquet fixture result=%s\n",
            static_cast<unsigned int>(result.status),
            result.error_message != nullptr ? result.error_message : "",
            result.diagnostics_json != nullptr ? result.diagnostics_json : "",
            result.result_json != nullptr ? result.result_json : "");
    }
    check(result.status == FULLMAG_FEM_FD_OK,
          "shared-domain Floquet production adapter must certify the original descriptor");
    const char *cabi_window_status = best_effort_window_status(
        result.diagnostics_json,
        request.requested_mode_count);
    const std::string cabi_result_window_status =
        "\"window_completeness\":\"" +
        std::string(cabi_window_status) + "\"";
    const std::string cabi_diagnostics_window_status =
        "\"window_completeness\":{\"policy\":\"best_effort\",\"status\":\"" +
        std::string(cabi_window_status) +
        "\",\"certification_method\":\"none\"";
    check(contains(result.diagnostics_json,
                   "\"complete\":false,\"execution_lane\":\"production_cpu\"") &&
              contains(result.diagnostics_json,
                       cabi_diagnostics_window_status.c_str()) &&
              contains(result.diagnostics_json,
                       "\"unsupported_reason\":\"floquet_nev_refill_dimension_limit_reached\"") &&
              contains(result.result_json, cabi_result_window_status.c_str()),
          "best_effort C ABI result preserves incomplete coverage and its refill reason");
    check(contains(result.diagnostics_json,
                   "\"deduplication_inner_product\":\"floquet_positive_tangent_mass\"") &&
              contains(result.diagnostics_json,
                       "\"deduplication_mass_matrix\":\"provided_complex_csr\""),
          "shared-domain Floquet production must deduplicate with its producer-owned geometric mass");
    check(contains(result.result_json, "\"accepted_mode_count\":1"),
          "shared-domain Floquet window must publish one accepted mode");
    check(contains(result.result_json, "\"floquet_descriptor_certified\":true"),
          "shared-domain Floquet window must publish the descriptor certificate");
    check(contains(result.result_json, "\"floquet_geometric_bc_certified\":false"),
          "shared-domain Floquet window must preserve the geometric-BC certificate distinction");
    if (!contains(result.result_json,
                  "\"potential_representation\":\"complex_coefficients\"")) {
        print_bounded_cabi_modal_result(
            "C ABI shared-domain Floquet potential representation",
            result);
    }
    check(contains(result.result_json,
                   "\"floquet_mode_vector_physical_complex\":true") &&
              contains(result.result_json,
                   "\"potential_representation\":\"complex_coefficients\""),
          "shared-domain Floquet window must publish the reconstructed potential representation");
    check(contains(result.result_json, "\"magnetic_relative_residual\":"),
          "shared-domain Floquet window must publish the original magnetic residual");
    check(contains(
              result.diagnostics_json,
              "\"operator_diagnostics\":{\"operator_family\":\"mfem_linearized_llg\","
              "\"payload_kind\":\"certified_shared_domain\","
              "\"operator_diagnostics\":{\"shared_domain_operator_provenance\":"
              "{\"scope\":\"nested-only\"}}}"),
          "nested operator provenance fixture must remain nested under operator diagnostics");
    check(contains(
              result.diagnostics_json,
              ",\"shared_domain_operator_provenance\":{\"schema_version\":\"poisson_airbox_shared_domain_operator_provenance.v1\""),
          "modal solver must append assembled provenance at the diagnostics top level");
    check(contains(
              result.result_json,
              ",\"shared_domain_operator_provenance\":{\"schema_version\":\"poisson_airbox_shared_domain_operator_provenance.v1\""),
          "modal solver must append assembled provenance at the result top level");
    check(contains(result.result_json, "\"potential_relative_residual\":"),
          "shared-domain Floquet window must publish the original potential residual");
    check(contains(result.result_json,
                   "\"mode_vector_transport\":\"typed_abi_v18\"") &&
              contains(result.result_json,
                       "\"q_layout\":\"interleaved_node_component\"") &&
              contains(result.result_json,
                       "\"phi_layout\":\"complex_coefficients\"") &&
              !contains(result.result_json, "\"mode_vector_real\":[") &&
              !contains(result.result_json, "\"mode_q_real\":[") &&
              !contains(result.result_json, "\"mode_q_imag\":[") &&
              !contains(result.result_json, "\"mode_phi_real\":[") &&
              !contains(result.result_json, "\"mode_phi_imag\":[") &&
              !contains(result.result_json, "\"potential_vector_real\":[") &&
              !contains(result.result_json, "\"potential_vector_imag\":["),
          "shared-domain Floquet JSON carries transport metadata without numeric vectors");
    check(result.mode_count == 1 && result.mode_lambda_count == result.mode_count &&
              result.mode_residual_count == result.mode_count &&
              result.q_dof_count > 0 && result.phi_dof_count > 0 &&
              result.mode_q_complex_count == result.mode_count * result.q_dof_count &&
              result.mode_phi_complex_count == result.mode_count * result.phi_dof_count &&
              result.mode_cluster_id_count == 0,
          "shared-domain Floquet C ABI transports one complete accepted q/phi mode without synthetic clusters");
    bool floquet_typed_values_finite = result.mode_lambda != nullptr &&
        result.mode_residuals != nullptr && result.mode_q_complex != nullptr &&
        result.mode_phi_complex != nullptr;
    for (std::uint64_t value_index = 0;
         floquet_typed_values_finite && value_index < result.mode_q_complex_count;
         ++value_index) {
        floquet_typed_values_finite =
            std::isfinite(result.mode_q_complex[value_index].real) &&
            std::isfinite(result.mode_q_complex[value_index].imag);
    }
    for (std::uint64_t value_index = 0;
         floquet_typed_values_finite && value_index < result.mode_phi_complex_count;
         ++value_index) {
        floquet_typed_values_finite =
            std::isfinite(result.mode_phi_complex[value_index].real) &&
            std::isfinite(result.mode_phi_complex[value_index].imag);
    }
    check(floquet_typed_values_finite,
          "shared-domain Floquet typed q and phi values remain finite through the C ABI");
    // This request uses the sparse shared-domain descriptor. The legacy
    // dense Schur provider certificate describes separate basis-RHS solves;
    // it is not emitted by this route. Require the residual serialized with
    // the accepted mode instead of borrowing sparse subwindow telemetry.
    const double accepted_potential_residual = extract_json_number(
        result.result_json,
        "\"potential_relative_residual\":",
        "shared_domain_floquet_accepted_potential_residual");
    check(std::isfinite(accepted_potential_residual) &&
              accepted_potential_residual >= 0.0 &&
              accepted_potential_residual <= 1e-8 &&
              contains(result.result_json, "\"floquet_descriptor_certified\":true"),
          "sparse shared-domain Floquet publishes the certified accepted-mode potential residual");
    check(g_progress_event_count == 16,
          "shared-domain Floquet window progress must follow descriptor certification");
    fullmag_fem_frequency_domain_result_destroy(&result);
    check(result.mode_q_complex == nullptr && result.mode_phi_complex == nullptr &&
              result.mode_count == 0,
          "shared-domain Floquet C ABI destroy releases and clears typed vector buffers");

    modal_floquet_shared_domain_contour_original_k_certification(
        fixture, magnetic_stiffness);
#endif
}

void modal_shared_domain_floquet_mixed_dense_real_split_contract(
    bool require_certified_recovery = false)
{
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
    double sparse_recovered_solve_count = 0.0;
    const auto check_recovery_provenance = [&](
        const char *result_label,
        const FullmagFemFrequencyDomainResult &value) {
        if (!require_certified_recovery) {
            return;
        }
        constexpr const char *scope = "ksp_certified_recovery";
        const char *recovery_json = value.diagnostics_json != nullptr
            ? std::strstr(value.diagnostics_json, "\"ksp_certified_recovery\":{")
            : nullptr;
        const char *criterion_json = value.diagnostics_json != nullptr
            ? std::strstr(value.diagnostics_json, "\"ksp_true_residual_criterion\":{")
            : nullptr;
        if (recovery_json == nullptr || criterion_json == nullptr) {
            print_bounded_cabi_modal_result(result_label, value);
        }
        const std::string provenance_presence_message =
            std::string(result_label) +
            ": sparse recovery publishes separate owner and final-certificate objects";
        check(recovery_json != nullptr && criterion_json != nullptr,
              provenance_presence_message.c_str());
        check(contains(value.diagnostics_json,
                       "\"schema_version\":\"floquet_shifted_ksp_certified_recovery.v1\"") &&
                  contains(value.diagnostics_json,
                           "\"transport_ksp_type\":\"preonly\",\"transport_pc_type\":\"shell\"") &&
                  contains(value.diagnostics_json,
                           "\"inner_ksp_type\":\"gmres\",\"inner_pc_type\":\"lu\"") &&
                  (contains(value.diagnostics_json,
                            "\"certificate_source\":\"owner_recomputed_true_residual\"") ||
                   contains(value.diagnostics_json,
                            "\"certificate_source\":\"owner_recomputed_owned_true_probe_cache\"")) &&
                  contains(value.diagnostics_json,
                           "\"candidate_iteration\":") &&
                  contains(value.diagnostics_json,
                           "\"terminal_iteration\":") &&
                  contains(value.diagnostics_json,
                           "\"candidate_source\":\"") &&
                  contains(value.diagnostics_json,
                           "\"iteration_budget_semantics\":\"cumulative_per_original_rhs\""),
              "sparse Floquet recovery distinguishes ST transport, inner engine and physical certificate");
        const double solves = extract_json_number(
            recovery_json, "\"solve_count\":", scope);
        const double certificates = extract_json_number(
            recovery_json, "\"certified_count\":", scope);
        const double failed = extract_json_number(
            recovery_json, "\"failed_count\":", scope);
        const double maximum_ratio = extract_json_number(
            criterion_json, "\"maximum_tolerance_ratio\":",
            "ksp_true_residual_criterion");
        const double maximum_iterations = extract_json_number(
            recovery_json, "\"max_cumulative_iterations_per_solve\":", scope);
        const double configured_budget = extract_json_number(
            value.diagnostics_json, "\"ksp_max_iterations\":", "");
        check(solves > 0.0 && certificates == solves && failed == 0.0 &&
                  std::isfinite(maximum_ratio) && maximum_ratio <= 1.0 &&
                  maximum_iterations > 0.0 && configured_budget > 0.0 &&
                  maximum_iterations <= configured_budget,
              "every completed sparse Floquet ST action passes the original true threshold within its cumulative iteration budget");
        check(extract_json_number(criterion_json, "\"measured_count\":", scope) == solves &&
                  extract_json_number(criterion_json, "\"violation_count\":", scope) == 0.0 &&
                  extract_json_number(criterion_json, "\"unavailable_count\":", scope) == 0.0,
              "the sparse returned-vector observer measures every certificate without counting failed inner attempts as violations");
        const double recovered = extract_json_number(
            recovery_json, "\"recovered_solve_count\":", scope);
        if (recovered > 0.0) {
            check(extract_json_number(recovery_json, "\"failed_inner_attempt_count\":", scope) > 0.0 &&
                      extract_json_number(recovery_json, "\"last_failed_inner_reason\":", scope) ==
                          static_cast<double>(KSP_DIVERGED_BREAKDOWN) &&
                      extract_json_number(recovery_json, "\"last_failed_inner_iterations\":", scope) > 0.0,
                  "successful recovery retains the real rejected BREAKDOWN reason and iteration count");
        }
        sparse_recovered_solve_count += recovered;
    };
    const auto check_mixed_dense_lane_provenance = [&](
        const char *result_label,
        const FullmagFemFrequencyDomainResult &value) {
        const char *diagnostics = value.diagnostics_json;
        const bool reports_dense_preonly_lu =
            diagnostics != nullptr &&
            contains(diagnostics, "\"solver_adapter\":\"slepc_modal_eigen\"") &&
            contains(diagnostics,
                     "\"solver_model\":\"slepc_multi_shift_invert_production_cpu_dense\"") &&
            contains(diagnostics, "\"ksp_type\":\"preonly\"") &&
            contains(diagnostics, "\"pc_type\":\"lu\"");
        const bool omits_sparse_recovery_certificate =
            diagnostics != nullptr &&
            !contains(diagnostics, "\"ksp_certified_recovery\":{") &&
            !contains(diagnostics, "\"ksp_true_residual_criterion\":{") &&
            !contains(diagnostics, "floquet_shifted_ksp_certified_recovery.v1") &&
            !contains(diagnostics, "floquet_shifted_ksp_true_residual_criterion.v1");
        if (!reports_dense_preonly_lu || !omits_sparse_recovery_certificate) {
            print_bounded_cabi_modal_result(result_label, value);
        }
        const std::string message =
            std::string(result_label) +
            ": caller-dense lane reports PREONLY/LU without sparse recovery provenance";
        check(reports_dense_preonly_lu && omits_sparse_recovery_certificate,
              message.c_str());
    };

    FloquetContourSharedDomainFixture fixture{};
    fixture.initialize();
    fixture.descriptor.term_presence_mask =
        FULLMAG_FEM_MODAL_LINEARIZATION_TERM_FIELD;
    fixture.descriptor.field_term_digest =
        fixture.descriptor.linearization_state_digest;

    CsrOwned magnetic_stiffness{};
    // Keep a positive synthetic total A_qq in the minimal payload so the
    // shared-domain sparse Floquet pencil has a spectrum. The descriptor
    // advertises its supplied collinear static field but no Ku/anisotropy
    // term; the production owner separately assembles geometric tangent mass
    // from this mesh and its periodic classes.
    magnetic_stiffness.rows = 10u;
    magnetic_stiffness.columns = 10u;
    magnetic_stiffness.row_offsets.push_back(0u);
    for (std::uint32_t row = 0u; row < 10u; ++row) {
        magnetic_stiffness.column_indices.push_back(row);
        magnetic_stiffness.values.push_back(1.0);
        magnetic_stiffness.row_offsets.push_back(
            static_cast<std::uint32_t>(magnetic_stiffness.values.size()));
    }
    fixture.payload.magnetic_a_qq_csr = magnetic_stiffness.view();

    fd::PoissonAirboxSharedDomainAssemblyResult provider_assembly{};
    fd::FloquetAirboxDynamicDemagKResult provider_result{};
    check(fd::assemble_poisson_airbox_shared_domain_payload(
              fixture.payload,
              &provider_assembly,
              fixture.native_pairs.data(),
              fixture.native_pairs.size(),
              &fixture.k_vector,
              &provider_result) == fd::FrequencyDomainStatus::ok,
          "mixed dense Floquet regression assembles its shared-domain provider");
    check(provider_result.reconstruction.q_count == 2u &&
              provider_result.real_split_row_major.size() == 16u,
          "mixed dense Floquet regression derives the provider's 4-by-4 real-split dimension");

    const std::vector<double> caller_stiffness =
        complex_csr_to_real_split(provider_assembly.floquet_a_qq);
    const std::vector<double> caller_gyrotropic =
        complex_csr_to_real_split(provider_assembly.floquet_b_qq);
    const std::vector<double> caller_tangent_mass =
        complex_csr_to_real_split(
            provider_assembly.floquet_positive_tangent_mass);
    check(caller_stiffness.size() == 16u &&
              caller_gyrotropic.size() == 16u &&
              caller_tangent_mass.size() == 16u,
          "mixed dense Floquet regression supplies caller K/G/M with full 4-by-4 real-split storage");
    {
        constexpr std::size_t tangent_mass_dimension = 4u;
        constexpr std::size_t maximum_values_to_print = 16u;
        const double symmetry_tolerance_scale =
            64.0 * std::numeric_limits<double>::epsilon();
        bool matrix_finite = true;
        std::size_t finite_value_count = 0u;
        std::size_t printed_value_count = 0u;
        std::size_t nonfinite_value_count = 0u;
        double global_max_abs = 0.0;
        std::fprintf(
            stderr,
            "INFO: mixed caller tangent mass row-major finite values (max %zu): [",
            maximum_values_to_print);
        for (std::size_t index = 0u;
             index < caller_tangent_mass.size();
             ++index) {
            const double value = caller_tangent_mass[index];
            if (!std::isfinite(value)) {
                matrix_finite = false;
                ++nonfinite_value_count;
                continue;
            }
            ++finite_value_count;
            global_max_abs = std::max(global_max_abs, std::abs(value));
            if (printed_value_count < maximum_values_to_print) {
                std::fprintf(
                    stderr,
                    "%s%zu:%.17g",
                    printed_value_count == 0u ? "" : ", ",
                    index,
                    value);
                ++printed_value_count;
            }
        }
        std::fprintf(
            stderr,
            "] finite_count=%zu printed_count=%zu nonfinite_count=%zu\n",
            finite_value_count,
            printed_value_count,
            nonfinite_value_count);

        double maximum_transpose_asymmetry = 0.0;
        bool has_maximum_asymmetry_pair = false;
        std::size_t maximum_asymmetry_row = 0u;
        std::size_t maximum_asymmetry_column = 0u;
        bool has_dense_validator_offending_pair = false;
        std::size_t offending_pair_row = 0u;
        std::size_t offending_pair_column = 0u;
        double offending_pair_difference = 0.0;
        double offending_pair_bound = 0.0;
        if (caller_tangent_mass.size() ==
            tangent_mass_dimension * tangent_mass_dimension) {
            for (std::size_t row = 0u; row < tangent_mass_dimension; ++row) {
                for (std::size_t column = row + 1u;
                     column < tangent_mass_dimension;
                     ++column) {
                    const double upper = caller_tangent_mass[
                        row * tangent_mass_dimension + column];
                    const double lower = caller_tangent_mass[
                        column * tangent_mass_dimension + row];
                    if (!std::isfinite(upper) || !std::isfinite(lower)) {
                        matrix_finite = false;
                        continue;
                    }
                    const double difference = std::abs(upper - lower);
                    if (!has_maximum_asymmetry_pair ||
                        difference > maximum_transpose_asymmetry) {
                        has_maximum_asymmetry_pair = true;
                        maximum_transpose_asymmetry = difference;
                        maximum_asymmetry_row = row;
                        maximum_asymmetry_column = column;
                    }
                    const double pair_bound = symmetry_tolerance_scale *
                        std::max(std::abs(upper), std::abs(lower));
                    if (!has_dense_validator_offending_pair &&
                        difference > pair_bound) {
                        has_dense_validator_offending_pair = true;
                        offending_pair_row = row;
                        offending_pair_column = column;
                        offending_pair_difference = difference;
                        offending_pair_bound = pair_bound;
                    }
                }
            }
        }

        std::size_t positive_diagonal_count = 0u;
        std::size_t first_invalid_diagonal = tangent_mass_dimension;
        double minimum_diagonal = std::numeric_limits<double>::infinity();
        if (caller_tangent_mass.size() ==
            tangent_mass_dimension * tangent_mass_dimension) {
            for (std::size_t index = 0u;
                 index < tangent_mass_dimension;
                 ++index) {
                const double diagonal = caller_tangent_mass[
                    index * tangent_mass_dimension + index];
                if (std::isfinite(diagonal) && diagonal > 0.0) {
                    ++positive_diagonal_count;
                    minimum_diagonal = std::min(minimum_diagonal, diagonal);
                } else if (first_invalid_diagonal == tangent_mass_dimension) {
                    first_invalid_diagonal = index;
                }
            }
        } else {
            first_invalid_diagonal = 0u;
        }

        std::fprintf(
            stderr,
            "INFO: mixed caller tangent mass validator diagnostics finite=%s "
            "global_max_abs=%.17g max_transpose_asymmetry=%.17g at=(%zu,%zu) ",
            matrix_finite ? "true" : "false",
            global_max_abs,
            maximum_transpose_asymmetry,
            maximum_asymmetry_row,
            maximum_asymmetry_column);
        if (has_dense_validator_offending_pair) {
            const std::size_t upper_index =
                offending_pair_row * tangent_mass_dimension + offending_pair_column;
            const std::size_t lower_index =
                offending_pair_column * tangent_mass_dimension + offending_pair_row;
            std::fprintf(
                stderr,
                "64eps_offender=(%zu,%zu) row_major_indices=(%zu,%zu) "
                "difference=%.17g pair_bound=%.17g\n",
                offending_pair_row,
                offending_pair_column,
                upper_index,
                lower_index,
                offending_pair_difference,
                offending_pair_bound);
        } else {
            std::fprintf(stderr, "64eps_offender=none\n");
        }
        std::fprintf(
            stderr,
            "INFO: mixed caller tangent mass diagonal_positive=%s positive_count=%zu/%zu "
            "minimum_positive_diagonal=%.17g first_invalid_index=%zu\n",
            positive_diagonal_count == tangent_mass_dimension ? "true" : "false",
            positive_diagonal_count,
            tangent_mass_dimension,
            minimum_diagonal,
            first_invalid_diagonal == tangent_mass_dimension
                ? tangent_mass_dimension
                : first_invalid_diagonal);
    }
    double caller_stiffness_max_abs = 0.0;
    for (double value : caller_stiffness) {
        check(std::isfinite(value),
              "mixed dense Floquet caller K contains only finite real-split values");
        caller_stiffness_max_abs =
            std::max(caller_stiffness_max_abs, std::abs(value));
    }
    check(std::isfinite(caller_stiffness_max_abs) &&
              caller_stiffness_max_abs > 0.0,
          "mixed dense Floquet caller K has a finite nonzero physical scale");

    constexpr double two_pi = 2.0 * 3.14159265358979323846;
    const double gamma0_m_per_a_s = fixture.payload.gamma0_m_per_a_s;
    const double bias_field_a_per_m = fixture.h_eff[2];
    const double saturation_a_per_m =
        fixture.payload.uniform_saturation_magnetisation_a_per_m;
    const double kittel_reference_frequency_hz =
        gamma0_m_per_a_s * bias_field_a_per_m / two_pi;
    const double energy_upper_frequency_hz =
        gamma0_m_per_a_s * (bias_field_a_per_m + saturation_a_per_m) / two_pi;
    const double frequency_min_hz = 0.90 * kittel_reference_frequency_hz;
    const double frequency_max_hz = 1.03 * energy_upper_frequency_hz;
    check(std::isfinite(kittel_reference_frequency_hz) &&
              std::isfinite(energy_upper_frequency_hz) &&
              std::isfinite(frequency_min_hz) &&
              std::isfinite(frequency_max_hz) &&
              kittel_reference_frequency_hz > 0.0 &&
              frequency_min_hz < kittel_reference_frequency_hz &&
              kittel_reference_frequency_hz < energy_upper_frequency_hz &&
              energy_upper_frequency_hz < frequency_max_hz,
          "mixed dense Floquet bracket follows the fixture Kittel and demag-energy bounds");

    const auto make_mixed_request = [&](const double *stiffness) {
        FullmagFemModalEigenRequest request = make_floquet_contour_request(
            fixture, stiffness, caller_gyrotropic.data(), 4u);
        request.target_frequency_hz = kittel_reference_frequency_hz;
        request.frequency_min_hz = frequency_min_hz;
        request.frequency_max_hz = frequency_max_hz;
        request.eigensolver_family = 1;
        request.completeness_policy = 0;
        request.mfem_mass_matrix_row_major = caller_tangent_mass.data();
        return request;
    };

    FullmagFemModalEigenRequest payload_only_request =
        make_floquet_contour_request(fixture, nullptr, nullptr);
    payload_only_request.target_frequency_hz = kittel_reference_frequency_hz;
    payload_only_request.frequency_min_hz = frequency_min_hz;
    payload_only_request.frequency_max_hz = frequency_max_hz;
    payload_only_request.eigensolver_family = 1;
    payload_only_request.completeness_policy = 0;
    FullmagFemFrequencyDomainResult payload_only_result =
        fullmag_fem_modal_eigen_solve(&payload_only_request);
    const char *payload_only_diagnostics = payload_only_result.diagnostics_json != nullptr
        ? payload_only_result.diagnostics_json : "<null>";
    const std::size_t payload_only_diagnostics_length = std::strlen(payload_only_diagnostics);
    const std::string payload_only_failure =
        "payload-only shared-domain Floquet routing must certify its sparse descriptor; status=" +
        std::to_string(static_cast<int>(payload_only_result.status)) +
        " error=" + std::string(payload_only_result.error_message != nullptr
            ? payload_only_result.error_message : "<null>").substr(0u, 512u) +
        " diagnostics_length=" + std::to_string(payload_only_diagnostics_length) +
        " diagnostics_truncated=" + (payload_only_diagnostics_length > 131072u ? "true" : "false") +
        " diagnostics=" + std::string(payload_only_diagnostics).substr(0u, 131072u) +
        " result=" + std::string(payload_only_result.result_json != nullptr
            ? payload_only_result.result_json : "<null>").substr(0u, 2048u);
    check(payload_only_result.status == FULLMAG_FEM_FD_OK &&
              contains(payload_only_result.result_json,
                       "\"floquet_descriptor_certified\":true"),
          payload_only_failure.c_str());
    check_recovery_provenance(
        "payload-only shared-domain Floquet result",
        payload_only_result);
    fullmag_fem_frequency_domain_result_destroy(&payload_only_result);

    FullmagFemModalEigenRequest mixed_request =
        make_mixed_request(caller_stiffness.data());
    FullmagFemFrequencyDomainResult mixed_result =
        fullmag_fem_modal_eigen_solve(&mixed_request);
    if (mixed_result.status != FULLMAG_FEM_FD_OK) {
        print_bounded_cabi_modal_result(
            "C ABI mixed shared-domain Floquet request",
            mixed_result);
    }
    check(mixed_result.status == FULLMAG_FEM_FD_OK,
          "mixed shared-domain Floquet request solves using caller K/G/M and provider K_demag");
    check_mixed_dense_lane_provenance(
        "mixed shared-domain Floquet result",
        mixed_result);
    // This physical fixture must return a certified mode, whether the dense
    // refill finishes or returns a valid best-effort partial. The explicitly
    // dimension-limited generic fixture below checks partial-pool transport.
    const double mixed_mode_count = extract_json_number(
        mixed_result.result_json,
        "\"accepted_mode_count\":",
        "modal_shared_domain_floquet_mixed_dense_real_split_contract");
    const double mixed_reported_count = extract_json_number(
        mixed_result.diagnostics_json,
        "\"returned_modes\":",
        "modal_shared_domain_floquet_mixed_dense_real_split_contract");
    check(std::isfinite(mixed_mode_count) && mixed_mode_count > 0.0 &&
              mixed_mode_count == mixed_reported_count &&
              mixed_mode_count <= static_cast<double>(mixed_request.requested_mode_count),
          "mixed shared-domain Floquet result transports its nonempty certified mode pool");
    check(contains(
              mixed_result.diagnostics_json,
              "\"deduplication_inner_product\":\"mfem_tangent_mass\"") &&
              contains(
                  mixed_result.diagnostics_json,
                  "\"deduplication_mass_matrix\":\"provided_dense_row_major\""),
          "mixed shared-domain Floquet solve and deduplication retain the caller's dense tangent mass");
    check(contains(mixed_result.diagnostics_json,
                   "\"dynamic_demag_k_operator\":{\"payload_kind\":\"dense_real_split_tangent_matrix\",\"value_count\":16") &&
              contains(mixed_result.result_json,
                       "\"floquet_descriptor_certified\":true") &&
              contains(mixed_result.result_json,
                       "\"potential_representation\":\"doubled_real_split_complex_coefficients\""),
          "mixed shared-domain Floquet result certifies the full real-split original descriptor");
    const double base_frequency_hz = extract_json_number(
        mixed_result.result_json,
        "\"frequency_hz\":",
        "modal_shared_domain_floquet_mixed_dense_real_split_contract_base");
    const double magnetic_relative_residual = extract_json_number(
        mixed_result.result_json,
        "\"magnetic_relative_residual\":",
        "modal_shared_domain_floquet_mixed_dense_real_split_contract_magnetic_residual");
    const double potential_relative_residual = extract_json_number(
        mixed_result.result_json,
        "\"potential_relative_residual\":",
        "modal_shared_domain_floquet_mixed_dense_real_split_contract_potential_residual");
    check(std::isfinite(base_frequency_hz) && base_frequency_hz > 0.0 &&
              base_frequency_hz >= frequency_min_hz &&
              base_frequency_hz <= frequency_max_hz &&
              std::isfinite(magnetic_relative_residual) &&
              std::isfinite(potential_relative_residual) &&
              magnetic_relative_residual >= 0.0 &&
              magnetic_relative_residual <= 1.0e-8 &&
              potential_relative_residual >= 0.0 &&
              potential_relative_residual <= 1.0e-8,
          "mixed shared-domain Floquet output lies in the fixture energy bracket and meets both 1e-8 original-descriptor residual gates");
    fullmag_fem_frequency_domain_result_destroy(&mixed_result);

    // A dimensionless global scaling preserves the real-split basis and
    // Hermitian structure while changing only the caller-owned physical K.
    std::vector<double> perturbed_stiffness = caller_stiffness;
    constexpr double caller_stiffness_scale = 1.05;
    for (double &value : perturbed_stiffness) {
        value *= caller_stiffness_scale;
    }
    FullmagFemModalEigenRequest perturbed_request =
        make_mixed_request(perturbed_stiffness.data());
    FullmagFemFrequencyDomainResult perturbed_result =
        fullmag_fem_modal_eigen_solve(&perturbed_request);
    check(perturbed_result.status == FULLMAG_FEM_FD_OK &&
              contains(perturbed_result.result_json,
                       "\"floquet_descriptor_certified\":true"),
          "a caller-perturbed K still passes its own full descriptor residual certificate");
    const double perturbed_frequency_hz = extract_json_number(
        perturbed_result.result_json,
        "\"frequency_hz\":",
        "modal_shared_domain_floquet_mixed_dense_real_split_contract_perturbed");
    const double perturbed_magnetic_relative_residual = extract_json_number(
        perturbed_result.result_json,
        "\"magnetic_relative_residual\":",
        "modal_shared_domain_floquet_mixed_dense_real_split_contract_perturbed_magnetic_residual");
    const double perturbed_potential_relative_residual = extract_json_number(
        perturbed_result.result_json,
        "\"potential_relative_residual\":",
        "modal_shared_domain_floquet_mixed_dense_real_split_contract_perturbed_potential_residual");
    check(std::isfinite(perturbed_frequency_hz) &&
              perturbed_frequency_hz > 0.0 &&
              perturbed_frequency_hz >= frequency_min_hz &&
              perturbed_frequency_hz <= frequency_max_hz &&
              std::isfinite(perturbed_magnetic_relative_residual) &&
              perturbed_magnetic_relative_residual >= 0.0 &&
              perturbed_magnetic_relative_residual <= 1.0e-8 &&
              std::isfinite(perturbed_potential_relative_residual) &&
              perturbed_potential_relative_residual >= 0.0 &&
              perturbed_potential_relative_residual <= 1.0e-8 &&
              std::abs(perturbed_frequency_hz - base_frequency_hz) /
                      base_frequency_hz >
                  1.0e-6,
          "dimensionlessly perturbed caller K changes frequency while both models stay inside the independent bracket and residual gates");
    fullmag_fem_frequency_domain_result_destroy(&perturbed_result);

    const std::vector<double> legacy_stiffness{
        1.0, 0.0,
        0.0, 1.0,
    };
    const std::vector<double> legacy_gyrotropic{
        0.0, -1.0,
        1.0, 0.0,
    };
    const std::vector<double> legacy_mass{
        1.0, 0.0,
        0.0, 1.0,
    };
    FullmagFemModalEigenRequest legacy_dimension_request =
        make_floquet_contour_request(
            fixture,
            legacy_stiffness.data(),
            legacy_gyrotropic.data(),
            2u);
    legacy_dimension_request.eigensolver_family = 1;
    legacy_dimension_request.completeness_policy = 0;
    legacy_dimension_request.mfem_mass_matrix_row_major = legacy_mass.data();
    reset_progress_capture();
    legacy_dimension_request.progress_callback = capture_progress;
    FullmagFemFrequencyDomainResult legacy_dimension_result =
        fullmag_fem_modal_eigen_solve(&legacy_dimension_request);
    check(legacy_dimension_result.status == FULLMAG_FEM_FD_VALIDATION_ERROR &&
              contains(legacy_dimension_result.diagnostics_json,
                       "\"reason\":\"floquet_shared_domain_dense_real_split_dimension_mismatch\""),
          "legacy q-dimensional dense K/G/M is rejected before provider demag attachment or reconstruction");
    check(g_progress_event_count == 0,
          "invalid legacy dense dimensions do not publish solve progress");
    fullmag_fem_frequency_domain_result_destroy(&legacy_dimension_result);
    if (require_certified_recovery) {
        std::printf(
            "INFO: payload-only sparse natural recovered_solve_count=%.0f; incidental_recovery_not_required\n",
            sparse_recovered_solve_count);
    }
#else
    std::printf("SKIP: modal_shared_domain_floquet_mixed_dense_real_split_requires_mfem_slepc\n");
#endif
}

void modal_v6_c_abi_relation_views_accept_golden_and_reject_digest_tamper()
{
    ModalCertificateV6CAbiGoldenFixture fixture{};
    fixture.initialize();
    check(fixture.native_binding.canonical_preimage_sha256[0] != '\0',
          "v6 golden fixture must produce a canonical preimage digest");

    fullmag_fem_mesh_desc sentinel_mesh{};
    std::uint32_t reduced_node[] = {0u};
    FullmagFemModalSharedDomainPayload payload = certificate_payload();
    payload.mesh = &sentinel_mesh;
    payload.scalar_reduced_node = reduced_node;
    payload.scalar_reduced_node_count = 1;
    payload.magnetic_reduced_node = reduced_node;
    payload.magnetic_reduced_node_count = 1;
    payload.canonical_preimage = fixture.native_binding.canonical_preimage.c_str();
    payload.canonical_preimage_len = fixture.native_binding.canonical_preimage.size();
    payload.canonical_preimage_sha256 = fixture.native_binding.canonical_preimage_sha256;
    payload.magnetic_class_digest_sha256 = fixture.native_binding.magnetic_class_digest_sha256;
    payload.scalar_class_digest_sha256 = fixture.native_binding.scalar_class_digest_sha256;
    payload.certificate_binding_v6 = &fixture.c_binding;

    FullmagFemModalEigenRequest request = base_request();
    request.poisson_airbox_periodic_mesh_certificate_schema =
        "periodic_mesh_certificate.v6";
    request.poisson_airbox_magnetic_pair_count = 1;
    request.poisson_airbox_airbox_pair_count = 1;
    request.mesh_generation_identity = "mesh-generation:fixture";
    request.canonical_preimage_sha256 = fixture.native_binding.canonical_preimage_sha256;
    request.shared_domain_payload = &payload;

    const FullmagFemModalCertificateV6Relation *saved_generators =
        fixture.c_binding.mesh_magnetic.generator_relations;
    fixture.c_binding.mesh_magnetic.generator_relations = nullptr;
    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "modal C ABI rejects a v6 view with a missing generator relation array");
    check(contains(result.diagnostics_json, "periodic_mesh_certificate_v6_c_abi_view_missing"),
          "modal C ABI reports a stable malformed v6 view token");
    fullmag_fem_frequency_domain_result_destroy(&result);
    fixture.c_binding.mesh_magnetic.generator_relations = saved_generators;

    result = fullmag_fem_modal_eigen_solve(&request);
    check(result.resolved_certificate_binding_status ==
              FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_ACCEPTED,
          "modal C ABI accepts a complete v6 relation-view binding before solver dispatch");
    check(!contains(result.diagnostics_json, "unsupported_abi_version"),
          "public v17 relation fixture is normalized to the internal v16 solver ABI");
    check(contains(result.resolved_canonical_preimage_sha256,
                   fixture.native_binding.canonical_preimage_sha256),
          "modal C ABI publishes the accepted v6 canonical binding digest");
    check(!contains(result.diagnostics_json, "canonical_certificate_binding_unverifiable"),
          "accepted v6 relation views must not be reported as unverifiable");
    fullmag_fem_frequency_domain_result_destroy(&result);

    payload.canonical_preimage = nullptr;
    payload.canonical_preimage_len = 0;
    result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "modal C ABI rejects complete v6 relation views without canonical preimage bytes");
    check(contains(result.diagnostics_json, "canonical_preimage_missing"),
          "modal C ABI reports missing canonical preimage bytes");
    fullmag_fem_frequency_domain_result_destroy(&result);
    payload.canonical_preimage = fixture.native_binding.canonical_preimage.c_str();
    payload.canonical_preimage_len = fixture.native_binding.canonical_preimage.size();

    payload.canonical_preimage_sha256 = nullptr;
    request.canonical_preimage_sha256 = nullptr;
    result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "modal C ABI rejects a v6 binding with a missing canonical digest");
    check(contains(result.diagnostics_json, "canonical_certificate_binding_unverifiable"),
          "modal C ABI reports a stable missing canonical digest reason");
    fullmag_fem_frequency_domain_result_destroy(&result);
    payload.canonical_preimage_sha256 = fixture.native_binding.canonical_preimage_sha256;
    request.canonical_preimage_sha256 = fixture.native_binding.canonical_preimage_sha256;

    payload.canonical_preimage_sha256 =
        "sha256:ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";
    request.canonical_preimage_sha256 = payload.canonical_preimage_sha256;
    result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "modal C ABI rejects a stale v6 canonical binding digest");
    check(contains(result.diagnostics_json,
                   "periodic_mesh_certificate_v6_binding_digest_mismatch"),
          "modal C ABI reports a stable v6 binding digest mismatch");
    fullmag_fem_frequency_domain_result_destroy(&result);
}

void modal_v18_is_fail_closed_and_v19_descriptor_validation_is_preserved()
{
    ModalCertificateV6CAbiGoldenFixture certificate_fixture{};
    certificate_fixture.initialize();
    ModalLinearizationDescriptorFixture descriptor_fixture{};
    double nodes_xyz[6] = {0.0, 0.0, 0.0, 1.0, 0.0, 0.0};
    fullmag_fem_mesh_desc sentinel_mesh{};
    sentinel_mesh.nodes_xyz = nodes_xyz;
    sentinel_mesh.nodes_xyz_len = 6;
    std::uint32_t reduced_node[] = {0u};
    fullmag_fem_frequency_domain_exchange_edge exchange_edge{0u, 1u, 1.0};
    FullmagFemModalSharedDomainPayload payload = certificate_payload();
    payload.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_V18_ABI_VERSION;
    payload.struct_size = sizeof(payload);
    payload.mesh = &sentinel_mesh;
    payload.scalar_reduced_node = reduced_node;
    payload.scalar_reduced_node_count = 1;
    payload.magnetic_reduced_node = reduced_node;
    payload.magnetic_reduced_node_count = 1;
    payload.equilibrium_m0_xyz = descriptor_fixture.equilibrium;
    payload.equilibrium_m0_xyz_count = 6;
    payload.canonical_preimage = certificate_fixture.native_binding.canonical_preimage.c_str();
    payload.canonical_preimage_len = certificate_fixture.native_binding.canonical_preimage.size();
    payload.canonical_preimage_sha256 =
        certificate_fixture.native_binding.canonical_preimage_sha256;
    payload.magnetic_class_digest_sha256 =
        certificate_fixture.native_binding.magnetic_class_digest_sha256;
    payload.scalar_class_digest_sha256 = certificate_fixture.native_binding.scalar_class_digest_sha256;
    payload.certificate_binding_v6 = &certificate_fixture.c_binding;
    descriptor_fixture.descriptor.linearization_state_digest = payload.linearization_state_digest;
    descriptor_fixture.descriptor.equilibrium_digest = payload.equilibrium_digest;

    FullmagFemModalEigenRequest request = base_request();
    request.poisson_airbox_periodic_mesh_certificate_schema = "periodic_mesh_certificate.v6";
    request.poisson_airbox_magnetic_pair_count = 1;
    request.poisson_airbox_airbox_pair_count = 1;
    request.mesh_generation_identity = "mesh-generation:fixture";
    request.canonical_preimage_sha256 =
        certificate_fixture.native_binding.canonical_preimage_sha256;
    request.shared_domain_payload = &payload;

    FullmagFemModalSharedDomainPayload short_payload = payload;
    short_payload.struct_size = static_cast<std::uint32_t>(
        offsetof(FullmagFemModalSharedDomainPayload, linearization_descriptor));
    request.shared_domain_payload = &short_payload;
    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "v18 modal payload with a short descriptor tail must fail closed");
    check(contains(result.diagnostics_json, "shared_payload_struct_size_too_small"),
          "v18 modal payload reports a short descriptor-tail reason");
    fullmag_fem_frequency_domain_result_destroy(&result);
    FullmagFemModalSharedDomainPayload v17_prefix_payload = payload;
    v17_prefix_payload.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_V17_ABI_VERSION;
    v17_prefix_payload.struct_size = static_cast<std::uint32_t>(
        offsetof(FullmagFemModalSharedDomainPayload, linearization_descriptor));
    request.shared_domain_payload = &v17_prefix_payload;
    result = fullmag_fem_modal_eigen_solve(&request);
#if FULLMAG_HAS_MFEM_STACK
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "complete v17 modal payload reaches the v17 solver boundary without reading v18 fields");
    check(contains(result.diagnostics_json, "shared_domain_assembly_failed"),
          "complete v17 modal payload reports the sentinel shared-domain assembly failure");
#else
    check(result.status == FULLMAG_FEM_FD_UNAVAILABLE,
          "complete v17 modal payload reaches the provider boundary without reading v18 fields");
    check(contains(result.diagnostics_json, "shared_domain_requires_mfem_stack"),
          "complete v17 modal payload reports the unavailable provider without assembly");
#endif
    fullmag_fem_frequency_domain_result_destroy(&result);
    FullmagFemModalSharedDomainPayload v16_prefix_payload = payload;
    v16_prefix_payload.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_V16_ABI_VERSION;
    v16_prefix_payload.struct_size = static_cast<std::uint32_t>(
        offsetof(FullmagFemModalSharedDomainPayload, mesh_generation_identity));
    request.shared_domain_payload = &v16_prefix_payload;
    result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "v16 modal payload must fail before reading v18 tail fields");
    check(contains(result.diagnostics_json, "shared_payload_struct_size_too_small"),
          "v16 modal payload reports a stable short-prefix reason");
    fullmag_fem_frequency_domain_result_destroy(&result);
    request.shared_domain_payload = &payload;

    result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "v18 modal payload without an acceptance tail must fail closed");
    check(contains(result.diagnostics_json, "equilibrium_acceptance_certificate_missing"),
          "v18 modal payload reports the missing acceptance-tail reason");
    fullmag_fem_frequency_domain_result_destroy(&result);

    payload.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION;
    payload.acceptance_criterion = "energy";
    payload.acceptance_metric_kind = "total_energy_plateau_range_j";
    payload.acceptance_unit = "J";
    payload.acceptance_metric_value = 1.0e-19;
    payload.acceptance_threshold = 1.0e-18;
    payload.acceptance_certificate_sha256 =
        "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const fd::EquilibriumAcceptanceCertificateDescriptor acceptance{
        payload.acceptance_criterion,
        payload.acceptance_metric_kind,
        payload.acceptance_unit,
        payload.acceptance_metric_value,
        payload.acceptance_threshold,
        payload.acceptance_certificate_sha256};
    char acceptance_error[128]{};
    check(fd::validate_equilibrium_acceptance_certificate(
              acceptance, acceptance_error) == fd::FrequencyDomainStatus::ok,
          "v19 descriptor fixture starts from a valid acceptance certificate");
    payload.linearization_descriptor = &descriptor_fixture.descriptor;
    descriptor_fixture.descriptor.coordinate_unit = "mm";
    result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "v19 modal payload rejects a non-SI descriptor unit");
    check(contains(result.diagnostics_json, "linearization_descriptor_unit_invalid"),
          "v19 modal payload reports the descriptor unit reason");
    fullmag_fem_frequency_domain_result_destroy(&result);
    descriptor_fixture.descriptor.coordinate_unit = "m";

    descriptor_fixture.descriptor.linearization_state_digest = "not-a-digest";
    result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "v19 modal payload rejects a malformed descriptor digest");
    check(contains(result.diagnostics_json, "linearization_descriptor_digest_invalid"),
          "v19 modal payload reports the descriptor digest reason");
    fullmag_fem_frequency_domain_result_destroy(&result);
    descriptor_fixture.descriptor.linearization_state_digest =
        payload.linearization_state_digest;

    descriptor_fixture.descriptor.linearization_state_digest =
        ModalLinearizationDescriptorFixture::kDigest;
    result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "v19 modal payload rejects a descriptor state-digest mismatch");
    check(contains(result.diagnostics_json, "linearization_descriptor_state_digest_mismatch"),
          "v19 modal payload reports the state-digest mismatch reason");
    fullmag_fem_frequency_domain_result_destroy(&result);
    descriptor_fixture.descriptor.linearization_state_digest =
        payload.linearization_state_digest;

    descriptor_fixture.descriptor.equilibrium_digest =
        "sha256:ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";
    result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "v19 modal payload rejects a descriptor equilibrium-digest mismatch");
    check(contains(result.diagnostics_json, "linearization_descriptor_equilibrium_digest_mismatch"),
          "v19 modal payload reports the equilibrium-digest mismatch reason");
    fullmag_fem_frequency_domain_result_destroy(&result);
    descriptor_fixture.descriptor.equilibrium_digest = payload.equilibrium_digest;

    descriptor_fixture.descriptor.tangent_frame_xyz_count = 0;
    result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "v19 modal payload rejects a descriptor with an incompatible array count");
    check(contains(result.diagnostics_json, "linearization_descriptor_state_arrays_invalid"),
          "v19 modal payload reports the descriptor array-count reason");
    fullmag_fem_frequency_domain_result_destroy(&result);

    descriptor_fixture.descriptor.tangent_frame_xyz_count = 12;
    descriptor_fixture.descriptor.exchange_edge_count = 1;
    result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "v19 modal payload rejects an inactive exchange view with a non-zero count");
    check(contains(result.diagnostics_json, "linearization_descriptor_exchange_invalid"),
          "v19 modal payload reports the inactive exchange-view reason");
    fullmag_fem_frequency_domain_result_destroy(&result);
    descriptor_fixture.descriptor.exchange_edge_count = 0;
    descriptor_fixture.descriptor.exchange_edges = &exchange_edge;
    result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "v19 modal payload rejects an inactive exchange view with a non-null pointer");
    check(contains(result.diagnostics_json, "linearization_descriptor_exchange_invalid"),
          "v19 modal payload reports the inactive exchange-pointer reason");
    fullmag_fem_frequency_domain_result_destroy(&result);

    descriptor_fixture.descriptor.term_presence_mask =
        FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE;
    descriptor_fixture.descriptor.exchange_term_digest = payload.linearization_state_digest;
    descriptor_fixture.descriptor.exchange_edge_count = 1;
    result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR &&
              contains(result.diagnostics_json, "linearization_descriptor_exchange_invalid"),
          "v19 modal payload rejects graph-only exchange without scalar material carrier");
    fullmag_fem_frequency_domain_result_destroy(&result);

    FullmagFemModalExchangeMaterialView material_view{};
    material_view.abi_version = FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_V1_ABI_VERSION;
    material_view.struct_size = sizeof(material_view);
    material_view.schema_version = FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_SCHEMA;
    material_view.material_kind = FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_KIND_AEX;
    material_view.exchange_stiffness_j_per_m = 1.0;
    payload.exchange_material_view = &material_view;
    descriptor_fixture.descriptor.exchange_edges = nullptr;
    descriptor_fixture.descriptor.exchange_edge_count = 0;
    result = fullmag_fem_modal_eigen_solve(&request);
    check(!contains(result.diagnostics_json, "linearization_descriptor_exchange_invalid"),
          "v19 modal payload accepts scalar exchange material carrier without graph edges");
    check(!contains(result.diagnostics_json, "exchange_material_view_invalid"),
          "v19 modal payload accepts a valid append-only exchange material view");
    fullmag_fem_frequency_domain_result_destroy(&result);

    material_view.exchange_stiffness_j_per_m = -1.0;
    result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "v19 modal payload rejects non-positive scalar exchange material");
    check(contains(result.diagnostics_json, "exchange_material_view_invalid"),
          "invalid scalar exchange material uses a stable reason");
    fullmag_fem_frequency_domain_result_destroy(&result);
    material_view.exchange_stiffness_j_per_m = 1.0;
    payload.exchange_material_view = nullptr;

    descriptor_fixture.descriptor.term_presence_mask = 0;
    descriptor_fixture.descriptor.exchange_term_digest = nullptr;
    descriptor_fixture.descriptor.exchange_edges = nullptr;
    descriptor_fixture.descriptor.exchange_edge_count = 0;
    result = fullmag_fem_modal_eigen_solve(&request);
    check(!contains(result.diagnostics_json, "linearization_descriptor_"),
          "v19 modal payload accepts a complete inactive-term descriptor");
    fullmag_fem_frequency_domain_result_destroy(&result);
}

void modal_certificate_boundary_rejects_stale_and_mismatched_identity()
{
    FullmagFemModalEigenRequest request = base_request();
    request.struct_size = sizeof(request);
    request.poisson_airbox_magnetic_pair_count = 1;
    request.poisson_airbox_airbox_pair_count = 1;
    request.poisson_airbox_periodic_mesh_certificate_schema =
        "periodic_mesh_certificate.v5";
    request.mesh_generation_identity = "mesh-generation:fixture";
    request.canonical_preimage_sha256 =
        "sha256:5c4867e34716043a16db534f5ffca90613cff84119573b5da0afdb2f1aafb6d2";

    FullmagFemModalSharedDomainPayload payload = certificate_payload();
    request.shared_domain_payload = &payload;
    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "modal C ABI rejects request/payload certificate schema disagreement");
    check(contains(result.diagnostics_json, "mesh_certificate_schema_mismatch"),
          "modal C ABI reports stable certificate schema mismatch reason");
    check(result.resolved_fallback_state == 0u,
          "certificate rejection must not select a fallback lane");
    check(contains(result.resolved_fallback_reason, "none"),
          "certificate rejection records fallback=none");
    fullmag_fem_frequency_domain_result_destroy(&result);

    request.poisson_airbox_periodic_mesh_certificate_schema =
        "periodic_mesh_certificate.v6";
    payload.mesh_certificate_digest = "stale-certificate";
    result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "modal C ABI rejects stale certificate identity before solve");
    check(contains(result.diagnostics_json, "invalid_mesh_certificate_digest"),
          "modal C ABI reports stable stale certificate identity reason");
    fullmag_fem_frequency_domain_result_destroy(&result);

    payload = certificate_payload();
    payload.struct_size =
        static_cast<std::uint32_t>(offsetof(FullmagFemModalSharedDomainPayload,
                                            mesh_certificate_map_binding_digest));
    result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "modal C ABI rejects a shared payload shorter than its certificate tail");
    check(contains(result.diagnostics_json, "shared_payload_struct_size_too_small"),
          "modal C ABI reports stable short payload reason");
    fullmag_fem_frequency_domain_result_destroy(&result);

    payload = certificate_payload();
    payload.struct_size = 0;
    result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "modal C ABI rejects an absent shared payload struct_size before tail dereference");
    check(contains(result.diagnostics_json, "shared_payload_struct_size_too_small"),
          "modal C ABI reports an absent shared payload prefix reason");
    fullmag_fem_frequency_domain_result_destroy(&result);

    fullmag_fem_mesh_desc sentinel_mesh{};
    std::uint32_t reduced_node[] = {0u};
    payload = certificate_payload();
    payload.mesh = &sentinel_mesh;
    payload.scalar_reduced_node = reduced_node;
    payload.scalar_reduced_node_count = 1;
    payload.magnetic_reduced_node = reduced_node;
    payload.magnetic_reduced_node_count = 1;
    payload.magnetic_pair_count = 2;
    result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "modal C ABI rejects a changed magnetic certificate pair count");
    check(contains(result.diagnostics_json, "certificate_pair_count_mismatch"),
          "modal C ABI reports the changed pair count with a stable token");
    fullmag_fem_frequency_domain_result_destroy(&result);

    FullmagFemModalSharedDomainPayload missing_identity = certificate_payload();
    missing_identity.bias_field_sample_id = nullptr;
    request.shared_domain_payload = &missing_identity;
    result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "modal C ABI rejects a missing certificate identity");
    check(contains(result.diagnostics_json, "missing_certificate_identity"),
          "modal C ABI reports the missing identity with a stable token");
    fullmag_fem_frequency_domain_result_destroy(&result);

    payload = certificate_payload();
    payload.mesh = &sentinel_mesh;
    payload.scalar_reduced_node = reduced_node;
    payload.scalar_reduced_node_count = 1;
    payload.magnetic_reduced_node = reduced_node;
    payload.magnetic_reduced_node_count = 1;
    payload.boundary_marker = 0;
    request.shared_domain_payload = &payload;
    result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "modal C ABI rejects an unknown airbox marker before assembly");
    check(contains(result.diagnostics_json, "unknown_airbox_marker"),
          "modal C ABI reports the unknown marker with a stable token");
    fullmag_fem_frequency_domain_result_destroy(&result);

    payload.boundary_marker = 1;
    payload.equilibrium_digest =
        "sha256:6123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "modal C ABI refuses a well-formed identity without a canonical binding verifier");
    check(contains(result.diagnostics_json, "canonical_certificate_binding_unverifiable"),
          "modal C ABI fails closed when the producer cannot prove canonical identity binding");
    check(result.resolved_certificate_binding_status ==
              FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_UNVERIFIABLE,
          "modal C ABI exposes an unverifiable certificate binding status");
    check(result.resolved_canonical_preimage_sha256 != nullptr &&
              result.resolved_canonical_preimage_sha256[0] == '\0',
          "modal C ABI does not publish a producer canonical digest without relation views");
    check(contains(result.resolved_certificate_binding_reason,
                   "canonical_certificate_binding_unverifiable"),
          "modal C ABI exposes the stable binding reason");
    fullmag_fem_frequency_domain_result_destroy(&result);
}

void modal_v17_certificate_preimage_validation_is_fail_closed()
{
    fullmag_fem_mesh_desc sentinel_mesh{};
    std::uint32_t reduced_node[] = {0u};
    ModalCertificateV6CAbiGoldenFixture fixture{};
    fixture.initialize();
    const auto bind_v6_payload = [&](FullmagFemModalSharedDomainPayload &payload) {
        payload.canonical_preimage = fixture.native_binding.canonical_preimage.c_str();
        payload.canonical_preimage_len = fixture.native_binding.canonical_preimage.size();
        payload.canonical_preimage_sha256 = fixture.native_binding.canonical_preimage_sha256;
        payload.magnetic_class_digest_sha256 =
            fixture.native_binding.magnetic_class_digest_sha256;
        payload.scalar_class_digest_sha256 =
            fixture.native_binding.scalar_class_digest_sha256;
        payload.certificate_binding_v6 = &fixture.c_binding;
    };
    FullmagFemModalEigenRequest request = base_request();
    request.poisson_airbox_periodic_mesh_certificate_schema =
        "periodic_mesh_certificate.v6";
    request.poisson_airbox_magnetic_pair_count = 1;
    request.poisson_airbox_airbox_pair_count = 1;
    request.mesh_generation_identity = "mesh-generation:fixture";
    request.canonical_preimage_sha256 = fixture.native_binding.canonical_preimage_sha256;

    FullmagFemModalSharedDomainPayload payload = certificate_payload();
    bind_v6_payload(payload);
    payload.mesh = &sentinel_mesh;
    payload.scalar_reduced_node = reduced_node;
    payload.scalar_reduced_node_count = 1;
    payload.magnetic_reduced_node = reduced_node;
    payload.magnetic_reduced_node_count = 1;
    request.shared_domain_payload = &payload;

    FullmagFemModalEigenRequest short_request = request;
    short_request.struct_size =
        static_cast<std::uint64_t>(offsetof(FullmagFemModalEigenRequest,
                                            mesh_generation_identity));
    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&short_request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "v17 modal request rejects a prefix shorter than certificate identity fields");
    check(contains(result.diagnostics_json, "struct_size_too_small"),
          "v17 modal request reports a short certificate prefix");
    fullmag_fem_frequency_domain_result_destroy(&result);

    FullmagFemModalSharedDomainPayload short_payload = payload;
    short_payload.struct_size = static_cast<std::uint32_t>(
        offsetof(FullmagFemModalSharedDomainPayload, mesh_generation_identity));
    request.shared_domain_payload = &short_payload;
    result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "v17 modal payload rejects a prefix shorter than certificate fields");
    check(contains(result.diagnostics_json, "shared_payload_struct_size_too_small"),
          "v17 modal payload reports a short certificate prefix");
    fullmag_fem_frequency_domain_result_destroy(&result);

    request.shared_domain_payload = &payload;
    payload.canonical_preimage_sha256 =
        "sha256:8c4867e34716043a16db534f5ffca90613cff84119573b5da0afdb2f1aafb6d2";
    request.canonical_preimage_sha256 = payload.canonical_preimage_sha256;
    result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "v17 modal payload rejects a mismatched canonical preimage digest");
    check(contains(result.diagnostics_json,
                   "periodic_mesh_certificate_v6_binding_digest_mismatch"),
          "v17 modal payload reports the specific v6 binding digest mismatch");
    check(result.resolved_certificate_binding_status ==
              FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
          "v17 digest mismatch reports invalid binding status");
    fullmag_fem_frequency_domain_result_destroy(&result);

    payload = certificate_payload();
    bind_v6_payload(payload);
    payload.mesh = &sentinel_mesh;
    payload.scalar_reduced_node = reduced_node;
    payload.scalar_reduced_node_count = 1;
    payload.magnetic_reduced_node = reduced_node;
    payload.magnetic_reduced_node_count = 1;
    static const char invalid_utf8[] = "canonical\xC0\xAF";
    payload.canonical_preimage = invalid_utf8;
    payload.canonical_preimage_len = sizeof(invalid_utf8) - 1u;
    payload.canonical_preimage_sha256 = fixture.native_binding.canonical_preimage_sha256;
    request.canonical_preimage_sha256 = payload.canonical_preimage_sha256;
    request.shared_domain_payload = &payload;
    result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "v17 modal payload rejects invalid UTF-8 canonical preimage bytes");
    check(contains(result.diagnostics_json, "canonical_preimage_utf8_invalid"),
          "v17 modal payload reports invalid UTF-8");
    fullmag_fem_frequency_domain_result_destroy(&result);

    payload = certificate_payload();
    bind_v6_payload(payload);
    payload.mesh = &sentinel_mesh;
    payload.scalar_reduced_node = reduced_node;
    payload.scalar_reduced_node_count = 1;
    payload.magnetic_reduced_node = reduced_node;
    payload.magnetic_reduced_node_count = 1;
    payload.canonical_preimage_len -= 1u;
    request.canonical_preimage_sha256 = payload.canonical_preimage_sha256;
    request.shared_domain_payload = &payload;
    result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "v17 modal payload rejects a canonical preimage length mismatch");
    check(contains(result.diagnostics_json, "canonical_preimage_digest_mismatch"),
          "v17 modal payload fails closed after a preimage length mismatch");
    fullmag_fem_frequency_domain_result_destroy(&result);

    payload = certificate_payload();
    bind_v6_payload(payload);
    payload.mesh = &sentinel_mesh;
    payload.scalar_reduced_node = reduced_node;
    payload.scalar_reduced_node_count = 1;
    payload.magnetic_reduced_node = reduced_node;
    payload.magnetic_reduced_node_count = 1;
    request.mesh_generation_identity = "mesh-generation:other";
    request.canonical_preimage_sha256 = payload.canonical_preimage_sha256;
    request.shared_domain_payload = &payload;
    result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "v17 modal request rejects a mismatched mesh generation identity");
    check(contains(result.diagnostics_json, "certificate_binding_identity_mismatch"),
          "v17 modal request reports identity mismatch");
    fullmag_fem_frequency_domain_result_destroy(&result);
}

void modal_result_provenance_is_resolved_or_explicitly_unavailable()
{
    FullmagFemModalEigenRequest request = base_request();
    request.struct_size = sizeof(request);
    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_UNAVAILABLE,
          "unsolved modal request remains unavailable");
    check(contains(result.resolved_engine_id, "unavailable"),
          "unavailable modal result exposes resolved engine state instead of requested AUTO");
    check(result.resolved_fallback_state == 0u,
          "unavailable modal result must not claim a fallback");
    check(contains(result.resolved_fallback_reason, "none"),
          "unavailable modal result records fallback=none");
    fullmag_fem_frequency_domain_result_destroy(&result);
}

void modal_result_destroy_is_safe_for_partial_allocation_and_repeated_calls()
{
    FullmagFemFrequencyDomainResult partial{};
    partial.error_message = new char[1]{'\0'};
    partial.mode_lambda = new FullmagFemComplex64[1]{};
    partial.mode_lambda_count = 1;
    partial.resolved_engine_id = new char[1]{'\0'};
    partial.resolved_canonical_preimage_sha256 = new char[1]{'\0'};
    partial.resolved_certificate_binding_reason = new char[1]{'\0'};
    fullmag_fem_frequency_domain_result_destroy(&partial);
    check(partial.error_message == nullptr && partial.mode_lambda == nullptr &&
              partial.resolved_engine_id == nullptr &&
              partial.resolved_canonical_preimage_sha256 == nullptr &&
              partial.resolved_certificate_binding_reason == nullptr,
          "destroy clears a partially allocated modal result");
    fullmag_fem_frequency_domain_result_destroy(&partial);
}

void modal_v18_result_is_frozen_and_strict_gpu_requires_v20_attestation()
{
    static_assert(FULLMAG_FEM_FREQUENCY_DOMAIN_RESULT_ABI_VERSION == 18u,
                  "the by-value modal result ABI must remain frozen at v18");

    FullmagFemModalEigenRequest request = base_request();
    request.execution_target = FULLMAG_FEM_MODAL_EXECUTION_PRODUCTION_GPU;
    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
    check(result.abi_version == FULLMAG_FEM_FREQUENCY_DOMAIN_RESULT_ABI_VERSION,
          "legacy by-value modal callers continue to receive the frozen v18 result");
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "strict production GPU through the v18 result ABI must fail closed");
    check(contains(result.diagnostics_json, "k0_poisson_airbox_gpu_attestation_abi_required"),
          "strict production GPU through v18 reports the v20 attestation requirement");
    fullmag_fem_frequency_domain_result_destroy(&result);
}

void modal_v20_short_envelope_is_rejected_before_any_write()
{
    FullmagFemFrequencyDomainResultV20 result{};
    std::memset(&result, 0xa5, sizeof(result));
    result.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_RESULT_V20_ABI_VERSION;
    result.struct_size =
        static_cast<std::uint32_t>(offsetof(FullmagFemFrequencyDomainResultV20,
                                            scientific_result_v18));
    std::array<std::uint8_t, sizeof(result)> before{};
    std::memcpy(before.data(), &result, sizeof(result));

    const FullmagFemModalEigenRequest request = base_request();
    check(fullmag_fem_modal_eigen_solve_v20(&request, &result) == FULLMAG_FEM_ERR_INVALID,
          "v20 modal solve rejects a short caller envelope");
    check(std::memcmp(before.data(), &result, sizeof(result)) == 0,
          "v20 modal solve rejects a short caller envelope before any write");
}

void modal_v20_strict_gpu_attestation_is_present_complete_and_known()
{
    FullmagFemModalEigenRequest request = base_request();
    request.execution_target = FULLMAG_FEM_MODAL_EXECUTION_PRODUCTION_GPU;

    FullmagFemFrequencyDomainResultV20 result{};
    result.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_RESULT_V20_ABI_VERSION;
    result.struct_size = sizeof(result);
    check(fullmag_fem_modal_eigen_solve_v20(&request, &result) == FULLMAG_FEM_OK,
          "v20 modal solve accepts a complete caller envelope");
    check(result.scientific_result_v18.abi_version ==
              FULLMAG_FEM_FREQUENCY_DOMAIN_RESULT_ABI_VERSION,
          "v20 envelope embeds the frozen scientific v18 result");
    check(result.gpu_attestation != nullptr,
          "strict production GPU v20 result rejects completion without an attestation");
    check(result.gpu_attestation->abi_version ==
              FULLMAG_FEM_MODAL_GPU_ATTESTATION_V1_ABI_VERSION,
          "strict production GPU v20 result rejects an unknown attestation ABI");
    check(result.gpu_attestation->struct_size >= sizeof(FullmagFemModalGpuAttestationV1),
          "strict production GPU v20 result rejects a short attestation before tail access");
    check(result.gpu_attestation->measurement_state ==
              FULLMAG_FEM_MODAL_GPU_MEASUREMENT_UNAVAILABLE,
          "strict production GPU v20 result rejects an unknown attestation measurement state");
    check(result.gpu_attestation->device_residency_verified == 0u,
          "T3-only v20 sidecar must not promote full object-graph residency");
    check((result.gpu_attestation->measurement_coverage_flags &
               ~FULLMAG_FEM_MODAL_GPU_COVERAGE_SETUP) == 0u,
          "T3-only v20 sidecar must not claim T4 or export coverage");
    check(result.scientific_result_v18.status != FULLMAG_FEM_FD_OK,
          "unavailable GPU attestation cannot mark a strict production result complete");

    fullmag_fem_frequency_domain_result_v20_destroy(&result);
    check(result.abi_version == FULLMAG_FEM_FREQUENCY_DOMAIN_RESULT_V20_ABI_VERSION &&
              result.struct_size == sizeof(result) &&
              result.gpu_attestation == nullptr &&
              result.scientific_result_v18.status ==
                  static_cast<FullmagFemFrequencyDomainStatus>(0),
          "v20 destroy clears the complete envelope while preserving its caller header");
    fullmag_fem_frequency_domain_result_v20_destroy(&result);
}

void modal_v20_tiny_validation_rejects_forced_production_gpu()
{
    constexpr double stiffness_matrix_row_major[] = {1.0, 0.0, 0.0, 1.0};
    constexpr double gyrotropic_mass_row_major[] = {0.0, -1.0, 1.0, 0.0};

    FullmagFemModalEigenRequest request = base_request();
    request.execution_target = FULLMAG_FEM_MODAL_EXECUTION_PRODUCTION_GPU;
    request.tiny_validation_enabled = 1;
    request.tiny_validation_tangent_dof_count = 2;
    request.tiny_validation_stiffness_matrix_row_major = stiffness_matrix_row_major;
    request.tiny_validation_mass_matrix_row_major = gyrotropic_mass_row_major;

    FullmagFemFrequencyDomainResultV20 result{};
    result.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_RESULT_V20_ABI_VERSION;
    result.struct_size = sizeof(result);
    check(fullmag_fem_modal_eigen_solve_v20(&request, &result) == FULLMAG_FEM_OK,
          "v20 accepts the forced-GPU tiny-conflict request envelope");
    const FullmagFemFrequencyDomainResult &scientific_result =
        result.scientific_result_v18;
    check(scientific_result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "forced production GPU with a tiny fixture is rejected before validation solve");
    check(contains(
              scientific_result.diagnostics_json,
              "tiny_validation_production_gpu_conflict"),
          "forced-GPU tiny rejection reports its explicit conflict reason");
    check(scientific_result.resolved_execution_target ==
              FULLMAG_FEM_MODAL_EXECUTION_PRODUCTION_GPU,
          "rejection preserves the explicitly requested GPU target as resolved target");
    check(scientific_result.resolved_fallback_state ==
              0u &&
              contains(scientific_result.resolved_fallback_reason, "none"),
          "forced-GPU tiny rejection records no CPU or validation fallback");
    check(contains(
              scientific_result.resolved_engine_id,
              "production_gpu_tiny_validation_rejected"),
          "resolved engine identifies the rejected GPU/tiny combination");
    check(!contains(
              scientific_result.diagnostics_json,
              "\"tiny_validation_solver\":true") &&
              !contains(
                  scientific_result.result_json,
                  "\"tiny_validation_solver\":true"),
          "the forced-GPU request never enters the toy validation solver");
    check(result.gpu_attestation != nullptr &&
              result.gpu_attestation->measurement_state ==
                  FULLMAG_FEM_MODAL_GPU_MEASUREMENT_UNAVAILABLE &&
              result.gpu_attestation->fallback_state ==
                  FULLMAG_FEM_MODAL_GPU_FALLBACK_NONE,
          "rejected GPU request remains unavailable with no attested fallback");

    fullmag_fem_frequency_domain_result_v20_destroy(&result);
}

void modal_v20_destroy_is_safe_for_partial_allocation_and_repeated_calls()
{
    FullmagFemFrequencyDomainResultV20 partial{};
    partial.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_RESULT_V20_ABI_VERSION;
    partial.struct_size = sizeof(partial);
    partial.scientific_result_v18.error_message = new char[1]{'\0'};
    partial.gpu_attestation = new FullmagFemModalGpuAttestationV1{};
    partial.gpu_attestation->device_name = new char[1]{'\0'};

    fullmag_fem_frequency_domain_result_v20_destroy(&partial);
    check(partial.abi_version == FULLMAG_FEM_FREQUENCY_DOMAIN_RESULT_V20_ABI_VERSION &&
              partial.struct_size == sizeof(partial) &&
              partial.scientific_result_v18.error_message == nullptr &&
              partial.gpu_attestation == nullptr,
          "v20 destroy clears a partially allocated result envelope");
    fullmag_fem_frequency_domain_result_v20_destroy(&partial);
}

void modal_shift_invert_finds_macrospin_mode()
{
    constexpr double stiffness_matrix_row_major[] = {1.0, 0.0, 0.0, 1.0};
    constexpr double gyrotropic_mass_row_major[] = {0.0, -1.0, 1.0, 0.0};

    FullmagFemModalEigenRequest request = base_request();
    request.tiny_validation_enabled = 1;
    request.tiny_validation_tangent_dof_count = 2;
    request.tiny_validation_stiffness_matrix_row_major = stiffness_matrix_row_major;
    request.tiny_validation_mass_matrix_row_major = gyrotropic_mass_row_major;

    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
    if (result.status != FULLMAG_FEM_FD_OK) {
        std::fprintf(stderr,
                     "DIAG: tiny macrospin status=%d error=%s diagnostics=%s result=%s\n",
                     static_cast<int>(result.status),
                     result.error_message != nullptr ? result.error_message : "",
                     result.diagnostics_json != nullptr ? result.diagnostics_json : "",
                     result.result_json != nullptr ? result.result_json : "");
    }
    check(result.status == FULLMAG_FEM_FD_OK, "macrospin modal validation should succeed");
    check(contains(result.diagnostics_json, "\"tiny_validation_solver\":true"),
          "macrospin modal validation diagnostics identify validation lane");
    check(contains(result.result_json, "\"status\":\"ok\""),
          "macrospin modal result reports ok");
    check(contains(result.result_json, "\"accepted_mode_count\":1"),
          "macrospin modal result accepts one positive-frequency mode");
    check(result.resolved_execution_target == FULLMAG_FEM_MODAL_EXECUTION_VALIDATION,
          "tiny validation reports the execution lane selected by the solver");
    check(result.resolved_spectral_transform_kind ==
              FULLMAG_FEM_MODAL_SPECTRAL_TRANSFORM_SHIFT_INVERT,
          "tiny validation reports its actual shift-invert transform");
    check(contains(result.resolved_engine_id, "tiny_validation_modal_eigen"),
          "tiny validation reports the actual modal engine without JSON inference");
    check(result.resolved_fallback_state == 0u &&
              contains(result.resolved_fallback_reason, "none"),
          "tiny validation records that no fallback was used");
    const double frequency_hz =
        extract_json_number(
            result.result_json,
            "\"frequency_hz\":",
            "modal_shift_invert_finds_macrospin_mode");
    check(std::abs(frequency_hz - 0.15915494309189535) < 1.0e-12,
          "macrospin modal frequency matches 1/(2*pi)");
    fullmag_fem_frequency_domain_result_destroy(&result);
}

void modal_shift_invert_residual_below_tolerance()
{
    constexpr double stiffness_matrix_row_major[] = {1.0, 0.0, 0.0, 1.0};
    constexpr double gyrotropic_mass_row_major[] = {0.0, -1.0, 1.0, 0.0};

    FullmagFemModalEigenRequest request = base_request();
    request.tiny_validation_enabled = 1;
    request.tiny_validation_tangent_dof_count = 2;
    request.tiny_validation_stiffness_matrix_row_major = stiffness_matrix_row_major;
    request.tiny_validation_mass_matrix_row_major = gyrotropic_mass_row_major;

    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_OK, "macrospin residual validation should succeed");
    const double residual =
        extract_json_number(
            result.result_json,
            "\"relative_residual\":",
            "modal_shift_invert_residual_below_tolerance");
    check(residual <= request.residual_tolerance,
          "macrospin modal residual must satisfy requested tolerance");
    fullmag_fem_frequency_domain_result_destroy(&result);
}

void modal_shift_invert_validation_reports_slepc_adapter_configuration()
{
    constexpr double stiffness_matrix_row_major[] = {1.0, 0.0, 0.0, 1.0};
    constexpr double gyrotropic_mass_row_major[] = {0.0, -1.0, 1.0, 0.0};

    FullmagFemModalEigenRequest request = base_request();
    request.tiny_validation_enabled = 1;
    request.tiny_validation_tangent_dof_count = 2;
    request.tiny_validation_stiffness_matrix_row_major = stiffness_matrix_row_major;
    request.tiny_validation_mass_matrix_row_major = gyrotropic_mass_row_major;

    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_OK,
          "macrospin SLEPc modal validation should succeed");
#if FULLMAG_FEM_WITH_SLEPC
    check(contains(result.diagnostics_json, "\"solver_adapter\":\"slepc_modal_eigen\""),
          "macrospin validation diagnostics must name the SLEPc modal adapter");
    check(contains(result.diagnostics_json, "\"solver_family\":\"slepc_shift_invert_validation\""),
          "macrospin validation diagnostics must report the SLEPc shift-invert family");
    check(contains(result.diagnostics_json, "\"eps_type\":\"krylovschur\""),
          "macrospin validation diagnostics must report the SLEPc EPS type");
    check(contains(result.diagnostics_json, "\"slepc_problem_type\":\"gnhep\""),
          "macrospin validation diagnostics must report the generalized non-Hermitian problem type");
    check(contains(result.diagnostics_json, "\"spectral_transform\":\"shift_invert\""),
          "macrospin validation diagnostics must report shift-invert spectral transform");
    check(contains(result.diagnostics_json, "\"which_eigenpairs\":\"target_magnitude\""),
          "macrospin validation diagnostics must report target-magnitude eigenpair selection");
    check(contains(result.diagnostics_json, "\"ksp_type\":\"preonly\""),
          "macrospin validation diagnostics must report the shifted linear KSP type");
    check(contains(result.diagnostics_json, "\"pc_type\":\"lu\""),
          "macrospin validation diagnostics must report the shifted linear PC type");
    check(contains(result.diagnostics_json, "\"ksp_rtol\":"),
          "macrospin validation diagnostics must report KSP relative tolerance");
    check(contains(result.diagnostics_json, "\"ksp_atol\":"),
          "macrospin validation diagnostics must report KSP absolute tolerance");
    check(contains(result.diagnostics_json, "\"ksp_max_iterations\":128"),
          "macrospin validation diagnostics must report KSP iteration cap");
    check(contains(result.diagnostics_json, "\"ksp_final_residual\":"),
          "macrospin validation diagnostics must report final KSP residual");
    check(contains(result.result_json, "\"solver_adapter\":\"slepc_modal_eigen\""),
          "macrospin validation result must name the SLEPc modal adapter");
#else
    check(contains(result.diagnostics_json, "\"solver_family\":\"analytic_validation_shift_target\""),
          "non-SLEPc macrospin validation keeps the analytic validation family");
#endif
    const double diagnostics_shift_frequency_hz =
        extract_json_number(
            result.diagnostics_json,
            "\"shift_frequency_hz\":",
            "modal_shift_invert_validation_reports_slepc_adapter_configuration");
    check(std::abs(diagnostics_shift_frequency_hz - request.target_frequency_hz) < 1.0e-15,
          "macrospin validation diagnostics must report the requested shift frequency");
    const double diagnostics_shift_omega_rad_s =
        extract_json_number(
            result.diagnostics_json,
            "\"shift_omega_rad_s\":",
            "modal_shift_invert_validation_reports_slepc_adapter_configuration");
    check(std::abs(diagnostics_shift_omega_rad_s - 2.0 * M_PI * request.target_frequency_hz) < 1.0e-15,
          "macrospin validation diagnostics must report the angular shift");
    const double result_shift_frequency_hz =
        extract_json_number(
            result.result_json,
            "\"shift_frequency_hz\":",
            "modal_shift_invert_validation_reports_slepc_adapter_configuration");
    check(std::abs(result_shift_frequency_hz - request.target_frequency_hz) < 1.0e-15,
          "macrospin validation result must report the requested shift frequency");
    const double result_shift_omega_rad_s =
        extract_json_number(
            result.result_json,
            "\"shift_omega_rad_s\":",
            "modal_shift_invert_validation_reports_slepc_adapter_configuration");
    check(std::abs(result_shift_omega_rad_s - 2.0 * M_PI * request.target_frequency_hz) < 1.0e-15,
          "macrospin validation result must report the angular shift");
    fullmag_fem_frequency_domain_result_destroy(&result);
}

void modal_shift_invert_reports_ksp_iterations()
{
    constexpr double stiffness_matrix_row_major[] = {1.0, 0.0, 0.0, 1.0};
    constexpr double gyrotropic_mass_row_major[] = {0.0, -1.0, 1.0, 0.0};

    reset_progress_capture();
    FullmagFemModalEigenRequest request = base_request();
    request.tiny_validation_enabled = 1;
    request.tiny_validation_tangent_dof_count = 2;
    request.tiny_validation_stiffness_matrix_row_major = stiffness_matrix_row_major;
    request.tiny_validation_mass_matrix_row_major = gyrotropic_mass_row_major;
    request.progress_callback = capture_progress;

    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_OK, "progress-reporting modal validation should succeed");
    check(contains(g_last_progress_json, "\"solver_phase\":\"solving_shift_invert\""),
          "modal progress phase reports solving_shift_invert");
    check(contains(g_last_progress_json, "\"outer_iteration\":1"),
          "modal progress reports outer iterations");
    check(contains(g_last_progress_json, "\"linear_iteration\":1"),
          "modal progress reports shifted linear iterations");
    check(contains(g_last_progress_json, "\"accepted_mode_count\":1"),
          "modal progress reports accepted mode count");
    const double current_shift_hz =
        extract_json_number(
            g_last_progress_json,
            "\"current_shift_hz\":",
            "modal_shift_invert_reports_ksp_iterations");
    check(std::abs(current_shift_hz - request.target_frequency_hz) < 1.0e-15,
          "modal progress preserves the legacy current shift");
    const double shift_frequency_hz =
        extract_json_number(
            g_last_progress_json,
            "\"shift_frequency_hz\":",
            "modal_shift_invert_reports_ksp_iterations");
    check(std::abs(shift_frequency_hz - request.target_frequency_hz) < 1.0e-15,
          "modal progress reports shift frequency provenance");
    const double shift_omega_rad_s =
        extract_json_number(
            g_last_progress_json,
            "\"shift_omega_rad_s\":",
            "modal_shift_invert_reports_ksp_iterations");
    check(std::abs(shift_omega_rad_s - 2.0 * M_PI * request.target_frequency_hz) < 1.0e-15,
          "modal progress reports angular shift provenance");
    fullmag_fem_frequency_domain_result_destroy(&result);
}

void modal_shift_invert_cancel_returns_interrupted()
{
    constexpr double stiffness_matrix_row_major[] = {1.0, 0.0, 0.0, 1.0};
    constexpr double gyrotropic_mass_row_major[] = {0.0, -1.0, 1.0, 0.0};

    FullmagFemModalEigenRequest request = base_request();
    request.tiny_validation_enabled = 1;
    request.tiny_validation_tangent_dof_count = 2;
    request.tiny_validation_stiffness_matrix_row_major = stiffness_matrix_row_major;
    request.tiny_validation_mass_matrix_row_major = gyrotropic_mass_row_major;
    request.cancel_requested = always_cancel;

    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_INTERRUPTED,
          "modal cancellation must report interrupted");
    check(contains(result.diagnostics_json, "\"status\":\"interrupted\""),
          "cancelled modal diagnostics report interrupted");
    check(contains(result.diagnostics_json, "\"stop_reason\":\"cancel_requested\""),
          "cancelled modal diagnostics report cancel stop reason");
    check(contains(result.result_json, "\"status\":\"interrupted\""),
          "cancelled modal result reports interrupted");
    fullmag_fem_frequency_domain_result_destroy(&result);
}

void frequency_window_reports_unresolved_subwindow()
{
    constexpr double stiffness_matrix_row_major[] = {1.0, 0.0, 0.0, 1.0};
    constexpr double gyrotropic_mass_row_major[] = {0.0, -1.0, 1.0, 0.0};

    FullmagFemModalEigenRequest request = base_request();
    request.target_kind = "frequency_window";
    request.frequency_min_hz = 0.1;
    request.frequency_max_hz = 0.5;
    request.max_outer_iterations = 0;
    request.tiny_validation_enabled = 1;
    request.tiny_validation_tangent_dof_count = 2;
    request.tiny_validation_stiffness_matrix_row_major = stiffness_matrix_row_major;
    request.tiny_validation_mass_matrix_row_major = gyrotropic_mass_row_major;

    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_SOLVE_ERROR,
          "unresolved frequency window must not report ok");
    check(contains(result.diagnostics_json, "\"window_completeness\""),
          "unresolved frequency window diagnostics include completeness");
    check(contains(result.diagnostics_json, "\"status\":\"partial_convergence\""),
          "unresolved frequency window reports partial convergence");
    check(contains(result.diagnostics_json, "\"stop_reason\":\"max_iterations\""),
          "unresolved frequency window records max_iterations stop reason");
    check(contains(result.result_json, "\"window_completeness\":\"partial_convergence\""),
          "unresolved frequency window result exposes completeness status");
    fullmag_fem_frequency_domain_result_destroy(&result);
}

void frequency_window_wide_auto_selects_contour_interval_solver()
{
    constexpr double stiffness_matrix_row_major[] = {1.0, 0.0, 0.0, 1.0};
    constexpr double gyrotropic_mass_row_major[] = {0.0, -1.0, 1.0, 0.0};

    reset_progress_capture();
    FullmagFemModalEigenRequest request = base_request();
    request.target_kind = "frequency_window";
    request.frequency_min_hz = 0.1;
    request.frequency_max_hz = 0.5;
    request.eigensolver_family = 0;
    request.tiny_validation_enabled = 1;
    request.tiny_validation_tangent_dof_count = 2;
    request.tiny_validation_stiffness_matrix_row_major = stiffness_matrix_row_major;
    request.tiny_validation_mass_matrix_row_major = gyrotropic_mass_row_major;
    request.progress_callback = capture_progress;

    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_OK,
          "wide frequency window should select the contour interval solver");
    check(contains(result.diagnostics_json, "\"resolved_solver_family\":\"contour_interval\""),
          "wide frequency window diagnostics expose the contour solver family");
    check(contains(result.diagnostics_json, "\"solver_selection_reason\":\"frequency_window_relative_width_ge_0.5\""),
          "wide frequency window diagnostics expose resolved policy");
    check(contains(result.diagnostics_json, "\"contour_point_count\":16"),
          "contour diagnostics expose contour point count");
    check(contains(result.diagnostics_json, "\"certified_count\":true"),
          "contour diagnostics expose certified contour count separately");
    check(contains(result.result_json, "\"window_completeness\":\"certified\""),
          "contour interval result exposes certified window completeness");
    check(g_progress_event_count == 16,
          "contour interval solve must emit one progress event per contour point");
    check(contains(g_last_progress_json, "\"solver_phase\":\"solving_contour_interval\""),
          "contour progress reports solving_contour_interval");
    check(contains(g_last_progress_json, "\"contour_point_index\":15"),
          "contour progress reports the final contour point index");
    fullmag_fem_frequency_domain_result_destroy(&result);
}

void modal_frequency_window_production_payload_contour_accepts_multiple_modes()
{
    constexpr double stiffness_matrix_row_major[] = {
        1.0, 0.0, 0.0, 0.0,
        0.0, 1.0, 0.0, 0.0,
        0.0, 0.0, 2.0, 0.0,
        0.0, 0.0, 0.0, 2.0,
    };
    constexpr double gyrotropic_matrix_row_major[] = {
        0.0, -1.0, 0.0, 0.0,
        1.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, -1.0,
        0.0, 0.0, 1.0, 0.0,
    };

    reset_progress_capture();
    FullmagFemModalEigenRequest request = base_request();
    request.target_kind = "frequency_window";
    request.frequency_min_hz = 0.1;
    request.frequency_max_hz = 0.5;
    request.requested_mode_count = 4;
    request.eigensolver_family = 2;
    request.completeness_policy = 1;
    request.mfem_operator_enabled = 1;
    request.mfem_tangent_dof_count = 4;
    request.mfem_stiffness_matrix_row_major = stiffness_matrix_row_major;
    request.mfem_gyrotropic_matrix_row_major = gyrotropic_matrix_row_major;
    request.operator_request.operator_diagnostics_json =
        "{\"operator_family\":\"mfem_linearized_llg\",\"tangent_dof_count\":4}";
    request.progress_callback = capture_progress;

    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
#if FULLMAG_FEM_WITH_SLEPC
    check(result.status == FULLMAG_FEM_FD_OK,
          "multi-mode production contour payload should solve through the contour interval adapter");
    check(contains(result.diagnostics_json, "\"resolved_solver_family\":\"contour_interval\""),
          "multi-mode contour diagnostics expose the contour solver family");
    check(contains(result.diagnostics_json, "\"solver_model\":\"contour_interval_production_cpu_dense\""),
          "multi-mode contour diagnostics publish the production contour solver model");
    check(contains(result.diagnostics_json, "\"solver_family\":\"contour_interval_production_cpu_dense\""),
          "multi-mode contour diagnostics report the production contour family");
    check(contains(result.diagnostics_json, "\"estimated_mode_count\":2"),
          "multi-mode contour diagnostics publish the certified mode count");
    check(contains(result.diagnostics_json, "\"projection_rank\":2"),
          "multi-mode contour diagnostics publish projector rank");
    check(contains(result.diagnostics_json, "\"accepted_mode_count\":2"),
          "multi-mode contour diagnostics accept both modes");
    check(contains(result.result_json, "\"accepted_mode_count\":2"),
          "multi-mode contour result accepts both modes");
    check(contains(result.result_json, "\"frequency_hz\":0.159154943091895"),
          "multi-mode contour result includes the lower positive mode");
    check(contains(result.result_json, "\"frequency_hz\":0.318309886183790"),
          "multi-mode contour result includes the upper positive mode");
    check(contains(result.result_json,
                   "\"mode_vector_transport\":\"typed_abi_v18\""),
          "multi-mode contour result identifies typed ABI vector transport");
    check(!contains(result.result_json, "\"mode_vector_real\":[") &&
              !contains(result.result_json, "\"mode_vector_imag\":["),
          "multi-mode contour result keeps numeric vectors out of JSON");
    check(contains(result.result_json, "\"phi_layout\":null") &&
              !contains(result.result_json, "\"potential_representation\":"),
          "generic contour modes report zero phi without a coefficient representation");
    check(result.mode_count == 2 && result.mode_lambda_count == 2 &&
              result.mode_residual_count == 2 && result.q_dof_count == 4 &&
              result.phi_dof_count == 0 && result.mode_q_complex_count == 8 &&
              result.mode_phi_complex_count == 0 && result.mode_cluster_id_count == 0,
          "multi-mode contour C ABI reports exact accepted mode and vector shapes");
    check(result.mode_lambda != nullptr && result.mode_q_complex != nullptr &&
              result.mode_residuals != nullptr &&
              std::abs(result.mode_lambda[0].imag) <
                  std::abs(result.mode_lambda[1].imag),
          "multi-mode contour typed lambdas preserve ascending accepted-frequency order");
    bool contour_typed_values_finite = result.mode_q_complex != nullptr &&
        result.mode_residuals != nullptr;
    for (std::uint64_t value_index = 0;
         contour_typed_values_finite && value_index < result.mode_q_complex_count;
         ++value_index) {
        contour_typed_values_finite = contour_typed_values_finite &&
            std::isfinite(result.mode_q_complex[value_index].real) &&
            std::isfinite(result.mode_q_complex[value_index].imag);
    }
    for (std::uint64_t mode_index = 0;
         contour_typed_values_finite && mode_index < result.mode_residual_count;
         ++mode_index) {
        contour_typed_values_finite = contour_typed_values_finite &&
            std::isfinite(result.mode_residuals[mode_index]) &&
            result.mode_residuals[mode_index] >= 0.0;
    }
    check(contour_typed_values_finite,
          "multi-mode contour typed q and residual buffers remain finite");
    check(contains(result.result_json, "\"window_completeness\":\"certified\""),
          "multi-mode contour result exposes certified window completeness");
    check(g_progress_event_count == 16,
          "multi-mode production contour payload must emit one progress event per contour point");
#else
    check(result.status == FULLMAG_FEM_FD_UNAVAILABLE,
          "multi-mode production contour payload remains unavailable without SLEPc");
#endif
    fullmag_fem_frequency_domain_result_destroy(&result);
    check(result.mode_q_complex == nullptr && result.mode_lambda == nullptr &&
              result.mode_q_complex_count == 0 && result.mode_count == 0,
          "multi-mode contour C ABI destroy releases and clears typed buffers");
}

void textured_tet4_nodal_tangent_lift_reports_interior_normal_component()
{
    constexpr std::uint64_t node_count = 4u;
    const double diagonal = std::sqrt(0.5);
    const double equilibrium_xyz[] = {
        0.0, 0.0, 1.0,
        1.0, 0.0, 0.0,
        0.0, 1.0, 0.0,
        diagonal, 0.0, diagonal,
    };
    fd::TangentFrameNode tangent_frames[node_count]{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(
            equilibrium_xyz, node_count, tangent_frames, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "textured Tet4 nodal unit magnetizations produce tangent frames");

    const double tangent_coordinates[] = {
        1.0, 0.0,
        1.0, 0.0,
        1.0, 0.0,
        1.0, 0.0,
    };
    double lifted_delta_xyz[3u * node_count]{};
    fd::lift_tangent_to_full(
        tangent_frames, tangent_coordinates, node_count, lifted_delta_xyz);

    constexpr double nodal_roundoff_bound =
        128.0 * std::numeric_limits<double>::epsilon();
    double max_nodal_normal_component = 0.0;
    for (std::uint64_t node = 0u; node < node_count; ++node) {
        const double nodal_normal_component = fd::dot3(
            tangent_frames[node].m, lifted_delta_xyz + 3u * node);
        check(
            std::isfinite(nodal_normal_component) &&
                std::abs(nodal_normal_component) <= nodal_roundoff_bound,
            "the lifted P1 perturbation is tangent at every node to roundoff");
        max_nodal_normal_component = std::max(
            max_nodal_normal_component, std::abs(nodal_normal_component));
    }

    // At the Tet4 barycenter, all four P1 shape functions are exactly 1/4.
    constexpr double shape_value = 0.25;
    double interpolated_m0[3]{};
    double interpolated_delta[3]{};
    for (std::uint64_t node = 0u; node < node_count; ++node) {
        for (std::uint64_t axis = 0u; axis < 3u; ++axis) {
            interpolated_m0[axis] +=
                shape_value * equilibrium_xyz[3u * node + axis];
            interpolated_delta[axis] +=
                shape_value * lifted_delta_xyz[3u * node + axis];
        }
    }
    const double interpolated_m0_norm =
        std::sqrt(fd::dot3(interpolated_m0, interpolated_m0));
    check(
        std::isfinite(interpolated_m0_norm) && interpolated_m0_norm > 0.0,
        "textured Tet4 interpolated m0 is finite and nonzero");
    for (double &component : interpolated_m0) {
        component /= interpolated_m0_norm;
    }
    const double interior_normal_component =
        fd::dot3(interpolated_m0, interpolated_delta);
    check(
        std::isfinite(interior_normal_component) &&
            std::abs(interior_normal_component) > nodal_roundoff_bound,
        "the normalized interior m0 reports the expected nonzero P1 approximation component");

    // Record this pointwise component as the nodal P1 interpolation approximation;
    // it is not a solver rejection or a pointwise-tangency acceptance criterion.
    std::fprintf(
        stdout,
        "MEASURE: g6_textured_tet4_nodal_tangent_lift "
        "nodal_max_abs_normal=%.17g interior_normal_component=%.17g "
        "classification=nodal_P1_approximation_not_solver_failure\n",
        max_nodal_normal_component,
        interior_normal_component);
}

void modal_gamma_cabi_route_preserves_authored_k()
{
    namespace fd = fullmag::fem::frequency_domain;

    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "MFEM modal payload tangent frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.zeeman_enabled = true;
    descriptor.mfem_mesh_available = true;

    fd::MfemTangentSpaceLayout layout{};
    fd::MfemTangentSpaceDiagnostics layout_diagnostics{};
    check(
        fd::build_mfem_tangent_space_layout(descriptor, &layout, &layout_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "MFEM modal payload tangent layout succeeds");

    const double h_ext_a_per_m[] = {0.0, 0.0, 1.0};
    const double tangent_lumped_mass[] = {2.0};
    double stiffness_matrix_row_major[4]{};
    double dynamic_mass_matrix_row_major[4]{};
    double tangent_mass_matrix_row_major[4]{};
    fd::MfemModalDenseOperatorPayloadResult payload_result{};
    const fd::FrequencyDomainStatus payload_status =
        fd::assemble_mfem_modal_dense_operator_payload(
            fd::MfemModalDenseOperatorPayloadProblem{
                descriptor,
                layout,
                &node,
                nullptr,
                0,
                h_ext_a_per_m,
                nullptr,
                0.0,
                nullptr,
                tangent_lumped_mass,
                1.0,
                0.0,
                stiffness_matrix_row_major,
                dynamic_mass_matrix_row_major,
                tangent_mass_matrix_row_major,
                4,
            },
            &payload_result);

    check(payload_status == fd::FrequencyDomainStatus::ok,
          "MFEM modal dense payload assembly succeeds");
    check(payload_result.tangent_dof_count == 2,
          "MFEM modal payload keeps tangent DOF count");
    check(std::strcmp(payload_result.payload_kind, "dense_linearized_mfem_operator") == 0,
          "MFEM modal payload reports dense linearized payload kind");
    check(std::strcmp(payload_result.algebraic_form, "first_order_complex") == 0,
          "MFEM modal payload reports first-order complex algebraic form");
    check(std::abs(payload_result.max_abs_tangent_mass_matrix - 2.0) < 1.0e-12,
          "MFEM modal payload reports tangent mass matrix scale");
    check(std::abs(stiffness_matrix_row_major[1] + 1.0) < 1.0e-12,
          "MFEM modal payload dynamic matrix k01");
    check(std::abs(stiffness_matrix_row_major[2] - 1.0) < 1.0e-12,
          "MFEM modal payload dynamic matrix k10");
    check(std::abs(stiffness_matrix_row_major[0]) < 1.0e-12,
          "MFEM modal payload dynamic matrix k00");
    check(std::abs(stiffness_matrix_row_major[3]) < 1.0e-12,
          "MFEM modal payload dynamic matrix k11");
    check(std::abs(dynamic_mass_matrix_row_major[0] - 1.0) < 1.0e-12,
          "MFEM modal payload mass matrix m00");
    check(std::abs(dynamic_mass_matrix_row_major[1]) < 1.0e-12,
          "MFEM modal payload mass matrix m01");
    check(std::abs(dynamic_mass_matrix_row_major[2]) < 1.0e-12,
          "MFEM modal payload mass matrix m10");
    check(std::abs(dynamic_mass_matrix_row_major[3] - 1.0) < 1.0e-12,
          "MFEM modal payload mass matrix m11");
    check(std::abs(tangent_mass_matrix_row_major[0] - 2.0) < 1.0e-12,
          "MFEM modal payload tangent mass matrix mt00");
    check(std::abs(tangent_mass_matrix_row_major[1]) < 1.0e-12,
          "MFEM modal payload tangent mass matrix mt01");
    check(std::abs(tangent_mass_matrix_row_major[2]) < 1.0e-12,
          "MFEM modal payload tangent mass matrix mt10");
    check(std::abs(tangent_mass_matrix_row_major[3] - 2.0) < 1.0e-12,
          "MFEM modal payload tangent mass matrix mt11");
    check(std::abs(payload_result.linearized_pencil_gamma0_m_per_a_s - 1.0) < 1.0e-12,
          "MFEM modal payload publishes canonical pencil gamma0 metadata");
    const fd::MfemLinearizedPencilDependency shared_dependency{
        descriptor, layout, &node, nullptr, 0, h_ext_a_per_m, 3,
        nullptr, 0, 0.0, nullptr, 0, 1.0, 0.0,
        nullptr, 0, nullptr, 0, nullptr, 0, 0.0,
        nullptr, 0, nullptr, nullptr, 0, false,
    };
    const std::string driven_dependency_digest =
        fd::mfem_linearized_pencil_dependency_digest(shared_dependency);
    const auto true_residual_pencil = fd::LinearizedDynamicPencil::from_real_callbacks(
        fd::dynamic_pencil_metadata_from_legacy_gamma0(
            1.0, fd::FrequencyDomainPhaseConvention::exp_i_omega_t),
        2,
        {},
        driven_dependency_digest,
        "mfem_linearized_cpu_jvp.v1");
    check(std::strcmp(payload_result.dependency_digest, driven_dependency_digest.c_str()) == 0,
          "modal payload and driven operator share dynamic-demag and static-periodic provenance");
    check(true_residual_pencil.dependency_digest() == driven_dependency_digest,
          "true residual provenance uses the driven dependency digest");
    check(std::strcmp(payload_result.operator_digest, true_residual_pencil.digest().c_str()) == 0,
          "one MFEM dependency fixture gives modal and true-residual paths one canonical pencil identity");

    FullmagFemModalEigenRequest request = base_request();
    request.target_kind = "frequency_window";
    request.frequency_min_hz = 0.1;
    request.frequency_max_hz = 0.2;
    request.eigensolver_family = 1;
    request.mfem_operator_enabled = 1;
    request.mfem_tangent_dof_count = payload_result.tangent_dof_count;
    request.mfem_stiffness_matrix_row_major = stiffness_matrix_row_major;
    request.mfem_gyrotropic_matrix_row_major = dynamic_mass_matrix_row_major;
    request.mfem_mass_matrix_row_major = tangent_mass_matrix_row_major;
    request.mfem_linearized_pencil_dependency_digest = payload_result.dependency_digest;
    request.mfem_linearized_pencil_gamma0_m_per_a_s =
        payload_result.linearized_pencil_gamma0_m_per_a_s;
    request.operator_request.operator_diagnostics_json =
        "{\"operator_family\":\"mfem_linearized_llg\",\"payload_kind\":\"dense_linearized_mfem_operator\"}";
    request.operator_request.spin_wave_bc_kind = "floquet";
    // Each component lies on the closed Gamma boundary although the vector norm exceeds it.
    constexpr double k_vector_rad_m[] = {1.0e-12, -1.0e-12, 1.0e-12};
    request.operator_request.k_vector_rad_m = k_vector_rad_m;
    request.operator_request.k_vector_len = 3;

    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
    const std::string diagnostics_json = result.diagnostics_json != nullptr
        ? result.diagnostics_json
        : "";
#if FULLMAG_FEM_WITH_SLEPC
    check(result.status == FULLMAG_FEM_FD_OK,
          "MFEM-assembled modal payload should solve through production SLEPc path");
    check(contains(diagnostics_json.c_str(), "\"execution_lane\":\"production_cpu\""),
          "MFEM-assembled modal payload diagnostics report production lane");
    check(contains(diagnostics_json.c_str(), payload_result.operator_digest),
          "magnetic modal route publishes the payload's canonical pencil digest");
    check(contains(
              diagnostics_json.c_str(),
              "\"linearized_dynamic_pencil_gamma0_m_per_a_s\":1"),
          "magnetic modal route reports payload-sourced canonical pencil metadata");
    check(contains(diagnostics_json.c_str(), "\"solver_family\":\"slepc_multi_shift_invert_production_cpu_dense\""),
          "MFEM-assembled modal payload diagnostics report production multi-shift SLEPc family");
    check(contains(diagnostics_json.c_str(), "\"solver_model\":\"slepc_multi_shift_invert_production_cpu_dense\""),
          "a vector on the componentwise Gamma boundary routes through the production K0 modal solver");
    check(contains(
              diagnostics_json.c_str(),
              "\"deduplication_inner_product\":\"mfem_tangent_mass\"") &&
              contains(
                  diagnostics_json.c_str(),
                  "\"deduplication_mass_matrix\":\"provided_dense_row_major\""),
          "MFEM-assembled modal payload diagnostics report the caller's validated dense tangent mass");
    const double frequency_hz =
        extract_json_number(
            result.result_json,
            "\"frequency_hz\":",
            "modal_gamma_cabi_route_preserves_authored_k");
    check(std::abs(frequency_hz - 0.15915494309189535) < 1.0e-10,
          "MFEM-assembled modal payload frequency matches one radian per second");
#else
    check(result.status == FULLMAG_FEM_FD_UNAVAILABLE,
          "MFEM-assembled modal payload remains unavailable without SLEPc");
#endif
    check(!contains(
              diagnostics_json.c_str(),
              "\"production_cpu_rejection_reason\":\"production_cpu_modal_nonzero_k_floquet_operator_missing\""),
          "a Gamma-class C ABI vector does not request the nonzero-k Floquet operator");
    const std::string k_vector_marker = "\"k_vector_rad_m\":[";
    const std::size_t k_vector_position =
        diagnostics_json.find(k_vector_marker);
    bool preserved_authored_k_vector = false;
    if (k_vector_position != std::string::npos) {
        const char *components = diagnostics_json.c_str() +
            k_vector_position + k_vector_marker.size();
        char *kx_end = nullptr;
        const double kx = std::strtod(components, &kx_end);
        bool parsed_components = kx_end != components && *kx_end == ',';
        double ky = 0.0;
        double kz = 0.0;
        if (parsed_components) {
            const char *ky_begin = kx_end + 1;
            char *ky_end = nullptr;
            ky = std::strtod(ky_begin, &ky_end);
            parsed_components = ky_end != ky_begin && *ky_end == ',';
            if (parsed_components) {
                const char *kz_begin = ky_end + 1;
                char *kz_end = nullptr;
                kz = std::strtod(kz_begin, &kz_end);
                parsed_components = kz_end != kz_begin && *kz_end == ']';
            }
        }
        preserved_authored_k_vector = parsed_components &&
            kx == k_vector_rad_m[0] && ky == k_vector_rad_m[1] &&
            kz == k_vector_rad_m[2];
    }
    check(preserved_authored_k_vector,
          "public C ABI diagnostics preserve all authored Floquet k components exactly");
    check(contains(diagnostics_json.c_str(), "\"k_vector_len\":3"),
          "public C ABI diagnostics preserve the authored k-vector length");
    fullmag_fem_frequency_domain_result_destroy(&result);

    const double empty_slice_backing[] = {2.0e-12, 0.0, 0.0};
    FullmagFemModalEigenRequest empty_raw_k_request = request;
    empty_raw_k_request.operator_request.k_vector_rad_m = empty_slice_backing;
    empty_raw_k_request.operator_request.k_vector_len = 0;
    FullmagFemFrequencyDomainResult empty_raw_k_result =
        fullmag_fem_modal_eigen_solve(&empty_raw_k_request);
    const std::string empty_raw_diagnostics =
        empty_raw_k_result.diagnostics_json != nullptr
            ? empty_raw_k_result.diagnostics_json
            : "";
#if FULLMAG_FEM_WITH_SLEPC
    check(empty_raw_k_result.status == FULLMAG_FEM_FD_OK,
          "a zero-count raw C ABI k slice remains the legacy implicit-Gamma route");
#else
    check(empty_raw_k_result.status == FULLMAG_FEM_FD_UNAVAILABLE,
          "a zero-count raw C ABI k slice remains unavailable only for missing SLEPc");
#endif
    check(!contains(
              empty_raw_diagnostics.c_str(),
              "\"production_cpu_rejection_reason\":\"production_cpu_modal_nonzero_k_floquet_operator_missing\""),
          "a zero-count raw C ABI pointer is ignored rather than routed as nonzero-k");
    check(empty_raw_diagnostics.find("\"k_vector_rad_m\"") == std::string::npos,
          "an omitted zero-count C ABI slice is not serialized as a k-vector");
    fullmag_fem_frequency_domain_result_destroy(&empty_raw_k_result);
}

void production_cpu_modal_eigen_direct_entry_validates_floquet_k()
{
    const double malformed_k[] = {1.0, 0.0};
    const double nonfinite_k[] = {
        std::numeric_limits<double>::quiet_NaN(), 0.0, 0.0};
    struct InvalidFloquetVectorCase {
        const double *values;
        int length;
    };
    const InvalidFloquetVectorCase invalid_cases[] = {
        {malformed_k, 2},
        {nonfinite_k, 3},
        {nullptr, 3},
        {malformed_k, -1},
    };
    for (const auto &invalid_case : invalid_cases) {
        fd::ModalEigenRequest invalid_request{};
        invalid_request.operator_request.spin_wave_bc_kind = "floquet";
        invalid_request.operator_request.k_vector_rad_m = invalid_case.values;
        invalid_request.operator_request.k_vector_len = invalid_case.length;
        const fd::FrequencyDomainContractResult invalid_result =
            fd::production_cpu_modal_eigen_unavailable(invalid_request, nullptr);
        check(invalid_result.status == fd::FrequencyDomainStatus::validation_error,
              "direct production CPU entry rejects every malformed declared Floquet vector");
        check(invalid_result.diagnostics_json.find("\"k_vector_rad_m\"") ==
                  std::string::npos &&
                  invalid_result.diagnostics_json.find("nan") == std::string::npos,
              "invalid Floquet k errors omit the raw vector so NaN cannot break JSON");
    }

    const double empty_slice_backing[] = {2.0e-12, 0.0, 0.0};
    fd::ModalEigenRequest empty_raw_request{};
    empty_raw_request.operator_request.spin_wave_bc_kind = "floquet";
    empty_raw_request.operator_request.k_vector_rad_m = empty_slice_backing;
    empty_raw_request.operator_request.k_vector_len = 0;
    const fd::FrequencyDomainContractResult empty_raw_result =
        fd::production_cpu_modal_eigen_unavailable(empty_raw_request, nullptr);
    check(empty_raw_result.status == fd::FrequencyDomainStatus::unavailable &&
              empty_raw_result.diagnostics_json.find(
                  "production_cpu_modal_nonzero_k_floquet_operator_missing") ==
                  std::string::npos,
          "direct production entry treats a nonnull zero-count raw slice as implicit Gamma");

    fd::ModalEigenRequest empty_raw_with_fixed = empty_raw_request;
    empty_raw_with_fixed.has_floquet_k_vector = true;
    empty_raw_with_fixed.floquet_k_vector_rad_per_m[0] = 2.0e-12;
    empty_raw_with_fixed.floquet_k_vector_rad_per_m[1] = 0.0;
    empty_raw_with_fixed.floquet_k_vector_rad_per_m[2] = 0.0;
    const fd::FrequencyDomainContractResult fixed_fallback_result =
        fd::production_cpu_modal_eigen_unavailable(empty_raw_with_fixed, nullptr);
    check(fixed_fallback_result.status == fd::FrequencyDomainStatus::unavailable &&
              fixed_fallback_result.diagnostics_json.find(
                  "production_cpu_modal_nonzero_k_floquet_operator_missing") !=
                  std::string::npos,
          "a zero-count raw view selects the declared fixed vector when present");

    fd::ModalEigenRequest legacy_non_floquet_request{};
    const fd::FrequencyDomainContractResult legacy_result =
        fd::production_cpu_modal_eigen_unavailable(legacy_non_floquet_request, nullptr);
    check(legacy_result.status == fd::FrequencyDomainStatus::unavailable,
          "a valid non-Floquet legacy request remains on its existing production route");
}

void modal_dynamic_demag_materialization_preserves_legacy_s_sign()
{
    namespace fd = fullmag::fem::frequency_domain;

    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "dynamic-demag modal payload tangent frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.demag_enabled = true;
    descriptor.demag_kind = fd::FrequencyDomainDemagKind::static_k0;
    descriptor.mfem_mesh_available = true;

    fd::MfemTangentSpaceLayout layout{};
    fd::MfemTangentSpaceDiagnostics layout_diagnostics{};
    check(
        fd::build_mfem_tangent_space_layout(descriptor, &layout, &layout_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "dynamic-demag modal payload tangent layout succeeds");

    const double tangent_lumped_mass[] = {1.0};
    // For H_demag = D e_j, legacy S(:, j) = (H_demag[1], -H_demag[0]), while
    // the canonical JVP is L=-S. With D=[[2,5],[7,11]], legacy S is
    // [[7,11],[-2,-5]], proving both tangent basis columns are materialized.
    const double demag_tangent_matrix_row_major[] = {2.0, 5.0, 7.0, 11.0};
    double stiffness_matrix_row_major[4]{};
    double dynamic_mass_matrix_row_major[4]{};
    double tangent_mass_matrix_row_major[4]{};
    fd::MfemModalDenseOperatorPayloadResult payload_result{};
    const fd::FrequencyDomainStatus payload_status =
        fd::assemble_mfem_modal_dense_operator_payload(
            fd::MfemModalDenseOperatorPayloadProblem{
                descriptor,
                layout,
                &node,
                nullptr,
                0,
                nullptr,
                nullptr,
                0.0,
                nullptr,
                tangent_lumped_mass,
                1.0,
                0.0,
                stiffness_matrix_row_major,
                dynamic_mass_matrix_row_major,
                tangent_mass_matrix_row_major,
                4,
                nullptr,
                0,
                nullptr,
                nullptr,
                0.0,
                demag_tangent_matrix_row_major,
                4,
                "dynamic_demag_provider.v1",
                nullptr,
                0,
                false,
            },
            &payload_result);

    check(payload_status == fd::FrequencyDomainStatus::ok,
          "dynamic-demag modal dense payload assembly succeeds");
    check(std::abs(stiffness_matrix_row_major[0] - 7.0) < 1.0e-12,
          "dynamic-demag legacy S materializes column-zero first entry");
    check(std::abs(stiffness_matrix_row_major[1] - 11.0) < 1.0e-12,
          "dynamic-demag legacy S materializes column-one first entry");
    check(std::abs(stiffness_matrix_row_major[2] + 2.0) < 1.0e-12,
          "dynamic-demag legacy S materializes column-zero second entry");
    check(std::abs(stiffness_matrix_row_major[3] + 5.0) < 1.0e-12,
          "dynamic-demag legacy S materializes column-one second entry");
}

void modal_shift_invert_dense_full_2x2_payload_accepts_k0_kittel_macrospin()
{
    constexpr double mu0 = 1.25663706212e-6;
    constexpr double gamma0_rad_s_per_a_m = 2.211e5;
    constexpr double field_t = 0.02;
    constexpr double field_a_per_m = field_t / mu0;
    constexpr double omega_rad_s = gamma0_rad_s_per_a_m * field_a_per_m;
    constexpr double expected_frequency_hz = omega_rad_s / (2.0 * M_PI);
    const double stiffness_matrix_row_major[] = {
        omega_rad_s,
        0.0,
        0.0,
        omega_rad_s,
    };
    constexpr double gyrotropic_mass_row_major[] = {
        0.0,
        1.0,
        -1.0,
        0.0,
    };
    constexpr double tangent_mass_row_major[] = {
        1.0,
        0.0,
        0.0,
        1.0,
    };

    FullmagFemModalEigenRequest request = base_request();
    request.target_kind = "frequency_window";
    request.target_frequency_hz = 2.55e9;
    request.frequency_min_hz = 100.0e6;
    request.frequency_max_hz = 5.0e9;
    request.eigensolver_family = 1;
    request.mfem_operator_enabled = 1;
    request.mfem_tangent_dof_count = 2;
    request.mfem_stiffness_matrix_row_major = stiffness_matrix_row_major;
    request.mfem_gyrotropic_matrix_row_major = gyrotropic_mass_row_major;
    request.mfem_mass_matrix_row_major = tangent_mass_row_major;
    request.operator_request.operator_diagnostics_json =
        "{\"operator_family\":\"rust_full_2x2_dense_operator\","
        "\"payload_kind\":\"rust_full_2x2_dense_operator\"}";

    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
#if FULLMAG_FEM_WITH_SLEPC
    check(result.status == FULLMAG_FEM_FD_OK,
          "full_2x2 Kittel dense payload should solve through production SLEPc path");
    check(contains(result.result_json, "\"accepted_mode_count\":1"),
          "full_2x2 Kittel dense payload accepts one positive-frequency mode");
    const double frequency_hz =
        extract_json_number(
            result.result_json,
            "\"frequency_hz\":",
            "modal_shift_invert_dense_full_2x2_payload_accepts_k0_kittel_macrospin");
    check(std::abs(frequency_hz - expected_frequency_hz) / expected_frequency_hz < 1.0e-10,
          "full_2x2 Kittel dense payload frequency matches gamma0 H/(2*pi)");
#else
    check(result.status == FULLMAG_FEM_FD_UNAVAILABLE,
          "full_2x2 Kittel dense payload remains unavailable without SLEPc");
#endif
    fullmag_fem_frequency_domain_result_destroy(&result);
}

void modal_shift_invert_sparse_payload_can_be_assembled_from_mfem_operator()
{
    namespace fd = fullmag::fem::frequency_domain;

    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "MFEM sparse modal payload tangent frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.zeeman_enabled = true;
    descriptor.mfem_mesh_available = true;

    fd::MfemTangentSpaceLayout layout{};
    fd::MfemTangentSpaceDiagnostics layout_diagnostics{};
    check(
        fd::build_mfem_tangent_space_layout(descriptor, &layout, &layout_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "MFEM sparse modal payload tangent layout succeeds");

    const double h_ext_a_per_m[] = {0.0, 0.0, 1.0};
    const double tangent_lumped_mass[] = {2.0};
    uint32_t dynamic_offsets[3]{};
    uint32_t dynamic_columns[2]{};
    double dynamic_values[2]{};
    uint32_t gyrotropic_offsets[3]{};
    uint32_t gyrotropic_columns[2]{};
    double gyrotropic_values[2]{};
    uint32_t mass_offsets[3]{};
    uint32_t mass_columns[2]{};
    double mass_values[2]{};
    fd::MfemModalSparseOperatorPayloadResult payload_result{};
    const fd::FrequencyDomainStatus payload_status =
        fd::assemble_mfem_modal_sparse_operator_payload(
            fd::MfemModalSparseOperatorPayloadProblem{
                fd::MfemModalDenseOperatorPayloadProblem{
                    descriptor,
                    layout,
                    &node,
                    nullptr,
                    0,
                    h_ext_a_per_m,
                    nullptr,
                    0.0,
                    nullptr,
                    tangent_lumped_mass,
                    1.0,
                    0.0,
                    nullptr,
                    nullptr,
                    nullptr,
                    0,
                },
                fd::MfemModalCsrOutputBuffer{
                    dynamic_offsets,
                    3,
                    dynamic_columns,
                    2,
                    dynamic_values,
                    2,
                },
                fd::MfemModalCsrOutputBuffer{
                    gyrotropic_offsets,
                    3,
                    gyrotropic_columns,
                    2,
                    gyrotropic_values,
                    2,
                },
                fd::MfemModalCsrOutputBuffer{
                    mass_offsets,
                    3,
                    mass_columns,
                    2,
                    mass_values,
                    2,
                },
                1.0e-15,
            },
            &payload_result);

    check(payload_status == fd::FrequencyDomainStatus::ok,
          "MFEM modal sparse payload assembly succeeds");
    check(payload_result.tangent_dof_count == 2,
          "MFEM sparse modal payload keeps tangent DOF count");
    check(std::strcmp(payload_result.payload_kind, "sparse_csr_from_dense_linearized_mfem_operator") == 0,
          "MFEM sparse modal payload reports materialized sparse payload kind");
    check(payload_result.dynamic_matrix_nnz == 2,
          "MFEM sparse modal dynamic matrix keeps two nonzero entries");
    check(payload_result.dynamic_mass_matrix_nnz == 2,
          "MFEM sparse modal gyrotropic mass matrix keeps two nonzero entries");
    check(payload_result.tangent_mass_matrix_nnz == 2,
          "MFEM sparse modal tangent mass matrix keeps two nonzero entries");
    check(dynamic_offsets[0] == 0 && dynamic_offsets[1] == 1 && dynamic_offsets[2] == 2,
          "MFEM sparse modal dynamic row offsets are compact");
    check(dynamic_columns[0] == 1 && dynamic_columns[1] == 0,
          "MFEM sparse modal dynamic columns preserve off-diagonal gyrotropic structure");
    check(std::abs(dynamic_values[0] + 1.0) < 1.0e-12,
          "MFEM sparse modal dynamic first value");
    check(std::abs(dynamic_values[1] - 1.0) < 1.0e-12,
          "MFEM sparse modal dynamic second value");
    check(gyrotropic_offsets[0] == 0 && gyrotropic_offsets[1] == 1 && gyrotropic_offsets[2] == 2,
          "MFEM sparse modal gyrotropic row offsets are compact");
    check(gyrotropic_columns[0] == 0 && gyrotropic_columns[1] == 1,
          "MFEM sparse modal gyrotropic columns preserve diagonal mass");
    check(std::abs(gyrotropic_values[0] - 1.0) < 1.0e-12,
          "MFEM sparse modal gyrotropic first value");
    check(std::abs(gyrotropic_values[1] - 1.0) < 1.0e-12,
          "MFEM sparse modal gyrotropic second value");
    check(mass_offsets[0] == 0 && mass_offsets[1] == 1 && mass_offsets[2] == 2,
          "MFEM sparse modal tangent mass row offsets are compact");
    check(mass_columns[0] == 0 && mass_columns[1] == 1,
          "MFEM sparse modal tangent mass columns preserve diagonal mass");
    check(std::abs(mass_values[0] - 2.0) < 1.0e-12,
          "MFEM sparse modal tangent mass first value");
    check(std::abs(mass_values[1] - 2.0) < 1.0e-12,
          "MFEM sparse modal tangent mass second value");

    FullmagFemModalEigenRequest request = base_request();
    request.target_kind = "frequency_window";
    request.frequency_min_hz = 0.1;
    request.frequency_max_hz = 0.2;
    request.eigensolver_family = 1;
    request.mfem_sparse_operator_enabled = 1;
    request.mfem_sparse_stiffness_csr =
        FullmagFemCsrMatrixView{2, 2, dynamic_offsets, 3, dynamic_columns, payload_result.dynamic_matrix_nnz, dynamic_values, payload_result.dynamic_matrix_nnz};
    request.mfem_sparse_gyrotropic_csr =
        FullmagFemCsrMatrixView{2, 2, gyrotropic_offsets, 3, gyrotropic_columns, payload_result.dynamic_mass_matrix_nnz, gyrotropic_values, payload_result.dynamic_mass_matrix_nnz};
    request.mfem_sparse_mass_csr =
        FullmagFemCsrMatrixView{2, 2, mass_offsets, 3, mass_columns, payload_result.tangent_mass_matrix_nnz, mass_values, payload_result.tangent_mass_matrix_nnz};
    request.operator_request.operator_diagnostics_json =
        "{\"operator_family\":\"mfem_linearized_llg\",\"payload_kind\":\"sparse_csr_from_dense_linearized_mfem_operator\"}";

    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
#if FULLMAG_FEM_WITH_SLEPC
    if (result.status != FULLMAG_FEM_FD_OK) {
        std::fprintf(
            stderr,
            "FAIL-DIAGNOSTICS: generic_mfem_sparse status=%d error=%.1024s diagnostics=%s result=%s\n",
            static_cast<int>(result.status),
            result.error_message != nullptr ? result.error_message : "null",
            result.diagnostics_json != nullptr ? result.diagnostics_json : "null",
            result.result_json != nullptr ? result.result_json : "null");
    }
    check(result.status == FULLMAG_FEM_FD_OK,
          "MFEM-assembled sparse modal payload should solve through production SLEPc path");
    check(contains(result.diagnostics_json, "\"mfem_operator_payload\":\"sparse_csr\""),
          "MFEM-assembled sparse modal payload diagnostics report sparse CSR payload");
    check(contains(result.diagnostics_json, "\"solver_model\":\"slepc_multi_shift_invert_production_cpu_sparse_csr\""),
          "MFEM-assembled sparse modal payload diagnostics report sparse multi-shift SLEPc family");
    check(contains(result.diagnostics_json, "\"deduplication_mass_matrix\":\"provided_sparse_csr\""),
          "MFEM-assembled sparse modal payload diagnostics report provided sparse tangent mass");
#else
    check(result.status == FULLMAG_FEM_FD_UNAVAILABLE,
          "MFEM-assembled sparse modal payload remains unavailable without SLEPc");
#endif
    check(!contains(result.diagnostics_json, "\"mfem_operator_payload\":\"dense_gyrotropic_matrix\""),
          "MFEM-assembled sparse modal payload must not fall back to the dense MFEM payload lane");
    fullmag_fem_frequency_domain_result_destroy(&result);

#if FULLMAG_FEM_WITH_SLEPC
    request.target_kind = "nearest_frequency";
    request.frequency_min_hz = 0.0;
    request.frequency_max_hz = 0.0;
    request.target_frequency_hz = 0.16;
    FullmagFemFrequencyDomainResult nearest_result =
        fullmag_fem_modal_eigen_solve(&request);
    check(nearest_result.status == FULLMAG_FEM_FD_OK,
          "ordinary k=0 sparse nearest-frequency solve should remain available");
    check(contains(nearest_result.diagnostics_json,
                   "\"solver_adapter\":\"slepc_modal_eigen\""),
          "ordinary k=0 sparse nearest-frequency solve keeps the generic adapter");
    check(!contains(nearest_result.diagnostics_json, "\"ksp_diagnostics_available\":"),
          "generic k=0 nearest-frequency diagnostics omit Floquet-only KSP telemetry");
    check(!contains(nearest_result.diagnostics_json,
                    "\"shifted_ksp_configuration_before_eps\":"),
          "generic k=0 nearest-frequency diagnostics omit Floquet pre-EPS telemetry");
    check(!contains(nearest_result.diagnostics_json,
                    "\"ksp_true_residual_criterion\":"),
          "generic k=0 nearest-frequency diagnostics omit Floquet true-residual telemetry");
    check(!contains(nearest_result.diagnostics_json,
                    "\"ksp_monitor_progress\":"),
          "generic k=0 nearest-frequency diagnostics omit Floquet-only monitor telemetry");
    fullmag_fem_frequency_domain_result_destroy(&nearest_result);

    std::printf("PASS: generic_sparse_mfem_window_and_nearest_certification\n");

    FullmagFemModalEigenRequest missing_mass_request = request;
    missing_mass_request.mfem_sparse_mass_csr = FullmagFemCsrMatrixView{};
    FullmagFemFrequencyDomainResult missing_mass_result =
        fullmag_fem_modal_eigen_solve(&missing_mass_request);
    check(missing_mass_result.status == FULLMAG_FEM_FD_VALIDATION_ERROR &&
              contains(missing_mass_result.diagnostics_json,
                       "invalid_sparse_csr_payload"),
          "generic sparse nearest solve rejects a missing geometric mass CSR payload");
    fullmag_fem_frequency_domain_result_destroy(&missing_mass_result);

    const double invalid_mass_values[] = {-2.0, 2.0};
    FullmagFemModalEigenRequest invalid_mass_request = request;
    invalid_mass_request.mfem_sparse_mass_csr.values = invalid_mass_values;
    FullmagFemFrequencyDomainResult invalid_mass_result =
        fullmag_fem_modal_eigen_solve(&invalid_mass_request);
    check(invalid_mass_result.status == FULLMAG_FEM_FD_VALIDATION_ERROR &&
              contains(invalid_mass_result.diagnostics_json,
                       "invalid_tangent_mass_metric"),
          "generic sparse nearest solve rejects a non-positive geometric mass");
    fullmag_fem_frequency_domain_result_destroy(&invalid_mass_result);
#endif
}

void generic_dense_window_refills_after_search_filtering()
{
    constexpr int tangent_dof_count = 10;
    std::vector<double> stiffness(
        static_cast<std::size_t>(tangent_dof_count * tangent_dof_count), 0.0);
    std::vector<double> gyrotropic(stiffness.size(), 0.0);
    std::vector<double> tangent_mass(stiffness.size(), 0.0);
    for (int block = 0; block < tangent_dof_count / 2; ++block) {
        const int row = 2 * block;
        const double omega = 2.0 * M_PI * static_cast<double>(block + 1);
        stiffness[static_cast<std::size_t>(row * tangent_dof_count + row)] = omega;
        stiffness[static_cast<std::size_t>((row + 1) * tangent_dof_count + row + 1)] = omega;
        gyrotropic[static_cast<std::size_t>(row * tangent_dof_count + row + 1)] = 1.0;
        gyrotropic[static_cast<std::size_t>((row + 1) * tangent_dof_count + row)] = -1.0;
        tangent_mass[static_cast<std::size_t>(row * tangent_dof_count + row)] = 1.0;
        tangent_mass[static_cast<std::size_t>((row + 1) * tangent_dof_count + row + 1)] = 1.0;
    }

#if FULLMAG_FEM_WITH_SLEPC
    // Only one resonance lies in this Floquet subwindow. More converged
    // eigenpairs outside it must not force a NEV refill to four modes.
    fd::SLEPcTinyGyrotropicModalEigenRequest bounded{};
    bounded.tangent_dof_count = tangent_dof_count;
    bounded.stiffness_matrix_row_major = stiffness.data();
    bounded.gyrotropic_matrix_row_major = gyrotropic.data();
    bounded.tangent_mass_matrix_row_major = tangent_mass.data();
    bounded.requested_mode_count = 4;
    bounded.frequency_min_hz = 0.96;
    bounded.frequency_max_hz = 1.02;
    bounded.target_frequency_hz = 0.99;
    bounded.bounded_floquet_window = true;
    const auto underfilled = fd::solve_slepc_tiny_gyrotropic_modal_eigen(bounded);
    check(underfilled.ok && underfilled.eps_window_guard_reached &&
              underfilled.eps_attempt_count == 1 && underfilled.accepted_mode_count == 1 &&
              underfilled.residual_rejection_count == 0 &&
              std::abs(underfilled.frequency_hz - 1.0) < 1.e-8,
          "bounded magnetic Floquet window stops at a converged exterior guard");
    // At Gamma the runner supplies the same real pencil in CSR form.
    const auto k_csr = dense_to_csr(tangent_dof_count, tangent_dof_count, stiffness.data());
    const auto b_csr = dense_to_csr(tangent_dof_count, tangent_dof_count, gyrotropic.data());
    const auto m_csr = dense_to_csr(tangent_dof_count, tangent_dof_count, tangent_mass.data());
    fd::SLEPcSparseGyrotropicModalEigenRequest gamma{};
    gamma.tangent_dof_count = tangent_dof_count;
    gamma.stiffness_csr = native_csr_view(k_csr);
    gamma.gyrotropic_csr = native_csr_view(b_csr);
    gamma.tangent_mass_csr = native_csr_view(m_csr);
    gamma.requested_mode_count = bounded.requested_mode_count;
    gamma.frequency_min_hz = bounded.frequency_min_hz;
    gamma.frequency_max_hz = bounded.frequency_max_hz;
    gamma.target_frequency_hz = bounded.target_frequency_hz;
    gamma.bounded_floquet_window = true;
    const auto at_gamma = fd::solve_slepc_sparse_gyrotropic_modal_eigen(gamma);
    check(at_gamma.ok && at_gamma.eps_window_guard_reached &&
              at_gamma.eps_attempt_count == 1 && at_gamma.accepted_mode_count == 1 &&
              at_gamma.residual_rejection_count == 0 &&
              std::abs(at_gamma.frequency_hz - underfilled.frequency_hz) < 1.e-8,
          "magnetic Floquet CSR and dense searches honor the same subwindow cap");
    bounded.frequency_min_hz = 1.25;
    bounded.frequency_max_hz = 1.75;
    bounded.target_frequency_hz = 1.5;
    const auto empty = fd::solve_slepc_tiny_gyrotropic_modal_eigen(bounded);
    check(!empty.ok && !empty.eps_window_guard_reached && empty.accepted_modes.empty(),
          "bounded search does not turn exterior modes into accepted modes");
#endif

    FullmagFemModalEigenRequest request = base_request();
    request.target_kind = "frequency_window";
    request.target_frequency_hz = 1.0;
    request.frequency_min_hz = 0.99;
    request.frequency_max_hz = 1.01;
    request.requested_mode_count = 1;
    request.completeness_policy = 0;
    request.residual_tolerance = 1.0e-10;
    request.max_outer_iterations = 256;
    request.max_linear_iterations = 256;
    request.eigensolver_family = 1;
    request.mfem_operator_enabled = 1;
    request.mfem_tangent_dof_count = tangent_dof_count;
    request.mfem_stiffness_matrix_row_major = stiffness.data();
    request.mfem_gyrotropic_matrix_row_major = gyrotropic.data();
    request.mfem_mass_matrix_row_major = tangent_mass.data();
    request.operator_request.operator_diagnostics_json =
        "{\"operator_family\":\"generic_mass_refill_fixture\","
        "\"payload_kind\":\"dense_linearized_mfem_operator\"}";

    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
#if FULLMAG_FEM_WITH_SLEPC
    check(result.status == FULLMAG_FEM_FD_OK,
          "best-effort generic dense window retains a certified dimension-limited mode");
    check(contains(result.diagnostics_json,
                   "\"deduplication_mass_matrix\":\"provided_dense_row_major\""),
          "generic dense window uses the provided geometric tangent mass");
    check(contains(result.diagnostics_json, "\"complete\":false") &&
              contains(result.diagnostics_json,
                       "\"window_completeness\":{\"policy\":\"best_effort\",\"status\":\"partial_convergence\""),
          "best-effort dimension-limited window reports partial, incomplete coverage");
    const char *partial_subwindow =
        std::strstr(result.diagnostics_json, "\"status\":\"partial\"");
    const double partial_candidate_count = partial_subwindow != nullptr
        ? extract_json_number(
              partial_subwindow,
              "\"certified_partial_candidate_count\":",
              "generic_dense_window_refills_after_search_filtering")
        : 0.0;
    check(std::isfinite(partial_candidate_count) && partial_candidate_count > 0.0,
          "dimension-limited dense window transports a nonempty certified partial pool");
    const int refill_attempts = static_cast<int>(extract_json_number(
        result.diagnostics_json,
        "\"attempt_count\":",
        "generic_dense_window_refills_after_search_filtering"));
    const int solved_attempts = static_cast<int>(extract_json_number(
        result.diagnostics_json,
        "\"solved_attempt_count\":",
        "generic_dense_window_refills_after_search_filtering"));
    const int initial_nev = static_cast<int>(extract_json_number(
        result.diagnostics_json,
        "\"initial_nev\":",
        "generic_dense_window_refills_after_search_filtering"));
    const int last_nev = static_cast<int>(extract_json_number(
        result.diagnostics_json,
        "\"last_attempt_nev\":",
        "generic_dense_window_refills_after_search_filtering"));
    const int initial_ncv = static_cast<int>(extract_json_number(
        result.diagnostics_json,
        "\"initial_resolved_ncv\":",
        "generic_dense_window_refills_after_search_filtering"));
    const int initial_mpd = static_cast<int>(extract_json_number(
        result.diagnostics_json,
        "\"initial_resolved_mpd\":",
        "generic_dense_window_refills_after_search_filtering"));
    const int last_ncv = static_cast<int>(extract_json_number(
        result.diagnostics_json,
        "\"last_attempt_ncv\":",
        "generic_dense_window_refills_after_search_filtering"));
    const int last_mpd = static_cast<int>(extract_json_number(
        result.diagnostics_json,
        "\"last_attempt_mpd\":",
        "generic_dense_window_refills_after_search_filtering"));
    const int last_finalized_attempt = static_cast<int>(extract_json_number(
        result.diagnostics_json,
        "\"last_finalized_attempt\":",
        "generic_dense_window_refills_after_search_filtering"));
    const int outer_iteration_budget = static_cast<int>(extract_json_number(
        result.diagnostics_json,
        "\"outer_iteration_budget\":",
        "generic_dense_window_refills_after_search_filtering"));
    const int cumulative_outer_iterations = static_cast<int>(extract_json_number(
        result.diagnostics_json,
        "\"cumulative_outer_iterations\":",
        "generic_dense_window_refills_after_search_filtering"));
    check(refill_attempts >= 2 && solved_attempts >= 2,
          "generic provider performs another solved EPS attempt after search-window filtering");
    check(initial_nev > 0 && last_nev > initial_nev,
          "generic provider increases NEV after the first solved attempt");
    check(initial_ncv > 0 && initial_mpd > 0 &&
              last_ncv == initial_ncv && last_mpd == initial_mpd,
          "generic provider preserves the initially resolved NCV and MPD across refill");
    check(last_finalized_attempt == refill_attempts,
          "generic provider publishes only the final attempt's certified pool");
    check(outer_iteration_budget > 0 && cumulative_outer_iterations >= 0 &&
              cumulative_outer_iterations <= outer_iteration_budget,
          "generic provider reports cumulative iterations within the first-attempt budget");
    check(contains(result.result_json, "\"accepted_mode_count\":1") &&
              contains(result.result_json, "\"modes\":["),
          "best-effort partial result retains the certified window mode");
#else
    check(result.status == FULLMAG_FEM_FD_UNAVAILABLE,
          "generic dense refill fixture remains unavailable without SLEPc");
#endif
    fullmag_fem_frequency_domain_result_destroy(&result);

#if FULLMAG_FEM_WITH_SLEPC
    FullmagFemModalEigenRequest missing_mass_request = request;
    missing_mass_request.mfem_mass_matrix_row_major = nullptr;
    FullmagFemFrequencyDomainResult missing_mass =
        fullmag_fem_modal_eigen_solve(&missing_mass_request);
    check(missing_mass.status == FULLMAG_FEM_FD_VALIDATION_ERROR &&
              contains(missing_mass.diagnostics_json,
                       "invalid_tangent_mass_metric"),
          "generic dense window rejects a missing geometric tangent mass");
    fullmag_fem_frequency_domain_result_destroy(&missing_mass);

    std::vector<double> asymmetric_mass = tangent_mass;
    asymmetric_mass[1] = 0.25;
    FullmagFemModalEigenRequest invalid_mass_request = request;
    invalid_mass_request.mfem_mass_matrix_row_major = asymmetric_mass.data();
    FullmagFemFrequencyDomainResult invalid_mass =
        fullmag_fem_modal_eigen_solve(&invalid_mass_request);
    check(invalid_mass.status == FULLMAG_FEM_FD_VALIDATION_ERROR &&
              contains(invalid_mass.diagnostics_json,
                       "invalid_tangent_mass_metric"),
          "generic dense window rejects an asymmetric geometric tangent mass");
    fullmag_fem_frequency_domain_result_destroy(&invalid_mass);

    FullmagFemModalEigenRequest nearest_underfill_request = request;
    nearest_underfill_request.target_kind = "nearest_frequency";
    nearest_underfill_request.target_frequency_hz = 2.5;
    nearest_underfill_request.frequency_min_hz = 0.0;
    nearest_underfill_request.frequency_max_hz = 0.0;
    nearest_underfill_request.requested_mode_count = 6;
    FullmagFemFrequencyDomainResult nearest_underfill =
        fullmag_fem_modal_eigen_solve(&nearest_underfill_request);
    check(nearest_underfill.status == FULLMAG_FEM_FD_SOLVE_ERROR,
          "generic nearest request fails closed when the physical pool is smaller than the requested count");
    check(contains(nearest_underfill.diagnostics_json,
                   "\"certified_partial_candidate_count\":"),
          "generic nearest underfill retains certified candidates as diagnostics");
    check(!contains(nearest_underfill.result_json, "\"modes\":[") &&
              contains(nearest_underfill.result_json, "\"solve_complete\":false"),
          "generic nearest underfill does not publish partial candidates as canonical modes");
    fullmag_fem_frequency_domain_result_destroy(&nearest_underfill);

    FullmagFemModalEigenRequest budget_request = request;
    budget_request.target_kind = "nearest_frequency";
    budget_request.target_frequency_hz = 1.0;
    budget_request.frequency_min_hz = 0.0;
    budget_request.frequency_max_hz = 0.0;
    budget_request.requested_mode_count = 1;
    budget_request.residual_tolerance = 1.0e-30;
    budget_request.max_outer_iterations = 1;
    FullmagFemFrequencyDomainResult budget_result =
        fullmag_fem_modal_eigen_solve(&budget_request);
    check(budget_result.status == FULLMAG_FEM_FD_SOLVE_ERROR &&
              contains(budget_result.diagnostics_json,
                       "\"outer_iteration_budget\":1"),
          "generic nearest solve fails closed and records a one-iteration EPS budget");
    if (!contains(budget_result.diagnostics_json,
                  "\"outer_iteration_budget_exhausted\":true")) {
        std::fprintf(
            stderr,
            "FAIL-DIAGNOSTICS: generic_budget status=%d error=%.1024s diagnostics=%s result=%s\n",
            static_cast<int>(budget_result.status),
            budget_result.error_message != nullptr ? budget_result.error_message : "null",
            budget_result.diagnostics_json != nullptr ? budget_result.diagnostics_json : "null",
            budget_result.result_json != nullptr ? budget_result.result_json : "null");
    }
    check(contains(budget_result.diagnostics_json,
                   "\"outer_iteration_budget_exhausted\":true") &&
              !contains(budget_result.result_json, "\"modes\":["),
          "generic budget exhaustion remains explicit and does not publish a canonical partial mode");
    fullmag_fem_frequency_domain_result_destroy(&budget_result);
#endif
}

void modal_without_validation_problem_stays_unavailable()
{
    FullmagFemModalEigenRequest request = base_request();

    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_UNAVAILABLE,
          "modal contract without validation problem stays unavailable");
    check(contains(result.diagnostics_json, "\"study_product\":\"modal_eigen\""),
          "modal diagnostics preserve study_product");
    check(contains(result.diagnostics_json, "progress_schema_version"),
          "modal diagnostics expose progress schema");
    check(contains(result.result_json, "\"status\":\"unavailable\""),
          "modal result json reports unavailable");
    fullmag_fem_frequency_domain_result_destroy(&result);
}

void assert_modal_phase_kinematics(
    const std::string &json,
    const std::string &test_context,
    double expected_lambda_imag,
    const char *expected_phasor_convention,
    bool require_mode_vectors)
{
    const auto number = [&](const char *key) {
        return extract_json_number(json.c_str(), key, test_context.c_str());
    };
    const auto close_to = [&](double actual, double expected, double tolerance,
                              const char *field) {
        const std::string message = test_context + " " + field;
        check(
            std::isfinite(actual) && std::abs(actual - expected) <= tolerance,
            message.c_str());
    };

    check(
        contains(
            json.c_str(),
            (std::string("\"phasor_convention\":\"") +
             expected_phasor_convention + "\"").c_str()),
        (test_context + " reports the actual phasor convention").c_str());
    const std::size_t phasor_key = json.find("\"phasor_convention\":");
    check(phasor_key != std::string::npos, "kinematics record has phasor provenance");
    check(
        json.find("\"phasor_convention\":", phasor_key + 1u) == std::string::npos,
        (test_context + " has exactly one phasor-convention key").c_str());

    const double frequency_hz = number("\"frequency_hz\":");
    const double omega_rad_s = number("\"omega_rad_s\":");
    const double lambda_real = number("\"lambda_real_per_s\":");
    const double lambda_imag = number("\"lambda_imag_rad_per_s\":");
    const double eigenvalue_real = number("\"eigenvalue_real\":");
    const double eigenvalue_imag = number("\"eigenvalue_imag\":");
    const double branch_sign = number("\"branch_sign\":");
    const double relative_residual = number("\"relative_residual\":");
    close_to(frequency_hz, 1.0, 1.0e-6, "frequency_hz is positive and convention mapped");
    close_to(omega_rad_s, 6.2831853071795864769, 1.0e-5,
             "omega_rad_s is positive and convention mapped");
    close_to(lambda_real, 0.0, 1.0e-5, "raw lambda real part is preserved");
    close_to(lambda_imag, expected_lambda_imag, 1.0e-5,
             "raw lambda imaginary sign follows the requested convention");
    close_to(eigenvalue_real, lambda_real, 0.0,
             "eigenvalue_real preserves the raw lambda real part");
    close_to(eigenvalue_imag, lambda_imag, 0.0,
             "eigenvalue_imag preserves the raw lambda imaginary part");
    close_to(branch_sign, 1.0, 0.0, "branch_sign selects positive physical frequency");
    check(
        std::isfinite(relative_residual) && relative_residual >= 0.0 &&
            relative_residual <= 1.0e-8,
        (test_context + " retains a finite accepted residual").c_str());

    if (require_mode_vectors) {
        check(contains(json.c_str(),
                       "\"mode_vector_transport\":\"typed_abi_v18\""),
              (test_context + " identifies the typed ABI vector transport").c_str());
        check(json.find("\"mode_vector_real\":[") == std::string::npos &&
                  json.find("\"mode_vector_imag\":[") == std::string::npos,
              (test_context + " keeps numeric mode vectors out of JSON").c_str());
        check(number("\"q_dof_count\":") > 0.0,
              (test_context + " reports the typed q vector width").c_str());
        check(contains(json.c_str(), "\"phi_layout\":null") &&
                  json.find("\"potential_representation\":") == std::string::npos,
              (test_context + " explicitly reports unavailable phi without a representation").c_str());
    }
}

void generic_slepc_phase_convention_cabi()
{
    constexpr int tangent_dof_count = 10;
    const std::size_t matrix_size =
        static_cast<std::size_t>(tangent_dof_count * tangent_dof_count);
    std::vector<double> stiffness(matrix_size, 0.0);
    std::vector<double> gyrotropic(matrix_size, 0.0);
    std::vector<double> tangent_mass(matrix_size, 0.0);
    for (int block = 0; block < tangent_dof_count / 2; ++block) {
        const int row = 2 * block;
        const double omega = 6.2831853071795864769 *
            static_cast<double>(block + 1);
        stiffness[static_cast<std::size_t>(row * tangent_dof_count + row)] = omega;
        stiffness[static_cast<std::size_t>(
            (row + 1) * tangent_dof_count + row + 1)] = omega;
        gyrotropic[static_cast<std::size_t>(
            row * tangent_dof_count + row + 1)] = 1.0;
        gyrotropic[static_cast<std::size_t>(
            (row + 1) * tangent_dof_count + row)] = -1.0;
        tangent_mass[static_cast<std::size_t>(
            row * tangent_dof_count + row)] = 1.0;
        tangent_mass[static_cast<std::size_t>(
            (row + 1) * tangent_dof_count + row + 1)] = 1.0;
    }

    const CsrOwned stiffness_csr = dense_to_csr(
        tangent_dof_count, tangent_dof_count, stiffness.data());
    const CsrOwned gyrotropic_csr = dense_to_csr(
        tangent_dof_count, tangent_dof_count, gyrotropic.data());
    const CsrOwned mass_csr = dense_to_csr(
        tangent_dof_count, tangent_dof_count, tangent_mass.data());
    const bool sparse_payloads[] = {false, true};
    const char *target_kinds[] = {"nearest_frequency", "frequency_window"};
    const bool negative_phasors[] = {false, true};

    for (const bool sparse_payload : sparse_payloads) {
        for (const char *target_kind : target_kinds) {
            for (const bool negative_phasor : negative_phasors) {
                FullmagFemModalEigenRequest request = base_request();
                request.operator_request.mesh_asset_id =
                    "generic_modal_phase_convention_fixture";
                request.target_kind = target_kind;
                request.target_frequency_hz = 1.0;
                request.frequency_min_hz =
                    std::strcmp(target_kind, "frequency_window") == 0 ? 0.99 : 0.0;
                request.frequency_max_hz =
                    std::strcmp(target_kind, "frequency_window") == 0 ? 1.01 : 0.0;
                request.requested_mode_count = 1;
                request.completeness_policy = 0;
                request.residual_tolerance = 1.0e-10;
                request.max_outer_iterations = 256;
                request.max_linear_iterations = 256;
                request.eigensolver_family = 1;
                request.phase_convention = negative_phasor
                    ? FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_MINUS_I_OMEGA_T
                    : FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T;
                request.operator_request.operator_diagnostics_json =
                    "{\"operator_family\":\"generic_modal_phase_convention_fixture\","
                    "\"payload_kind\":\"dense_linearized_mfem_operator\"}";
                if (sparse_payload) {
                    request.mfem_sparse_operator_enabled = 1;
                    request.mfem_sparse_stiffness_csr = stiffness_csr.view();
                    request.mfem_sparse_gyrotropic_csr = gyrotropic_csr.view();
                    request.mfem_sparse_mass_csr = mass_csr.view();
                    request.operator_request.operator_diagnostics_json =
                        "{\"operator_family\":\"generic_modal_phase_convention_fixture\","
                        "\"payload_kind\":\"sparse_csr\"}";
                } else {
                    request.mfem_operator_enabled = 1;
                    request.mfem_tangent_dof_count = tangent_dof_count;
                    request.mfem_stiffness_matrix_row_major = stiffness.data();
                    request.mfem_gyrotropic_matrix_row_major = gyrotropic.data();
                    request.mfem_mass_matrix_row_major = tangent_mass.data();
                }

                char context[160]{};
                std::snprintf(
                    context,
                    sizeof(context),
                    "%s %s %s",
                    sparse_payload ? "CSR" : "dense",
                    target_kind,
                    negative_phasor ? "exp_minus_i_omega_t" : "exp_i_omega_t");
                FullmagFemFrequencyDomainResult result =
                    fullmag_fem_modal_eigen_solve(&request);
                check(
                    result.status == FULLMAG_FEM_FD_OK,
                    "generic SLEPc C ABI phase fixture must produce accepted modes");
                check(
                    contains(result.diagnostics_json, "\"solver_adapter\":\"slepc_modal_eigen\""),
                    "generic phase fixture must use the SLEPc modal provider");
                check(
                    contains(
                        result.diagnostics_json,
                        sparse_payload
                            ? "\"mfem_operator_payload\":\"sparse_csr\""
                            : "\"mfem_operator_payload\":\"dense_gyrotropic_matrix\""),
                    "generic phase fixture must exercise the requested dense or CSR provider");

                const std::string result_json = result.result_json;
                const std::size_t modes_key = result_json.find("\"modes\":[");
                check(modes_key != std::string::npos,
                      "generic SLEPc result must publish its mode array");
                const std::string top_level = result_json.substr(0, modes_key);
                const char *phasor_label = negative_phasor
                    ? "exp_minus_i_omega_t" : "exp_i_omega_t";
                const double expected_lambda_imag = negative_phasor
                    ? -6.2831853071795864769 : 6.2831853071795864769;
                assert_modal_phase_kinematics(
                    top_level,
                    std::string(context) + " top-level",
                    expected_lambda_imag,
                    phasor_label,
                    false);
                const double accepted_mode_count = extract_json_number(
                    top_level.c_str(),
                    "\"accepted_mode_count\":",
                    context);
                check(
                    accepted_mode_count == 1.0,
                    "focused phase fixture must select exactly one physical mode");
                const std::size_t mode_begin = result_json.find('{', modes_key);
                const std::size_t mode_end = result_json.find('}', mode_begin);
                check(
                    mode_begin != std::string::npos &&
                        mode_end != std::string::npos,
                    "generic SLEPc result must contain its single mode object");
                const std::string mode = result_json.substr(
                    mode_begin,
                    mode_end - mode_begin + 1u);
                check(
                    result_json.find("\"mode_index\":1", mode_end + 1u) ==
                        std::string::npos,
                    "focused phase result must not publish an additional mode");
                assert_modal_phase_kinematics(
                    mode,
                    std::string(context) + " mode 0",
                    expected_lambda_imag,
                    phasor_label,
                    true);
                check(result.mode_count == 1 && result.mode_lambda_count == 1 &&
                          result.mode_residual_count == 1,
                      "generic SLEPc C ABI transports one accepted mode and residual");
                check(result.q_dof_count == tangent_dof_count &&
                          result.mode_q_complex_count ==
                              result.mode_count * result.q_dof_count &&
                          result.mode_phi_complex_count == 0 &&
                          result.mode_cluster_id_count == 0,
                      "generic SLEPc C ABI reports exact q width without invented phi or clusters");
                check(result.mode_lambda != nullptr && result.mode_q_complex != nullptr &&
                          result.mode_residuals != nullptr &&
                          std::abs(result.mode_lambda[0].imag - expected_lambda_imag) <= 1.0e-5 &&
                          std::isfinite(result.mode_residuals[0]) &&
                          result.mode_residuals[0] >= 0.0,
                      "generic SLEPc typed lambda and residual preserve accepted mode zero");
                bool q_values_finite = result.mode_q_complex != nullptr;
                for (std::uint64_t value_index = 0;
                     q_values_finite && value_index < result.mode_q_complex_count;
                     ++value_index) {
                    q_values_finite = q_values_finite &&
                        std::isfinite(result.mode_q_complex[value_index].real) &&
                        std::isfinite(result.mode_q_complex[value_index].imag);
                }
                check(q_values_finite,
                      "generic SLEPc typed q coefficients remain finite through the C ABI");
                fullmag_fem_frequency_domain_result_destroy(&result);
                check(result.mode_q_complex == nullptr && result.mode_lambda == nullptr &&
                          result.mode_q_complex_count == 0 && result.mode_count == 0,
                      "generic SLEPc C ABI destroy releases and clears typed mode buffers");
            }
        }
    }
}

void modal_sparse_validation_error_preserves_explicit_k_vector()
{
    constexpr double k_vector_rad_m[] = {0.0, 0.0, 0.0};

    FullmagFemModalEigenRequest request = base_request();
    request.mfem_sparse_operator_enabled = 1;
    request.mfem_sparse_stiffness_csr.row_count = 1;
    request.mfem_sparse_stiffness_csr.column_count = 1;
    request.operator_request.k_vector_rad_m = k_vector_rad_m;
    request.operator_request.k_vector_len = 3;

    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "modal sparse validation error keeps validation status");
    check(contains(result.diagnostics_json, "\"k_vector_rad_m\":[0,0,0]"),
          "modal sparse validation diagnostics preserve the explicit k-vector");
    check(contains(result.diagnostics_json, "\"k_vector_len\":3"),
          "modal sparse validation diagnostics preserve the explicit k-vector length");
    fullmag_fem_frequency_domain_result_destroy(&result);
}

void modal_diagnostics_preserve_explicit_k_vector()
{
    constexpr double k_vector_rad_m[] = {0.0, 0.0, 0.0};

    FullmagFemModalEigenRequest request = base_request();
    request.operator_request.k_vector_rad_m = k_vector_rad_m;
    request.operator_request.k_vector_len = 3;

    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
    check(contains(result.diagnostics_json, "\"k_vector_rad_m\":[0,0,0]"),
          "modal diagnostics preserve the explicit k-vector");
    check(contains(result.diagnostics_json, "\"k_vector_len\":3"),
          "modal diagnostics preserve the explicit k-vector length");
    fullmag_fem_frequency_domain_result_destroy(&result);
}

void modal_floquet_wavevector_validation_precedes_tiny_dispatch()
{
    constexpr double stiffness_matrix_row_major[] = {1.0, 0.0, 0.0, 1.0};
    constexpr double gyrotropic_mass_row_major[] = {0.0, -1.0, 1.0, 0.0};
    const auto check_tiny_matrix_buffer_bindings = [
        expected_mass = gyrotropic_mass_row_major,
        expected_stiffness = stiffness_matrix_row_major](const char *case_name,
                                                       const char *phase,
                                                       const FullmagFemModalEigenRequest &request) {
        char message[256]{};
        std::snprintf(message,
                      sizeof(message),
                      "case=%s phase=%s mass pointer must remain bound to the outer fixture buffer",
                      case_name,
                      phase);
        check(request.tiny_validation_mass_matrix_row_major == expected_mass,
              message);
        std::snprintf(message,
                      sizeof(message),
                      "case=%s phase=%s stiffness pointer must remain bound to the outer fixture buffer",
                      case_name,
                      phase);
        check(request.tiny_validation_stiffness_matrix_row_major == expected_stiffness,
              message);
    };
    const auto tiny_floquet_request = [
        mass_buffer = gyrotropic_mass_row_major,
        stiffness_buffer = stiffness_matrix_row_major,
        &check_tiny_matrix_buffer_bindings]() {
        FullmagFemModalEigenRequest request = base_request();
        request.operator_request.spin_wave_bc_kind = "floquet";
        request.tiny_validation_enabled = 1;
        request.tiny_validation_tangent_dof_count = 2;
        request.tiny_validation_stiffness_matrix_row_major = stiffness_buffer;
        request.tiny_validation_mass_matrix_row_major = mass_buffer;
        check_tiny_matrix_buffer_bindings("tiny_floquet_request", "construction", request);
        return request;
    };
    const FullmagFemModalEigenRequest initial_factory_request = tiny_floquet_request();
    check_tiny_matrix_buffer_bindings(
        "initial_factory_request",
        "before first C ABI call",
        initial_factory_request);
    const auto expect_invalid_wavevector = [&](const char *case_name,
                                              FullmagFemModalEigenRequest request) {
        check_tiny_matrix_buffer_bindings(case_name, "after input mutations", request);
        FullmagFemFrequencyDomainResult result =
            fullmag_fem_modal_eigen_solve(&request);
        check_tiny_matrix_buffer_bindings(case_name, "after solve", request);
        if (result.status != FULLMAG_FEM_FD_VALIDATION_ERROR) {
            std::fprintf(
                stderr,
                "INFO: invalid Floquet fixture case=%s raw_len=%d has_fallback=%u status=%u error=%.512s diagnostics=%.2048s\n",
                case_name,
                static_cast<int>(request.operator_request.k_vector_len),
                static_cast<unsigned int>(request.has_floquet_k_vector),
                static_cast<unsigned int>(result.status),
                result.error_message != nullptr ? result.error_message : "",
                result.diagnostics_json != nullptr ? result.diagnostics_json : "");
        }
        check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
              "an invalid declared Floquet wavevector must fail validation");
        check(contains(result.diagnostics_json, "invalid_floquet_wavevector"),
              "invalid Floquet wavevector diagnostics must expose a stable reason");
        check(!contains(result.diagnostics_json, "tiny_validation_solver"),
              "invalid Floquet wavevector must be rejected before tiny validation");
        fullmag_fem_frequency_domain_result_destroy(&result);
        check_tiny_matrix_buffer_bindings(case_name, "after result destroy", request);
    };
    const auto report_unexpected_success_status = [](
        const char *case_name,
        const FullmagFemFrequencyDomainResult &result) {
        if (result.status == FULLMAG_FEM_FD_OK) {
            return;
        }
        std::fprintf(
            stderr,
            "INFO: modal C ABI case=%s status=%u error=%.512s diagnostics=%.2048s\n",
            case_name,
            static_cast<unsigned int>(result.status),
            result.error_message != nullptr ? result.error_message : "",
            result.diagnostics_json != nullptr ? result.diagnostics_json : "");
    };

    const double nonfinite_components[] = {
        std::numeric_limits<double>::quiet_NaN(),
        std::numeric_limits<double>::infinity(),
        -std::numeric_limits<double>::infinity(),
    };
    const char *const fixed_nonfinite_case_names[] = {
        "fixed_nan",
        "fixed_positive_infinity",
        "fixed_negative_infinity",
    };
    for (std::size_t index = 0; index < 3; ++index) {
        FullmagFemModalEigenRequest request = tiny_floquet_request();
        request.has_floquet_k_vector = 1;
        request.floquet_k_vector_rad_per_m[0] = nonfinite_components[index];
        expect_invalid_wavevector(fixed_nonfinite_case_names[index], request);
    }

    const double short_wavevector[] = {0.0, 0.0};
    const double raw_zero_wavevector[] = {0.0, 0.0, 0.0};
    const double long_wavevector[] = {0.0, 0.0, 0.0, 0.0};
    FullmagFemModalEigenRequest invalid_length = tiny_floquet_request();
    invalid_length.operator_request.k_vector_rad_m = short_wavevector;
    invalid_length.operator_request.k_vector_len = 2;
    expect_invalid_wavevector("short_raw_vector", invalid_length);

    // A zero-count raw slice is omitted, irrespective of its backing pointer.
    const double ignored_raw_backing[] = {
        std::numeric_limits<double>::quiet_NaN(),
        std::numeric_limits<double>::infinity(),
        -std::numeric_limits<double>::infinity(),
    };
    FullmagFemModalEigenRequest omitted_raw_slice = tiny_floquet_request();
    omitted_raw_slice.operator_request.k_vector_rad_m = ignored_raw_backing;
    omitted_raw_slice.operator_request.k_vector_len = 0;
    FullmagFemFrequencyDomainResult omitted_raw_result =
        fullmag_fem_modal_eigen_solve(&omitted_raw_slice);
    report_unexpected_success_status("omitted_nonnull_raw_slice", omitted_raw_result);
    check(omitted_raw_result.status == FULLMAG_FEM_FD_OK &&
              contains(omitted_raw_result.diagnostics_json,
                       "\"tiny_validation_solver\":true"),
          "a nonnull zero-count raw slice preserves implicit Gamma without reading nonfinite backing data");
    fullmag_fem_frequency_domain_result_destroy(&omitted_raw_result);

    const int invalid_raw_lengths[] = {-1, 4};
    const char *const invalid_raw_length_case_names[] = {
        "negative_raw_length",
        "long_raw_length",
    };
    for (std::size_t index = 0; index < 2; ++index) {
        const int invalid_raw_length = invalid_raw_lengths[index];
        FullmagFemModalEigenRequest invalid_raw_length_request = tiny_floquet_request();
        invalid_raw_length_request.operator_request.k_vector_rad_m =
            invalid_raw_length == 4 ? long_wavevector : raw_zero_wavevector;
        invalid_raw_length_request.operator_request.k_vector_len = invalid_raw_length;
        expect_invalid_wavevector(
            invalid_raw_length_case_names[index],
            invalid_raw_length_request);
    }

    FullmagFemModalEigenRequest null_raw_pointer_with_length = tiny_floquet_request();
    null_raw_pointer_with_length.operator_request.k_vector_rad_m = nullptr;
    null_raw_pointer_with_length.operator_request.k_vector_len = 3;
    expect_invalid_wavevector("null_raw_pointer_with_length", null_raw_pointer_with_length);

    const char *const raw_nonfinite_case_names[] = {
        "raw_nan_component",
        "raw_positive_infinity_component",
        "raw_negative_infinity_component",
    };
    for (std::size_t index = 0; index < 3; ++index) {
        const double raw_nonfinite_wavevector[] = {nonfinite_components[index], 0.0, 0.0};
        FullmagFemModalEigenRequest request = tiny_floquet_request();
        request.operator_request.k_vector_rad_m = raw_nonfinite_wavevector;
        request.operator_request.k_vector_len = 3;
        expect_invalid_wavevector(raw_nonfinite_case_names[index], request);
    }

    // A valid raw vector takes precedence over a malformed fixed-array fallback.
    FullmagFemModalEigenRequest raw_vector_wins = tiny_floquet_request();
    raw_vector_wins.operator_request.k_vector_rad_m = raw_zero_wavevector;
    raw_vector_wins.operator_request.k_vector_len = 3;
    raw_vector_wins.has_floquet_k_vector = 1;
    raw_vector_wins.floquet_k_vector_rad_per_m[0] =
        std::numeric_limits<double>::quiet_NaN();
    check(raw_vector_wins.tiny_validation_mass_matrix_row_major == gyrotropic_mass_row_major,
          "raw-vector fixture must bind the live mass buffer before the C ABI call");
    check(raw_vector_wins.tiny_validation_stiffness_matrix_row_major == stiffness_matrix_row_major,
          "raw-vector fixture must bind the live stiffness buffer before the C ABI call");
    FullmagFemFrequencyDomainResult raw_vector_wins_result =
        fullmag_fem_modal_eigen_solve(&raw_vector_wins);
    if (raw_vector_wins_result.status != FULLMAG_FEM_FD_OK) {
        std::fprintf(
            stderr,
            "INFO: modal C ABI fixture case=raw_vector_wins abi=%u struct_size=%llu "
            "request_size=%zu mass_offset=%zu mass_field_size=%zu "
            "request_mass_ptr=%p fixture_mass_ptr=%p pointer_matches=%d "
            "fixture_mass=[%.17g,%.17g,%.17g,%.17g]\n",
            static_cast<unsigned int>(raw_vector_wins.abi_version),
            static_cast<unsigned long long>(raw_vector_wins.struct_size),
            sizeof(raw_vector_wins),
            offsetof(FullmagFemModalEigenRequest, tiny_validation_mass_matrix_row_major),
            sizeof(raw_vector_wins.tiny_validation_mass_matrix_row_major),
            const_cast<void *>(static_cast<const void *>(
                raw_vector_wins.tiny_validation_mass_matrix_row_major)),
            const_cast<void *>(static_cast<const void *>(gyrotropic_mass_row_major)),
            raw_vector_wins.tiny_validation_mass_matrix_row_major ==
                gyrotropic_mass_row_major,
            gyrotropic_mass_row_major[0],
            gyrotropic_mass_row_major[1],
            gyrotropic_mass_row_major[2],
            gyrotropic_mass_row_major[3]);
    }
    report_unexpected_success_status("raw_vector_wins", raw_vector_wins_result);
    check(raw_vector_wins_result.status == FULLMAG_FEM_FD_OK,
          "a finite raw vector must take precedence over a nonfinite fixed-array fallback");
    check(contains(raw_vector_wins_result.diagnostics_json,
                   "\"tiny_validation_solver\":true"),
          "a valid raw Gamma vector must preserve tiny-validation dispatch");
    fullmag_fem_frequency_domain_result_destroy(&raw_vector_wins_result);

    // A positive but invalid raw length must not be hidden by a valid fallback.
    FullmagFemModalEigenRequest raw_invalid_length_with_fallback = tiny_floquet_request();
    raw_invalid_length_with_fallback.operator_request.k_vector_rad_m = short_wavevector;
    raw_invalid_length_with_fallback.operator_request.k_vector_len = 2;
    raw_invalid_length_with_fallback.has_floquet_k_vector = 1;
    expect_invalid_wavevector("raw_invalid_length_with_fallback", raw_invalid_length_with_fallback);

    // An empty raw pointer/length pair can still select the explicit fallback.
    FullmagFemModalEigenRequest raw_empty_with_fallback = tiny_floquet_request();
    raw_empty_with_fallback.operator_request.k_vector_rad_m = raw_zero_wavevector;
    raw_empty_with_fallback.operator_request.k_vector_len = 0;
    raw_empty_with_fallback.has_floquet_k_vector = 1;
    FullmagFemFrequencyDomainResult raw_empty_with_fallback_result =
        fullmag_fem_modal_eigen_solve(&raw_empty_with_fallback);
    report_unexpected_success_status(
        "raw_empty_with_fallback",
        raw_empty_with_fallback_result);
    check(raw_empty_with_fallback_result.status == FULLMAG_FEM_FD_OK,
          "a nonnull zero-length raw vector must preserve the fixed-array fallback");
    check(contains(raw_empty_with_fallback_result.diagnostics_json,
                   "\"tiny_validation_solver\":true"),
          "the fixed-array fallback must preserve tiny-validation dispatch");
    fullmag_fem_frequency_domain_result_destroy(&raw_empty_with_fallback_result);

    // A null raw pointer also selects the fixed-array fallback when it is declared.
    FullmagFemModalEigenRequest null_raw_with_fallback = tiny_floquet_request();
    null_raw_with_fallback.operator_request.k_vector_rad_m = nullptr;
    null_raw_with_fallback.operator_request.k_vector_len = 3;
    null_raw_with_fallback.has_floquet_k_vector = 1;
    FullmagFemFrequencyDomainResult null_raw_with_fallback_result =
        fullmag_fem_modal_eigen_solve(&null_raw_with_fallback);
    report_unexpected_success_status(
        "null_raw_with_fallback",
        null_raw_with_fallback_result);
    check(null_raw_with_fallback_result.status == FULLMAG_FEM_FD_OK,
          "a declared fixed array must remain available when the raw pointer is null");
    check(contains(null_raw_with_fallback_result.diagnostics_json,
                   "\"tiny_validation_solver\":true"),
          "the null-pointer fixed-array fallback must preserve tiny-validation dispatch");
    fullmag_fem_frequency_domain_result_destroy(&null_raw_with_fallback_result);

    // A missing explicit vector remains the legacy implicit-Gamma request.
    FullmagFemModalEigenRequest implicit_gamma = tiny_floquet_request();
    FullmagFemFrequencyDomainResult implicit_gamma_result =
        fullmag_fem_modal_eigen_solve(&implicit_gamma);
    check(implicit_gamma_result.status == FULLMAG_FEM_FD_OK,
          "Floquet Gamma without an explicit vector must preserve implicit-Gamma compatibility");
    check(contains(implicit_gamma_result.diagnostics_json,
                   "\"tiny_validation_solver\":true"),
          "implicit Floquet Gamma must retain the existing tiny-validation dispatch");
    fullmag_fem_frequency_domain_result_destroy(&implicit_gamma_result);

    // The ABI's fixed-array presence flag is another explicit k-vector source.
    FullmagFemModalEigenRequest explicit_gamma = tiny_floquet_request();
    explicit_gamma.has_floquet_k_vector = 1;
    FullmagFemFrequencyDomainResult explicit_gamma_result =
        fullmag_fem_modal_eigen_solve(&explicit_gamma);
    check(explicit_gamma_result.status == FULLMAG_FEM_FD_OK,
          "a finite explicit Gamma vector must remain valid");
    check(contains(explicit_gamma_result.diagnostics_json,
                   "\"tiny_validation_solver\":true"),
          "finite explicit Gamma must preserve the existing tiny-validation dispatch");
    fullmag_fem_frequency_domain_result_destroy(&explicit_gamma_result);
}

void modal_nonzero_k_floquet_payload_rejects_until_production_operator_exists()
{
    constexpr double stiffness_matrix_row_major[] = {1.0, 0.0, 0.0, 1.0};
    constexpr double gyrotropic_mass_row_major[] = {0.0, -1.0, 1.0, 0.0};
    constexpr double k_vector_rad_m[] = {1.0e6, 0.0, 0.0};

    FullmagFemModalEigenRequest request = base_request();
    request.target_kind = "frequency_window";
    request.frequency_min_hz = 0.1;
    request.frequency_max_hz = 0.2;
    request.mfem_operator_enabled = 1;
    request.mfem_tangent_dof_count = 2;
    request.mfem_stiffness_matrix_row_major = stiffness_matrix_row_major;
    request.mfem_gyrotropic_matrix_row_major = gyrotropic_mass_row_major;
    request.operator_request.spin_wave_bc_kind = "floquet";
    request.operator_request.k_vector_rad_m = k_vector_rad_m;
    request.operator_request.k_vector_len = 3;

    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_UNAVAILABLE,
          "nonzero-k Floquet modal payload must remain unavailable until the production operator exists");
    check(contains(result.diagnostics_json,
                   "\"production_cpu_rejection_reason\":\"production_cpu_modal_nonzero_k_floquet_operator_missing\""),
          "nonzero-k Floquet modal diagnostics expose production CPU rejection reason");
    check(contains(result.diagnostics_json,
                   "\"production_cpu_rejection_scope\":\"selected_spectrum_nonzero_k_floquet_modal\""),
          "nonzero-k Floquet modal diagnostics expose rejection scope");
    check(contains(result.diagnostics_json,
                   "\"required_operator_contract\":\"bloch_floquet_tangent_operator_with_periodic_pairs\""),
          "nonzero-k Floquet modal diagnostics name the missing operator contract");
    check(contains(result.diagnostics_json,
                   "\"required_operator_payload_kind\":\"bloch_floquet_tangent_operator\""),
          "nonzero-k Floquet modal diagnostics name the missing operator payload kind");
    check(contains(result.diagnostics_json, "\"modal_periodic_pair_contract_available\":false"),
          "nonzero-k Floquet modal diagnostics report missing modal periodic-pair contract");
    check(contains(result.result_json,
                   "\"required_operator_contract\":\"bloch_floquet_tangent_operator_with_periodic_pairs\""),
          "nonzero-k Floquet modal result names the missing operator contract");
    check(contains(result.diagnostics_json, "\"k_vector_rad_m\":[1000000,0,0]"),
          "nonzero-k Floquet modal diagnostics preserve the requested k-vector");
    fullmag_fem_frequency_domain_result_destroy(&result);
}

void modal_nonzero_k_floquet_never_enters_k0_poisson_path()
{
    constexpr double k_vector_rad_m[] = {1.0e6, 0.0, 0.0};

    fd::ModalEigenRequest request{};
    request.abi_version = fd::kFrequencyDomainAbiVersion;
    request.operator_request.abi_version = fd::kFrequencyDomainAbiVersion;
    request.operator_request.gamma_rad_s_T = 1.760859e11;
    request.operator_request.mu0_T_m_A = 1.25663706212e-6;
    request.operator_request.spin_wave_bc_kind = "floquet";
    request.operator_request.k_vector_rad_m = k_vector_rad_m;
    request.operator_request.k_vector_len = 3;
    request.poisson_airbox_shared_domain_enabled = 1;

    const fd::FrequencyDomainContractResult result =
        fd::solve_modal_eigen_contract(request);
    check(result.status == fd::FrequencyDomainStatus::unavailable,
          "nonzero-k Floquet shared-domain request must remain unavailable");
    check(result.error_message.find("real k=0 Poisson-airbox path") != std::string::npos,
          "nonzero-k Floquet shared-domain request must explain the k=0 routing guard");
    check(result.diagnostics_json.find(
              "\"unsupported_reason\":\"nonzero_k_floquet_k0_poisson_path\"") !=
              std::string::npos,
          "nonzero-k Floquet shared-domain diagnostics must expose the k=0 routing guard");
    check(result.result_json.find(
              "\"required_operator_contract\":\"bloch_floquet_airbox_shared_domain_operator\"") !=
              std::string::npos,
          "nonzero-k Floquet shared-domain result must name the required operator");
}

void modal_nonzero_k_floquet_legacy_poisson_block_never_enters_k0_solver()
{
    constexpr double k_vector_rad_m[] = {1.0e6, 0.0, 0.0};

    fd::ModalEigenRequest request{};
    request.abi_version = fd::kFrequencyDomainAbiVersion;
    request.operator_request.abi_version = fd::kFrequencyDomainAbiVersion;
    request.operator_request.gamma_rad_s_T = 1.760859e11;
    request.operator_request.mu0_T_m_A = 1.25663706212e-6;
    request.operator_request.spin_wave_bc_kind = "floquet";
    request.operator_request.k_vector_rad_m = k_vector_rad_m;
    request.operator_request.k_vector_len = 3;
    request.poisson_airbox_block_enabled = 1;

    const fd::FrequencyDomainContractResult result =
        fd::solve_modal_eigen_contract(request);
    check(result.status == fd::FrequencyDomainStatus::unavailable,
          "nonzero-k Floquet legacy Poisson block must remain unavailable");
    check(result.diagnostics_json.find(
              "\"unsupported_reason\":\"nonzero_k_floquet_k0_poisson_path\"") !=
              std::string::npos,
          "nonzero-k Floquet legacy Poisson diagnostics must expose the k=0 routing guard");
}

void modal_k0_shared_domain_without_mfem_is_unavailable()
{
#if !FULLMAG_HAS_MFEM_STACK
    FullmagFemModalSharedDomainPayload payload{};
    fd::ModalEigenRequest request{};
    request.abi_version = fd::kFrequencyDomainAbiVersion;
    request.operator_request.abi_version = fd::kFrequencyDomainAbiVersion;
    request.operator_request.gamma_rad_s_T = 1.760859e11;
    request.operator_request.mu0_T_m_A = 1.25663706212e-6;
    request.execution_target = fd::ModalExecutionTarget::production_cpu;
    request.spectral_transform_kind = fd::ModalSpectralTransformKind::shift_invert;
    request.result_field_representation = fd::ModalResultFieldRepresentation::tangent_q;
    request.poisson_airbox_shared_domain_enabled = 1;
    request.poisson_airbox_shared_domain_payload = &payload;

    const fd::FrequencyDomainContractResult present_payload_result =
        fd::solve_modal_eigen_contract(request);
    check(present_payload_result.status == fd::FrequencyDomainStatus::unavailable,
          "no-MFEM k=0 shared-domain request with a payload is explicitly unavailable");
    check(present_payload_result.diagnostics_json.find(
              "\"unsupported_reason\":\"shared_domain_requires_mfem_stack\"") !=
              std::string::npos,
          "no-MFEM shared-domain diagnostics name the required MFEM stack");
    check(present_payload_result.modal_execution.execution_target ==
              static_cast<std::uint32_t>(fd::ModalExecutionTarget::production_cpu),
          "no-MFEM shared-domain result preserves the requested CPU execution target");
    check(present_payload_result.modal_execution.spectral_transform_kind ==
              static_cast<std::uint32_t>(fd::ModalSpectralTransformKind::shift_invert),
          "no-MFEM shared-domain result preserves the requested spectral transform");

    request.poisson_airbox_shared_domain_payload = nullptr;
    const fd::FrequencyDomainContractResult missing_payload_result =
        fd::solve_modal_eigen_contract(request);
    check(missing_payload_result.status == fd::FrequencyDomainStatus::validation_error,
          "no-MFEM k=0 shared-domain request still validates a missing payload first");
    check(missing_payload_result.diagnostics_json.find(
              "\"reason\":\"missing_shared_domain_payload\"") != std::string::npos,
          "missing shared-domain payload retains its validation reason without MFEM");
#endif
}

void modal_nonzero_k_floquet_tail_payload_preserves_periodic_pair_contract()
{
    constexpr double stiffness_matrix_row_major[] = {1.0, 0.0, 0.0, 1.0};
    constexpr double gyrotropic_mass_row_major[] = {0.0, -1.0, 1.0, 0.0};

    fullmag_fem_frequency_domain_floquet_periodic_pair pair{};
    pair.pair_id = "x_periodic_pair_0";
    pair.node_a = 10;
    pair.node_b = 20;
    pair.has_translation = 1;
    pair.translation_m[0] = 1.0e-6;
    pair.has_phase = 1;
    pair.phase_rad = -1.0;

    FullmagFemModalEigenRequest request = base_request();
    request.target_kind = "frequency_window";
    request.frequency_min_hz = 0.1;
    request.frequency_max_hz = 0.2;
    request.mfem_operator_enabled = 1;
    request.mfem_tangent_dof_count = 2;
    request.mfem_stiffness_matrix_row_major = stiffness_matrix_row_major;
    request.mfem_gyrotropic_matrix_row_major = gyrotropic_mass_row_major;
    request.operator_request.spin_wave_bc_kind = "floquet";
    request.has_floquet_k_vector = 1;
    request.floquet_k_vector_rad_per_m[0] = 1.0e6;
    request.phase_convention =
        FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T;
    request.mfem_floquet_periodic_pairs = &pair;
    request.mfem_floquet_periodic_pair_count = 1;

    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_UNAVAILABLE,
          "modal Floquet tail payload must reject until the production operator exists");
    check(contains(result.diagnostics_json,
                   "\"production_cpu_rejection_reason\":\"production_cpu_modal_nonzero_k_floquet_operator_missing\""),
          "modal Floquet tail diagnostics expose production CPU rejection reason");
    check(contains(result.diagnostics_json, "\"k_vector_rad_m\":[1000000,0,0]"),
          "modal Floquet tail diagnostics preserve the requested k-vector");
    check(contains(result.diagnostics_json, "\"floquet_periodic_pair_count\":1"),
          "modal Floquet tail diagnostics preserve the periodic-pair count");
    check(contains(result.diagnostics_json,
                   "\"modal_periodic_pair_contract_available\":true"),
          "modal Floquet tail diagnostics report the supplied periodic-pair contract");
    check(contains(result.diagnostics_json,
                   "\"required_operator_payload_kind\":\"bloch_floquet_tangent_operator\""),
          "modal Floquet tail diagnostics still name the missing operator payload kind");
    fullmag_fem_frequency_domain_result_destroy(&result);
}

void modal_nonzero_k_floquet_bloch_payload_reaches_production_solver()
{
    constexpr double stiffness_matrix_row_major[] = {1.0, 0.0, 0.0, 1.0};
    constexpr double gyrotropic_mass_row_major[] = {0.0, -1.0, 1.0, 0.0};
    // This meshless ABI-routing fixture supplies its positive metric explicitly.
    constexpr double tangent_mass_matrix_row_major[] = {1.0, 0.0, 0.0, 1.0};

    fullmag_fem_frequency_domain_floquet_periodic_pair pair{};
    pair.pair_id = "x_periodic_pair_0";
    pair.node_a = 10;
    pair.node_b = 20;
    pair.has_translation = 1;
    pair.translation_m[0] = 1.0e-6;
    pair.has_phase = 1;
    pair.phase_rad = -1.0;

    FullmagFemModalEigenRequest request = base_request();
    request.target_kind = "frequency_window";
    request.frequency_min_hz = 0.1;
    request.frequency_max_hz = 0.2;
    request.eigensolver_family = 1;
    request.mfem_operator_enabled = 1;
    request.mfem_tangent_dof_count = 2;
    request.mfem_stiffness_matrix_row_major = stiffness_matrix_row_major;
    request.mfem_gyrotropic_matrix_row_major = gyrotropic_mass_row_major;
    request.mfem_mass_matrix_row_major = tangent_mass_matrix_row_major;
    request.operator_request.operator_diagnostics_json =
        "{\"operator_family\":\"mfem_linearized_llg\","
        "\"payload_kind\":\"bloch_floquet_tangent_operator\"}";
    request.operator_request.spin_wave_bc_kind = "floquet";
    request.has_floquet_k_vector = 1;
    request.floquet_k_vector_rad_per_m[0] = 1.0e6;
    request.phase_convention =
        FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T;
    request.mfem_floquet_periodic_pairs = &pair;
    request.mfem_floquet_periodic_pair_count = 1;

    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
#if FULLMAG_FEM_WITH_SLEPC
    if (result.status != FULLMAG_FEM_FD_OK) {
        print_bounded_cabi_modal_result(
            "C ABI nonzero-k Floquet Bloch payload",
            result);
    }
    check(result.status == FULLMAG_FEM_FD_OK,
          "nonzero-k Floquet Bloch payload reaches the production SLEPc path");
    check(contains(result.diagnostics_json, "\"execution_lane\":\"production_cpu\""),
          "nonzero-k Floquet Bloch payload diagnostics report production lane");
    check(contains(result.result_json, "\"accepted_mode_count\":1"),
          "nonzero-k Floquet Bloch payload solves one accepted mode");
    check(contains(result.diagnostics_json,
                   "\"deduplication_mass_matrix\":\"provided_dense_row_major\""),
          "nonzero-k Floquet Bloch payload consumes the explicit caller-provided mass metric");
#else
    check(result.status == FULLMAG_FEM_FD_UNAVAILABLE,
          "nonzero-k Floquet Bloch payload remains unavailable without SLEPc");
#endif
    check(!contains(result.diagnostics_json,
                    "\"production_cpu_rejection_reason\":\"production_cpu_modal_nonzero_k_floquet_operator_missing\""),
          "nonzero-k Floquet Bloch payload must not be rejected as a missing operator");
    check(contains(result.diagnostics_json, "\"floquet_periodic_pair_count\":1"),
          "nonzero-k Floquet Bloch payload diagnostics preserve periodic-pair count");
    check(contains(result.diagnostics_json,
                   "\"payload_kind\":\"bloch_floquet_tangent_operator\""),
          "nonzero-k Floquet Bloch payload diagnostics preserve operator payload kind");
    fullmag_fem_frequency_domain_result_destroy(&result);
}

void modal_nonzero_k_floquet_bloch_payload_rejects_gated_operator_terms()
{
    constexpr double stiffness_matrix_row_major[] = {1.0, 0.0, 0.0, 1.0};
    constexpr double gyrotropic_mass_row_major[] = {0.0, -1.0, 1.0, 0.0};

    fullmag_fem_frequency_domain_floquet_periodic_pair pair{};
    pair.pair_id = "x_periodic_pair_0";
    pair.node_a = 10;
    pair.node_b = 20;
    pair.has_translation = 1;
    pair.translation_m[0] = 1.0e-6;
    pair.has_phase = 1;
    pair.phase_rad = -1.0;

    FullmagFemModalEigenRequest request = base_request();
    request.target_kind = "frequency_window";
    request.frequency_min_hz = 0.1;
    request.frequency_max_hz = 0.2;
    request.eigensolver_family = 1;
    request.mfem_operator_enabled = 1;
    request.mfem_tangent_dof_count = 2;
    request.mfem_stiffness_matrix_row_major = stiffness_matrix_row_major;
    request.mfem_gyrotropic_matrix_row_major = gyrotropic_mass_row_major;
    request.operator_request.operator_diagnostics_json =
        "{\"operator_family\":\"mfem_linearized_llg\","
        "\"payload_kind\":\"bloch_floquet_tangent_operator\","
        "\"operator_terms_included\":[\"exchange\",\"dynamic_demag\"]}";
    request.operator_request.spin_wave_bc_kind = "floquet";
    request.has_floquet_k_vector = 1;
    request.floquet_k_vector_rad_per_m[0] = 1.0e6;
    request.phase_convention =
        FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T;
    request.mfem_floquet_periodic_pairs = &pair;
    request.mfem_floquet_periodic_pair_count = 1;

    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
    if (!contains(result.diagnostics_json,
                  "\"production_cpu_rejection_reason\":\"production_cpu_modal_gated_operator_terms_present\"")) {
        std::fprintf(stderr,
                     "INFO: gated Floquet terms status=%u include_demag=%d pair_count=%llu "
                     "error=%.512s operator=%.512s diagnostics=%.2048s result=%.2048s\n",
                     static_cast<unsigned int>(result.status),
                     request.operator_request.include_demag,
                     static_cast<unsigned long long>(request.mfem_floquet_periodic_pair_count),
                     result.error_message != nullptr ? result.error_message : "",
                     request.operator_request.operator_diagnostics_json,
                     result.diagnostics_json != nullptr ? result.diagnostics_json : "",
                     result.result_json != nullptr ? result.result_json : "");
    }
    check(result.status == FULLMAG_FEM_FD_UNAVAILABLE,
          "nonzero-k Floquet modal payload with gated operator terms must remain unavailable");
    check(contains(result.diagnostics_json,
                   "\"production_cpu_rejection_reason\":\"production_cpu_modal_gated_operator_terms_present\""),
          "nonzero-k Floquet modal diagnostics expose gated operator terms rejection reason");
    check(contains(result.diagnostics_json, "\"gated_operator_term\":\"dynamic_demag\""),
          "nonzero-k Floquet modal diagnostics name the gated operator term");
    check(contains(result.result_json,
                   "\"production_cpu_rejection_reason\":\"production_cpu_modal_gated_operator_terms_present\""),
          "nonzero-k Floquet modal result exposes gated operator terms rejection reason");
    fullmag_fem_frequency_domain_result_destroy(&result);
}

void modal_nonzero_k_floquet_bloch_payload_with_demag_is_unavailable()
{
    constexpr double stiffness_matrix_row_major[] = {1.0, 0.0, 0.0, 1.0};
    constexpr double gyrotropic_mass_row_major[] = {0.0, -1.0, 1.0, 0.0};

    fullmag_fem_frequency_domain_floquet_periodic_pair pair{};
    pair.pair_id = "x_periodic_pair_0";
    pair.node_a = 10;
    pair.node_b = 20;
    pair.has_translation = 1;
    pair.translation_m[0] = 1.0e-6;
    pair.has_phase = 1;
    pair.phase_rad = -1.0;

    FullmagFemModalEigenRequest request = base_request();
    request.target_kind = "frequency_window";
    request.frequency_min_hz = 0.1;
    request.frequency_max_hz = 0.2;
    request.eigensolver_family = 1;
    request.mfem_operator_enabled = 1;
    request.mfem_tangent_dof_count = 2;
    request.mfem_stiffness_matrix_row_major = stiffness_matrix_row_major;
    request.mfem_gyrotropic_matrix_row_major = gyrotropic_mass_row_major;
    request.operator_request.include_demag = 1;
    request.operator_request.demag_realization = "floquet_airbox";
    request.operator_request.operator_diagnostics_json =
        "{\"operator_family\":\"mfem_linearized_llg\","
        "\"payload_kind\":\"bloch_floquet_tangent_operator\","
        "\"demag_payload_kind\":\"dynamic_demag_k_operator\"}";
    request.operator_request.spin_wave_bc_kind = "floquet";
    request.has_floquet_k_vector = 1;
    request.floquet_k_vector_rad_per_m[0] = 1.0e6;
    request.phase_convention =
        FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T;
    request.mfem_floquet_periodic_pairs = &pair;
    request.mfem_floquet_periodic_pair_count = 1;

    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_UNAVAILABLE,
          "nonzero-k Floquet modal demag payload must remain unavailable until dynamic demag-k exists");
    check(contains(result.diagnostics_json,
                   "\"production_cpu_rejection_reason\":\"production_cpu_modal_dynamic_demag_k_operator_missing\""),
          "nonzero-k Floquet modal demag diagnostics reject a labelled dynamic demag-k payload");
    check(contains(result.diagnostics_json,
                   "\"required_operator_contract\":\"bloch_floquet_tangent_operator_with_dynamic_demag_k\""),
          "nonzero-k Floquet modal demag diagnostics name the dynamic demag-k operator contract");
    check(contains(result.diagnostics_json,
                   "\"required_demag_payload_kind\":\"dynamic_demag_k_operator\""),
          "nonzero-k Floquet modal demag diagnostics name the required demag payload kind");
    check(contains(result.diagnostics_json,
                   "\"dynamic_demag_operator_source\":\"missing_numeric_fem_demag_k\""),
          "nonzero-k Floquet modal demag diagnostics report missing dense block-real matrix data");
    check(!contains(result.diagnostics_json,
                    "\"dynamic_demag_operator_source\":\"provided_numeric_fem_demag_k_pending_full_fe_constraint_grad_k\""),
          "nonzero-k Floquet modal demag diagnostics must not report an unimplemented payload as provided");
    check(!contains(result.diagnostics_json,
                    "\"production_cpu_rejection_reason\":\"production_cpu_modal_nonzero_k_floquet_operator_missing\""),
          "nonzero-k Floquet modal demag must not be rejected as a generic missing Bloch payload");
    check(contains(result.result_json,
                   "\"required_operator_contract\":\"bloch_floquet_tangent_operator_with_dynamic_demag_k\""),
          "nonzero-k Floquet modal demag result names the dynamic demag-k operator contract");
    fullmag_fem_frequency_domain_result_destroy(&result);
}

void modal_nonzero_k_floquet_dynamic_demag_matrix_admission_fails_closed_without_phi_transport()
{
    constexpr double stiffness_matrix_row_major[] = {1.0, 0.0, 0.0, 1.0};
    constexpr double gyrotropic_mass_row_major[] = {0.0, -1.0, 1.0, 0.0};
    constexpr double tangent_mass_matrix_row_major[] = {1.0, 0.0, 0.0, 1.0};
    constexpr double dynamic_demag_k_row_major[] = {0.25, 0.0, 0.0, 0.25};

    fullmag_fem_frequency_domain_floquet_periodic_pair pair{};
    pair.pair_id = "x_periodic_pair_0";
    pair.node_a = 10;
    pair.node_b = 20;
    pair.has_translation = 1;
    pair.translation_m[0] = 1.0e-6;
    pair.has_phase = 1;
    pair.phase_rad = -1.0;

    FullmagFemModalEigenRequest request = base_request();
    request.target_kind = "frequency_window";
    request.frequency_min_hz = 0.1;
    request.frequency_max_hz = 0.3;
    request.eigensolver_family = 1;
    request.mfem_operator_enabled = 1;
    request.mfem_tangent_dof_count = 2;
    request.mfem_stiffness_matrix_row_major = stiffness_matrix_row_major;
    request.mfem_gyrotropic_matrix_row_major = gyrotropic_mass_row_major;
    request.mfem_mass_matrix_row_major = tangent_mass_matrix_row_major;
    request.operator_request.include_demag = 1;
    request.operator_request.demag_realization = "floquet_airbox";
    request.operator_request.operator_diagnostics_json =
        "{\"operator_family\":\"mfem_linearized_llg\","
        "\"payload_kind\":\"bloch_floquet_tangent_operator\","
        "\"operator_terms_included\":[\"exchange\",\"dynamic_demag\"]}";
    request.operator_request.spin_wave_bc_kind = "floquet";
    request.has_floquet_k_vector = 1;
    request.floquet_k_vector_rad_per_m[0] = 1.0e6;
    request.phase_convention =
        FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T;
    request.mfem_floquet_periodic_pairs = &pair;
    request.mfem_floquet_periodic_pair_count = 1;
    request.dynamic_demag_k_tangent_matrix_row_major = dynamic_demag_k_row_major;
    request.dynamic_demag_k_tangent_matrix_value_count = 4;

    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
#if FULLMAG_FEM_WITH_SLEPC
    if (result.status != FULLMAG_FEM_FD_SOLVE_ERROR) {
        print_bounded_cabi_modal_result("C ABI matrix-only nonzero-k dynamic-demag payload", result);
    }
    check(result.status == FULLMAG_FEM_FD_SOLVE_ERROR,
          "matrix-only nonzero-k dynamic demag may reach SLEPc but cannot publish a mode without reconstructed phi");
    check(contains(result.error_message, "required_phi_vector_missing"),
          "matrix-only nonzero-k dynamic demag fails at required-potential typed transport");
    check(contains(result.diagnostics_json,
                   "\"mode_vector_transport_error\":\"required_phi_vector_missing\""),
          "matrix-only dynamic demag diagnostics report the fail-closed transport reason");
    check(contains(result.result_json,
                   "\"mode_vector_transport_error\":\"required_phi_vector_missing\""),
          "matrix-only dynamic demag result reports the fail-closed transport reason");
    check(contains(result.result_json, "\"accepted_mode_count\":1"),
          "the dense solver candidate remains visible as diagnostic metadata");
    check(contains(result.result_json, "\"mode_index\":0") &&
              contains(result.result_json, "\"mode_vector_transport\":\"typed_abi_v18\"") &&
              contains(result.result_json, "\"q_dof_count\":2") &&
              contains(result.result_json, "\"phi_dof_count\":0"),
          "diagnostic candidate metadata records q and the absent reconstructable phi without exporting vectors");
    check(contains(result.diagnostics_json,
                   "\"solver_adapter\":\"slepc_modal_eigen\"") &&
              contains(result.diagnostics_json,
                       "\"solver_model\":\"slepc_multi_shift_invert_production_cpu_dense\""),
          "the window candidate is produced by the dense SLEPc modal adapter before transport fails");
    check(contains(result.resolved_engine_id, "floquet_airbox_cpu_schur_slepc"),
          "matrix-only typed publication failure retains the resolved engine identity");
    check(contains(result.diagnostics_json, "\"complete\":false"),
          "matrix-only transport failure clears the completed-solve diagnostic claim");
#else
    check(result.status == FULLMAG_FEM_FD_UNAVAILABLE,
          "a numeric nonzero-k dynamic demag matrix still requires SLEPc");
#endif
    check(result.mode_count == 0 && result.mode_lambda_count == 0 &&
              result.mode_q_complex_count == 0 && result.mode_phi_complex_count == 0 &&
              result.mode_delta_m_xyz_complex_count == 0 && result.mode_residual_count == 0 &&
              result.mode_cluster_id_count == 0 && result.q_dof_count == 0 &&
              result.phi_dof_count == 0 && result.mode_lambda == nullptr &&
              result.mode_q_complex == nullptr && result.mode_phi_complex == nullptr &&
              result.mode_delta_m_xyz_complex == nullptr && result.mode_residuals == nullptr &&
              result.mode_cluster_ids == nullptr,
          "a matrix-only Floquet candidate without phi exports no typed modal buffers");
    check(!contains(result.diagnostics_json,
                    "\"production_cpu_rejection_reason\":\"production_cpu_modal_dynamic_demag_k_operator_missing\""),
          "a supplied dynamic demag matrix must not be reported as missing");
    check(contains(result.diagnostics_json,
                   "\"dynamic_demag_k_operator\":{\"payload_kind\":\"dense_real_split_tangent_matrix\""),
          "dynamic demag diagnostics must identify the real-split payload");
    check(contains(result.diagnostics_json, "\"value_count\":4"),
          "dynamic demag diagnostics must preserve the payload extent");
    fullmag_fem_frequency_domain_result_destroy(&result);

    // The same matrix-only Floquet input must retain nearest-frequency
    // selected-only metadata while failing closed at required-phi transport.
    request.target_kind = "nearest_frequency";
    request.target_frequency_hz = 0.2;
    FullmagFemFrequencyDomainResult nearest_result =
        fullmag_fem_modal_eigen_solve(&request);
#if FULLMAG_FEM_WITH_SLEPC
    if (nearest_result.status != FULLMAG_FEM_FD_SOLVE_ERROR) {
        print_bounded_cabi_modal_result(
            "C ABI matrix-only nearest nonzero-k dynamic-demag payload",
            nearest_result);
    }
    check(nearest_result.status == FULLMAG_FEM_FD_SOLVE_ERROR,
          "nearest matrix-only Floquet demag fails closed when required phi cannot be reconstructed");
    check(contains(nearest_result.diagnostics_json,
                   "\"mode_vector_transport_error\":\"required_phi_vector_missing\"") &&
              contains(nearest_result.result_json,
                       "\"mode_vector_transport_error\":\"required_phi_vector_missing\""),
          "nearest diagnostics and result preserve the required-phi transport failure");
    check(contains(nearest_result.result_json, "\"accepted_mode_count\":1") &&
              contains(nearest_result.result_json, "\"mode_index\":0") &&
              contains(nearest_result.result_json, "\"phi_dof_count\":0"),
          "nearest solver candidate remains diagnostic metadata without a transported potential");
#else
    check(nearest_result.status == FULLMAG_FEM_FD_UNAVAILABLE,
          "nearest matrix-only Floquet demag remains unavailable without SLEPc");
#endif
    check(contains(nearest_result.diagnostics_json,
                   "\"target_kind\":\"nearest_frequency\""),
          "nearest Floquet diagnostics must publish the native target kind");
    check(contains(nearest_result.diagnostics_json,
                   "\"target_frequency_hz\":0.2"),
          "nearest Floquet diagnostics must publish the requested target frequency");
    check(contains(nearest_result.diagnostics_json,
                   "\"spectrum_completeness\":\"selected_only\""),
          "nearest Floquet diagnostics must publish selected-only completeness");
    check(contains(nearest_result.diagnostics_json,
                   "\"window_complete\":false"),
          "nearest Floquet diagnostics must never publish a complete window");
    check(contains(nearest_result.diagnostics_json, "\"solve_complete\":false"),
          "nearest Floquet diagnostics must report incomplete execution after transport failure");
    check(contains(nearest_result.result_json,
                   "\"target_kind\":\"nearest_frequency\""),
          "nearest Floquet result must publish the native target kind");
    check(contains(nearest_result.result_json,
                   "\"target_frequency_hz\":0.2"),
          "nearest Floquet result must publish the requested target frequency");
    check(contains(nearest_result.result_json,
                   "\"spectrum_completeness\":\"selected_only\""),
          "nearest Floquet result must publish selected-only completeness");
    check(contains(nearest_result.result_json,
                   "\"window_complete\":false"),
          "nearest Floquet result must never publish a complete window");
    check(contains(nearest_result.result_json, "\"solve_complete\":false"),
          "nearest Floquet result must report incomplete execution after transport failure");
    check(nearest_result.mode_count == 0 && nearest_result.mode_lambda_count == 0 &&
              nearest_result.mode_q_complex_count == 0 &&
              nearest_result.mode_phi_complex_count == 0 &&
              nearest_result.mode_delta_m_xyz_complex_count == 0 &&
              nearest_result.mode_residual_count == 0 &&
              nearest_result.mode_cluster_id_count == 0 &&
              nearest_result.q_dof_count == 0 && nearest_result.phi_dof_count == 0 &&
              nearest_result.mode_lambda == nullptr &&
              nearest_result.mode_q_complex == nullptr &&
              nearest_result.mode_phi_complex == nullptr &&
              nearest_result.mode_delta_m_xyz_complex == nullptr &&
              nearest_result.mode_residuals == nullptr &&
              nearest_result.mode_cluster_ids == nullptr,
          "nearest matrix-only Floquet candidate exports no typed modal buffers");
    fullmag_fem_frequency_domain_result_destroy(&nearest_result);
}

std::string copy_json_object(const char *object_begin)
{
    if (object_begin == nullptr || *object_begin != '{') {
        return std::string{};
    }
    std::size_t brace_depth = 0u;
    bool inside_string = false;
    bool escaped = false;
    for (const char *cursor = object_begin; *cursor != '\0'; ++cursor) {
        if (inside_string) {
            if (escaped) {
                escaped = false;
            } else if (*cursor == '\\') {
                escaped = true;
            } else if (*cursor == '"') {
                inside_string = false;
            }
            continue;
        }
        if (*cursor == '"') {
            inside_string = true;
        } else if (*cursor == '{') {
            ++brace_depth;
        } else if (*cursor == '}') {
            if (brace_depth == 0u) {
                return std::string{};
            }
            --brace_depth;
            if (brace_depth == 0u) {
                return std::string(object_begin, cursor + 1);
            }
        }
    }
    return std::string{};
}

// These test consumers read direct members only, so another diagnostic object
// cannot satisfy an assertion for the last true-probe observation.
const char *json_member_after_key(const char *json, const char *key)
{
    if (json == nullptr || *json != '{' || key == nullptr || *key == '\0') {
        return nullptr;
    }
    std::size_t depth = 0u;
    bool inside_string = false;
    bool escaped = false;
    for (const char *cursor = json; *cursor != '\0'; ++cursor) {
        if (inside_string) {
            if (escaped) {
                escaped = false;
            } else if (*cursor == '\\') {
                escaped = true;
            } else if (*cursor == '"') {
                inside_string = false;
            }
            continue;
        }
        if (*cursor == '"') {
            if (depth == 1u && std::strncmp(cursor, key, std::strlen(key)) == 0) {
                const char *value = cursor + std::strlen(key);
                while (*value == ' ' || *value == '\t' ||
                       *value == '\r' || *value == '\n') {
                    ++value;
                }
                return value;
            }
            inside_string = true;
        } else if (*cursor == '{' || *cursor == '[') {
            ++depth;
        } else if (*cursor == '}' || *cursor == ']') {
            if (depth == 0u || --depth == 0u) {
                return nullptr;
            }
        }
    }
    return nullptr;
}

std::string json_object_after_key(const char *json, const char *key)
{
    return copy_json_object(json_member_after_key(json, key));
}

bool json_member_has_literal(const char *json, const char *key, const char *literal);

std::string json_array_after_key(const char *json, const char *key)
{
    const char *array_begin = json_member_after_key(json, key);
    if (array_begin == nullptr || *array_begin != '[') {
        return {};
    }
    std::size_t depth = 0u;
    bool inside_string = false;
    bool escaped = false;
    for (const char *cursor = array_begin; *cursor != '\0'; ++cursor) {
        if (inside_string) {
            if (escaped) {
                escaped = false;
            } else if (*cursor == '\\') {
                escaped = true;
            } else if (*cursor == '"') {
                inside_string = false;
            }
            continue;
        }
        if (*cursor == '"') {
            inside_string = true;
        } else if (*cursor == '[') {
            ++depth;
        } else if (*cursor == ']') {
            if (depth == 0u) {
                return {};
            }
            --depth;
            if (depth == 0u) {
                return std::string(array_begin, cursor + 1);
            }
        }
    }
    return {};
}

std::vector<std::string> json_array_objects(const std::string &json_array)
{
    std::vector<std::string> objects;
    if (json_array.size() < 2u || json_array.front() != '[' ||
        json_array.back() != ']') {
        return objects;
    }
    std::size_t object_depth = 0u;
    std::size_t object_begin = std::string::npos;
    bool inside_string = false;
    bool escaped = false;
    for (std::size_t index = 1u; index + 1u < json_array.size(); ++index) {
        const char value = json_array[index];
        if (inside_string) {
            if (escaped) {
                escaped = false;
            } else if (value == '\\') {
                escaped = true;
            } else if (value == '"') {
                inside_string = false;
            }
            continue;
        }
        if (value == '"') {
            inside_string = true;
        } else if (value == '{') {
            if (object_depth == 0u) {
                object_begin = index;
            }
            ++object_depth;
        } else if (value == '}') {
            if (object_depth == 0u) {
                return {};
            }
            if (--object_depth == 0u) {
                objects.emplace_back(
                    json_array.substr(object_begin, index - object_begin + 1u));
                object_begin = std::string::npos;
            }
        }
    }
    if (inside_string || object_depth != 0u) {
        return {};
    }
    return objects;
}

bool json_member_is_finite_number(const char *json, const char *key)
{
    const char *value = json_member_after_key(json, key);
    if (value == nullptr) {
        return false;
    }
    char *end = nullptr;
    const double parsed = std::strtod(value, &end);
    if (end == value || !std::isfinite(parsed)) {
        return false;
    }
    while (*end == ' ' || *end == '\t' || *end == '\r' || *end == '\n') {
        ++end;
    }
    return *end == ',' || *end == '}';
}

bool json_member_is_nonnegative_integer(const char *json, const char *key, int *out)
{
    const char *value = json_member_after_key(json, key);
    if (value == nullptr || out == nullptr) {
        return false;
    }
    char *end = nullptr;
    const double parsed = std::strtod(value, &end);
    if (end == value || !std::isfinite(parsed) || parsed < 0.0 ||
        parsed > static_cast<double>(std::numeric_limits<int>::max()) ||
        std::floor(parsed) != parsed) {
        return false;
    }
    while (*end == ' ' || *end == '\t' || *end == '\r' || *end == '\n') {
        ++end;
    }
    if (*end != ',' && *end != '}') {
        return false;
    }
    *out = static_cast<int>(parsed);
    return true;
}

bool floquet_dense_raw_spectrum_is_consistent(
    const char *result_json,
    bool require_rotated_entry)
{
    const std::string oracle = json_object_after_key(
        result_json, "\"floquet_dense_oracle\":");
    if (!json_member_has_literal(
            oracle.c_str(),
            "\"schema_version\":",
            "\"floquet_dense_original_schur_oracle.v1\"")) {
        return false;
    }
    const std::string spectrum = json_object_after_key(
        oracle.c_str(), "\"raw_spectrum\":");
    const std::string entries_json = json_array_after_key(
        spectrum.c_str(), "\"entries\":");
    if (spectrum.empty() || entries_json.empty()) {
        return false;
    }
    const std::vector<std::string> entries = json_array_objects(entries_json);
    if (json_member_has_literal(spectrum.c_str(), "\"count_available\":", "false")) {
        return !require_rotated_entry &&
            json_member_has_literal(spectrum.c_str(), "\"total_count\":", "null") &&
            json_member_has_literal(spectrum.c_str(), "\"entry_count\":", "null") &&
            json_member_has_literal(spectrum.c_str(), "\"truncated\":", "null") &&
            entries_json == "[]" && entries.empty();
    }
    if (!json_member_has_literal(spectrum.c_str(), "\"count_available\":", "true")) {
        return false;
    }
    int total_count = 0;
    int entry_count = 0;
    int eps_converged_count = 0;
    if (!json_member_is_nonnegative_integer(
            spectrum.c_str(), "\"total_count\":", &total_count) ||
        !json_member_is_nonnegative_integer(
            spectrum.c_str(), "\"entry_count\":", &entry_count) ||
        !json_member_is_nonnegative_integer(
            oracle.c_str(), "\"eps_converged_count\":", &eps_converged_count) ||
        total_count != eps_converged_count) {
        return false;
    }
    const int capacity = static_cast<int>(fd::FloquetDenseOracleDiagnostics::kRawSpectrumCapacity);
    const int expected_entries = std::min(total_count, capacity);
    if (entry_count != expected_entries ||
        entries.size() != static_cast<std::size_t>(expected_entries) ||
        (expected_entries == 0 && entries_json != "[]") ||
        !json_member_has_literal(
            spectrum.c_str(),
            "\"truncated\":",
            total_count > capacity ? "true" : "false")) {
        return false;
    }
    bool rotated_entry_available = false;
    for (const std::string &entry : entries) {
        if (json_member_has_literal(entry.c_str(), "\"available\":", "true")) {
            if (!json_member_is_finite_number(
                    entry.c_str(), "\"rotated_eps_real_rad_s\":") ||
                !json_member_is_finite_number(
                    entry.c_str(), "\"rotated_eps_imaginary_rad_s\":") ||
                !json_member_is_finite_number(
                    entry.c_str(), "\"raw_lambda_real_per_s\":") ||
                !json_member_is_finite_number(
                    entry.c_str(), "\"raw_lambda_imag_rad_per_s\":")) {
                return false;
            }
            const bool shift_distance_available = json_member_has_literal(
                entry.c_str(), "\"shift_distance_available\":", "true");
            if ((!shift_distance_available &&
                 !json_member_has_literal(
                     entry.c_str(), "\"shift_distance_available\":", "false")) ||
                (shift_distance_available &&
                 (!json_member_is_finite_number(
                      entry.c_str(), "\"shift_distance_rad_s\":") ||
                  !json_member_is_finite_number(
                      entry.c_str(), "\"shift_distance_hz\":"))) ||
                (!shift_distance_available &&
                 (!json_member_has_literal(
                      entry.c_str(), "\"shift_distance_rad_s\":", "null") ||
                  !json_member_has_literal(
                      entry.c_str(), "\"shift_distance_hz\":", "null")))) {
                return false;
            }
            rotated_entry_available = true;
        } else if (!json_member_has_literal(
                       entry.c_str(), "\"available\":", "false") ||
                   !json_member_has_literal(
                       entry.c_str(), "\"rotated_eps_real_rad_s\":", "null") ||
                   !json_member_has_literal(
                       entry.c_str(), "\"rotated_eps_imaginary_rad_s\":", "null") ||
                   !json_member_has_literal(
                       entry.c_str(), "\"raw_lambda_real_per_s\":", "null") ||
                   !json_member_has_literal(
                       entry.c_str(), "\"raw_lambda_imag_rad_per_s\":", "null") ||
                   !json_member_has_literal(
                       entry.c_str(), "\"shift_distance_available\":", "false") ||
                   !json_member_has_literal(
                       entry.c_str(), "\"shift_distance_rad_s\":", "null") ||
                   !json_member_has_literal(
                       entry.c_str(), "\"shift_distance_hz\":", "null")) {
            return false;
        }
    }
    return !require_rotated_entry || rotated_entry_available;
}

bool json_member_has_literal(const char *json, const char *key, const char *literal)
{
    const char *value = json_member_after_key(json, key);
    if (value == nullptr || std::strncmp(value, literal, std::strlen(literal)) != 0) {
        return false;
    }
    value += std::strlen(literal);
    while (*value == ' ' || *value == '\t' || *value == '\r' || *value == '\n') {
        ++value;
    }
    return *value == ',' || *value == '}';
}

std::string last_true_probe_live_pc_observation(const char *diagnostics)
{
    const std::string failure = json_object_after_key(
        diagnostics, "\"shifted_ksp_failure_probe\":");
    const std::string probe = json_object_after_key(
        failure.c_str(), "\"last_true_probe\":");
    const std::string candidate = json_object_after_key(
        probe.c_str(), "\"candidate_operator_diagnostic\":");
    return json_object_after_key(candidate.c_str(), "\"live_pc_observation\":");
}

bool row_fault_phi_invariance_unavailable(const char *observation, bool rhs)
{
    return json_member_has_literal(observation,
               rhs ? "\"production_phi_rhs_unchanged_after_observation_available\":"
                   : "\"production_phi_solution_unchanged_after_observation_available\":",
               "false") &&
        json_member_has_literal(observation,
               rhs ? "\"production_phi_rhs_unchanged_after_observation\":"
                   : "\"production_phi_solution_unchanged_after_observation\":",
               "null");
}

bool row_fault_live_pc_evidence_unavailable(const char *diagnostics)
{
    const std::string observation = last_true_probe_live_pc_observation(diagnostics);
    return json_member_has_literal(observation.c_str(), "\"status\":", "\"unavailable\"") &&
        json_member_has_literal(observation.c_str(), "\"available\":", "false") &&
        row_fault_phi_invariance_unavailable(observation.c_str(), true) &&
        row_fault_phi_invariance_unavailable(observation.c_str(), false);
}

void verify_row_fault_unavailable_json_consumer()
{
    const auto wrap = [](const std::string &observation) {
        return std::string("{\"shifted_ksp_failure_probe\":{\"last_true_probe\":{") +
            "\"candidate_operator_diagnostic\":{\"live_pc_observation\":" +
            observation + "}}}}";
    };
    const std::string rhs =
        "\"production_phi_rhs_unchanged_after_observation_available\":false,"
        "\"production_phi_rhs_unchanged_after_observation\":null";
    const std::string solution =
        "\"production_phi_solution_unchanged_after_observation_available\":false,"
        "\"production_phi_solution_unchanged_after_observation\":null";
    const std::string unavailable =
        "{\"status\":\"unavailable\",\"available\":false," + rhs + "," + solution + "}";
    check(row_fault_live_pc_evidence_unavailable(wrap(unavailable).c_str()),
          "row-fault consumer accepts accurately unavailable phi evidence in the last true probe");
    for (const std::string &pair : {rhs, solution}) {
        const std::size_t pair_begin = unavailable.find(pair);
        const std::size_t separator = pair.find(',');
        for (const std::string &field : {
                 pair.substr(0u, separator), pair.substr(separator + 1u)}) {
            std::string missing = unavailable;
            missing.replace(missing.find(field), field.size(), "\"omitted_phi_field\":null");
            check(!row_fault_live_pc_evidence_unavailable(wrap(missing).c_str()),
                  "row-fault consumer rejects each missing phi invariant field");
        }
        for (const char *available : {"false", "true"}) {
            std::string fabricated_pair = pair;
            fabricated_pair.replace(fabricated_pair.find("false"), 5u, available);
            fabricated_pair.replace(fabricated_pair.find("null"), 4u, "true");
            std::string fabricated = unavailable;
            fabricated.replace(pair_begin, pair.size(), fabricated_pair);
            check(!row_fault_live_pc_evidence_unavailable(wrap(fabricated).c_str()),
                  "row-fault consumer rejects unavailable true values and fabricated measured invariance");
        }
    }
    const std::string empty_observation = "{\"status\":\"unavailable\",\"available\":false}";
    const std::string foreign_sibling = wrap(empty_observation);
    const std::string outside_scope = foreign_sibling.substr(0u, foreign_sibling.size() - 1u) +
        ",\"foreign_observation\":" + unavailable + "}";
    check(!row_fault_live_pc_evidence_unavailable(outside_scope.c_str()),
          "row-fault consumer rejects phi evidence outside the exact last true-probe scope");
    const std::string nested_foreign =
        "{\"status\":\"unavailable\",\"available\":false,\"foreign\":" + unavailable + "}";
    check(!row_fault_live_pc_evidence_unavailable(wrap(nested_foreign).c_str()),
          "row-fault consumer rejects phi evidence in a nested foreign object");
}

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
void check_native_hard_ksp_budget_failure(const char *diagnostics)
{
    // The monitor runs before GMRES finalizes its reason. Use the cached
    // post-KSPSolve evidence, even after the outer EPSSolve has unwound.
    const std::string recovery = json_object_after_key(
        diagnostics, "\"ksp_certified_recovery\":");
    const std::string exhausted = std::to_string(static_cast<int>(KSP_DIVERGED_ITS));
    const std::string failed = std::to_string(static_cast<int>(PETSC_ERR_NOT_CONVERGED));
    const bool reached_budget =
        json_member_has_literal(recovery.c_str(), "\"last_inner_reason\":", exhausted.c_str()) &&
        json_member_has_literal(recovery.c_str(), "\"last_failed_inner_iterations\":", "1") &&
        json_member_has_literal(recovery.c_str(), "\"last_certified\":", "false") &&
        json_member_has_literal(recovery.c_str(), "\"primary_error\":", failed.c_str());
    if (!reached_budget) {
        std::fprintf(stderr, "Unexpected hard-KSP outcome: %.2048s\n", recovery.c_str());
    }
    check(reached_budget, "the inner GMRES solve exhausted its single iteration without a certificate");
}

FullmagFemModalEigenRequest make_native_hard_ksp_request(
    const FloquetContourSharedDomainFixture &fixture)
{
    FullmagFemModalEigenRequest request =
        make_floquet_contour_request(fixture, nullptr, nullptr);
    request.target_kind = "nearest_frequency";
    request.target_frequency_hz = fixture.reference_frequency_hz;
    request.frequency_min_hz = 0.0;
    request.frequency_max_hz = 0.0;
    request.eigensolver_family = 1;
    request.max_linear_iterations = 64;

    // The P2 potential moves the mode away from the field-only Kittel
    // frequency. At that old shift the exact Schur PC can converge in one
    // iteration. Measure a certified mode of this very same undamped pencil.
    FullmagFemFrequencyDomainResult control = fullmag_fem_modal_eigen_solve(&request);
    check(control.status == FULLMAG_FEM_FD_OK &&
              contains(control.result_json, "\"floquet_descriptor_certified\":true") &&
              !contains(control.diagnostics_json, "\"shifted_ksp_failure_probe\":"),
          "native hard-KSP control must certify a mode before probing failure");
    const double mode_hz = extract_json_number(
        control.result_json, "\"frequency_hz\":", "hard_ksp_certified_control");
    fullmag_fem_frequency_domain_result_destroy(&control);
    check(std::isfinite(mode_hz) && mode_hz > 0.0,
          "native hard-KSP control provides a positive finite frequency");

    // Keep the shift just off the pole so LU setup succeeds, but a single
    // GMRES step cannot resolve the ill-conditioned shifted equation. This
    // exercises the real EPSSolve failure after the monitor has been called.
    request.target_frequency_hz = mode_hz * (1.0 - 1.0e-9);
    request.max_linear_iterations = 1;
    return request;
}
#endif

void floquet_live_shift_configuration_uses_native_count_fixture()
{
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
    FloquetContourSharedDomainFixture fixture{};
    fixture.initialize(5u, true);
    initialize_native_count_fixture(fixture);
    verify_native_count_fixture_composed_operator(fixture);
    const FullmagFemCsrMatrixView &legacy_magnetic_a_qq =
        fixture.payload.magnetic_a_qq_csr;
    check(legacy_magnetic_a_qq.row_count == 0u &&
              legacy_magnetic_a_qq.column_count == 0u &&
              legacy_magnetic_a_qq.row_offsets == nullptr &&
              legacy_magnetic_a_qq.row_offsets_len == 0u &&
              legacy_magnetic_a_qq.column_indices == nullptr &&
              legacy_magnetic_a_qq.column_indices_len == 0u &&
              legacy_magnetic_a_qq.values == nullptr &&
              legacy_magnetic_a_qq.values_len == 0u,
          "native-count fixture must reach production through its shared-domain owner without a legacy A_qq CSR");
    check(fixture.descriptor.tangent_frame_xyz != nullptr &&
              fixture.descriptor.node_count == fixture.nodes.size() / 3u &&
              fixture.descriptor.tangent_frame_xyz_count ==
                  6u * fixture.descriptor.node_count,
          "native-count modal payload preserves its canonical two-vector tangent frame at every mesh node");

    FullmagFemModalEigenRequest request = make_native_hard_ksp_request(fixture);

    const ScopedFloquetDiagnosticEnvironment diagnostic_environment{};
    check(diagnostic_environment.ready,
          "enable the opt-in Floquet diagnostics for the native-count shift measurement");
    FullmagFemFrequencyDomainResult result =
        fullmag_fem_modal_eigen_solve(&request);

    const auto bounded_text = [](const char *value, std::size_t maximum) {
        if (value == nullptr) {
            return std::string("<null>");
        }
        return std::string(value, std::min(std::strlen(value), maximum));
    };
    const int raw_status = static_cast<int>(result.status);
    const std::string error_snapshot = bounded_text(result.error_message, 512u);
    const std::string result_snapshot = bounded_text(result.result_json, 2048u);
    const char *diagnostics = result.diagnostics_json;
    const std::string failure_probe_json = json_object_after_key(
        diagnostics, "\"shifted_ksp_failure_probe\":");
    const std::string ksp_monitor_json = json_object_after_key(
        diagnostics, "\"ksp_monitor_progress\":");
    const std::string live_pclu_monitor_json = json_object_after_key(
        ksp_monitor_json.c_str(), "\"live_pclu_configuration\":");
    const std::string live_pclu_configuration_json = json_object_after_key(
        live_pclu_monitor_json.c_str(), "\"configuration\":");
    const char *reason = result.result_json != nullptr
        ? std::strstr(result.result_json, "\"stop_reason\":")
        : nullptr;
    const std::string reason_snapshot = bounded_text(reason, 256u);
    const std::string query_snapshot = bounded_text(
        !live_pclu_monitor_json.empty()
            ? live_pclu_monitor_json.c_str()
            : diagnostics,
        4096u);
    std::fprintf(
        stderr,
        "NATIVE-COUNT FLOQUET SHIFT DIAGNOSTIC (not solve qualification): "
        "raw_status=%d error=%s reason=%s result_prefix=%s query_prefix=%s\n",
        raw_status,
        error_snapshot.c_str(),
        reason_snapshot.c_str(),
        result_snapshot.c_str(),
        query_snapshot.c_str());

    check(result.status == FULLMAG_FEM_FD_SOLVE_ERROR &&
              contains(result.result_json,
                       "\"stop_reason\":\"floquet_slepc_solve_failed\"") &&
              contains(failure_probe_json.c_str(),
                       "\"schema_version\":\"shifted_ksp_failure_probe.v1\""),
          "native-count nearest fixture must reach and report the real shifted SLEPc solve failure");
    check_native_hard_ksp_budget_failure(diagnostics);
    check(contains(ksp_monitor_json.c_str(),
                   "\"schema_version\":\"floquet_shifted_ksp_monitor_progress.v1\"") &&
              contains(live_pclu_monitor_json.c_str(),
                       "\"schema_version\":\"floquet_live_pclu_monitor_observation.v1\"") &&
              contains(live_pclu_monitor_json.c_str(), "\"requested\":true") &&
              contains(failure_probe_json.c_str(),
                       "\"schema_version\":\"shifted_ksp_failure_probe.v1\""),
          "native-count EPS failure serializes the opt-in live-PCLU record in monitor progress");
    check(contains(live_pclu_monitor_json.c_str(),
                   "\"measurement_scope\":\"queried_live_PCLU_configuration_during_ksp_monitor_not_actual_factor_perturbation\"") &&
              contains(live_pclu_monitor_json.c_str(),
                       "\"ksp_get_pc_error_code_available\":true,\"ksp_get_pc_error_code\":0") &&
              contains(live_pclu_configuration_json.c_str(),
                       "\"status\":\"measured\",\"reason\":\"live_pclu_shift_configuration_observed\"") &&
              contains(live_pclu_configuration_json.c_str(),
                       "\"pc_type_is_exact_pclu\":true") &&
              contains(live_pclu_configuration_json.c_str(),
                       "\"factor_getters_attempted\":true") &&
              contains(live_pclu_configuration_json.c_str(),
                       "\"pc_type_query_error_code_available\":true,\"pc_type_query_error_code\":0") &&
              contains(live_pclu_configuration_json.c_str(),
                       "\"shift_type_query_error_code_available\":true,\"shift_type_query_error_code\":0") &&
              contains(live_pclu_configuration_json.c_str(),
                       "\"shift_amount_query_error_code_available\":true,\"shift_amount_query_error_code\":0") &&
              contains(live_pclu_configuration_json.c_str(),
                       "\"actual_factorization_perturbation_measured\":false"),
          "monitor-time KSP/PC getter codes must be zero without claiming factor perturbation");

    const double eps_attempt_number = extract_json_number(
        failure_probe_json.c_str(),
        "\"eps_attempt_number\":",
        "native_count_shift_failure_eps_attempt");
    const double monitor_query_count = extract_json_number(
        live_pclu_monitor_json.c_str(),
        "\"query_count\":",
        "native_count_live_pclu_monitor_query_count");
    const double callback_ordinal = extract_json_number(
        live_pclu_monitor_json.c_str(),
        "\"callback_ordinal\":",
        "native_count_live_pclu_monitor_callback_ordinal");
    const double monitor_iteration = extract_json_number(
        live_pclu_monitor_json.c_str(),
        "\"iteration\":",
        "native_count_live_pclu_monitor_iteration");
    const double monitor_eps_attempt = extract_json_number(
        live_pclu_monitor_json.c_str(),
        "\"eps_attempt_number\":",
        "native_count_live_pclu_monitor_eps_attempt");
    const double shift_type_enum_value = extract_json_number(
        live_pclu_configuration_json.c_str(),
        "\"shift_type_enum_value\":",
        "native_count_live_pclu_monitor_shift_type_enum");
    const double shift_amount = extract_json_number(
        live_pclu_configuration_json.c_str(),
        "\"shift_amount\":",
        "native_count_live_pclu_monitor_shift_amount");
    const bool shift_type_is_mapped =
        contains(live_pclu_configuration_json.c_str(),
                 "\"shift_type_name\":\"MAT_SHIFT_NONE\"") ||
        contains(live_pclu_configuration_json.c_str(),
                 "\"shift_type_name\":\"MAT_SHIFT_NONZERO\"") ||
        contains(live_pclu_configuration_json.c_str(),
                 "\"shift_type_name\":\"MAT_SHIFT_POSITIVE_DEFINITE\"") ||
        contains(live_pclu_configuration_json.c_str(),
                 "\"shift_type_name\":\"MAT_SHIFT_INBLOCKS\"");
    check(eps_attempt_number >= 1.0 && monitor_query_count >= 1.0 &&
              callback_ordinal >= 1.0 && monitor_iteration >= 0.0 &&
              monitor_eps_attempt == eps_attempt_number &&
              callback_ordinal == monitor_query_count,
          "monitor getter snapshot binds a real callback ordinal and EPS attempt before failure");
    check(std::isfinite(shift_type_enum_value) &&
              shift_type_enum_value >= 0.0 && shift_type_enum_value <= 3.0 &&
              shift_type_enum_value == std::floor(shift_type_enum_value) &&
              shift_type_is_mapped && std::isfinite(shift_amount) &&
              contains(live_pclu_configuration_json.c_str(),
                       "\"shift_amount_nonfinite_available\":true,\"shift_amount_nonfinite\":false"),
          "monitor observation retains the actual mapped finite live PCLU shift configuration");

    std::fprintf(
        stdout,
        "NATIVE-COUNT LIVE PCLU MONITOR SNAPSHOT (diagnostic only): "
        "raw_status=%d tangent_frame_components=%llu eps_attempt=%.0f "
        "queries=%.0f callback_ordinal=%.0f iteration=%.0f "
        "shift_enum=%.0f shift_amount=%.17g query_prefix=%s\n",
        raw_status,
        static_cast<unsigned long long>(
            fixture.descriptor.tangent_frame_xyz_count),
        eps_attempt_number,
        monitor_query_count,
        callback_ordinal,
        monitor_iteration,
        shift_type_enum_value,
        shift_amount,
        query_snapshot.c_str());
    fullmag_fem_frequency_domain_result_destroy(&result);
#else
    check(false,
          "native-count live PCLU configuration probe requires MFEM and SLEPc");
#endif
}

enum class FloquetHardKspProbeCase {
    none,
    diagnostics_opt_out,
    nearest_diagnostics,
    fresh_setup_fault,
    window,
};

void native_floquet_best_effort_budget_partial_policy_is_narrow()
{
    const char *budget_partial_reasons[] = {
        "floquet_nev_refill_outer_iteration_budget_exhausted",
        "floquet_nev_refill_outer_iteration_budget_exhausted",
    };
    const std::uint8_t partials_with_certified_modes[] = {1u, 1u};
    const std::uint8_t one_partial_missing_mode[] = {1u, 0u};
    const char *mixed_budget_and_dimension_reasons[] = {
        "floquet_nev_refill_outer_iteration_budget_exhausted",
        "floquet_nev_refill_dimension_limit_reached",
    };
    const char *residual_rejected_partial_reasons[] = {
        "floquet_nev_refill_outer_iteration_budget_exhausted",
        "floquet_original_descriptor_residual_not_met",
    };
    const char *unsupported_partial_reasons[] = {
        "floquet_nev_refill_dimension_limit_reached",
        "floquet_slepc_no_converged_eigenpairs",
    };

    check(fd::detail::native_floquet_best_effort_budget_partials_are_publishable(
              true, 0, 1, 1u, false, 2u, budget_partial_reasons,
              partials_with_certified_modes),
          "best_effort publishes the requested unique mode when every outer-budget partial contributes a certified global-window mode");
    check(fd::detail::native_floquet_best_effort_budget_partials_are_publishable(
              true, 0, 1, 1u, false, 2u, mixed_budget_and_dimension_reasons,
              partials_with_certified_modes),
          "best_effort publishes when partials mix outer-iteration budget and legal dimension-limit reasons and every partial contributes a certified global-window mode");
    check(!fd::detail::native_floquet_best_effort_budget_partials_are_publishable(
              true, 0, 1, 1u, false, 2u, mixed_budget_and_dimension_reasons,
              one_partial_missing_mode),
          "mixed budget/dimension partials still reject a partial shift without its own certified global-window mode");
    check(!fd::detail::native_floquet_best_effort_budget_partials_are_publishable(
              true, 1, 1, 1u, false, 2u, mixed_budget_and_dimension_reasons,
              partials_with_certified_modes),
          "certified_count remains fail-closed on mixed budget/dimension partials");
    check(!fd::detail::native_floquet_best_effort_budget_partials_are_publishable(
              true, 0, 2, 1u, false, 2u, budget_partial_reasons,
              partials_with_certified_modes),
          "best_effort still fails when the unique global pool is below the public count");
    check(!fd::detail::native_floquet_best_effort_budget_partials_are_publishable(
              true, 0, 1, 1u, false, 2u, budget_partial_reasons,
              one_partial_missing_mode),
          "best_effort does not accept a budget partial without its own certified global-window mode");
    check(!fd::detail::native_floquet_best_effort_budget_partials_are_publishable(
              true, 1, 1, 1u, false, 2u, budget_partial_reasons,
              partials_with_certified_modes),
          "certified_count remains fail-closed after EPS budget exhaustion");
    check(!fd::detail::native_floquet_best_effort_budget_partials_are_publishable(
              true, 0, 1, 1u, true, 2u, budget_partial_reasons,
              partials_with_certified_modes),
          "a hard subwindow failure or cancellation is never waived by best_effort");
    check(!fd::detail::native_floquet_best_effort_budget_partials_are_publishable(
              true, 0, 1, 1u, false, 2u, residual_rejected_partial_reasons,
              partials_with_certified_modes),
          "residual-rejected partials must remain fail-closed");
    check(!fd::detail::native_floquet_best_effort_budget_partials_are_publishable(
              true, 0, 1, 1u, false, 2u, unsupported_partial_reasons,
              partials_with_certified_modes),
          "other unsupported partial reasons must remain fail-closed");
    check(!fd::detail::native_floquet_best_effort_budget_partials_are_publishable(
              true, 0, 1, 1u, false, 0u, nullptr, nullptr),
          "a completed pool without an EPS-budget partial does not use this exception");
    check(!fd::detail::native_floquet_best_effort_budget_partials_are_publishable(
              false, 0, 1, 1u, false, 2u, budget_partial_reasons,
              partials_with_certified_modes),
          "the exception is restricted to native Floquet sparse windows");
    check(fd::detail::resolve_native_floquet_residual_tolerance(0.0) == 1.0e-10,
          "omitted ABI residual_tolerance=0.0 must resolve to the 1e-10 Floquet default gate");
    check(fd::detail::resolve_native_floquet_residual_tolerance(1.0e-8) == 1.0e-8,
          "explicit positive residual_tolerance must be preserved");
    check(fd::detail::resolve_native_floquet_residual_tolerance(-1.0) == -1.0,
          "negative residual_tolerance must stay fail-closed without defaulting");
}

void modal_nonzero_k_floquet_shared_domain_nearest_reports_shifted_ksp_diagnostics(
    bool count_certificate_only = false,
    bool fault_quarantine_only = false,
    bool borrowed_pmat_row_restore_fault_only = false,
    bool borrowed_pmat_primary_cleanup_fault_only = false,
    bool pattern_mismatch_fixture_only = false,
    bool post_fault_backing_bytes_only = false,
    FloquetHardKspProbeCase hard_ksp_probe_case = FloquetHardKspProbeCase::none)
{
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
    FloquetContourSharedDomainFixture fixture{};
    fixture.initialize(count_certificate_only ? 5u : 0u, count_certificate_only);
    if (count_certificate_only) {
        initialize_native_count_fixture(fixture);
        verify_native_count_fixture_composed_operator(fixture);
    } else {
        // The compact fixture supplies a collinear static effective field.
        // Advertise that existing term so native A_qq assembly receives a
        // complete descriptor instead of the initializer's empty term mask.
        fixture.descriptor.term_presence_mask =
            FULLMAG_FEM_MODAL_LINEARIZATION_TERM_FIELD;
        fixture.descriptor.field_term_digest =
            fixture.descriptor.linearization_state_digest;
    }

    // Derive search intervals from the native FIELD descriptor, rather than
    // the retired caller-dense 0.16 Hz carrier. Dynamic demag is nonnegative;
    // gamma0 (H + Ms)/(2 pi) provides the same energy upper scale used by
    // the independent contour fixture. These are search bounds, not a
    // frequency-accuracy assertion for the damped production operator.
    constexpr double two_pi = 2.0 * 3.14159265358979323846;
    const double field_frequency_hz = fixture.payload.gamma0_m_per_a_s *
        fixture.h_eff[2] / two_pi;
    const double energy_upper_frequency_hz = fixture.payload.gamma0_m_per_a_s *
        (fixture.h_eff[2] + fixture.payload.uniform_saturation_magnetisation_a_per_m) /
        two_pi;
    check(std::isfinite(field_frequency_hz) && field_frequency_hz > 0.0 &&
              std::isfinite(energy_upper_frequency_hz) &&
              energy_upper_frequency_hz > field_frequency_hz,
          "native Floquet search bounds use the positive descriptor field and material scales");
    // The shared-domain production path assembles native A_qq from this
    // descriptor; it does not consume a caller CSR carrier or dense K/G.
    // Count-certificate cases instead bind the native FIELD/DEMAG terms.

    FullmagFemModalEigenRequest request =
        make_floquet_contour_request(fixture, nullptr, nullptr);
    request.target_kind = "nearest_frequency";
    request.target_frequency_hz = count_certificate_only
        ? fixture.reference_frequency_hz
        : field_frequency_hz;
    request.frequency_min_hz = 0.0;
    request.frequency_max_hz = 0.0;
    request.eigensolver_family = 1;
    request.mfem_operator_enabled = 0;
    request.mfem_tangent_dof_count = 0u;
    request.mfem_stiffness_matrix_row_major = nullptr;
    request.mfem_gyrotropic_matrix_row_major = nullptr;
    request.operator_request.operator_diagnostics_json =
        "{\"operator_family\":\"mfem_linearized_llg\","
        "\"payload_kind\":\"certified_shared_domain\"}";

    const FullmagFemModalEigenRequest compact_observer_request = request;

    if (pattern_mismatch_fixture_only) {
        const ScopedFloquetDiagnosticEnvironment diagnostic_environment{};
        SavedEnvironmentValue fault_environment{
            "FULLMAG_FLOQUET_LIVE_PC_DIAGNOSTIC_FAULT"};
        check(diagnostic_environment.ready,
              "enable the private successful Floquet observer in the pattern process");
        FullmagFemModalEigenRequest fixture_request = request;
        fixture_request.max_linear_iterations = 1;
        FullmagFemFrequencyDomainResult opt_out_result{};
        {
            const ScopedFloquetDiagnosticEnvironment opt_out_environment{};
            check(opt_out_environment.ready &&
                      set_floquet_diagnostic_environment(opt_out_environment.dense_oracle.name, "") == 0 &&
                      set_floquet_diagnostic_environment(opt_out_environment.schur_action.name, "") == 0,
                  "disable both private observer opt-ins for the successful control");
            opt_out_result = fullmag_fem_modal_eigen_solve(&fixture_request);
        }
        check(opt_out_result.status == FULLMAG_FEM_FD_OK &&
                  !contains(opt_out_result.diagnostics_json, "\"candidate_operator_observation\":") &&
                  !contains(opt_out_result.diagnostics_json, "\"shifted_ksp_failure_probe\":"),
              "opt-out successful solve publishes neither a private observer nor a failure probe");
        FullmagFemFrequencyDomainResult control_result =
            fullmag_fem_modal_eigen_solve(&fixture_request);
        const std::string control_observation = json_object_after_key(
            control_result.diagnostics_json, "\"candidate_operator_observation\":");
        const std::string control_live_pc = json_object_after_key(
            control_observation.c_str(), "\"live_pc_observation\":");
        check(control_result.status == FULLMAG_FEM_FD_OK &&
                  json_member_has_literal(control_observation.c_str(), "\"requested\":", "true") &&
                  json_member_has_literal(control_observation.c_str(), "\"sample_available\":", "true") &&
                  json_member_has_literal(control_live_pc.c_str(), "\"status\":", "\"measured\"") &&
                  json_member_has_literal(control_live_pc.c_str(), "\"available\":", "true") &&
                  contains(control_live_pc.c_str(),
                      "\"production_phi_rhs_unchanged_after_observation_available\":true,\"production_phi_rhs_unchanged_after_observation\":true") &&
                  contains(control_live_pc.c_str(),
                      "\"production_phi_solution_unchanged_after_observation_available\":true,\"production_phi_solution_unchanged_after_observation\":true") &&
                  !contains(control_result.diagnostics_json, "\"shifted_ksp_failure_probe\":"),
              "successful opt-in control publishes a measured cached live-PC observer under its neutral key");
        const auto solver_agrees_with_control = [&](const FullmagFemFrequencyDomainResult &candidate) {
            if (candidate.status != FULLMAG_FEM_FD_OK || candidate.mode_count != 1u ||
                control_result.mode_count != 1u || candidate.mode_lambda == nullptr ||
                control_result.mode_lambda == nullptr || candidate.mode_residuals == nullptr ||
                !std::isfinite(candidate.mode_residuals[0]) || candidate.mode_residuals[0] < 0.0 ||
                candidate.mode_residuals[0] > fixture_request.residual_tolerance) {
                return false;
            }
            const double scale = std::hypot(control_result.mode_lambda[0].real,
                                             control_result.mode_lambda[0].imag);
            const double defect = std::hypot(
                candidate.mode_lambda[0].real - control_result.mode_lambda[0].real,
                candidate.mode_lambda[0].imag - control_result.mode_lambda[0].imag);
            return std::isfinite(scale) && scale > 0.0 && std::isfinite(defect) &&
                defect / scale <= fixture_request.residual_tolerance;
        };
        check(solver_agrees_with_control(opt_out_result),
              "private opt-in observation preserves the successful solver result at the existing residual tolerance");
        fullmag_fem_frequency_domain_result_destroy(&opt_out_result);
        check(set_floquet_diagnostic_environment(
                  fault_environment.name, "pattern_mismatch_fixture") == 0,
              "enable the private bounded pattern-mismatch fixture during opt-in diagnostics");
        FullmagFemFrequencyDomainResult fixture_result =
            fullmag_fem_modal_eigen_solve(&fixture_request);
        fault_environment.restore();

        const std::string pattern_observation = json_object_after_key(
            fixture_result.diagnostics_json, "\"candidate_operator_observation\":");
        const std::string pattern_live_pc = json_object_after_key(
            pattern_observation.c_str(), "\"live_pc_observation\":");
        const std::string pattern_borrowed_pmat = json_object_after_key(
            pattern_live_pc.c_str(), "\"borrowed_pmat_copy\":");
        const char *borrowed_observation = pattern_borrowed_pmat.empty()
            ? nullptr : pattern_borrowed_pmat.c_str();
        if (borrowed_observation == nullptr) {
            const char *diagnostics = fixture_result.diagnostics_json != nullptr
                ? fixture_result.diagnostics_json : "null";
            const std::size_t diagnostic_length = std::strlen(diagnostics);
            std::fprintf(stderr,
                         "FAIL-DIAGNOSTICS: pattern_fixture borrowed_observation_present=0 status=%d "
                         "error=%.512s diagnostics_length=%zu diagnostics_truncated=%d\n"
                         "pattern_fixture_diagnostics=%.131072s\npattern_fixture_result=%.2048s\n",
                         static_cast<int>(fixture_result.status),
                         fixture_result.error_message != nullptr
                             ? fixture_result.error_message : "null",
                         diagnostic_length, diagnostic_length > 131072u ? 1 : 0,
                         diagnostics,
                         fixture_result.result_json != nullptr
                             ? fixture_result.result_json : "null");
        }
        check(borrowed_observation != nullptr,
              "bounded pattern fixture evidence is scoped to the borrowed-Pmat object");
        const double actual_rows = extract_json_number(
            borrowed_observation, "\"matrix_rows\":", "actual_borrowed_pmat_dimensions");
        const double actual_copied_nnz = extract_json_number(
            borrowed_observation, "\"copied_nnz\":", "actual_borrowed_pmat_copied_nnz");
        const double actual_reference_nnz = extract_json_number(
            borrowed_observation, "\"reference_nnz\":", "actual_borrowed_pmat_reference_nnz");
        const double fixture_copied_nnz = extract_json_number(
            borrowed_observation,
            "\"bounded_pattern_fixture_copied_nnz\":",
            "bounded_pattern_fixture_copied_nnz");
        const double fixture_reference_nnz = extract_json_number(
            borrowed_observation,
            "\"bounded_pattern_fixture_reference_nnz\":",
            "bounded_pattern_fixture_reference_nnz");
        const bool actual_pmat_counts_are_nonzero =
            std::isfinite(actual_rows) && actual_rows > 0.0 &&
            std::isfinite(actual_copied_nnz) && actual_copied_nnz > 0.0 &&
            std::isfinite(actual_reference_nnz) && actual_reference_nnz > 0.0 &&
            actual_copied_nnz >= actual_rows &&
            actual_reference_nnz >= actual_rows &&
            actual_copied_nnz == actual_reference_nnz;
        const bool known_pattern_fixture_is_distinguished =
            fixture_copied_nnz == 3.0 &&
            fixture_reference_nnz == 4.0 &&
            contains(
                borrowed_observation,
                "\"bounded_pattern_fixture_requested\":true,\"bounded_pattern_fixture_attempted\":true,\"bounded_pattern_fixture_available\":true") &&
            contains(
                borrowed_observation,
                "\"bounded_pattern_fixture_status_available\":true,\"bounded_pattern_fixture_status\":\"measured\"") &&
            contains(
                borrowed_observation,
                "\"bounded_pattern_fixture_nnz_match_available\":true,\"bounded_pattern_fixture_nnz_match\":false") &&
            contains(
                borrowed_observation,
                "\"bounded_pattern_fixture_structural_pattern_match_available\":true,\"bounded_pattern_fixture_structural_pattern_match\":false");
        const bool pattern_fixture_contract_observed =
            solver_agrees_with_control(fixture_result) &&
            contains(borrowed_observation,
                     "\"full_explicit_entry_comparison_available\":true") &&
            contains(borrowed_observation,
                     "\"nnz_match_available\":true,\"nnz_match\":true") &&
            contains(borrowed_observation,
                     "\"structural_pattern_match_available\":true,\"structural_pattern_match\":true") &&
            contains(borrowed_observation,
                     "\"values_equal_available\":true,\"values_equal\":true") &&
            actual_pmat_counts_are_nonzero &&
            known_pattern_fixture_is_distinguished &&
            contains(
                borrowed_observation,
                "\"cleanup_attempted\":true,\"cleanup_succeeded_available\":true,\"cleanup_succeeded\":true") &&
            contains(fixture_result.result_json, "\"status\":\"ok\"") &&
            !contains(fixture_result.diagnostics_json, "\"shifted_ksp_failure_probe\":");
        if (!pattern_fixture_contract_observed) {
            std::fprintf(stderr,
                         "FAIL-DIAGNOSTICS: pattern_fixture status=%d actual_pmat_counts_are_nonzero=%d "
                         "known_pattern_fixture_is_distinguished=%d borrowed_observation=%.16384s\n",
                         static_cast<int>(fixture_result.status),
                         actual_pmat_counts_are_nonzero ? 1 : 0,
                         known_pattern_fixture_is_distinguished ? 1 : 0,
                         borrowed_observation != nullptr ? borrowed_observation : "null");
        }
        check(pattern_fixture_contract_observed,
              "owned 2x2 SeqAIJ fixture detects the known 3/4-entry and structural-pattern mismatch without replacing actual-Pmat evidence");
        check(set_floquet_diagnostic_environment(fault_environment.name, "fresh_setup") == 0,
              "inject only an unavailable private fresh-LU measurement after a successful solve");
        FullmagFemFrequencyDomainResult unavailable_result =
            fullmag_fem_modal_eigen_solve(&fixture_request);
        fault_environment.restore();
        const std::string unavailable_observation = json_object_after_key(
            unavailable_result.diagnostics_json, "\"candidate_operator_observation\":");
        const std::string unavailable_live_pc = json_object_after_key(
            unavailable_observation.c_str(), "\"live_pc_observation\":");
        const std::string unavailable_borrowed = json_object_after_key(
            unavailable_live_pc.c_str(), "\"borrowed_pmat_copy\":");
        const double unavailable_setup_error = extract_json_number(
            unavailable_borrowed.c_str(), "\"fresh_ksp_setup_error_code\":",
            "unavailable_private_fresh_setup_error");
        check(solver_agrees_with_control(unavailable_result) &&
                  std::isfinite(unavailable_setup_error) && unavailable_setup_error != 0.0 &&
                  json_member_has_literal(unavailable_borrowed.c_str(),
                      "\"fresh_solver_reason\":", "\"injected_fresh_lu_setup_failure\"") &&
                  json_member_has_literal(unavailable_borrowed.c_str(),
                      "\"fresh_ksp_setup_error_code_available\":", "true") &&
                  json_member_has_literal(unavailable_borrowed.c_str(),
                      "\"fresh_ksp_setup_available\":", "false") &&
                  json_member_has_literal(unavailable_borrowed.c_str(),
                      "\"fresh_solve_available\":", "false") &&
                  contains(unavailable_borrowed.c_str(),
                      "\"fresh_pmat_relative_residual_available\":false,\"fresh_pmat_relative_residual\":null") &&
                  contains(unavailable_borrowed.c_str(),
                      "\"fresh_shifted_operator_relative_residual_available\":false,\"fresh_shifted_operator_relative_residual\":null") &&
                  contains(unavailable_borrowed.c_str(),
                      "\"cleanup_attempted\":true,\"cleanup_succeeded_available\":true,\"cleanup_succeeded\":true") &&
                  !contains(unavailable_result.diagnostics_json, "\"shifted_ksp_failure_probe\":"),
              "successful private observation preserves unavailable fresh-LU values as null without changing acceptance");
        fullmag_fem_frequency_domain_result_destroy(&unavailable_result);
        fullmag_fem_frequency_domain_result_destroy(&control_result);
        fullmag_fem_frequency_domain_result_destroy(&fixture_result);
        std::printf(
            "PASS: modal_eigen_borrowed_pmat_pattern_mismatch_fixture_probe\n");
        return;
    }
    if (borrowed_pmat_row_restore_fault_only || borrowed_pmat_primary_cleanup_fault_only) {
        verify_row_fault_unavailable_json_consumer();
        const ScopedFloquetDiagnosticEnvironment diagnostic_environment{};
        SavedEnvironmentValue fault_environment{
            "FULLMAG_FLOQUET_LIVE_PC_DIAGNOSTIC_FAULT"};
        const char *row_fault_name = borrowed_pmat_primary_cleanup_fault_only
            ? "reference_row_get_copy_restore" : "reference_row_restore";
        const bool fault_ready = diagnostic_environment.ready &&
            set_floquet_diagnostic_environment(
                fault_environment.name, row_fault_name) == 0;
        check(fault_ready,
              "enable the private borrowed-Pmat row-restore fault in its fresh process");
        FullmagFemModalEigenRequest fault_request = request;
        fault_request.max_linear_iterations = 1;
        fullmag::fem::frequency_domain::FloquetPhiBackingStorageTestHarness backing_harness;
        auto *previous_backing_harness = post_fault_backing_bytes_only
            ? fullmag::fem::frequency_domain::set_floquet_phi_backing_storage_test_harness(&backing_harness)
            : nullptr;
        FullmagFemFrequencyDomainResult fault_result =
            fullmag_fem_modal_eigen_solve(&fault_request);
        if (post_fault_backing_bytes_only) {
            fullmag::fem::frequency_domain::set_floquet_phi_backing_storage_test_harness(previous_backing_harness);
        }
        fault_environment.restore();

        const char *borrowed_observation = fault_result.diagnostics_json != nullptr
            ? std::strstr(fault_result.diagnostics_json, "\"borrowed_pmat_copy\":{")
            : nullptr;
        const std::string row_fault_live_observation =
            last_true_probe_live_pc_observation(fault_result.diagnostics_json);
        // The hard row-restore failure aborts before VecEqual. Do not claim
        // measured post-fault integrity or make PETSc calls on the unsafe graph.
        const bool row_fault_live_evidence_unavailable =
            row_fault_live_pc_evidence_unavailable(fault_result.diagnostics_json);
        const bool row_attempt_order_observed =
            borrowed_pmat_primary_cleanup_fault_only
                ? contains(
                      fault_result.diagnostics_json,
                      "\"reference_row_restore_attempted_available\":true,\"reference_row_restore_attempted\":false") &&
                      contains(
                          fault_result.diagnostics_json,
                          "\"copied_row_restore_attempted_available\":true,\"copied_row_restore_attempted\":true")
                : contains(
                      fault_result.diagnostics_json,
                      "\"reference_row_restore_attempted_available\":true,\"reference_row_restore_attempted\":true") &&
                      contains(
                          fault_result.diagnostics_json,
                          "\"copied_row_restore_attempted_available\":true,\"copied_row_restore_attempted\":false");
        const bool row_restore_failure_observed =
            fault_result.status == FULLMAG_FEM_FD_SOLVE_ERROR &&
            contains(fault_result.diagnostics_json,
                     "\"shifted_ksp_failure_probe\":{\"schema_version\":\"shifted_ksp_failure_probe.v1\"") &&
            borrowed_observation != nullptr &&
            contains(fault_result.diagnostics_json,
                     "\"borrowed_pmat_copy\":{\"schema_version\":\"floquet_borrowed_pmat_copy.v1\",\"requested\":true") &&
            (borrowed_pmat_primary_cleanup_fault_only
                 ? contains(
                       fault_result.diagnostics_json,
                       "\"comparison_reason\":\"copied_matrix_row_restore_failed_after_reference_row_unavailable\"")
                 : contains(
                       fault_result.diagnostics_json,
                       "\"comparison_reason\":\"reference_matrix_row_restore_failed\"")) &&
            contains(fault_result.diagnostics_json,
                     "\"row_restore_attempts_available\":true") &&
            row_attempt_order_observed &&
            contains(fault_result.diagnostics_json,
                     "\"cleanup_attempted\":true,\"cleanup_succeeded_available\":true,\"cleanup_succeeded\":false") &&
            contains(fault_result.diagnostics_json,
                     "\"cleanup_error_code_available\":true") &&
            contains(fault_result.diagnostics_json,
                     "\"reason\":\"matrix_row_restore_failed_diagnostic_graph_quarantined\"") &&
            row_fault_live_evidence_unavailable &&
            contains(fault_result.result_json, "\"status\":\"solve_error\"");
        const std::array<std::pair<bool, const char *>, 14> row_contract_checks{{
            {fault_result.status == FULLMAG_FEM_FD_SOLVE_ERROR, "status_solve_error"},
            {contains(fault_result.diagnostics_json,
                      "\"shifted_ksp_failure_probe\":{\"schema_version\":\"shifted_ksp_failure_probe.v1\""),
             "failure_probe_present"},
            {borrowed_observation != nullptr, "borrowed_observation_present"},
            {contains(fault_result.diagnostics_json,
                      "\"borrowed_pmat_copy\":{\"schema_version\":\"floquet_borrowed_pmat_copy.v1\",\"requested\":true"),
             "borrowed_observation_requested"},
            {borrowed_pmat_primary_cleanup_fault_only
                 ? contains(fault_result.diagnostics_json,
                            "\"comparison_reason\":\"copied_matrix_row_restore_failed_after_reference_row_unavailable\"")
                 : contains(fault_result.diagnostics_json,
                            "\"comparison_reason\":\"reference_matrix_row_restore_failed\""),
             "comparison_reason_expected"},
            {contains(fault_result.diagnostics_json, "\"row_restore_attempts_available\":true"),
             "row_restore_attempts_available"},
            {row_attempt_order_observed, "row_attempt_order_observed"},
            {contains(fault_result.diagnostics_json,
                      "\"cleanup_attempted\":true,\"cleanup_succeeded_available\":true,\"cleanup_succeeded\":false"),
             "cleanup_failure_observed"},
            {contains(fault_result.diagnostics_json, "\"cleanup_error_code_available\":true"),
             "cleanup_error_code_available"},
            {contains(fault_result.diagnostics_json,
                      "\"reason\":\"matrix_row_restore_failed_diagnostic_graph_quarantined\""),
             "diagnostic_graph_quarantine_reason"},
            {row_fault_live_evidence_unavailable, "scoped_live_pc_evidence_unavailable"},
            {row_fault_phi_invariance_unavailable(row_fault_live_observation.c_str(), true),
             "production_phi_rhs_invariance_unavailable"},
            {row_fault_phi_invariance_unavailable(row_fault_live_observation.c_str(), false),
             "production_phi_solution_invariance_unavailable"},
            {contains(fault_result.result_json, "\"status\":\"solve_error\""),
             "result_status_solve_error"},
        }};
        // Keep bounded scalar/string evidence alive across result destruction.
        const int fault_status = static_cast<int>(fault_result.status);
        const std::string fault_diagnostics = std::string(
            fault_result.diagnostics_json != nullptr ? fault_result.diagnostics_json : "null").substr(0u, 32768u);
        const std::string fault_result_json = std::string(
            fault_result.result_json != nullptr ? fault_result.result_json : "null").substr(0u, 32768u);
        const std::string fault_borrowed_observation = std::string(
            borrowed_observation != nullptr ? borrowed_observation : "null").substr(0u, 16384u);
        bool primary_cleanup_codes_distinct = !borrowed_pmat_primary_cleanup_fault_only;
        if (borrowed_pmat_primary_cleanup_fault_only && borrowed_observation != nullptr) {
            const double primary_error_code = extract_json_number(
                borrowed_observation,
                "\"first_error_code\":",
                "borrowed_pmat_row_primary_error");
            const double cleanup_error_code = extract_json_number(
                borrowed_observation,
                "\"cleanup_error_code\":",
                "borrowed_pmat_row_cleanup_error");
            primary_cleanup_codes_distinct =
                std::isfinite(primary_error_code) &&
                std::isfinite(cleanup_error_code) &&
                primary_error_code != cleanup_error_code;
        }
        bool process_unsafe_before_destroy = false;
        {
            std::lock_guard<std::mutex> lock(
                fullmag::fem::runtime::petsc_slepc_process_mutex());
            process_unsafe_before_destroy =
                fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked();
        }
        fullmag_fem_frequency_domain_result_destroy(&fault_result);
        bool process_unsafe_after_destroy = false;
        {
            std::lock_guard<std::mutex> lock(
                fullmag::fem::runtime::petsc_slepc_process_mutex());
            process_unsafe_after_destroy =
                fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked();
        }
        if (!row_restore_failure_observed || !primary_cleanup_codes_distinct ||
            !process_unsafe_before_destroy || !process_unsafe_after_destroy) {
            std::fprintf(stderr,
                         "FAIL-DIAGNOSTICS: borrowed_pmat fault=%s status=%d\n"
                         "diagnostics=%s\nresult=%s\nborrowed_observation=%s\n",
                         row_fault_name, fault_status, fault_diagnostics.c_str(),
                         fault_result_json.c_str(), fault_borrowed_observation.c_str());
            for (const auto &entry : row_contract_checks) {
                std::fprintf(stderr, "FAIL-DIAGNOSTICS: %s=%d\n", entry.second,
                             entry.first ? 1 : 0);
            }
            std::fprintf(stderr,
                         "FAIL-DIAGNOSTICS: row_restore_failure_observed=%d primary_cleanup_codes_distinct=%d "
                         "process_unsafe_before_destroy=%d process_unsafe_after_destroy=%d\n",
                         row_restore_failure_observed ? 1 : 0,
                         primary_cleanup_codes_distinct ? 1 : 0,
                         process_unsafe_before_destroy ? 1 : 0,
                         process_unsafe_after_destroy ? 1 : 0);
        }
        check(row_restore_failure_observed && primary_cleanup_codes_distinct,
              "borrowed-Pmat row failure preserves restore order, distinct primary/cleanup errors, and solve/quarantine evidence");
        check(process_unsafe_before_destroy && process_unsafe_after_destroy,
              "row-restore failure quarantines the PETSc/SLEPc graph across result destruction");
        if (post_fault_backing_bytes_only) {
            // The graph is quarantined. Only externally owned ordinary host
            // bytes are inspected here; no Vec getter/destroy or PETSc call.
            const auto bytes_match = [](const std::vector<unsigned char> &before,
                                        const std::vector<double> &after) {
                return !before.empty() && before.size() == after.size() * sizeof(double) &&
                    std::memcmp(before.data(), after.data(), before.size()) == 0;
            };
            const bool backing_available = backing_harness.factory_bound &&
                backing_harness.before_snapshot_available && backing_harness.storage &&
                backing_harness.scalar_bytes == sizeof(double);
            const bool rhs_same = backing_available &&
                bytes_match(backing_harness.rhs_before, backing_harness.storage->rhs);
            const bool solution_same = backing_available &&
                bytes_match(backing_harness.solution_before, backing_harness.storage->solution);
            if (!backing_available || !rhs_same || !solution_same) {
                std::fprintf(stderr,
                    "FAIL-DIAGNOSTICS: production_phi_backing_bytes available=%d rhs_same=%d solution_same=%d reason=%s\n",
                    backing_available ? 1 : 0, rhs_same ? 1 : 0, solution_same ? 1 : 0,
                    backing_harness.reason);
            }
            check(backing_available && rhs_same && solution_same,
                  "forced restore fault preserves measured whole bytes of bound production phi backing buffers");
            check(!bytes_match({}, backing_harness.storage->rhs),
                  "unavailable backing snapshot cannot satisfy byte invariance");
            auto corrupted_rhs_snapshot = backing_harness.rhs_before;
            corrupted_rhs_snapshot[0] ^= 1u;
            auto corrupted_solution_snapshot = backing_harness.solution_before;
            corrupted_solution_snapshot[0] ^= 1u;
            check(!bytes_match(corrupted_rhs_snapshot, backing_harness.storage->rhs) &&
                      !bytes_match(corrupted_solution_snapshot, backing_harness.storage->solution),
                  "independent byte mutation controls reject changes in either full buffer");
            std::printf("PASS: %s rhs_bytes=%zu solution_bytes=%zu scope=production_backing_bytes_only\n",
                borrowed_pmat_primary_cleanup_fault_only
                    ? "modal_eigen_row_primary_cleanup_production_phi_backing_bytes_probe"
                    : "modal_eigen_row_restore_production_phi_backing_bytes_probe",
                backing_harness.rhs_before.size(), backing_harness.solution_before.size());
        } else {
            std::printf("PASS: %s\n",
                borrowed_pmat_primary_cleanup_fault_only
                    ? "modal_eigen_borrowed_pmat_row_primary_cleanup_fault_quarantine_probe"
                    : "modal_eigen_borrowed_pmat_row_restore_fault_quarantine_probe");
        }
        return;
    }
    if (fault_quarantine_only) {
        const ScopedFloquetDiagnosticEnvironment diagnostic_environment{};
        SavedEnvironmentValue fault_environment{
            "FULLMAG_FLOQUET_LIVE_PC_DIAGNOSTIC_FAULT"};
        const bool fault_ready = diagnostic_environment.ready &&
            set_floquet_diagnostic_environment(
                fault_environment.name, "pc_apply") == 0;
        check(fault_ready,
              "enable the private live-PC apply fault hook in its fresh process");
        FullmagFemModalEigenRequest fault_request = request;
        fullmag::fem::frequency_domain::FloquetPhiBackingStorageTestHarness backing_harness;
        auto *previous_backing_harness = post_fault_backing_bytes_only
            ? fullmag::fem::frequency_domain::set_floquet_phi_backing_storage_test_harness(&backing_harness)
            : nullptr;
        FullmagFemFrequencyDomainResult fault_result =
            fullmag_fem_modal_eigen_solve(&fault_request);
        if (post_fault_backing_bytes_only) {
            fullmag::fem::frequency_domain::set_floquet_phi_backing_storage_test_harness(previous_backing_harness);
        }
        fault_environment.restore();
        const std::array<std::pair<bool, const char *>, 12> fault_contract_checks{{
            {
                fault_result.status == FULLMAG_FEM_FD_SOLVE_ERROR,
                "injected PCApply failure returns solve_error",
            },
            {
                contains(fault_result.diagnostics_json,
                         "\"stop_reason\":\"floquet_slepc_solve_failed\"") &&
                    contains(fault_result.result_json,
                             "\"stop_reason\":\"floquet_slepc_solve_failed\""),
                "hard EPS failure reason is serialized",
            },
            {
                contains(fault_result.diagnostics_json,
                         "\"live_pc_observation\":{\"schema_version\":\"floquet_live_pc_observation.v1\""),
                "live-PC observation is serialized",
            },
            {
                contains(fault_result.diagnostics_json,
                         "\"pc_apply_fault_injected\":true"),
                "fresh process reached the injected PCApply callback",
            },
            {
                contains(fault_result.diagnostics_json,
                         "\"pc_apply_error_code_available\":true"),
                "injected PCApply error code is available",
            },
            {
                contains(fault_result.diagnostics_json,
                         "\"pmat_residual_l2_norm_available\":false,\"pmat_residual_l2_norm\":null"),
                "Pmat residual is unavailable after failed PCApply",
            },
            {
                contains(fault_result.diagnostics_json,
                         "\"shifted_operator_residual_l2_norm_available\":false,\"shifted_operator_residual_l2_norm\":null"),
                "shifted-operator residual is unavailable after failed PCApply",
            },
            {
                contains(fault_result.diagnostics_json,
                         "\"pc_apply_attempt_count\":1,\"pc_apply_success_count\":0"),
                "exactly one PCApply was attempted and none succeeded",
            },
            {
                contains(fault_result.diagnostics_json,
                         "\"repeat_pc_apply_attempt_count\":0"),
                "repeat PCApply was not attempted after the injected failure",
            },
            {
                contains(fault_result.diagnostics_json,
                         "\"pmat_action_attempt_count\":0,\"shifted_operator_action_attempt_count\":0"),
                "Pmat and shifted-operator residual actions were not attempted",
            },
            {
                contains(fault_result.diagnostics_json,
                         "\"sample_available\":false"),
                "candidate sample was not admitted after failed capture",
            },
            {
                contains(fault_result.result_json, "\"status\":\"solve_error\""),
                "result JSON reports solve_error",
            },
        }};
        bool process_unsafe_before_destroy = false;
        {
            std::lock_guard<std::mutex> lock(
                fullmag::fem::runtime::petsc_slepc_process_mutex());
            process_unsafe_before_destroy =
                fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked();
        }
        const auto bounded_fault_text = [](const char *value, std::size_t maximum) {
            if (value == nullptr) {
                return std::string("<null>");
            }
            return std::string(value, std::min(std::strlen(value), maximum));
        };
        const std::string fault_error_message =
            bounded_fault_text(fault_result.error_message, 512u);
        const std::string fault_diagnostics =
            bounded_fault_text(fault_result.diagnostics_json, 12288u);
        const std::string fault_result_json =
            bounded_fault_text(fault_result.result_json, 2048u);
        const int fault_status = static_cast<int>(fault_result.status);
        std::string failed_fault_checks;
        for (const auto &contract_check : fault_contract_checks) {
            if (contract_check.first) {
                continue;
            }
            if (!failed_fault_checks.empty()) {
                failed_fault_checks += ", ";
            }
            failed_fault_checks += contract_check.second;
        }
        if (!failed_fault_checks.empty()) {
            std::fprintf(
                stderr,
                "FAIL: fresh-process PCApply quarantine checks=[%s] unsafe_before_destroy=%s status=%d error=%.512s diagnostics=%.12288s result=%.2048s\n",
                failed_fault_checks.c_str(),
                process_unsafe_before_destroy ? "true" : "false",
                fault_status,
                fault_error_message.c_str(),
                fault_diagnostics.c_str(),
                fault_result_json.c_str());
        }
        fullmag_fem_frequency_domain_result_destroy(&fault_result);
        bool process_unsafe_after_destroy = false;
        {
            std::lock_guard<std::mutex> lock(
                fullmag::fem::runtime::petsc_slepc_process_mutex());
            process_unsafe_after_destroy =
                fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked();
        }
        if (!process_unsafe_after_destroy) {
            std::fprintf(
                stderr,
                "FAIL: canonical PETSc/SLEPc process safety was lost after result destruction; unsafe_before_destroy=%s status=%d error=%.512s diagnostics=%.12288s result=%.2048s\n",
                process_unsafe_before_destroy ? "true" : "false",
                fault_status,
                fault_error_message.c_str(),
                fault_diagnostics.c_str(),
                fault_result_json.c_str());
        }
        check(process_unsafe_after_destroy,
              "the actual hard EPS error leaves canonical PETSc/SLEPc process state unsafe after result destruction");
        for (const auto &contract_check : fault_contract_checks) {
            check(contract_check.first, contract_check.second);
        }
        return;
    }

    if (!count_certificate_only) {
        FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
        if (result.status != FULLMAG_FEM_FD_OK) {
            print_bounded_cabi_modal_result(
                "shared-domain Floquet nearest-frequency fixture failure", result);
        }
        check(result.status == FULLMAG_FEM_FD_OK,
              "shared-domain Floquet nearest-frequency fixture should reach production SLEPc");
        check(contains(result.resolved_engine_id, "floquet_airbox_cpu_schur_slepc"),
              "shared-domain nearest-frequency fixture resolves the Floquet CPU engine");
        check(contains(result.diagnostics_json,
                       "\"solver_adapter\":\"floquet_airbox_cpu_schur_slepc\""),
              "shared-domain nearest-frequency diagnostics publish the resolved Floquet adapter");
        check(contains(result.diagnostics_json,
                       "\"mfem_operator_payload\":\"floquet_shared_domain_sparse_matshell\""),
              "nearest regression exercises the shared-domain production MatShell payload");
        check(contains(result.result_json,
                       "\"floquet_descriptor_certified\":true"),
              "shared-domain nearest path certifies with an explicit positive tolerance");
        check(contains(result.diagnostics_json,
                       "\"target_kind\":\"nearest_frequency\""),
              "shared-domain nearest diagnostics preserve the requested target kind");
        check(contains(result.diagnostics_json,
                       "\"spectrum_completeness\":\"selected_only\""),
              "shared-domain nearest diagnostics remain selected-only");
        check(contains(result.diagnostics_json, "\"window_complete\":false"),
              "shared-domain nearest diagnostics do not claim a complete window");
        check(contains(result.diagnostics_json, "\"ksp_diagnostics_available\":"),
              "shared-domain nearest diagnostics publish cached shifted-KSP availability");
        check(contains(result.diagnostics_json,
                       "\"shifted_ksp_configuration_before_eps\":"),
              "shared-domain nearest diagnostics publish the pre-EPS KSP configuration field");
        check(contains(result.diagnostics_json,
                       "\"ksp_true_residual_criterion\":{\"schema_version\":"),
              "shared-domain nearest diagnostics publish true-residual criterion aggregates");
        check(contains(result.diagnostics_json,
                       "\"ksp_monitor_progress\":{\"schema_version\":\"floquet_shifted_ksp_monitor_progress.v1\""),
              "shared-domain nearest diagnostics publish a separately versioned monitor snapshot");
        check(contains(result.diagnostics_json,
                       "\"source\":\"petsc_ksp_monitor\""),
              "shared-domain nearest diagnostics identify the monitor source");
        check(contains(result.diagnostics_json,
                       "\"recursive_residual_semantics\":\"petsc_monitor_recursive_norm_not_true_residual\""),
              "shared-domain nearest diagnostics do not label the monitor norm as a true residual");
        check(contains(result.diagnostics_json,
                       "\"last_observed_reason_is_final\":false"),
              "shared-domain nearest diagnostics never promote a monitor reason to the final reason");
        check(contains(result.diagnostics_json,
                       "\"ksp_last_true_residual_available\":"),
              "shared-domain nearest diagnostics publish true-residual sample availability");
        check(contains(result.diagnostics_json, "\"ksp_last_true_residual_norm\":"),
              "shared-domain nearest diagnostics publish the cached true-residual norm");
        check(contains(result.diagnostics_json, "\"ksp_last_rhs_norm\":"),
              "shared-domain nearest diagnostics publish the cached true-residual RHS norm");
        check(contains(result.diagnostics_json, "\"ksp_last_true_relative_residual\":"),
              "shared-domain nearest diagnostics publish the cached true-relative residual");
        check(contains(result.diagnostics_json, "\"ksp_true_residual_sample_count\":"),
              "shared-domain nearest diagnostics publish the cached residual sample count");
        check(contains(result.diagnostics_json,
                       "\"ksp_true_residual_measurement_failure_count\":"),
              "shared-domain nearest diagnostics publish residual measurement failures");
        check(contains(result.diagnostics_json, "\"ksp_pc_side\":"),
              "shared-domain nearest diagnostics publish the available PC side or null");
        check(contains(result.diagnostics_json, "\"ksp_norm_type\":"),
              "shared-domain nearest diagnostics publish the available norm type or null");
        check(contains(result.diagnostics_json, "\"ksp_converged_reason\":"),
              "shared-domain nearest diagnostics publish the available KSP reason or null");
        check(contains(result.diagnostics_json, "\"eps_converged_reason\":"),
              "shared-domain nearest diagnostics publish the available EPS reason or null");
        check(contains(result.diagnostics_json, "\"eps_dimensions_available\":"),
              "shared-domain nearest diagnostics publish EPS dimensions availability");
        check(contains(result.diagnostics_json, "\"eps_nev\":"),
              "shared-domain nearest diagnostics publish the resolved EPS dimensions or null");
        check(contains(result.diagnostics_json, "\"eps_ncv\":"),
              "shared-domain nearest diagnostics publish the resolved EPS subspace or null");
        check(contains(result.diagnostics_json, "\"eps_mpd\":"),
              "shared-domain nearest diagnostics publish the resolved EPS maximum projected dimension or null");
        check(!contains(result.diagnostics_json,
                        "\"shifted_ksp_failure_probe\":"),
              "successful nearest diagnostics omit the failure-only shifted-KSP probe");
        const char *basic_ksp_keys[] = {
            "\"ksp_type\":", "\"ksp_rtol\":", "\"ksp_atol\":",
            "\"ksp_final_residual\":"};
        for (const char *key : basic_ksp_keys) {
            check(count_occurrences(result.diagnostics_json, key) == 1u,
                  "nearest Floquet diagnostics must serialize each basic KSP field exactly once");
        }
        check(!contains(result.result_json, "\"ksp_diagnostics_available\":"),
              "nearest result JSON keeps shifted-KSP telemetry in diagnostics only");
        check(contains(result.result_json, "\"solve_complete\":true"),
              "nearest result preserves solve completion independently of window coverage");
        check(contains(result.result_json, "\"spectrum_completeness\":\"selected_only\""),
              "nearest result remains selected-only");
        check(contains(result.result_json, "\"window_complete\":false"),
              "nearest result does not claim a complete window");
        fullmag_fem_frequency_domain_result_destroy(&result);
    }

    if (!count_certificate_only) {
        FullmagFemModalEigenRequest underfilled_nearest_request = request;
        underfilled_nearest_request.requested_mode_count = 100;
        FullmagFemFrequencyDomainResult underfilled_nearest_result =
            fullmag_fem_modal_eigen_solve(&underfilled_nearest_request);
        check(underfilled_nearest_result.status == FULLMAG_FEM_FD_SOLVE_ERROR,
              "native nearest solve cannot report success when its requested count is underfilled");
        check(contains(underfilled_nearest_result.result_json,
                       "\"accepted_mode_count\":") &&
                  !contains(underfilled_nearest_result.result_json,
                            "\"accepted_mode_count\":0") &&
                  !contains(underfilled_nearest_result.result_json,
                            "\"accepted_mode_count\":100") &&
                  contains(underfilled_nearest_result.result_json,
                           "\"modes\":[{") &&
                  contains(underfilled_nearest_result.result_json,
                           "\"floquet_descriptor_certified\":true"),
              "public nearest result retains certified modes below the requested count");
        check(contains(underfilled_nearest_result.result_json,
                       "\"solve_complete\":false") &&
                  contains(underfilled_nearest_result.result_json,
                           "\"window_complete\":false") &&
                  contains(underfilled_nearest_result.result_json,
                           "\"stop_reason\":\"floquet_nev_refill_dimension_limit_reached\""),
              "public nearest JSON reports the refill limit without claiming solve or window completion");
        fullmag_fem_frequency_domain_result_destroy(&underfilled_nearest_result);
        std::printf("PASS: public_native_floquet_nearest_underfill_retains_certified_modes\n");
    }

    // Reuse the exact imported native operator through the public production
    // entry. The normal suite spans overlapping subwindows; the focused count
    // path uses one narrow subwindow to isolate certificate admission.
    FullmagFemModalEigenRequest window_request = request;
    window_request.target_kind = "frequency_window";
    if (count_certificate_only) {
        constexpr double upper_factor = (100.0 + 2.0) / 100.0;
        window_request.frequency_min_hz = 0.90 * fixture.reference_frequency_hz;
        window_request.frequency_max_hz = 1.03 * fixture.reference_frequency_hz;
        const double midpoint_hz = 0.5 * (
            window_request.frequency_min_hz + window_request.frequency_max_hz);
        check(window_request.frequency_min_hz < fixture.reference_frequency_hz &&
                  midpoint_hz < fixture.reference_frequency_hz &&
                  window_request.frequency_max_hz >
                      upper_factor * fixture.reference_frequency_hz,
              "physical count window brackets the oracle band with its sole midpoint below it");
    } else {
        window_request.frequency_min_hz = 0.90 * field_frequency_hz;
        window_request.frequency_max_hz = 1.03 * energy_upper_frequency_hz;
    }
    window_request.requested_mode_count = 1;
    window_request.completeness_policy = 0;
    FullmagFemFrequencyDomainResult window_result =
        fullmag_fem_modal_eigen_solve(&window_request);
    if (window_result.status != FULLMAG_FEM_FD_OK) {
        std::fprintf(
            stderr,
            "FAIL-DIAGNOSTICS: native_floquet_window status=%d error=%.1024s diagnostics=%s result=%s\n",
            static_cast<int>(window_result.status),
            window_result.error_message != nullptr ? window_result.error_message : "null",
            window_result.diagnostics_json != nullptr ? window_result.diagnostics_json : "null",
            window_result.result_json != nullptr ? window_result.result_json : "null");
    }
    check(window_result.status == FULLMAG_FEM_FD_OK,
          "native Floquet production frequency window accepts a certified mode");
    check(contains(window_result.diagnostics_json, "\"demag_kind\":\"floquet_airbox\"") &&
              contains(window_result.result_json, "\"demag_kind\":\"floquet_airbox\""),
          "the shared-domain window identifies the Bloch potential in both payloads");
    if (count_certificate_only) {
        const double selected_frequency_hz = extract_json_number(
            window_result.result_json,
            "\"frequency_hz\":",
            "native_count_fixture_selected_frequency");
        const double selected_omega_rad_s = extract_json_number(
            window_result.result_json,
            "\"omega_rad_s\":",
            "native_count_fixture_selected_omega");
        const double selected_branch_sign = extract_json_number(
            window_result.result_json,
            "\"branch_sign\":",
            "native_count_fixture_selected_branch");
        constexpr double gamma0_m_per_a_s = 3.0;
        constexpr double saturation_a_per_m = 2.0;
        constexpr double bias_a_per_m = 100.0;
        const double upper_frequency_hz =
            gamma0_m_per_a_s * (bias_a_per_m + saturation_a_per_m) /
            (2.0 * 3.14159265358979323846);
        const double lower_frequency_hz = fixture.reference_frequency_hz;
        check(selected_frequency_hz > 0.0 && selected_omega_rad_s > 0.0 &&
                  selected_branch_sign == 1.0 &&
                  selected_frequency_hz >= lower_frequency_hz * (1.0 - 1.0e-8) &&
                  selected_frequency_hz <= upper_frequency_hz * (1.0 + 1.0e-8) &&
                  std::abs(selected_omega_rad_s -
                           2.0 * 3.14159265358979323846 * selected_frequency_hz) <=
                      1.0e-10 * selected_omega_rad_s,
              "native count mode has the positive branch and lies inside the independent energy bracket");
    }
    check(contains(window_result.diagnostics_json,
                   "\"deduplication_inner_product\":\"floquet_positive_tangent_mass\""),
          "native window merge reports its physical reduced tangent mass");
    check(contains(window_result.diagnostics_json,
                   "\"deduplication_mass_matrix\":\"provided_complex_csr\""),
          "native window merge keeps the owned complex CSR metric");
    check(!contains(window_result.diagnostics_json, "identity_fallback"),
          "native window cannot revert to Euclidean identity deduplication");
    check(contains(window_result.result_json, "\"accepted_mode_count\":1,") ||
              contains(window_result.result_json, "\"accepted_mode_count\":1}"),
          "native window applies the exact user publication cap after merging");
    check(contains(window_result.result_json,
                   "\"floquet_descriptor_certified\":true"),
          "native window keeps original descriptor certification after merging");
    const double accepted_modes_before_cap = extract_json_number(
        window_result.diagnostics_json,
        "\"accepted_modes_before_cap\":",
        "native_floquet_window_modes_before_cap");
    const bool publication_cap_truncated_modes =
        accepted_modes_before_cap >
        static_cast<double>(window_request.requested_mode_count);
    const char *expected_window_completeness = "not_certified";
    if (count_certificate_only || publication_cap_truncated_modes) {
        expected_window_completeness = "truncated_by_requested_count";
    } else if (contains(window_result.diagnostics_json,
                        "\"stop_reason\":\"partial_convergence\"")) {
        expected_window_completeness = "partial_convergence";
    }
    const std::string expected_result_window_completeness =
        "\"window_completeness\":\"" +
        std::string(expected_window_completeness) + "\"";
    const std::string expected_diagnostic_window_completeness =
        "\"window_completeness\":{\"policy\":\"best_effort\",\"status\":\"" +
        std::string(expected_window_completeness) +
        "\",\"certification_method\":\"none\"";
    check(contains(window_result.result_json,
                   expected_result_window_completeness.c_str()) &&
              contains(window_result.diagnostics_json,
                       "\"complete\":false,\"execution_lane\":\"production_cpu\"") &&
              contains(window_result.diagnostics_json,
                       expected_diagnostic_window_completeness.c_str()) &&
              contains(window_result.diagnostics_json,
                       "\"additional_modes_may_exist\":true"),
          "native merge preserves the exact incomplete best_effort window status");
    check(!contains(window_result.diagnostics_json,
                    "\"shifted_ksp_failure_probe\":"),
          "successful window subsolves omit the failure-only shifted-KSP probe");

    if (count_certificate_only) {
        const std::size_t best_effort_subwindow_count =
            count_occurrences(window_result.diagnostics_json, "\"requested_hz\":[");
        check(best_effort_subwindow_count == 1u &&
                  count_occurrences(
                      window_result.diagnostics_json,
                      "\"status\":\"ok\",\"requested_hz\":[") ==
                      best_effort_subwindow_count &&
                  !contains(window_result.diagnostics_json,
                            "\"status\":\"partial\"") &&
                  !contains(window_result.diagnostics_json,
                            "floquet_nev_refill_dimension_limit_reached"),
              "best_effort control has one completed native subwindow with no partial or refill-limit result");

        check(accepted_modes_before_cap >= 4.0,
              "expanded fixture supplies at least four independent in-window modes before the public cap");

        FullmagFemModalEigenRequest uncertified_count_request = window_request;
        uncertified_count_request.completeness_policy = 1;
        FullmagFemFrequencyDomainResult uncertified_count_result =
            fullmag_fem_modal_eigen_solve(&uncertified_count_request);
        const double retained_uncertified_mode_count =
            extract_json_number(
                uncertified_count_result.result_json,
                "\"accepted_mode_count\":",
                "public_native_floquet_certified_count_without_certificate");
        check(uncertified_count_result.status == FULLMAG_FEM_FD_SOLVE_ERROR &&
                  contains(uncertified_count_result.result_json,
                           "\"status\":\"solve_error\"") &&
                  contains(uncertified_count_result.diagnostics_json,
                           "\"policy\":\"certified_count\"") &&
                  contains(uncertified_count_result.diagnostics_json,
                           "\"certification_method\":\"none\"") &&
                  contains(uncertified_count_result.diagnostics_json,
                           "\"certification_unavailable_reason\":\"native_floquet_count_certificate_unavailable\""),
              "certified_count fails closed when native Floquet has no count-certificate producer");
        check(retained_uncertified_mode_count == 1.0 &&
                  contains(uncertified_count_result.result_json, "\"modes\":[{") &&
                  contains(uncertified_count_result.diagnostics_json,
                           "\"additional_modes_may_exist\":true") &&
                  contains(uncertified_count_result.diagnostics_json,
                           "\"complete\":false,\"execution_lane\":\"production_cpu\"") &&
                  contains(uncertified_count_result.result_json,
                           "\"window_completeness\":\"truncated_by_requested_count\"") &&
                  contains(uncertified_count_result.diagnostics_json,
                           "\"window_completeness\":{\"policy\":\"certified_count\",\"status\":\"truncated_by_requested_count\",\"certification_method\":\"none\""),
              "strict failure retains validated diagnostic modes without claiming window completeness");

        const double strict_modes_before_cap =
            extract_json_number(
                uncertified_count_result.diagnostics_json,
                "\"accepted_modes_before_cap\":",
                "public_native_floquet_strict_count_fixture_unique_modes");
        check(strict_modes_before_cap >= 4.0,
              "strict adapter retains the same four independent modes before enforcing the certificate gate");

        const std::size_t strict_subwindow_count =
            count_occurrences(
                uncertified_count_result.diagnostics_json, "\"requested_hz\":[");
        check(strict_subwindow_count == 1u &&
                  count_occurrences(
                      uncertified_count_result.diagnostics_json,
                      "\"status\":\"ok\",\"requested_hz\":[") ==
                      strict_subwindow_count &&
                  count_occurrences(
                      uncertified_count_result.diagnostics_json,
                      "\"stop_reason\":\"converged\"") == strict_subwindow_count &&
                  !contains(uncertified_count_result.diagnostics_json,
                            "\"status\":\"partial\"") &&
                  !contains(uncertified_count_result.diagnostics_json,
                            "\"stop_reason\":\"partial_convergence\"") &&
                  !contains(uncertified_count_result.diagnostics_json,
                            "floquet_nev_refill_dimension_limit_reached") &&
                  contains(uncertified_count_result.diagnostics_json,
                           "\"stop_reason\":\"count_certificate_unavailable\"") &&
                  !contains(uncertified_count_result.diagnostics_json,
                            "\"window_completeness\":{\"policy\":\"certified_count\",\"status\":\"solver_error\""),
              "certified_count fails only after its one native subwindow completed without refill or solver error");
        check(contains(uncertified_count_result.error_message, "count certificate"),
              "strict native failure reports the unavailable count certificate directly");
        fullmag_fem_frequency_domain_result_destroy(&uncertified_count_result);
    }
    fullmag_fem_frequency_domain_result_destroy(&window_result);
    std::printf("PASS: native_floquet_production_window_positive_mass_merge\n");
    if (count_certificate_only) {
        std::printf("PASS: public_native_floquet_certified_count_requires_count_certificate\n");
        return;
    }

    // The public count is a maximum publication cap. The per-subwindow NEV
    // guard is internal overfetch and can exceed the real-split dimension, so
    // best_effort must retain a certified in-window pool when that guard alone
    // reaches its legal dimension limit.
    FullmagFemModalEigenRequest dimension_limited_one_request = request;
    dimension_limited_one_request.target_kind = "frequency_window";
    dimension_limited_one_request.frequency_min_hz = window_request.frequency_min_hz;
    dimension_limited_one_request.frequency_max_hz = window_request.frequency_max_hz;
    dimension_limited_one_request.requested_mode_count = 1;
    dimension_limited_one_request.completeness_policy = 0;
    FullmagFemFrequencyDomainResult dimension_limited_one_result =
        fullmag_fem_modal_eigen_solve(&dimension_limited_one_request);
    check(dimension_limited_one_result.status == FULLMAG_FEM_FD_OK,
          "best_effort window returns a certified mode when only the internal NEV guard hits the dimension limit");
    const double dimension_limited_one_count =
        extract_json_number(
            dimension_limited_one_result.result_json,
            "\"accepted_mode_count\":",
            "public_native_floquet_window_dimension_limited_one_mode");
    check(dimension_limited_one_count == 1.0 &&
              dimension_limited_one_count <=
                  dimension_limited_one_request.requested_mode_count,
          "best_effort window keeps the public mode count as an upper cap");
    check(contains(dimension_limited_one_result.result_json,
                   "\"status\":\"ok\"") &&
              contains(dimension_limited_one_result.result_json, "\"modes\":[{"),
          "best_effort dimension-limited window publishes its certified mode");
    const double dimension_limited_one_modes_before_cap = extract_json_number(
        dimension_limited_one_result.diagnostics_json,
        "\"accepted_modes_before_cap\":",
        "public_native_floquet_window_dimension_limited_modes_before_cap");
    const bool dimension_limited_one_truncated =
        dimension_limited_one_modes_before_cap >
        static_cast<double>(dimension_limited_one_request.requested_mode_count);
    const char *expected_dimension_limited_one_window_status =
        dimension_limited_one_truncated
            ? "truncated_by_requested_count"
            : "partial_convergence";
    const std::string expected_dimension_limited_one_result_status =
        "\"window_completeness\":\"" +
        std::string(expected_dimension_limited_one_window_status) + "\"";
    const std::string expected_dimension_limited_one_diagnostic_status =
        "\"window_completeness\":{\"policy\":\"best_effort\",\"status\":\"" +
        std::string(expected_dimension_limited_one_window_status) +
        "\",\"certification_method\":\"none\"";
    check(contains(dimension_limited_one_result.diagnostics_json,
                   "\"complete\":false,\"execution_lane\":\"production_cpu\"") &&
              contains(dimension_limited_one_result.diagnostics_json,
                       expected_dimension_limited_one_diagnostic_status.c_str()) &&
              contains(dimension_limited_one_result.result_json,
                       expected_dimension_limited_one_result_status.c_str()) &&
              contains(dimension_limited_one_result.diagnostics_json,
                       "\"unsupported_reason\":\"floquet_nev_refill_dimension_limit_reached\""),
          "dimension-limited best_effort preserves its exact incomplete-window status and internal-limit evidence");
    if (dimension_limited_one_truncated) {
        check(contains(dimension_limited_one_result.diagnostics_json,
                       "\"result_truncated\":true") &&
                  contains(dimension_limited_one_result.diagnostics_json,
                           "\"truncation_reason\":\"requested_mode_cap\""),
              "actual public-cap truncation keeps its existing completeness classification");
    }
    fullmag_fem_frequency_domain_result_destroy(&dimension_limited_one_result);
    std::printf("PASS: public_native_floquet_window_dimension_limited_best_effort\n");

    // A larger public cap is still only an upper bound: the solver does not
    // claim that the requested count exists in the band or certify coverage.
    FullmagFemModalEigenRequest underfilled_request = request;
    underfilled_request.target_kind = "frequency_window";
    underfilled_request.frequency_min_hz = window_request.frequency_min_hz;
    underfilled_request.frequency_max_hz = window_request.frequency_max_hz;
    underfilled_request.requested_mode_count = 100;
    underfilled_request.completeness_policy = 0;
    FullmagFemFrequencyDomainResult underfilled_result =
        fullmag_fem_modal_eigen_solve(&underfilled_request);
    check(underfilled_result.status == FULLMAG_FEM_FD_OK,
          "best_effort window may return fewer certified modes than its public output cap");
    const double underfilled_mode_count =
        extract_json_number(
            underfilled_result.result_json,
            "\"accepted_mode_count\":",
            "public_native_floquet_window_cap_is_not_a_minimum");
    check(underfilled_mode_count > 0.0 &&
              underfilled_mode_count < underfilled_request.requested_mode_count &&
              contains(underfilled_result.result_json, "\"modes\":[{"),
          "best_effort result retains a nonempty certified pool below the public cap");
    check(contains(underfilled_result.diagnostics_json,
                   "\"requested_mode_count\":100") &&
              contains(underfilled_result.diagnostics_json,
                       "\"status\":\"ok\"") &&
              contains(underfilled_result.diagnostics_json,
                       "\"complete\":false") &&
              contains(underfilled_result.diagnostics_json,
                       "\"window_completeness\":{\"policy\":\"best_effort\",\"status\":\"partial_convergence\"") &&
              contains(underfilled_result.diagnostics_json,
                       "\"additional_modes_may_exist\":true") &&
              contains(underfilled_result.diagnostics_json,
                       "\"unsupported_reason\":\"floquet_nev_refill_dimension_limit_reached\""),
          "public diagnostics preserve the incomplete window and dimension-limited refill reason");
    check(contains(underfilled_result.result_json,
                   "\"status\":\"ok\"") &&
              contains(underfilled_result.result_json,
                       "\"window_completeness\":\"partial_convergence\""),
          "public result distinguishes usable partial modes from complete window coverage");
    fullmag_fem_frequency_domain_result_destroy(&underfilled_result);
    std::printf("PASS: public_native_floquet_window_count_is_upper_cap\n");

    FullmagFemModalEigenRequest strict_count_request = underfilled_request;
    strict_count_request.completeness_policy = 1;
    FullmagFemFrequencyDomainResult strict_count_result =
        fullmag_fem_modal_eigen_solve(&strict_count_request);
    check(strict_count_result.status == FULLMAG_FEM_FD_SOLVE_ERROR,
          "certified_count policy remains fail-closed when dimension-limited refill leaves the window incomplete");
    check(contains(strict_count_result.result_json, "\"modes\":[{") &&
              contains(strict_count_result.result_json,
                       "\"window_completeness\":\"partial_convergence\"") &&
              contains(strict_count_result.diagnostics_json,
                       "\"complete\":false,\"execution_lane\":\"production_cpu\"") &&
              contains(strict_count_result.diagnostics_json,
                       "\"window_completeness\":{\"policy\":\"certified_count\",\"status\":\"partial_convergence\",\"certification_method\":\"none\"") &&
              contains(strict_count_result.diagnostics_json,
                       "\"certification_unavailable_reason\":\"native_floquet_count_certificate_unavailable\"") &&
              contains(strict_count_result.diagnostics_json,
                       "\"unsupported_reason\":\"floquet_nev_refill_dimension_limit_reached\""),
          "strict policy preserves certified partial modes and explicit refill evidence without claiming completion");
    fullmag_fem_frequency_domain_result_destroy(&strict_count_result);
    std::printf("PASS: public_native_floquet_window_certified_count_remains_strict\n");

    request.residual_tolerance = 0.0;
    FullmagFemFrequencyDomainResult default_tolerance_result =
        fullmag_fem_modal_eigen_solve(&request);
    check(default_tolerance_result.status == FULLMAG_FEM_FD_OK &&
              contains(default_tolerance_result.result_json,
                       "\"floquet_descriptor_certified\":true"),
          "shared-domain nearest path resolves zero request tolerance before certifying");
    fullmag_fem_frequency_domain_result_destroy(&default_tolerance_result);

    FloquetContourSharedDomainFixture hard_ksp_fixture{};
    hard_ksp_fixture.initialize(5u, true);
    initialize_native_count_fixture(hard_ksp_fixture);
    verify_native_count_fixture_composed_operator(hard_ksp_fixture);
    FullmagFemModalEigenRequest hard_ksp_nearest_request{};
    if (hard_ksp_probe_case == FloquetHardKspProbeCase::diagnostics_opt_out ||
        hard_ksp_probe_case == FloquetHardKspProbeCase::nearest_diagnostics ||
        hard_ksp_probe_case == FloquetHardKspProbeCase::window) {
        hard_ksp_nearest_request = make_native_hard_ksp_request(hard_ksp_fixture);
    }
    if (hard_ksp_probe_case == FloquetHardKspProbeCase::diagnostics_opt_out) {
        FullmagFemFrequencyDomainResult hard_ksp_opt_out_result{};
        {
            const ScopedFloquetDiagnosticEnvironment diagnostic_environment{};
            const bool opt_out_ready = diagnostic_environment.ready &&
                set_floquet_diagnostic_environment(
                    diagnostic_environment.dense_oracle.name, "") == 0 &&
                set_floquet_diagnostic_environment(
                    diagnostic_environment.schur_action.name, "") == 0;
            check(opt_out_ready,
                  "disable existing private Floquet diagnostics for the opt-out serializer regression");
            if (opt_out_ready) {
                hard_ksp_opt_out_result =
                    fullmag_fem_modal_eigen_solve(&hard_ksp_nearest_request);
            }
        }
        const bool opt_out_failure_probe_present = contains(
            hard_ksp_opt_out_result.diagnostics_json,
            "\"shifted_ksp_failure_probe\":{\"schema_version\":\"shifted_ksp_failure_probe.v1\"");
        const bool opt_out_borrowed_pmat_present = contains(
            hard_ksp_opt_out_result.diagnostics_json,
            "\"borrowed_pmat_copy\"");
        const bool opt_out_dense_oracle_present = contains(
            hard_ksp_opt_out_result.result_json,
            "\"floquet_dense_oracle\":");
        const bool opt_out_serializer_contract =
            hard_ksp_opt_out_result.status == FULLMAG_FEM_FD_SOLVE_ERROR &&
            opt_out_failure_probe_present && !opt_out_borrowed_pmat_present &&
            !opt_out_dense_oracle_present;
        if (!opt_out_serializer_contract) {
            print_bounded_hard_ksp_opt_out_failure(
                hard_ksp_opt_out_result,
                opt_out_failure_probe_present,
                opt_out_borrowed_pmat_present);
        }
        check(opt_out_serializer_contract,
              "private borrowed-Pmat evidence adds no JSON object when diagnostics are opted out");
        check_native_hard_ksp_budget_failure(hard_ksp_opt_out_result.diagnostics_json);
        fullmag_fem_frequency_domain_result_destroy(&hard_ksp_opt_out_result);
        std::printf("PASS: modal_eigen_hard_ksp_diagnostics_opt_out_probe\n");
        return;
    }
    if (hard_ksp_probe_case == FloquetHardKspProbeCase::nearest_diagnostics) {
        FullmagFemFrequencyDomainResult hard_ksp_nearest_result{};
        {
            const ScopedFloquetDiagnosticEnvironment diagnostic_environment{};
            check(diagnostic_environment.ready,
                  "enable and restore the existing opt-in Floquet diagnostics for the hard-KSP serializer fixture");
            hard_ksp_nearest_result =
                fullmag_fem_modal_eigen_solve(&hard_ksp_nearest_request);
        }
        check(hard_ksp_nearest_result.status == FULLMAG_FEM_FD_SOLVE_ERROR &&
                  contains(hard_ksp_nearest_result.diagnostics_json,
                           "\"stop_reason\":\"floquet_slepc_solve_failed\"") &&
                  contains(hard_ksp_nearest_result.diagnostics_json,
                           "\"shifted_ksp_failure_probe\":{\"schema_version\":\"shifted_ksp_failure_probe.v1\"") &&
                  contains(hard_ksp_nearest_result.diagnostics_json,
                           "\"callback_count\":") &&
                  contains(hard_ksp_nearest_result.diagnostics_json,
                           "\"true_probe_attempt_count\":0"),
              "nearest hard KSP failure preserves its stop reason and failure-only scalar callback probe");
        check(extract_json_number(
                  hard_ksp_nearest_result.diagnostics_json,
                  "\"callback_count\":",
                  "hard_ksp_failure_probe_callback_count") >= 1.0,
              "hard failure retains the actual registered callback count");
        check_native_hard_ksp_budget_failure(hard_ksp_nearest_result.diagnostics_json);
        const bool candidate_waits_for_true_probe =
            contains(hard_ksp_nearest_result.diagnostics_json,
                     "\"candidate_operator_diagnostic\":{\"schema_version\":\"floquet_candidate_operator_diagnostic.v1\",\"requested\":true") &&
            contains(hard_ksp_nearest_result.diagnostics_json,
                     "\"reason\":\"awaiting_true_probe_candidate\"") &&
            contains(hard_ksp_nearest_result.diagnostics_json,
                     "\"sample_available\":false") &&
            contains(hard_ksp_nearest_result.diagnostics_json,
                     "\"live_pc_observation\":null");
        check(candidate_waits_for_true_probe,
              "hard failure keeps candidate measurements explicitly unavailable until a positive true-probe candidate exists");
        check(floquet_dense_raw_spectrum_is_consistent(
                  hard_ksp_nearest_result.result_json, false),
              "hard-KSP result preserves the requested cached dense-oracle schema and truthful raw-spectrum availability");
        check(extract_json_number(
                  hard_ksp_nearest_result.diagnostics_json,
                  "\"eps_attempt_number\":",
                  "nearest_shifted_ksp_failure_probe") >= 1.0 &&
                  extract_json_number(
                      hard_ksp_nearest_result.diagnostics_json,
                      "\"eps_nev_argument\":",
                      "nearest_shifted_ksp_failure_probe") >= 1.0 &&
                  extract_json_number(
                      hard_ksp_nearest_result.diagnostics_json,
                      "\"eps_ncv_argument\":",
                      "nearest_shifted_ksp_failure_probe") >= 1.0,
              "nearest failure JSON retains the actual attempt and EPS dimension arguments");
        check(contains(hard_ksp_nearest_result.diagnostics_json,
                       "\"scope\":\"internal_shifted_linear_system_not_original_descriptor\"") &&
                  contains(hard_ksp_nearest_result.diagnostics_json,
                           "\"true_probe_measurement_failure_count\":") &&
                  contains(hard_ksp_nearest_result.diagnostics_json,
                           "\"callback_ordinal\":"),
              "nearest failure JSON scopes the callback norms and exposes probe availability counts");
        if (contains(hard_ksp_nearest_result.diagnostics_json,
                     "\"last_true_probe\":{\"available\":false")) {
            check(contains(hard_ksp_nearest_result.diagnostics_json,
                           "\"rhs_l2_norm\":null") &&
                      contains(hard_ksp_nearest_result.diagnostics_json,
                               "\"true_residual_l2_norm\":null") &&
                      contains(hard_ksp_nearest_result.diagnostics_json,
                               "\"threshold_l2_norm\":null"),
                  "unavailable callback measurement values serialize as null rather than zero");
        }
        fullmag_fem_frequency_domain_result_destroy(&hard_ksp_nearest_result);
        std::printf("PASS: modal_eigen_hard_ksp_nearest_diagnostics_probe\n");
        return;
    }
    if (hard_ksp_probe_case == FloquetHardKspProbeCase::fresh_setup_fault) {
        const ScopedFloquetDiagnosticEnvironment diagnostic_environment{};
        SavedEnvironmentValue fault_environment{
            "FULLMAG_FLOQUET_LIVE_PC_DIAGNOSTIC_FAULT"};
        check(diagnostic_environment.ready &&
                  set_floquet_diagnostic_environment(fault_environment.name, "") == 0,
              "enable the private observer and clear its fault for a successful control");
        FullmagFemModalEigenRequest fixture_request = compact_observer_request;
        fixture_request.max_linear_iterations = 1;
        FullmagFemFrequencyDomainResult control_result =
            fullmag_fem_modal_eigen_solve(&fixture_request);
        check(floquet_dense_raw_spectrum_is_consistent(
                  control_result.result_json, true),
              "successful control retains actual raw rotated values with exact bounded count and truncation metadata");
        const std::string control_observation = json_object_after_key(
            control_result.diagnostics_json, "\"candidate_operator_observation\":");
        const std::string control_live_pc = json_object_after_key(
            control_observation.c_str(), "\"live_pc_observation\":");
        check(control_result.status == FULLMAG_FEM_FD_OK &&
                  json_member_has_literal(control_observation.c_str(), "\"requested\":", "true") &&
                  json_member_has_literal(control_observation.c_str(), "\"sample_available\":", "true") &&
                  json_member_has_literal(control_live_pc.c_str(), "\"status\":", "\"measured\"") &&
                  json_member_has_literal(control_live_pc.c_str(), "\"available\":", "true") &&
                  !contains(control_result.diagnostics_json, "\"shifted_ksp_failure_probe\":"),
              "positive control reaches a measured candidate before fresh-solve fault injection");
        const auto solver_agrees_with_control = [&](const FullmagFemFrequencyDomainResult &candidate) {
            if (candidate.status != FULLMAG_FEM_FD_OK || candidate.mode_count != 1u ||
                control_result.mode_count != 1u || candidate.mode_lambda == nullptr ||
                control_result.mode_lambda == nullptr || candidate.mode_residuals == nullptr ||
                !std::isfinite(candidate.mode_residuals[0]) || candidate.mode_residuals[0] < 0.0 ||
                candidate.mode_residuals[0] > fixture_request.residual_tolerance) {
                return false;
            }
            const double scale = std::hypot(control_result.mode_lambda[0].real,
                                             control_result.mode_lambda[0].imag);
            const double defect = std::hypot(
                candidate.mode_lambda[0].real - control_result.mode_lambda[0].real,
                candidate.mode_lambda[0].imag - control_result.mode_lambda[0].imag);
            return std::isfinite(scale) && scale > 0.0 && std::isfinite(defect) &&
                defect / scale <= fixture_request.residual_tolerance;
        };
        check(solver_agrees_with_control(control_result),
              "successful control result satisfies its own residual and spectral comparison");
        const bool shifted_lu_diagnostic_serialized =
            contains(control_result.diagnostics_json,
                     "\"shifted_lu_policy_comparison\":{\"schema_version\":\"floquet_shifted_lu_policy_comparison.v1\"") &&
            contains(control_result.diagnostics_json,
                     "\"mat_shift_nonzero\":{\"factorization_shift_policy\":\"MAT_SHIFT_NONZERO\"") &&
            contains(control_result.diagnostics_json,
                     "\"mat_shift_none\":{\"factorization_shift_policy\":\"MAT_SHIFT_NONE\"");
        check(shifted_lu_diagnostic_serialized,
              "successful fresh-solve control serializes separate exact-shift LU policy measurements");
        const bool borrowed_pmat_copy_full_observation =
            contains(control_result.diagnostics_json,
                     "\"borrowed_pmat_copy\":{\"schema_version\":\"floquet_borrowed_pmat_copy.v1\",\"requested\":true") &&
            contains(control_result.diagnostics_json,
                     "\"matrix_copy_method\":\"MatDuplicate(MAT_COPY_VALUES)\"") &&
            contains(control_result.diagnostics_json,
                     "\"full_explicit_entry_comparison_available\":true") &&
            contains(control_result.diagnostics_json,
                     "\"matrix_dimensions_match_available\":true,\"matrix_dimensions_match\":true") &&
            contains(control_result.diagnostics_json,
                     "\"nnz_match_available\":true,\"nnz_match\":true") &&
            contains(control_result.diagnostics_json,
                     "\"structural_pattern_match_available\":true,\"structural_pattern_match\":true") &&
            contains(control_result.diagnostics_json,
                     "\"values_equal_available\":true,\"values_equal\":true") &&
            contains(control_result.diagnostics_json,
                     "\"relative_frobenius_defect_available\":true") &&
            contains(control_result.diagnostics_json,
                     "\"actual_live_solver_package_available\":true") &&
            contains(control_result.diagnostics_json,
                     "\"fresh_requested_solver_package_available\":true") &&
            contains(control_result.diagnostics_json,
                     "\"fresh_shift_type_configured\":true") &&
            contains(control_result.diagnostics_json,
                     "\"fresh_shift_amount_configured_available\":true") &&
            contains(control_result.diagnostics_json,
                     "\"live_shift_query_status_available\":true,\"live_shift_query_status\":\"measured\"") &&
            contains(control_result.diagnostics_json,
                     "\"actual_factorization_shift_type_available\":true") &&
            contains(control_result.diagnostics_json,
                     "\"actual_factorization_shift_amount_available\":true") &&
            contains(control_result.diagnostics_json,
                     "\"actual_factorization_shift_type_query_error_code_available\":true,\"actual_factorization_shift_type_query_error_code\":0") &&
            contains(control_result.diagnostics_json,
                     "\"actual_factorization_shift_amount_query_error_code_available\":true,\"actual_factorization_shift_amount_query_error_code\":0") &&
            contains(control_result.diagnostics_json,
                     "\"actual_factorization_perturbation_measured\":false") &&
            contains(control_result.diagnostics_json,
                     "\"fresh_ksp_setup_available\":true") &&
            contains(control_result.diagnostics_json,
                     "\"fresh_solve_available\":true") &&
            contains(control_result.diagnostics_json,
                     "\"same_private_rhs_source\":\"live_pc_rhs_snapshot\"") &&
            contains(control_result.diagnostics_json,
                     "\"same_private_rhs_l2_norm_available\":true") &&
            contains(control_result.diagnostics_json,
                     "\"fresh_pmat_residual_l2_norm_available\":true") &&
            contains(control_result.diagnostics_json,
                     "\"fresh_shifted_operator_residual_l2_norm_available\":true") &&
            contains(control_result.diagnostics_json,
                     "\"live_vs_fresh_solution_relative_defect_available\":true") &&
            contains(control_result.diagnostics_json,
                     "\"cleanup_attempted\":true,\"cleanup_succeeded_available\":true,\"cleanup_succeeded\":true");
        check(borrowed_pmat_copy_full_observation,
              "opt-in successful-control diagnostics capture a complete explicit Pmat copy comparison and fresh-LU evidence on the same RHS");
        const char *borrowed_pmat_full_json = std::strstr(
            control_result.diagnostics_json,
            "\"borrowed_pmat_copy\":{");
        check(borrowed_pmat_full_json != nullptr,
              "private borrowed-Pmat count assertion is scoped to its serialized object");
        const double borrowed_pmat_rows = extract_json_number(
            borrowed_pmat_full_json,
            "\"matrix_rows\":",
            "borrowed_pmat_copy_full_explicit_entry_dimensions");
        const double borrowed_pmat_copy_nnz = extract_json_number(
            borrowed_pmat_full_json,
            "\"copied_nnz\":",
            "borrowed_pmat_copy_full_explicit_entry_count");
        const double borrowed_pmat_reference_nnz = extract_json_number(
            borrowed_pmat_full_json,
            "\"reference_nnz\":",
            "borrowed_pmat_reference_full_explicit_entry_count");
        const double live_factor_shift_type_enum_value = extract_json_number(
            borrowed_pmat_full_json,
            "\"actual_factorization_shift_type_enum_value\":",
            "borrowed_pmat_live_factor_shift_type_enum");
        const double live_factor_shift_amount = extract_json_number(
            borrowed_pmat_full_json,
            "\"actual_factorization_shift_amount\":",
            "borrowed_pmat_live_factor_shift_amount");
        const bool live_factor_shift_type_is_mapped =
            contains(borrowed_pmat_full_json,
                     "\"actual_factorization_shift_type\":\"MAT_SHIFT_NONE\"") ||
            contains(borrowed_pmat_full_json,
                     "\"actual_factorization_shift_type\":\"MAT_SHIFT_NONZERO\"") ||
            contains(borrowed_pmat_full_json,
                     "\"actual_factorization_shift_type\":\"MAT_SHIFT_POSITIVE_DEFINITE\"") ||
            contains(borrowed_pmat_full_json,
                     "\"actual_factorization_shift_type\":\"MAT_SHIFT_INBLOCKS\"");
        check(std::isfinite(live_factor_shift_type_enum_value) &&
                  live_factor_shift_type_enum_value >= 0.0 &&
                  live_factor_shift_type_enum_value <= 3.0 &&
                  live_factor_shift_type_enum_value ==
                      std::floor(live_factor_shift_type_enum_value) &&
                  live_factor_shift_type_is_mapped &&
                  std::isfinite(live_factor_shift_amount),
              "live PCLU configuration exposes its checked mapped shift enum and finite configured amount");
        check(std::isfinite(borrowed_pmat_rows) && borrowed_pmat_rows > 0.0 &&
                  std::isfinite(borrowed_pmat_copy_nnz) && borrowed_pmat_copy_nnz > 0.0 &&
                  std::isfinite(borrowed_pmat_reference_nnz) && borrowed_pmat_reference_nnz > 0.0 &&
                  borrowed_pmat_copy_nnz >= borrowed_pmat_rows &&
                  borrowed_pmat_reference_nnz >= borrowed_pmat_rows &&
                  borrowed_pmat_copy_nnz == borrowed_pmat_reference_nnz,
              "full explicit Pmat comparison reports matching known nonzero stored-entry counts at least covering the structural diagonal");
        const bool both_shifted_lu_setups_and_solves_available =
            contains(control_result.diagnostics_json,
                     "\"mat_shift_nonzero\":{\"factorization_shift_policy\":\"MAT_SHIFT_NONZERO\",\"factorization_shift_amount_is_honored_by_policy\":true,\"actual_factorization_perturbation_measured\":false,\"factorization_setup_available\":true,\"factorization_setup_error_code\":0,\"solve_available\":true") &&
            contains(control_result.diagnostics_json,
                     "\"mat_shift_none\":{\"factorization_shift_policy\":\"MAT_SHIFT_NONE\",\"factorization_shift_amount_is_honored_by_policy\":false,\"actual_factorization_perturbation_measured\":false,\"factorization_setup_available\":true,\"factorization_setup_error_code\":0,\"solve_available\":true");
        check(both_shifted_lu_setups_and_solves_available,
              "the real successful control callback retains successful independent setup and solve evidence for both LU policies");
        check(contains(control_result.diagnostics_json,
                       "\"shifted_operator_action_source\":\"isolated_copy_of_production_matshell_components\"") &&
                  contains(control_result.diagnostics_json,
                           "\"pc_type_available\":true,\"pc_type_overflow\":false,\"pc_type\":\"lu\"") &&
                  contains(control_result.diagnostics_json,
                           "\"pmat_type_available\":true") &&
                  contains(control_result.diagnostics_json,
                           "\"pc_side_available\":true") &&
                  contains(control_result.diagnostics_json,
                           "\"pc_pmat_matches_expected_available\":true,\"pc_pmat_matches_expected\":true") &&
                  contains(control_result.diagnostics_json,
                           "\"candidate_unchanged_after_repeat_apply\":true") &&
                  contains(control_result.diagnostics_json,
                           "\"production_phi_rhs_unchanged_after_observation_available\":true,\"production_phi_rhs_unchanged_after_observation\":true") &&
                  contains(control_result.diagnostics_json,
                           "\"production_phi_solution_unchanged_after_observation_available\":true,\"production_phi_solution_unchanged_after_observation\":true") &&
                  contains(control_result.diagnostics_json,
                           "\"ksp_diagonal_scaling_available\":true") &&
                  contains(control_result.diagnostics_json,
                           "\"mat_shift_nonzero_solution_defect_available\":true") &&
                  contains(control_result.diagnostics_json,
                           "\"mat_shift_none_solution_defect_available\":true"),
              "the successful observer JSON consumer retains live PC identity, candidate stability, and both isolated-LU differences");
        const double live_rhs_norm = extract_json_number(
            control_result.diagnostics_json,
            "\"rhs_l2_norm\":",
            "live_pc_rhs_norm");
        const double borrowed_pmat_copy_rhs_norm = extract_json_number(
            control_result.diagnostics_json,
            "\"same_private_rhs_l2_norm\":",
            "borrowed_pmat_copy_same_private_rhs");
        check(std::isfinite(borrowed_pmat_copy_rhs_norm) &&
                  std::abs(borrowed_pmat_copy_rhs_norm - live_rhs_norm) <=
                      16.0 * std::numeric_limits<double>::epsilon() *
                          std::max(1.0, std::abs(live_rhs_norm)),
              "fresh Pmat LU uses the same private RHS snapshot and norm as the live PC observation");
        const double live_pmat_residual = extract_json_number(
            control_result.diagnostics_json,
            "\"pmat_residual_l2_norm\":",
            "live_pc_pmat_residual");
        const double live_pmat_relative_residual = extract_json_number(
            control_result.diagnostics_json,
            "\"pmat_relative_residual\":",
            "live_pc_pmat_relative_residual");
        const double live_shifted_residual = extract_json_number(
            control_result.diagnostics_json,
            "\"shifted_operator_residual_l2_norm\":",
            "live_pc_shifted_residual");
        const double live_shifted_relative_residual = extract_json_number(
            control_result.diagnostics_json,
            "\"shifted_operator_relative_residual\":",
            "live_pc_shifted_relative_residual");
        const double live_rhs_denominator = std::max(
            live_rhs_norm, std::numeric_limits<double>::min());
        check(std::isfinite(live_rhs_norm) && std::isfinite(live_pmat_residual) &&
                  std::isfinite(live_pmat_relative_residual) &&
                  std::abs(live_pmat_relative_residual -
                           live_pmat_residual / live_rhs_denominator) <=
                      16.0 * std::numeric_limits<double>::epsilon() *
                          std::max(1.0, std::abs(live_pmat_relative_residual)) &&
                  std::isfinite(live_shifted_residual) &&
                  std::isfinite(live_shifted_relative_residual) &&
                  std::abs(live_shifted_relative_residual -
                           live_shifted_residual / live_rhs_denominator) <=
                      16.0 * std::numeric_limits<double>::epsilon() *
                          std::max(1.0, std::abs(live_shifted_relative_residual)),
              "serialized live-Pmat and normalized shifted-operator residual ratios use the same actual KSP RHS norm");
        check(contains(control_result.diagnostics_json,
                       "\"rhs_source\":\"live_shifted_ksp_get_rhs\"") &&
                  contains(control_result.diagnostics_json,
                           "\"operator_normalization_relation\":\"normalized_live_ksp_A_shift = operator_normalization_scale * raw_pencil_A_shift\"") &&
                  contains(control_result.diagnostics_json,
                           "\"solution_calibration\":\"P_normalized = preconditioner_normalization_scale * normalized_live_ksp_A_shift; x_A = preconditioner_normalization_scale * y_P\"") &&
                  contains(control_result.diagnostics_json,
                           "\"actual_factorization_perturbation_measured\":false") &&
                  contains(control_result.diagnostics_json,
                           "\"operator_residual_to_unchanged_ksp_threshold_ratio\":"),
              "LU JSON binds the live RHS and calibrated operator residual without claiming a measured factor perturbation");
        const bool fault_ready = set_floquet_diagnostic_environment(
            fault_environment.name, "fresh_solve") == 0;
        check(fault_ready,
              "inject fresh-solve observer fault only after the successful control measurements");
        FullmagFemFrequencyDomainResult fresh_solve_fault_result{};
        if (fault_ready) {
            fresh_solve_fault_result =
                fullmag_fem_modal_eigen_solve(&fixture_request);
        }
        fault_environment.restore();
        check(solver_agrees_with_control(fresh_solve_fault_result) &&
                  contains(fresh_solve_fault_result.diagnostics_json,
                           "\"fresh_solve_fault_injected\":true") &&
                  contains(fresh_solve_fault_result.diagnostics_json,
                           "\"fresh_ksp_setup_available\":true") &&
                  contains(fresh_solve_fault_result.diagnostics_json,
                           "\"fresh_solve_attempted\":true") &&
                  contains(fresh_solve_fault_result.diagnostics_json,
                           "\"fresh_solve_error_code_available\":true") &&
                  contains(fresh_solve_fault_result.diagnostics_json,
                           "\"fresh_solve_available\":false") &&
                  contains(fresh_solve_fault_result.diagnostics_json,
                           "\"fresh_pmat_residual_l2_norm_available\":false,\"fresh_pmat_residual_l2_norm\":null") &&
                  contains(fresh_solve_fault_result.diagnostics_json,
                           "\"fresh_pmat_relative_residual_available\":false,\"fresh_pmat_relative_residual\":null") &&
                  contains(fresh_solve_fault_result.diagnostics_json,
                           "\"fresh_shifted_operator_residual_l2_norm_available\":false,\"fresh_shifted_operator_residual_l2_norm\":null") &&
                  contains(fresh_solve_fault_result.diagnostics_json,
                           "\"fresh_shifted_operator_relative_residual_available\":false,\"fresh_shifted_operator_relative_residual\":null") &&
                  contains(fresh_solve_fault_result.diagnostics_json,
                           "\"cleanup_attempted\":true,\"cleanup_succeeded_available\":true,\"cleanup_succeeded\":true") &&
                  contains(fresh_solve_fault_result.diagnostics_json,
                           "\"candidate_unchanged_after_repeat_apply\":true") &&
                  contains(fresh_solve_fault_result.diagnostics_json,
                           "\"production_phi_rhs_unchanged_after_observation_available\":true,\"production_phi_rhs_unchanged_after_observation\":true") &&
                  contains(fresh_solve_fault_result.diagnostics_json,
                           "\"production_phi_solution_unchanged_after_observation_available\":true,\"production_phi_solution_unchanged_after_observation\":true"),
              "reached fresh-solve fault leaves observer measurements unavailable, cleans up, preserves workspaces, and keeps solver output equal to control");
        fullmag_fem_frequency_domain_result_destroy(&fresh_solve_fault_result);
        fullmag_fem_frequency_domain_result_destroy(&control_result);
        std::printf("PASS: modal_eigen_hard_ksp_fresh_setup_fault_probe\n");
        return;
    }
    if (hard_ksp_probe_case == FloquetHardKspProbeCase::window) {
        constexpr double hard_ksp_two_pi = 2.0 * 3.14159265358979323846;
        // A single subwindow uses its midpoint as the actual shift.
        const double shift_hz = hard_ksp_nearest_request.target_frequency_hz;
        const double hard_ksp_frequency_radius_hz = std::min(
            0.5 * shift_hz,
            hard_ksp_fixture.payload.gamma0_m_per_a_s *
                hard_ksp_fixture.payload.uniform_saturation_magnetisation_a_per_m /
                hard_ksp_two_pi);
        FullmagFemModalEigenRequest hard_ksp_window_request =
            hard_ksp_nearest_request;
        hard_ksp_window_request.target_kind = "frequency_window";
        hard_ksp_window_request.frequency_min_hz =
            shift_hz - hard_ksp_frequency_radius_hz;
        hard_ksp_window_request.frequency_max_hz =
            shift_hz + hard_ksp_frequency_radius_hz;
        hard_ksp_window_request.requested_mode_count = 1u;
        hard_ksp_window_request.completeness_policy = 0;
        check(std::isfinite(hard_ksp_frequency_radius_hz) &&
                  hard_ksp_frequency_radius_hz > 0.0 &&
                  std::isfinite(hard_ksp_window_request.frequency_min_hz) &&
                  std::isfinite(hard_ksp_window_request.frequency_max_hz) &&
                  hard_ksp_window_request.frequency_min_hz > 0.0 &&
                  hard_ksp_window_request.frequency_min_hz <
                      hard_ksp_fixture.reference_frequency_hz &&
                  hard_ksp_window_request.frequency_max_hz >
                      hard_ksp_fixture.reference_frequency_hz,
              "near-pole hard-KSP window brackets the field-only Kittel frequency");
        FullmagFemFrequencyDomainResult hard_ksp_window_result =
            fullmag_fem_modal_eigen_solve(&hard_ksp_window_request);
        check(hard_ksp_window_result.status == FULLMAG_FEM_FD_SOLVE_ERROR &&
                  contains(hard_ksp_window_result.diagnostics_json,
                           "floquet_slepc_solve_failed") &&
                  contains(hard_ksp_window_result.diagnostics_json,
                           "\"shifted_ksp_failure_probe\":{\"schema_version\":\"shifted_ksp_failure_probe.v1\""),
              "window hard KSP failure preserves the failing subwindow probe in aggregate diagnostics");
        const auto failed_subwindows = json_array_objects(json_array_after_key(
            hard_ksp_window_result.diagnostics_json, "\"subwindows\":"));
        check(failed_subwindows.size() == 1u &&
                  json_member_has_literal(failed_subwindows.front().c_str(),
                                          "\"unsupported_reason\":",
                                          "\"floquet_slepc_solve_failed\""),
              "the failure belongs to the only attempted subwindow");
        check_native_hard_ksp_budget_failure(failed_subwindows.front().c_str());
        check(contains(hard_ksp_window_result.diagnostics_json,
                       "\"complete\":false,\"execution_lane\":\"production_cpu\"") &&
                  contains(hard_ksp_window_result.diagnostics_json,
                           "\"window_completeness\":{\"policy\":\"best_effort\",\"status\":\"solver_error\"") &&
                  contains(hard_ksp_window_result.result_json,
                           "\"status\":\"solve_error\"") &&
                  contains(hard_ksp_window_result.result_json,
                           "\"window_completeness\":\"solver_error\""),
              "window failure probe does not promote the failed solve to completion");
        fullmag_fem_frequency_domain_result_destroy(&hard_ksp_window_result);
        std::printf("PASS: modal_eigen_hard_ksp_window_failure_probe\n");
        return;
    }


#else
    if (count_certificate_only || fault_quarantine_only || borrowed_pmat_row_restore_fault_only || borrowed_pmat_primary_cleanup_fault_only || pattern_mismatch_fixture_only) {
        std::fprintf(stderr,
                     "FAIL: isolated Floquet contract mode requires MFEM and SLEPc");
        std::exit(2);
    }
#endif
}

void modal_nonzero_k_floquet_dynamic_demag_k_rejects_malformed_payload()
{
    constexpr double stiffness_matrix_row_major[] = {1.0, 0.0, 0.0, 1.0};
    constexpr double gyrotropic_mass_row_major[] = {0.0, -1.0, 1.0, 0.0};
    constexpr double dynamic_demag_k_row_major[] = {0.25, 0.0, 0.0, 0.25};

    fullmag_fem_frequency_domain_floquet_periodic_pair pair{};
    pair.pair_id = "x_periodic_pair_0";
    pair.node_a = 10;
    pair.node_b = 20;
    pair.has_translation = 1;
    pair.translation_m[0] = 1.0e-6;
    pair.has_phase = 1;
    pair.phase_rad = -1.0;

    FullmagFemModalEigenRequest request = base_request();
    request.mfem_operator_enabled = 1;
    request.mfem_tangent_dof_count = 2;
    request.mfem_stiffness_matrix_row_major = stiffness_matrix_row_major;
    request.mfem_gyrotropic_matrix_row_major = gyrotropic_mass_row_major;
    request.operator_request.include_demag = 1;
    request.operator_request.demag_realization = "floquet_airbox";
    request.operator_request.operator_diagnostics_json =
        "{\"payload_kind\":\"bloch_floquet_tangent_operator\"}";
    request.operator_request.spin_wave_bc_kind = "floquet";
    request.has_floquet_k_vector = 1;
    request.floquet_k_vector_rad_per_m[0] = 1.0e6;
    request.mfem_floquet_periodic_pairs = &pair;
    request.mfem_floquet_periodic_pair_count = 1;
    request.dynamic_demag_k_tangent_matrix_row_major = dynamic_demag_k_row_major;
    request.dynamic_demag_k_tangent_matrix_value_count = 3;

    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "a dynamic demag matrix with a wrong extent must fail before solving");
    check(contains(result.diagnostics_json, "invalid_dynamic_demag_k_tangent_matrix"),
          "a malformed dynamic demag matrix must expose a stable validation reason");
    fullmag_fem_frequency_domain_result_destroy(&result);
}

void modal_poisson_airbox_tail_payload_resolves_augmented_gauge_schur_solver()
{
    constexpr double omega0 = 6.283185307179586476925286766559 * 2.0e9;
    const double a_qq[4] = {0.0, -omega0, omega0, 0.0};
    const double a_qphi[4] = {-1.5e8, 1.5e8, 0.0, 0.0};
    const double a_phiq[4] = {0.0, -1.0, 0.0, 1.0};
    const double a_phiphi[4] = {1.0, -1.0, -1.0, 1.0};
    const double b_qq[4] = {1.0, 0.0, 0.0, 1.0};
    const double weights[2] = {0.5, 0.5};
    const CsrOwned A_qq = dense_to_csr(2, 2, a_qq);
    const CsrOwned A_qphi = dense_to_csr(2, 2, a_qphi);
    const CsrOwned A_phiq = dense_to_csr(2, 2, a_phiq);
    const CsrOwned A_phiphi = dense_to_csr(2, 2, a_phiphi);
    const CsrOwned B_qq = dense_to_csr(2, 2, b_qq);

    FullmagFemModalEigenRequest request = base_request();
    const double gamma_k[3] = {0.0, 0.0, 0.0};
    request.operator_request.k_vector_rad_m = gamma_k;
    request.operator_request.k_vector_len = 3;
    request.operator_request.include_demag = 1;
    request.operator_request.demag_realization = "periodic_airbox_k0";
    request.operator_request.spin_wave_bc_kind = "floquet";
    request.target_kind = "nearest_frequency";
    request.target_frequency_hz = 2.0e9;
    request.frequency_min_hz = 1.0e9;
    request.frequency_max_hz = 3.0e9;
    request.residual_tolerance = 1.0e-10;
    request.poisson_airbox_block_enabled = 1;
    request.poisson_airbox_q_dof_count = 2;
    request.poisson_airbox_phi_dof_count = 2;
    request.poisson_airbox_a_qq_csr = A_qq.view();
    request.poisson_airbox_a_qphi_csr = A_qphi.view();
    request.poisson_airbox_a_phiq_csr = A_phiq.view();
    request.poisson_airbox_a_phiphi_csr = A_phiphi.view();
    request.poisson_airbox_b_qq_csr = B_qq.view();
    request.poisson_airbox_phi_mean_weights = weights;
    request.poisson_airbox_phi_mean_weights_count = 2;
    request.poisson_airbox_target_frequency_hz = 2.0e9;
    request.poisson_airbox_expected_reference_frequency_hz = 2.0119012110259213e9;
    request.poisson_airbox_periodic_mesh_certificate_schema = "periodic_mesh_certificate.v5";
    request.poisson_airbox_magnetic_pair_count = 1;
    request.poisson_airbox_airbox_pair_count = 1;
    request.poisson_airbox_outer_boundary_kind = "pure_neumann";
    request.poisson_airbox_robin_beta = 0.0;
    request.poisson_airbox_gauge_policy = "mean_zero_augmented";
    request.poisson_airbox_gauge_reason = "pure_neumann_nullspace";
    request.poisson_airbox_assembly_kind = "synthetic_algebraic_oracle";

    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
#if FULLMAG_FEM_WITH_SLEPC
    if (result.status != FULLMAG_FEM_FD_OK) {
        std::fprintf(
            stderr,
            "modal Poisson-airbox tail status=%d error=%s diagnostics=%s result=%s\n",
            static_cast<int>(result.status),
            result.error_message != nullptr ? result.error_message : "",
            result.diagnostics_json != nullptr ? result.diagnostics_json : "",
            result.result_json != nullptr ? result.result_json : "");
    }
    check(result.status == FULLMAG_FEM_FD_OK,
          "modal Poisson-airbox tail payload must solve through the certified Schur SLEPc lane");
    check(contains(result.diagnostics_json,
                   "\"solver_adapter\":\"k0_poisson_airbox_cpu_schur_slepc\""),
          "modal Poisson-airbox tail diagnostics name the resolved Schur adapter");
    check(contains(result.diagnostics_json, "\"k_vector_len\":3") &&
              contains(result.diagnostics_json, "\"k_vector_rad_m\":[0,0,0]"),
          "K0 special adapter diagnostics preserve the explicitly requested Gamma vector");
    check(contains(result.result_json, "\"k_vector_len\":3") &&
              contains(result.result_json, "\"k_vector_rad_m\":[0,0,0]"),
          "K0 special adapter result preserves the explicitly requested Gamma vector");
    check(contains(result.diagnostics_json, "\"demag_kind\":\"periodic_airbox_k0\""),
          "modal Poisson-airbox tail diagnostics preserve periodic_airbox_k0");
    check(contains(result.diagnostics_json, "\"gauge_policy\":\"mean_zero_augmented\""),
          "modal Poisson-airbox tail diagnostics preserve mean-zero gauge");
    check(contains(result.result_json,
                   "\"requested_solver_adapter\":\"k0_poisson_airbox_cpu_full_coupled_slepc\""),
          "modal Poisson-airbox tail result preserves the requested full-coupled adapter");
    check(contains(result.result_json,
                   "\"solver_adapter\":\"k0_poisson_airbox_cpu_schur_slepc\""),
          "modal Poisson-airbox tail result names the resolved Schur adapter");
    check(contains(result.result_json, "\"demag_kind\":\"periodic_airbox_k0\""),
          "modal Poisson-airbox tail result preserves periodic_airbox_k0");
    check(contains(result.result_json, "\"phi_dof_count\":2"),
          "modal Poisson-airbox tail result reports phi DOF count");
    check(contains(result.result_json, "\"augmented_phi_dof_count\":3"),
          "modal Poisson-airbox tail result reports augmented phi DOF count");
    check(contains(result.result_json, "\"poisson_constraint_relative_residual\""),
          "modal Poisson-airbox tail result reports Poisson residual");
    check(contains(result.result_json, "\"periodic_mesh_certificate\""),
          "modal Poisson-airbox tail result reports periodic mesh certificate metadata");
    check(contains(result.result_json, "\"magnetic_pair_count\":1"),
          "modal Poisson-airbox tail result reports magnetic pair count");
    check(contains(result.result_json, "\"airbox_pair_count\":1"),
          "modal Poisson-airbox tail result reports airbox pair count");
    check(contains(result.result_json,
                   "\"mode_vector_transport\":\"typed_abi_v18\"") &&
              contains(result.result_json, "\"q_layout\":\"block_component_node\"") &&
              contains(result.result_json, "\"phi_layout\":\"native_complex_dof\"") &&
              !contains(result.result_json, "\"mode_vector_real\":[") &&
              !contains(result.result_json, "\"mode_q_real\":[") &&
              !contains(result.result_json, "\"mode_q_imag\":[") &&
              !contains(result.result_json, "\"mode_phi_real\":[") &&
              !contains(result.result_json, "\"mode_phi_imag\":["),
          "modal Poisson-airbox CPU JSON publishes layout metadata without vector arrays");
    check(result.mode_count == 1, "modal Poisson-airbox ABI exposes one accepted mode");
    check(result.mode_lambda_count == result.mode_count,
          "modal Poisson-airbox ABI exposes one lambda per mode");
    check(result.mode_q_complex_count == result.mode_count * result.q_dof_count,
          "modal Poisson-airbox ABI exposes mode-major q vectors");
    check(result.mode_phi_complex_count == result.mode_count * result.phi_dof_count,
          "modal Poisson-airbox ABI exposes mode-major phi vectors");
    check(result.mode_residual_count == result.mode_count,
          "modal Poisson-airbox ABI exposes one residual per mode");
    check(contains(result.result_json, "\"mode_gauge_real\":") &&
              contains(result.result_json, "\"mode_gauge_imag\":"),
          "modal Poisson-airbox CPU metadata preserves augmented gauge coefficients");
    check(result.q_dof_count == 2 && result.phi_dof_count == 2 &&
              result.mode_cluster_id_count == 0,
          "modal Poisson-airbox CPU ABI reports exact q/phi widths and no fabricated clusters");
    check(result.mode_lambda != nullptr && result.mode_q_complex != nullptr &&
              result.mode_phi_complex != nullptr && result.mode_residuals != nullptr,
          "modal Poisson-airbox ABI owns all accepted-mode buffers");
    bool poisson_typed_values_finite = result.mode_lambda != nullptr &&
        result.mode_q_complex != nullptr && result.mode_phi_complex != nullptr &&
        result.mode_residuals != nullptr;
    if (poisson_typed_values_finite) {
        poisson_typed_values_finite =
            std::isfinite(result.mode_lambda[0].real) &&
            std::isfinite(result.mode_lambda[0].imag) &&
            std::isfinite(result.mode_residuals[0]) &&
            result.mode_residuals[0] >= 0.0;
    }
    for (std::uint64_t value_index = 0;
         poisson_typed_values_finite && value_index < result.mode_q_complex_count;
         ++value_index) {
        poisson_typed_values_finite = poisson_typed_values_finite &&
            std::isfinite(result.mode_q_complex[value_index].real) &&
            std::isfinite(result.mode_q_complex[value_index].imag);
    }
    for (std::uint64_t value_index = 0;
         poisson_typed_values_finite && value_index < result.mode_phi_complex_count;
         ++value_index) {
        poisson_typed_values_finite = poisson_typed_values_finite &&
            std::isfinite(result.mode_phi_complex[value_index].real) &&
            std::isfinite(result.mode_phi_complex[value_index].imag);
    }
    check(poisson_typed_values_finite,
          "modal Poisson-airbox typed lambda, q, phi, and residual remain finite");

    const double default_poisson_tolerance =
        fd::PoissonAirboxEigenBlockProblem{}.residual_tolerance;
    check(extract_json_number(
              result.diagnostics_json,
              "\"modal_original_unscaled_full_descriptor_threshold\":",
              "poisson_explicit_residual_threshold") == request.residual_tolerance,
          "the explicit Poisson residual policy reaches its original-descriptor acceptance threshold");
    struct PoissonResidualPolicyCase {
        const char *name;
        double requested_tolerance;
        int max_outer_iterations;
        int max_linear_iterations;
        double expected_tolerance;
    };
    const std::array<PoissonResidualPolicyCase, 4> policy_cases{{
        {"omitted_policy_abi_zero", FullmagFemModalEigenRequest{}.residual_tolerance,
         0, 0, default_poisson_tolerance},
        {"explicit_abi_zero", 0.0, 0, 0, default_poisson_tolerance},
        {"iteration_only_policy", 0.0, 64, 64, default_poisson_tolerance},
        {"explicit_nondefault_policy", 2.0 * default_poisson_tolerance,
         0, 0, 2.0 * default_poisson_tolerance},
    }};
    for (const auto &policy_case : policy_cases) {
        FullmagFemModalEigenRequest policy_request = request;
        policy_request.residual_tolerance = policy_case.requested_tolerance;
        policy_request.max_outer_iterations = policy_case.max_outer_iterations;
        policy_request.max_linear_iterations = policy_case.max_linear_iterations;
        FullmagFemFrequencyDomainResult policy_result =
            fullmag_fem_modal_eigen_solve(&policy_request);
        if (policy_result.status != FULLMAG_FEM_FD_OK) {
            std::fprintf(stderr,
                         "FAIL-DIAGNOSTICS: Poisson residual policy case=%s status=%d error=%.512s diagnostics=%.16384s\n",
                         policy_case.name, static_cast<int>(policy_result.status),
                         policy_result.error_message != nullptr ? policy_result.error_message : "null",
                         policy_result.diagnostics_json != nullptr ? policy_result.diagnostics_json : "null");
        }
        check(policy_result.status == FULLMAG_FEM_FD_OK && policy_result.mode_count == 1u &&
                  policy_result.mode_residuals != nullptr &&
                  std::isfinite(policy_result.mode_residuals[0]) &&
                  policy_result.mode_residuals[0] <= policy_case.expected_tolerance,
              "Poisson C ABI default and explicit residual policies retain certified accepted modes");
        check(extract_json_number(
                  policy_result.diagnostics_json,
                  "\"modal_original_unscaled_full_descriptor_threshold\":",
                  policy_case.name) == policy_case.expected_tolerance,
              "Poisson C ABI resolves only zero to the existing default and preserves explicit tolerance");
        check(policy_request.residual_tolerance == policy_case.requested_tolerance,
              "Poisson default resolution preserves the public request's zero sentinel");
        fullmag_fem_frequency_domain_result_destroy(&policy_result);
    }
    for (const double invalid_tolerance : {
             -default_poisson_tolerance, std::numeric_limits<double>::quiet_NaN(),
             std::numeric_limits<double>::infinity()}) {
        FullmagFemModalEigenRequest invalid_request = request;
        invalid_request.residual_tolerance = invalid_tolerance;
        FullmagFemFrequencyDomainResult invalid_result =
            fullmag_fem_modal_eigen_solve(&invalid_request);
        check(invalid_result.status == FULLMAG_FEM_FD_VALIDATION_ERROR &&
                  contains(invalid_result.diagnostics_json,
                           "poisson_airbox_eigen_invalid_tolerance_or_frequency") &&
                  invalid_result.mode_count == 0u,
              "Poisson C ABI rejects explicit negative and nonfinite tolerances without default normalization");
        fullmag_fem_frequency_domain_result_destroy(&invalid_result);
    }
#else
    check(result.status == FULLMAG_FEM_FD_UNAVAILABLE,
          "modal Poisson-airbox tail payload must require SLEPc when unavailable");
#endif
    fullmag_fem_frequency_domain_result_destroy(&result);
    check(result.mode_q_complex == nullptr && result.mode_phi_complex == nullptr &&
              result.mode_count == 0 && result.mode_q_complex_count == 0,
          "modal Poisson-airbox C ABI destroy releases and clears typed buffers");
}

void modal_poisson_airbox_tail_shift_invert_action_writes_artifact()
{
    constexpr double omega0 = 6.283185307179586476925286766559 * 2.0e9;
    const double a_qq[4] = {0.0, -omega0, omega0, 0.0};
    const double a_qphi[4] = {-1.5e8, 1.5e8, 0.0, 0.0};
    const double a_phiq[4] = {0.0, -1.0, 0.0, 1.0};
    const double a_phiphi[4] = {1.0, -1.0, -1.0, 1.0};
    const double b_qq[4] = {1.0, 0.0, 0.0, 1.0};
    const double weights[2] = {0.5, 0.5};
    const CsrOwned A_qq = dense_to_csr(2, 2, a_qq);
    const CsrOwned A_qphi = dense_to_csr(2, 2, a_qphi);
    const CsrOwned A_phiq = dense_to_csr(2, 2, a_phiq);
    const CsrOwned A_phiphi = dense_to_csr(2, 2, a_phiphi);
    const CsrOwned B_qq = dense_to_csr(2, 2, b_qq);
    const double v_re[2] = {1.0, -0.5};
    const double v_im[2] = {0.25, 0.75};

    const std::filesystem::path output_dir =
        std::filesystem::temp_directory_path() /
        "fullmag-pa-g3d-modal-cabi-shift-invert-action";
    std::filesystem::remove_all(output_dir);
    std::filesystem::create_directories(output_dir);
    const std::string output_dir_string = output_dir.string();

    FullmagFemModalEigenRequest request = base_request();
    request.operator_request.include_demag = 1;
    request.operator_request.demag_realization = "periodic_airbox_k0";
    request.operator_request.spin_wave_bc_kind = "floquet";
    request.target_kind = "nearest_frequency";
    request.target_frequency_hz = 2.0e9;
    request.residual_tolerance = 1.0e-10;
    request.output_directory = output_dir_string.c_str();
    request.write_partial_artifacts = 1;
    request.poisson_airbox_block_enabled = 1;
    request.poisson_airbox_q_dof_count = 2;
    request.poisson_airbox_phi_dof_count = 2;
    request.poisson_airbox_a_qq_csr = A_qq.view();
    request.poisson_airbox_a_qphi_csr = A_qphi.view();
    request.poisson_airbox_a_phiq_csr = A_phiq.view();
    request.poisson_airbox_a_phiphi_csr = A_phiphi.view();
    request.poisson_airbox_b_qq_csr = B_qq.view();
    request.poisson_airbox_phi_mean_weights = weights;
    request.poisson_airbox_phi_mean_weights_count = 2;
    request.poisson_airbox_target_frequency_hz = 2.0e9;
    request.poisson_airbox_expected_reference_frequency_hz = 2.0119012110259213e9;
    request.poisson_airbox_periodic_mesh_certificate_schema = "periodic_mesh_certificate.v5";
    request.poisson_airbox_magnetic_pair_count = 1;
    request.poisson_airbox_airbox_pair_count = 1;
    request.poisson_airbox_outer_boundary_kind = "pure_neumann";
    request.poisson_airbox_robin_beta = 0.0;
    request.poisson_airbox_gauge_policy = "mean_zero_augmented";
    request.poisson_airbox_gauge_reason = "pure_neumann_nullspace";
    request.poisson_airbox_assembly_kind = "synthetic_algebraic_oracle";
    request.poisson_airbox_shift_invert_action_enabled = 1;
    request.poisson_airbox_shift_sigma_real = 0.0;
    request.poisson_airbox_shift_sigma_imag = 6.283185307179586476925286766559 * 1.25e9;
    request.poisson_airbox_shift_action_vector_real = v_re;
    request.poisson_airbox_shift_action_vector_imag = v_im;
    request.poisson_airbox_shift_action_vector_count = 2;

    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
    check(result.status == FULLMAG_FEM_FD_OK,
          "the Poisson-airbox CPU reference shift-invert action must solve without SLEPc");
    check(contains(result.artifact_manifest_path,
                   "poisson_airbox_modal_shift_invert_action.v1.json"),
          "modal C ABI result must point at the shift-invert action artifact");
    check(contains(result.result_json, "\"operator_family\":\"full_modal_shift_invert\""),
          "modal C ABI result must identify full modal shift-invert");
    const std::filesystem::path artifact_path =
        output_dir / "eigen" / "diagnostics" /
        "poisson_airbox_modal_shift_invert_action.v1.json";
    const std::string artifact = read_text(artifact_path);
    check(artifact.find("\"schema_version\":\"poisson_airbox_modal_shift_invert_action.v1\"") !=
              std::string::npos,
          "modal C ABI action artifact must expose schema version");
    check(artifact.find("\"full_modal_shift_invert_claim\":true") !=
              std::string::npos,
          "modal C ABI action artifact must claim true modal shift-invert");
    fullmag_fem_frequency_domain_result_destroy(&result);
}

void modal_poisson_airbox_tail_gpu_shift_invert_action_writes_artifact()
{
    constexpr double omega0 = 6.283185307179586476925286766559 * 2.0e9;
    const double a_qq[4] = {0.0, -omega0, omega0, 0.0};
    const double a_qphi[4] = {-1.5e8, 1.5e8, 0.0, 0.0};
    const double a_phiq[4] = {0.0, -1.0, 0.0, 1.0};
    const double a_phiphi[4] = {1.0, -1.0, -1.0, 1.0};
    const double b_qq[4] = {1.0, 0.0, 0.0, 1.0};
    const double weights[2] = {0.5, 0.5};
    const CsrOwned A_qq = dense_to_csr(2, 2, a_qq);
    const CsrOwned A_qphi = dense_to_csr(2, 2, a_qphi);
    const CsrOwned A_phiq = dense_to_csr(2, 2, a_phiq);
    const CsrOwned A_phiphi = dense_to_csr(2, 2, a_phiphi);
    const CsrOwned B_qq = dense_to_csr(2, 2, b_qq);
    const double v_re[2] = {1.0, -0.5};
    const double v_im[2] = {0.25, 0.75};

    const std::filesystem::path output_dir =
        std::filesystem::temp_directory_path() /
        "fullmag-pa-g3g-modal-cabi-gpu-shift-invert-action";
    std::filesystem::remove_all(output_dir);
    std::filesystem::create_directories(output_dir);
    const std::string output_dir_string = output_dir.string();

    FullmagFemModalEigenRequest request = base_request();
    request.operator_request.include_demag = 1;
    request.operator_request.demag_realization = "periodic_airbox_k0";
    request.operator_request.spin_wave_bc_kind = "floquet";
    request.target_kind = "nearest_frequency";
    request.target_frequency_hz = 2.0e9;
    request.residual_tolerance = 1.0e-10;
    request.output_directory = output_dir_string.c_str();
    request.write_partial_artifacts = 1;
    request.poisson_airbox_block_enabled = 1;
    request.poisson_airbox_q_dof_count = 2;
    request.poisson_airbox_phi_dof_count = 2;
    request.poisson_airbox_a_qq_csr = A_qq.view();
    request.poisson_airbox_a_qphi_csr = A_qphi.view();
    request.poisson_airbox_a_phiq_csr = A_phiq.view();
    request.poisson_airbox_a_phiphi_csr = A_phiphi.view();
    request.poisson_airbox_b_qq_csr = B_qq.view();
    request.poisson_airbox_phi_mean_weights = weights;
    request.poisson_airbox_phi_mean_weights_count = 2;
    request.poisson_airbox_target_frequency_hz = 2.0e9;
    request.poisson_airbox_expected_reference_frequency_hz = 2.0119012110259213e9;
    request.poisson_airbox_periodic_mesh_certificate_schema = "periodic_mesh_certificate.v5";
    request.poisson_airbox_magnetic_pair_count = 1;
    request.poisson_airbox_airbox_pair_count = 1;
    request.poisson_airbox_outer_boundary_kind = "pure_neumann";
    request.poisson_airbox_robin_beta = 0.0;
    request.poisson_airbox_gauge_policy = "mean_zero_augmented";
    request.poisson_airbox_gauge_reason = "pure_neumann_nullspace";
    request.poisson_airbox_assembly_kind = "synthetic_algebraic_oracle";
    request.poisson_airbox_shift_invert_action_enabled = 1;
    request.poisson_airbox_shift_invert_action_device = 1;
    request.poisson_airbox_shift_sigma_real = 0.0;
    request.poisson_airbox_shift_sigma_imag = 6.283185307179586476925286766559 * 1.25e9;
    request.poisson_airbox_shift_action_vector_real = v_re;
    request.poisson_airbox_shift_action_vector_imag = v_im;
    request.poisson_airbox_shift_action_vector_count = 2;

    FullmagFemFrequencyDomainResult result = fullmag_fem_modal_eigen_solve(&request);
#if FULLMAG_HAS_CUDA_RUNTIME
    check(result.status == FULLMAG_FEM_FD_OK,
          "modal C ABI Poisson-airbox GPU shift-invert action must solve when CUDA is enabled");
    check(contains(result.artifact_manifest_path,
                   "gpu_modal_shift_invert_action.v1.json"),
          "modal C ABI result must point at the GPU shift-invert action artifact");
    check(contains(result.result_json,
                   "\"solver_adapter\":\"gpu_device_dense_modal_shift_invert_action_contract\""),
          "modal C ABI GPU action result must identify the GPU hidden action adapter");
    check(contains(result.result_json,
                   "\"execution_lane\":\"gpu_operator_host_modal_eigen_compatibility\""),
          "modal C ABI GPU action result must identify the hidden GPU-G4 compatibility lane");
    check(contains(result.result_json, "\"frequency_response_proxy\":false"),
          "modal C ABI GPU action result must reject frequency-response proxy semantics");
    const std::filesystem::path artifact_path =
        output_dir / "eigen" / "diagnostics" /
        "gpu_modal_shift_invert_action.v1.json";
    const std::string artifact = read_text(artifact_path);
    check(artifact.find("\"schema_version\":\"gpu_modal_shift_invert_action.v1\"") !=
              std::string::npos,
          "modal C ABI GPU action artifact must expose schema version");
    check(artifact.find("\"rhs_family\":\"modal_mass_times_vector\"") !=
              std::string::npos,
          "modal C ABI GPU action artifact must identify Bv RHS semantics");
    check(artifact.find("\"execution_lane\":\"gpu_operator_host_modal_eigen_compatibility\"") !=
              std::string::npos,
          "modal C ABI GPU action artifact must identify the hidden GPU-G4 compatibility lane");
    check(artifact.find("\"frequency_response_proxy\":false") !=
              std::string::npos,
          "modal C ABI GPU action artifact must reject frequency-response proxy semantics");
#else
    check(result.status == FULLMAG_FEM_FD_UNAVAILABLE,
          "modal C ABI Poisson-airbox GPU shift-invert action must require CUDA when unavailable");
#endif
    fullmag_fem_frequency_domain_result_destroy(&result);
}

void modal_poisson_iteration_policy_preserves_lane_defaults()
{
    for (const auto target : {fd::ModalExecutionTarget::auto_select,
             fd::ModalExecutionTarget::production_cpu, fd::ModalExecutionTarget::production_gpu}) {
        fd::ModalEigenRequest request{};
        request.execution_target = target;
        const bool gpu = target == fd::ModalExecutionTarget::production_gpu;
        fd::PoissonAirboxEigenBlockProblem problem{};
        const auto default_outer = problem.max_outer_iterations;
        const auto default_linear = problem.max_linear_iterations;
        check(fd::apply_poisson_airbox_iteration_policy(problem, request) &&
                  problem.max_outer_iterations == (gpu ? default_outer : 0u) &&
                  problem.max_linear_iterations == (gpu ? default_linear : 0u),
              "omitted GPU budgets preserve native defaults while CPU retains PETSc sentinels");
        for (const auto budgets : {std::array<int, 2>{97, 211},
                 std::array<int, 2>{0, 211}, std::array<int, 2>{97, 0}}) {
            problem = fd::PoissonAirboxEigenBlockProblem{};
            request.max_outer_iterations = budgets[0];
            request.max_linear_iterations = budgets[1];
            check(fd::apply_poisson_airbox_iteration_policy(problem, request) &&
                      problem.max_outer_iterations == (gpu && budgets[0] == 0
                          ? default_outer : static_cast<std::uint32_t>(budgets[0])) &&
                      problem.max_linear_iterations == (gpu && budgets[1] == 0
                          ? default_linear : static_cast<std::uint32_t>(budgets[1])),
                  "explicit and partial budgets preserve authored values independently");
        }
        for (const auto budgets : {std::array<int, 2>{-1, 211},
                 std::array<int, 2>{97, -1},
                 std::array<int, 2>{std::numeric_limits<int>::min(), 0}}) {
            problem = fd::PoissonAirboxEigenBlockProblem{};
            request.max_outer_iterations = budgets[0];
            request.max_linear_iterations = budgets[1];
            check(!fd::apply_poisson_airbox_iteration_policy(problem, request) &&
                      problem.max_outer_iterations == default_outer &&
                      problem.max_linear_iterations == default_linear,
                  "invalid signed policy fails atomically before unsigned conversion");
            FullmagFemModalEigenRequest abi_request = base_request();
            abi_request.execution_target = static_cast<fullmag_fem_modal_execution_target>(target);
            abi_request.poisson_airbox_block_enabled = 1;
            abi_request.max_outer_iterations = budgets[0];
            abi_request.max_linear_iterations = budgets[1];
            FullmagFemFrequencyDomainResultV20 envelope{};
            envelope.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_RESULT_V20_ABI_VERSION;
            envelope.struct_size = sizeof(envelope);
            check(fullmag_fem_modal_eigen_solve_v20(&abi_request, &envelope) == FULLMAG_FEM_OK,
                  "caller-sized v20 envelope admits all requested targets before budget validation");
            const auto &result = envelope.scientific_result_v18;
            if (result.status != FULLMAG_FEM_FD_VALIDATION_ERROR ||
                !contains(result.diagnostics_json, "poisson_airbox_iteration_budget_invalid")) {
                std::fprintf(stderr,
                    "FAIL-DIAGNOSTICS: Poisson budget target=%u outer=%d linear=%d status=%d error=%.512s diagnostics=%.4096s\n",
                    static_cast<unsigned>(target), budgets[0], budgets[1], static_cast<int>(result.status),
                    result.error_message != nullptr ? result.error_message : "null",
                    result.diagnostics_json != nullptr ? result.diagnostics_json : "null");
            }
            check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR && result.mode_count == 0u &&
                      contains(result.diagnostics_json, "poisson_airbox_iteration_budget_invalid"),
                  "actual C ABI rejects negative budgets before device or matrix admission");
            fullmag_fem_frequency_domain_result_v20_destroy(&envelope);
        }
    }
    std::printf("PASS: modal_poisson_iteration_policy_preserves_lane_defaults\n");
}

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
struct ControlledRecoveryBreakdownTrigger {
    fd::detail::FloquetShiftedKspTrueConvergenceContext *true_context = nullptr;
    bool injected = false;
    bool candidate_provenance_valid = false;
    std::uint64_t attempt_id = 0;
    std::uint64_t callback_ordinal = 0;
    PetscInt iteration = -1;
    PetscReal rhs_norm = std::numeric_limits<PetscReal>::quiet_NaN();
    PetscReal residual_norm = std::numeric_limits<PetscReal>::quiet_NaN();
    PetscReal threshold = std::numeric_limits<PetscReal>::quiet_NaN();
    PetscReal test_default_rtol = 0.5;

    struct CallbackObservation {
        bool available = false;
        PetscInt iteration = -1;
        PetscReal recursive_residual_norm = std::numeric_limits<PetscReal>::quiet_NaN();
        PetscErrorCode tolerance_read_error = PETSC_SUCCESS;
        PetscErrorCode temporary_tolerance_error = PETSC_SUCCESS;
        PetscErrorCode callback_error = PETSC_SUCCESS;
        PetscErrorCode tolerance_restore_error = PETSC_SUCCESS;
        PetscErrorCode restored_tolerance_read_error = PETSC_SUCCESS;
        PetscReal ksp_rtol_before = std::numeric_limits<PetscReal>::quiet_NaN();
        PetscReal ksp_atol_before = std::numeric_limits<PetscReal>::quiet_NaN();
        PetscReal ksp_dtol_before = std::numeric_limits<PetscReal>::quiet_NaN();
        PetscInt ksp_max_iterations_before = -1;
        PetscReal ksp_rtol_after = std::numeric_limits<PetscReal>::quiet_NaN();
        PetscReal ksp_atol_after = std::numeric_limits<PetscReal>::quiet_NaN();
        PetscReal ksp_dtol_after = std::numeric_limits<PetscReal>::quiet_NaN();
        PetscInt ksp_max_iterations_after = -1;
        PetscReal true_gate_rtol = std::numeric_limits<PetscReal>::quiet_NaN();
        PetscReal true_gate_atol = std::numeric_limits<PetscReal>::quiet_NaN();
        bool callback_reason_available = false;
        int callback_reason = 0;
        std::uint64_t callback_ordinal = 0;
        std::uint64_t inner_attempt_id = 0;
        bool default_reason_available = false;
        int default_reason = 0;
        bool true_probe_available = false;
        bool true_probe_default_reason_available = false;
        int true_probe_default_reason = 0;
        bool true_probe_gate_reason_available = false;
        int true_probe_gate_reason = 0;
        PetscInt true_probe_iteration = -1;
        std::uint64_t true_probe_callback_ordinal = 0;
        bool owned_probe_available = false;
        std::uint64_t owned_probe_attempt_id = 0;
        std::uint64_t owned_probe_callback_ordinal = 0;
        PetscInt owned_probe_iteration = -1;
        PetscReal true_rhs_norm = std::numeric_limits<PetscReal>::quiet_NaN();
        PetscReal true_residual_norm = std::numeric_limits<PetscReal>::quiet_NaN();
        PetscReal true_threshold = std::numeric_limits<PetscReal>::quiet_NaN();
    } last_observation{}, injection_observation{};
};

thread_local ControlledRecoveryBreakdownTrigger *g_controlled_recovery_breakdown = nullptr;

PetscErrorCode controlled_recovery_breakdown_convergence_test(
    KSP ksp,
    PetscInt iteration,
    PetscReal recursive_residual_norm,
    KSPConvergedReason *reason,
    void *raw_context)
{
    auto *trigger = g_controlled_recovery_breakdown;
    auto *context =
        static_cast<fd::detail::FloquetShiftedKspTrueConvergenceContext *>(raw_context);
    if (trigger == nullptr || context == nullptr || trigger->true_context != context) {
        return fd::detail::floquet_shifted_true_convergence_test(
            ksp, iteration, recursive_residual_norm, reason, raw_context);
    }

    auto &observation = trigger->last_observation;
    observation = ControlledRecoveryBreakdownTrigger::CallbackObservation{};
    observation.available = true;
    observation.iteration = iteration;
    observation.recursive_residual_norm = recursive_residual_norm;

    const PetscErrorCode tolerance_read_error = KSPGetTolerances(
        ksp,
        &observation.ksp_rtol_before,
        &observation.ksp_atol_before,
        &observation.ksp_dtol_before,
        &observation.ksp_max_iterations_before);
    observation.tolerance_read_error = tolerance_read_error;
    if (tolerance_read_error != PETSC_SUCCESS) {
        return tolerance_read_error;
    }

    // Test-only provisional convergence criterion: the actual KSP candidate
    // and production true-residual gate remain untouched. PETSc's default
    // convergence test sees this temporary rtol; the saved KSP tolerance
    // values are restored before this wrapper returns on every callback path.
    const bool apply_loose_default = !trigger->injected;
    if (apply_loose_default) {
        observation.temporary_tolerance_error = KSPSetTolerances(
            ksp,
            trigger->test_default_rtol,
            PETSC_CURRENT,
            PETSC_CURRENT,
            PETSC_CURRENT);
    }
    PetscErrorCode callback_error = observation.temporary_tolerance_error;
    if (callback_error == PETSC_SUCCESS) {
        callback_error = fd::detail::floquet_shifted_true_convergence_test(
            ksp, iteration, recursive_residual_norm, reason, raw_context);
    }
    observation.callback_error = callback_error;

    if (apply_loose_default) {
        observation.tolerance_restore_error = KSPSetTolerances(
            ksp,
            observation.ksp_rtol_before,
            observation.ksp_atol_before,
            observation.ksp_dtol_before,
            observation.ksp_max_iterations_before);
    }
    observation.restored_tolerance_read_error = KSPGetTolerances(
        ksp,
        &observation.ksp_rtol_after,
        &observation.ksp_atol_after,
        &observation.ksp_dtol_after,
        &observation.ksp_max_iterations_after);

    observation.true_gate_rtol = context->rtol;
    observation.true_gate_atol = context->atol;
    observation.callback_reason_available = reason != nullptr;
    observation.callback_reason = reason == nullptr ? 0 : static_cast<int>(*reason);
    observation.callback_ordinal = context->callback_count;
    observation.inner_attempt_id = context->current_inner_attempt_id;
    observation.default_reason_available = context->last_default_reason_available;
    observation.default_reason = context->last_default_reason;
    observation.true_probe_available = context->last_true_probe_available;
    observation.true_probe_default_reason_available =
        context->last_true_probe_default_reason_available;
    observation.true_probe_default_reason = context->last_true_probe_default_reason;
    observation.true_probe_gate_reason_available =
        context->last_true_probe_reason_after_gate_available;
    observation.true_probe_gate_reason = context->last_true_probe_reason_after_gate;
    observation.true_probe_iteration = context->last_true_probe_iteration;
    observation.true_probe_callback_ordinal = context->last_true_probe_callback_ordinal;
    observation.owned_probe_available = context->owned_true_probe_solution_available;
    observation.owned_probe_attempt_id = context->owned_true_probe_attempt_id;
    observation.owned_probe_callback_ordinal =
        context->owned_true_probe_callback_ordinal;
    observation.owned_probe_iteration = context->owned_true_probe_iteration;
    observation.true_rhs_norm = context->last_true_rhs_norm;
    observation.true_residual_norm = context->last_true_residual_norm;
    observation.true_threshold = context->last_true_residual_threshold;

    // Preserve the callback failure as primary while still attempting to
    // restore the saved settings. A failed restoration is itself a test error.
    if (callback_error != PETSC_SUCCESS) {
        return callback_error;
    }
    if (observation.tolerance_restore_error != PETSC_SUCCESS) {
        return observation.tolerance_restore_error;
    }
    if (observation.restored_tolerance_read_error != PETSC_SUCCESS) {
        return observation.restored_tolerance_read_error;
    }
    if (trigger->injected || reason == nullptr) {
        return PETSC_SUCCESS;
    }

    const bool current_measured_progress =
        iteration > 0 && *reason == KSP_CONVERGED_ITERATING &&
        context->last_true_probe_available &&
        context->last_true_probe_default_reason_available &&
        context->last_true_probe_default_reason > 0 &&
        context->last_true_probe_reason_after_gate_available &&
        context->last_true_probe_reason_after_gate == KSP_CONVERGED_ITERATING &&
        context->last_true_probe_iteration == iteration &&
        context->owned_true_probe_solution_available &&
        context->owned_true_probe_attempt_id == context->current_inner_attempt_id &&
        context->owned_true_probe_callback_ordinal == context->callback_count &&
        context->last_true_probe_callback_ordinal == context->callback_count &&
        context->last_true_solution_norm_available &&
        std::isfinite(static_cast<double>(context->last_true_rhs_norm)) &&
        std::isfinite(static_cast<double>(context->last_true_residual_norm)) &&
        std::isfinite(static_cast<double>(context->last_true_residual_threshold)) &&
        context->last_true_residual_norm >
            context->last_true_residual_threshold &&
        context->last_true_residual_norm < context->last_true_rhs_norm;
    if (!current_measured_progress) {
        return PETSC_SUCCESS;
    }

    trigger->injection_observation = observation;
    trigger->attempt_id = context->owned_true_probe_attempt_id;
    trigger->callback_ordinal = context->owned_true_probe_callback_ordinal;
    trigger->iteration = context->owned_true_probe_iteration;
    trigger->rhs_norm = context->last_true_rhs_norm;
    trigger->residual_norm = context->last_true_residual_norm;
    trigger->threshold = context->last_true_residual_threshold;
    trigger->candidate_provenance_valid =
        trigger->attempt_id == context->current_inner_attempt_id &&
        trigger->callback_ordinal == context->callback_count &&
        trigger->iteration == iteration &&
        trigger->residual_norm > trigger->threshold &&
        trigger->residual_norm < trigger->rhs_norm;
    trigger->injected = true;
    *reason = KSP_DIVERGED_BREAKDOWN;
    return PETSC_SUCCESS;
}

struct AlgebraicCertifiedRecoveryFixture {
    Mat operator_matrix = nullptr;
    Mat preconditioner_matrix = nullptr;
    KSP inner = nullptr;
    KSP outer = nullptr;
    Vec rhs = nullptr;
    Vec solution = nullptr;
    std::unique_ptr<fd::detail::FloquetShiftedKspTrueConvergenceContext> true_context{};
    fd::detail::FloquetShiftedKspCertifiedRecoveryContext *owner = nullptr;
};

void initialize_algebraic_certified_recovery_fixture(
    AlgebraicCertifiedRecoveryFixture &fixture,
    PetscInt budget,
    PetscReal absolute_tolerance = 0.0)
{
    // Algebraic contract only: diagonal A is nonsingular, P=I is approximate,
    // and b=(1,1,1,1) needs more than one GMRES direction. No physical fixture
    // or production solver policy is changed by these local test settings.
    check(MatCreateSeqAIJ(PETSC_COMM_SELF, 4, 4, 1, nullptr,
                         &fixture.operator_matrix) == PETSC_SUCCESS &&
              MatCreateSeqAIJ(PETSC_COMM_SELF, 4, 4, 1, nullptr,
                             &fixture.preconditioner_matrix) == PETSC_SUCCESS,
          "create the algebraic A and identity preconditioner matrices");
    for (PetscInt row = 0; row < 4; ++row) {
        check(MatSetValue(fixture.operator_matrix, row, row,
                          static_cast<PetscScalar>(row + 1), INSERT_VALUES) == PETSC_SUCCESS &&
                  MatSetValue(fixture.preconditioner_matrix, row, row,
                              static_cast<PetscScalar>(1), INSERT_VALUES) == PETSC_SUCCESS,
              "populate nonsingular diagonal A and identity P");
    }
    for (Mat matrix : {fixture.operator_matrix, fixture.preconditioner_matrix}) {
        check(MatAssemblyBegin(matrix, MAT_FINAL_ASSEMBLY) == PETSC_SUCCESS &&
                  MatAssemblyEnd(matrix, MAT_FINAL_ASSEMBLY) == PETSC_SUCCESS,
              "assemble the algebraic matrices");
    }
    PC inner_pc = nullptr;
    check(KSPCreate(PETSC_COMM_SELF, &fixture.inner) == PETSC_SUCCESS &&
              KSPSetType(fixture.inner, KSPGMRES) == PETSC_SUCCESS &&
              KSPSetOperators(fixture.inner, fixture.operator_matrix,
                              fixture.preconditioner_matrix) == PETSC_SUCCESS &&
              KSPSetPCSide(fixture.inner, PC_RIGHT) == PETSC_SUCCESS &&
              KSPSetNormType(fixture.inner, KSP_NORM_UNPRECONDITIONED) == PETSC_SUCCESS &&
              KSPGMRESSetRestart(fixture.inner, 4) == PETSC_SUCCESS &&
              KSPGetPC(fixture.inner, &inner_pc) == PETSC_SUCCESS &&
              PCSetType(inner_pc, PCLU) == PETSC_SUCCESS &&
              KSPSetTolerances(fixture.inner, 1.0e-12, absolute_tolerance, PETSC_DEFAULT,
                               budget) == PETSC_SUCCESS &&
              KSPSetUp(fixture.inner) == PETSC_SUCCESS,
          "configure the separate algebraic GMRES with the original bounded budget");
    fd::detail::FloquetShiftedKspTrueConvergenceContext *raw_context = nullptr;
    check(fd::detail::create_floquet_shifted_ksp_true_convergence_context(
              fixture.inner, &raw_context) == PETSC_SUCCESS && raw_context != nullptr,
          "create the real production true-convergence callback context");
    fixture.true_context.reset(raw_context);
    check(KSPSetConvergenceTest(
              fixture.inner, (g_controlled_recovery_breakdown == nullptr
                   ? fd::detail::floquet_shifted_true_convergence_test
                   : controlled_recovery_breakdown_convergence_test),
              raw_context, fd::detail::destroy_floquet_shifted_ksp_true_convergence_context) == PETSC_SUCCESS,
          "install the production true-residual gate on the inner engine");
    PC outer_pc = nullptr;
    check(KSPCreate(PETSC_COMM_SELF, &fixture.outer) == PETSC_SUCCESS &&
              KSPSetType(fixture.outer, KSPPREONLY) == PETSC_SUCCESS &&
              KSPSetNormType(fixture.outer, KSP_NORM_NONE) == PETSC_SUCCESS &&
              KSPSetOperators(fixture.outer, fixture.operator_matrix,
                              fixture.preconditioner_matrix) == PETSC_SUCCESS &&
              KSPGetPC(fixture.outer, &outer_pc) == PETSC_SUCCESS &&
              PCSetType(outer_pc, PCSHELL) == PETSC_SUCCESS &&
              fd::detail::create_floquet_shifted_ksp_certified_recovery_shell(
                  outer_pc, fixture.inner, raw_context, &fixture.owner) == PETSC_SUCCESS &&
              KSPSetUp(fixture.outer) == PETSC_SUCCESS &&
              VecCreateSeq(PETSC_COMM_SELF, 4, &fixture.rhs) == PETSC_SUCCESS &&
              VecDuplicate(fixture.rhs, &fixture.solution) == PETSC_SUCCESS &&
              VecSet(fixture.rhs, static_cast<PetscScalar>(1)) == PETSC_SUCCESS,
          "configure the public PREONLY/PCSHELL transport and RHS");
}

void modal_certified_recovery_exhausted_budget_contract()
{
    std::lock_guard<std::mutex> lock(fullmag::fem::runtime::petsc_slepc_process_mutex());
    check(PetscInitializeNoArguments() == PETSC_SUCCESS &&
              PetscPushErrorHandler(PetscReturnErrorHandler, nullptr) == PETSC_SUCCESS,
          "initialize the isolated algebraic budget process");
    AlgebraicCertifiedRecoveryFixture fixture{};
    initialize_algebraic_certified_recovery_fixture(fixture, 1);
    const PetscErrorCode solve_error = KSPSolve(fixture.outer, fixture.rhs, fixture.solution);
    // Cached values only after the failed outer call. This selector deliberately
    // makes no claim about teardown of a partially unwound PETSc solve graph.
    const auto *snapshot = fd::detail::floquet_shifted_ksp_certified_recovery_snapshot(fixture.owner);
    check(solve_error == PETSC_ERR_NOT_CONVERGED && snapshot != nullptr &&
              !snapshot->unsafe && !snapshot->last_certified &&
              snapshot->certified_count == 0 && snapshot->failed_count == 1 &&
              snapshot->original_max_iterations == 1 &&
              snapshot->inner_attempt_count == 1 &&
              snapshot->last_cumulative_iterations == 1 &&
              snapshot->max_cumulative_iterations_per_solve == 1 &&
              snapshot->recovery_attempt_count == 0 &&
              snapshot->last_inner_reason_available &&
              snapshot->last_inner_reason == KSP_DIVERGED_ITS &&
              snapshot->threshold_available && snapshot->threshold == 2.0e-12 &&
              snapshot->final_residual_available &&
              snapshot->final_residual > snapshot->threshold,
          "budget exhaustion cannot grant a certificate, retry, or increase the original iteration budget");

    AlgebraicCertifiedRecoveryFixture candidate_fixture{};
    initialize_algebraic_certified_recovery_fixture(candidate_fixture, 8);
    auto *candidate_owner = candidate_fixture.owner;
    auto *candidate_true_context = candidate_fixture.true_context.get();
    const auto *candidate_snapshot =
        fd::detail::floquet_shifted_ksp_certified_recovery_snapshot(candidate_owner);
    const PetscInt indices[] = {0, 1, 2, 3};
    const PetscScalar approximate_values[] = {
        static_cast<PetscScalar>(0.5),
        static_cast<PetscScalar>(0.25),
        static_cast<PetscScalar>(1.0 / 6.0),
        static_cast<PetscScalar>(0.125),
    };
    check(candidate_true_context != nullptr &&
              candidate_true_context->owned_true_probe_solution != nullptr &&
              VecSet(candidate_fixture.rhs, static_cast<PetscScalar>(1)) == PETSC_SUCCESS &&
              VecSet(candidate_fixture.solution, static_cast<PetscScalar>(0)) == PETSC_SUCCESS &&
              VecSetValues(candidate_true_context->owned_true_probe_solution,
                           4, indices, approximate_values, INSERT_VALUES) == PETSC_SUCCESS &&
              VecAssemblyBegin(candidate_true_context->owned_true_probe_solution) == PETSC_SUCCESS &&
              VecAssemblyEnd(candidate_true_context->owned_true_probe_solution) == PETSC_SUCCESS,
          "prepare a terminal zero vector and an independently owned earlier Krylov candidate");
    PetscReal candidate_rhs_norm = 0.0;
    PetscReal committed_residual = PETSC_INFINITY;
    bool committed_residual_finite = false;
    check(VecNorm(candidate_fixture.rhs, NORM_2, &candidate_rhs_norm) == PETSC_SUCCESS &&
              fd::detail::floquet_recompute_certified_recovery_residual(
                  candidate_owner,
                  candidate_fixture.rhs,
                  candidate_fixture.solution,
                  &committed_residual,
                  &committed_residual_finite) == PETSC_SUCCESS &&
              committed_residual_finite && committed_residual == candidate_rhs_norm,
          "owner recomputation identifies the unchanged committed vector as no progress");
    PetscReal cached_solution_norm =
        std::numeric_limits<PetscReal>::quiet_NaN();
    check(VecNorm(candidate_true_context->owned_true_probe_solution,
                  NORM_2, &cached_solution_norm) == PETSC_SUCCESS,
          "measure the owned cache vector for controlled probe metadata");
    candidate_true_context->current_inner_attempt_id = 9;
    candidate_owner->snapshot.inner_attempt_count = 9;
    candidate_owner->snapshot.last_inner_reason_available = true;
    candidate_owner->snapshot.last_inner_reason = KSP_DIVERGED_BREAKDOWN;
    candidate_true_context->owned_true_probe_solution_available = true;
    candidate_true_context->owned_true_probe_attempt_id = 9;
    candidate_true_context->owned_true_probe_callback_ordinal = 26;
    candidate_true_context->owned_true_probe_iteration = 4;
    candidate_true_context->owned_true_probe_build_reason =
        KSP_CONVERGED_ITERATING;
    candidate_true_context->callback_count = 26;
    candidate_true_context->last_true_probe_available = true;
    candidate_true_context->last_true_probe_callback_ordinal = 26;
    candidate_true_context->last_true_probe_iteration = 4;
    candidate_true_context->last_true_build_reason_available = true;
    candidate_true_context->last_true_build_reason = KSP_CONVERGED_ITERATING;
    candidate_true_context->last_true_probe_default_reason_available = true;
    candidate_true_context->last_true_probe_default_reason = KSP_CONVERGED_RTOL;
    candidate_true_context->last_true_probe_reason_after_gate_available = true;
    candidate_true_context->last_true_probe_reason_after_gate =
        KSP_CONVERGED_ITERATING;
    candidate_true_context->last_true_solution_norm_available = true;
    candidate_true_context->last_true_solution_norm = cached_solution_norm;
    candidate_true_context->last_true_residual_norm = 1.0;
    candidate_true_context->last_true_residual_threshold = 2.0e-12;
    bool cached_candidate_selected = false;
    PetscReal cached_candidate_residual =
        std::numeric_limits<PetscReal>::quiet_NaN();
    check(fd::detail::floquet_select_owned_true_probe_candidate(
              candidate_owner,
              candidate_fixture.rhs,
              candidate_fixture.solution,
              20,
              KSP_DIVERGED_BREAKDOWN,
              5,
              5,
              candidate_rhs_norm,
              2.0e-12,
              PETSC_INFINITY,
              committed_residual,
              &cached_candidate_selected,
              &cached_candidate_residual) == PETSC_SUCCESS &&
              cached_candidate_selected && cached_candidate_residual < committed_residual &&
              cached_candidate_residual > 2.0e-12 &&
              candidate_snapshot != nullptr && !candidate_snapshot->last_certified &&
              candidate_snapshot->last_candidate_iteration == 4 &&
              candidate_snapshot->last_terminal_iteration == 5 &&
              std::strcmp(candidate_snapshot->last_candidate_source,
                          "owned_true_probe_cache") == 0,
          "a same-attempt iteration-4 cache replaces the invalid terminal-iteration-5 vector only after owner residual recomputation");
    PetscBool cached_vector_selected = PETSC_FALSE;
    check(VecEqual(candidate_fixture.solution,
                   candidate_true_context->owned_true_probe_solution,
                   &cached_vector_selected) == PETSC_SUCCESS &&
              cached_vector_selected == PETSC_TRUE &&
              !fd::detail::floquet_mark_owner_candidate_certified(
                  candidate_owner,
                  KSP_DIVERGED_BREAKDOWN,
                  false,
                  0.0,
                  2.0e-12,
                  true) &&
              !candidate_snapshot->last_certified,
          "cached scalar metadata cannot certify before a separate owner recomputation");

    candidate_true_context->current_inner_attempt_id = 10;
    candidate_owner->snapshot.inner_attempt_count = 10;
    candidate_owner->snapshot.last_candidate_iteration = -1;
    candidate_owner->snapshot.last_terminal_iteration = -1;
    candidate_owner->snapshot.last_candidate_source = "none";
    check(VecSet(candidate_fixture.solution, static_cast<PetscScalar>(0)) == PETSC_SUCCESS &&
              fd::detail::floquet_recompute_certified_recovery_residual(
                  candidate_owner,
                  candidate_fixture.rhs,
                  candidate_fixture.solution,
                  &committed_residual,
                  &committed_residual_finite) == PETSC_SUCCESS &&
              committed_residual_finite &&
              fd::detail::floquet_select_owned_true_probe_candidate(
                  candidate_owner,
                  candidate_fixture.rhs,
                  candidate_fixture.solution,
                  20,
                  KSP_DIVERGED_BREAKDOWN,
                  5,
                  5,
                  candidate_rhs_norm,
                  2.0e-12,
                  PETSC_INFINITY,
                  committed_residual,
                  &cached_candidate_selected,
                  &cached_candidate_residual) == PETSC_SUCCESS &&
              !cached_candidate_selected &&
              candidate_snapshot->last_candidate_iteration == -1 &&
              candidate_snapshot->last_terminal_iteration == -1 &&
              std::strcmp(candidate_snapshot->last_candidate_source, "none") == 0,
          "a valid-looking candidate from the previous inner attempt is rejected");

    const PetscScalar exact_values[] = {
        static_cast<PetscScalar>(1.0),
        static_cast<PetscScalar>(0.5),
        static_cast<PetscScalar>(1.0 / 3.0),
        static_cast<PetscScalar>(0.25),
    };
    check(VecSetValues(candidate_fixture.solution, 4, indices, exact_values,
                       INSERT_VALUES) == PETSC_SUCCESS &&
              VecAssemblyBegin(candidate_fixture.solution) == PETSC_SUCCESS &&
              VecAssemblyEnd(candidate_fixture.solution) == PETSC_SUCCESS &&
              !fd::detail::floquet_mark_owner_candidate_certified(
                  candidate_owner,
                  KSP_CONVERGED_RTOL,
                  false,
                  0.0,
                  2.0e-12,
                  false) &&
              !candidate_snapshot->last_certified,
          "a threshold-looking cached scalar still cannot certify the committed vector");
    PetscReal recomputed_exact_residual = PETSC_INFINITY;
    bool exact_residual_finite = false;
    check(fd::detail::floquet_recompute_certified_recovery_residual(
              candidate_owner,
              candidate_fixture.rhs,
              candidate_fixture.solution,
              &recomputed_exact_residual,
              &exact_residual_finite) == PETSC_SUCCESS &&
              exact_residual_finite && recomputed_exact_residual <= 2.0e-12 &&
              fd::detail::floquet_mark_owner_candidate_certified(
                  candidate_owner,
                  KSP_CONVERGED_RTOL,
                  exact_residual_finite,
                  recomputed_exact_residual,
                  2.0e-12,
                  false) &&
              candidate_snapshot->last_certified,
          "the owner grants a certificate only from the independently recomputed candidate residual");
    std::printf("PASS: algebraic_certified_recovery_budget scope=isolated_numerical_failure cleanup_certification=not_claimed\n");
    std::fflush(stdout);
    std::_Exit(0);
}

void modal_certified_recovery_exact_threshold_contract()
{
    std::lock_guard<std::mutex> lock(fullmag::fem::runtime::petsc_slepc_process_mutex());
    check(PetscInitializeNoArguments() == PETSC_SUCCESS,
          "initialize the isolated exact-threshold process");
    AlgebraicCertifiedRecoveryFixture fixture{};
    initialize_algebraic_certified_recovery_fixture(fixture, 8);
    check(VecSet(fixture.rhs, static_cast<PetscScalar>(0)) == PETSC_SUCCESS &&
              KSPSolve(fixture.outer, fixture.rhs, fixture.solution) == PETSC_SUCCESS,
          "the public transport certifies an exact zero RHS and returned solution");
    const auto *snapshot = fd::detail::floquet_shifted_ksp_certified_recovery_snapshot(fixture.owner);
    PetscReal solution_norm = PETSC_INFINITY;
    check(snapshot != nullptr && snapshot->last_certified &&
              snapshot->threshold_available && snapshot->threshold == 0.0 &&
              snapshot->final_residual_available && snapshot->final_residual == 0.0 &&
              snapshot->inner_attempt_count == 0 &&
              std::strcmp(snapshot->certificate_source, "zero_rhs_certificate") == 0 &&
              VecNorm(fixture.solution, NORM_2, &solution_norm) == PETSC_SUCCESS &&
              solution_norm == 0.0,
          "zero-RHS certificate requires exact zero residual and performs no inner iteration");
    PetscReal threshold = 0.0;
    KSPConvergedReason reason = KSP_CONVERGED_RTOL;
    check(fd::detail::apply_floquet_shifted_true_residual_gate(
              1, 2.0, 2.0e-12, &reason, 1.0e-12, 0.0, 8, &threshold) == PETSC_SUCCESS &&
              reason == KSP_CONVERGED_RTOL && threshold == 2.0e-12,
          "the exact unchanged original-RHS threshold is accepted");
    reason = KSP_CONVERGED_RTOL;
    check(fd::detail::apply_floquet_shifted_true_residual_gate(
              1, 2.0, std::nextafter(threshold, PETSC_INFINITY), &reason,
              1.0e-12, 0.0, 8) == PETSC_SUCCESS && reason == KSP_CONVERGED_ITERATING,
          "one representable residual above the unchanged threshold is rejected");
    reason = KSP_CONVERGED_ATOL;
    check(fd::detail::apply_floquet_shifted_true_residual_gate(
              1, 0.0, std::numeric_limits<PetscReal>::min(), &reason,
              1.0e-12, 0.0, 8) == PETSC_SUCCESS && reason == KSP_CONVERGED_ITERATING,
          "a nonzero residual cannot pass the exact zero-RHS threshold");
    check(KSPDestroy(&fixture.outer) == PETSC_SUCCESS &&
              KSPDestroy(&fixture.inner) == PETSC_SUCCESS,
          "destroy the successful transport and its retained inner engine once");
    fixture.true_context.reset();
    check(VecDestroy(&fixture.rhs) == PETSC_SUCCESS &&
              VecDestroy(&fixture.solution) == PETSC_SUCCESS &&
              MatDestroy(&fixture.operator_matrix) == PETSC_SUCCESS &&
              MatDestroy(&fixture.preconditioner_matrix) == PETSC_SUCCESS &&
              fullmag::fem::runtime::petsc_slepc_global_finalization_allowed_locked() &&
              PetscFinalize() == PETSC_SUCCESS,
          "release the safe isolated exact-threshold fixture");
    std::printf("PASS: algebraic_certified_recovery_exact_threshold\n");
}

void modal_certified_recovery_controlled_breakdown_contract()
{
    std::lock_guard<std::mutex> lock(fullmag::fem::runtime::petsc_slepc_process_mutex());
    PetscBool was_initialized = PETSC_FALSE;
    check(PetscInitialized(&was_initialized) == PETSC_SUCCESS,
          "inspect PETSc lifecycle before the controlled-recovery fixture");
    const bool initialized_here = was_initialized == PETSC_FALSE;
    if (initialized_here) {
        check(PetscInitializeNoArguments() == PETSC_SUCCESS,
              "initialize PETSc for the deterministic recovery case");
    }

    ControlledRecoveryBreakdownTrigger trigger{};
    g_controlled_recovery_breakdown = &trigger;
    AlgebraicCertifiedRecoveryFixture fixture{};
    // This is a controlled false-default-convergence scenario, not a claim
    // that a natural breakdown occurs. The wrapper temporarily loosens only
    // the default convergence-test rtol on the first attempt; the true gate
    // and recovery owner retain rtol=atol=1e-12 and the full eight-iteration
    // budget, and the retry uses the unmodified production callback.
    initialize_algebraic_certified_recovery_fixture(fixture, 8, 1.0e-12);
    trigger.true_context = fixture.true_context.get();

    const PetscErrorCode solve_error =
        KSPSolve(fixture.outer, fixture.rhs, fixture.solution);
    g_controlled_recovery_breakdown = nullptr;

    const auto *snapshot =
        fd::detail::floquet_shifted_ksp_certified_recovery_snapshot(fixture.owner);
    const auto &diagnostic = trigger.injected
        ? trigger.injection_observation
        : trigger.last_observation;
    std::printf(
        "INFO: controlled recovery observation injected=%s solve_error=%d test_default_rtol=%.17g callback_available=%s callback_count=%llu attempt=%llu iteration=%d recursive_rnorm=%.17g callback_reason_available=%s callback_reason=%d default_available=%s default_reason=%d probe_available=%s probe_default_available=%s probe_default_reason=%d probe_gate_available=%s probe_gate_reason=%d probe_iteration=%d probe_callback=%llu owned_probe=%s owned_attempt=%llu owned_callback=%llu owned_iteration=%d rhs=%.17g true_residual=%.17g true_threshold=%.17g gate_rtol=%.17g gate_atol=%.17g ksp_before=(%.17g,%.17g,%.17g,%d) ksp_after=(%.17g,%.17g,%.17g,%d) read_before_error=%d setup_error=%d callback_error=%d restore_error=%d read_after_error=%d owner=(rtol=%.17g,atol=%.17g,max_it=%d)\n",
        trigger.injected ? "true" : "false",
        static_cast<int>(solve_error),
        static_cast<double>(trigger.test_default_rtol),
        diagnostic.available ? "true" : "false",
        static_cast<unsigned long long>(diagnostic.callback_ordinal),
        static_cast<unsigned long long>(diagnostic.inner_attempt_id),
        static_cast<int>(diagnostic.iteration),
        static_cast<double>(diagnostic.recursive_residual_norm),
        diagnostic.callback_reason_available ? "true" : "false",
        diagnostic.callback_reason,
        diagnostic.default_reason_available ? "true" : "false",
        diagnostic.default_reason,
        diagnostic.true_probe_available ? "true" : "false",
        diagnostic.true_probe_default_reason_available ? "true" : "false",
        diagnostic.true_probe_default_reason,
        diagnostic.true_probe_gate_reason_available ? "true" : "false",
        diagnostic.true_probe_gate_reason,
        static_cast<int>(diagnostic.true_probe_iteration),
        static_cast<unsigned long long>(diagnostic.true_probe_callback_ordinal),
        diagnostic.owned_probe_available ? "true" : "false",
        static_cast<unsigned long long>(diagnostic.owned_probe_attempt_id),
        static_cast<unsigned long long>(diagnostic.owned_probe_callback_ordinal),
        static_cast<int>(diagnostic.owned_probe_iteration),
        static_cast<double>(diagnostic.true_rhs_norm),
        static_cast<double>(diagnostic.true_residual_norm),
        static_cast<double>(diagnostic.true_threshold),
        static_cast<double>(diagnostic.true_gate_rtol),
        static_cast<double>(diagnostic.true_gate_atol),
        static_cast<double>(diagnostic.ksp_rtol_before),
        static_cast<double>(diagnostic.ksp_atol_before),
        static_cast<double>(diagnostic.ksp_dtol_before),
        static_cast<int>(diagnostic.ksp_max_iterations_before),
        static_cast<double>(diagnostic.ksp_rtol_after),
        static_cast<double>(diagnostic.ksp_atol_after),
        static_cast<double>(diagnostic.ksp_dtol_after),
        static_cast<int>(diagnostic.ksp_max_iterations_after),
        static_cast<int>(diagnostic.tolerance_read_error),
        static_cast<int>(diagnostic.temporary_tolerance_error),
        static_cast<int>(diagnostic.callback_error),
        static_cast<int>(diagnostic.tolerance_restore_error),
        static_cast<int>(diagnostic.restored_tolerance_read_error),
        snapshot == nullptr ? std::numeric_limits<double>::quiet_NaN()
                            : static_cast<double>(snapshot->original_rtol),
        snapshot == nullptr ? std::numeric_limits<double>::quiet_NaN()
                            : static_cast<double>(snapshot->original_atol),
        snapshot == nullptr ? -1 : static_cast<int>(snapshot->original_max_iterations));
    std::fflush(stdout);
    check(solve_error == PETSC_SUCCESS,
          "the recovery owner resumes after one measured test-triggered breakdown");

    Vec independent_residual = nullptr;
    PetscReal rhs_norm = std::numeric_limits<PetscReal>::quiet_NaN();
    PetscReal residual_norm = std::numeric_limits<PetscReal>::quiet_NaN();
    check(VecDuplicate(fixture.rhs, &independent_residual) == PETSC_SUCCESS &&
              VecNorm(fixture.rhs, NORM_2, &rhs_norm) == PETSC_SUCCESS &&
              MatMult(fixture.operator_matrix, fixture.solution,
                      independent_residual) == PETSC_SUCCESS &&
              VecAYPX(independent_residual, static_cast<PetscScalar>(-1.0),
                      fixture.rhs) == PETSC_SUCCESS &&
              VecNorm(independent_residual, NORM_2, &residual_norm) == PETSC_SUCCESS,
          "independently recompute b-Ax from the returned algebraic solution");
    const PetscReal unchanged_threshold =
        std::max<PetscReal>(1.0e-12 * rhs_norm, 1.0e-12);
    const bool recognized_certificate =
        snapshot != nullptr &&
        (std::strcmp(snapshot->certificate_source,
                     "owner_recomputed_true_residual") == 0 ||
         std::strcmp(snapshot->certificate_source,
                     "owner_recomputed_owned_true_probe_cache") == 0);
    const bool recognized_candidate_source =
        snapshot != nullptr &&
        (std::strcmp(snapshot->last_candidate_source,
                     "owned_true_probe_cache") == 0 ||
         std::strcmp(snapshot->last_candidate_source,
                     "committed_inner_solution") == 0);
    check(trigger.injected && trigger.candidate_provenance_valid &&
              trigger.injection_observation.available &&
              trigger.injection_observation.tolerance_read_error == PETSC_SUCCESS &&
              trigger.injection_observation.temporary_tolerance_error == PETSC_SUCCESS &&
              trigger.injection_observation.callback_error == PETSC_SUCCESS &&
              trigger.injection_observation.tolerance_restore_error == PETSC_SUCCESS &&
              trigger.injection_observation.restored_tolerance_read_error == PETSC_SUCCESS &&
              trigger.injection_observation.ksp_rtol_before == 1.0e-12 &&
              trigger.injection_observation.ksp_atol_before == 1.0e-12 &&
              trigger.injection_observation.ksp_dtol_before ==
                  trigger.injection_observation.ksp_dtol_after &&
              trigger.injection_observation.ksp_rtol_after == 1.0e-12 &&
              trigger.injection_observation.ksp_atol_after == 1.0e-12 &&
              trigger.injection_observation.ksp_max_iterations_before == 8 &&
              trigger.injection_observation.ksp_max_iterations_after == 8 &&
              trigger.injection_observation.true_gate_rtol == 1.0e-12 &&
              trigger.injection_observation.true_gate_atol == 1.0e-12 &&
              trigger.injection_observation.true_threshold == unchanged_threshold &&
              trigger.injection_observation.default_reason_available &&
              trigger.injection_observation.default_reason > 0 &&
              trigger.injection_observation.callback_reason_available &&
              trigger.injection_observation.callback_reason ==
                  KSP_CONVERGED_ITERATING &&
              trigger.injection_observation.true_probe_available &&
              trigger.injection_observation.true_probe_default_reason_available &&
              trigger.injection_observation.true_probe_default_reason > 0 &&
              trigger.injection_observation.true_probe_gate_reason_available &&
              trigger.injection_observation.true_probe_gate_reason ==
                  KSP_CONVERGED_ITERATING &&
              trigger.injection_observation.true_probe_iteration ==
                  trigger.injection_observation.iteration &&
              trigger.injection_observation.true_probe_callback_ordinal ==
                  trigger.injection_observation.callback_ordinal &&
              snapshot != nullptr && snapshot->original_rtol == 1.0e-12 &&
              snapshot->original_atol == 1.0e-12 &&
              snapshot->original_max_iterations == 8 &&
              trigger.attempt_id == 1u && trigger.callback_ordinal > 0u &&
              trigger.iteration > 0 &&
              std::isfinite(static_cast<double>(trigger.rhs_norm)) &&
              std::isfinite(static_cast<double>(trigger.residual_norm)) &&
              std::isfinite(static_cast<double>(trigger.threshold)) &&
              trigger.residual_norm > trigger.threshold &&
              trigger.residual_norm < trigger.rhs_norm,
          "one-shot wrapper injects BREAKDOWN only after a measured current-attempt strict-progress candidate");
    check(snapshot != nullptr && snapshot->last_certified &&
              snapshot->last_recovered &&
              snapshot->recovered_solve_count == 1u &&
              snapshot->recovery_attempt_count > 0u &&
              snapshot->last_cycle_count >= 2 &&
              snapshot->last_failed_inner_reason_available &&
              snapshot->last_failed_inner_reason == KSP_DIVERGED_BREAKDOWN &&
              snapshot->last_failed_inner_iterations == trigger.iteration &&
              snapshot->original_max_iterations == 8 &&
              snapshot->last_cumulative_iterations > 0 &&
              snapshot->last_cumulative_iterations <= snapshot->original_max_iterations &&
              snapshot->max_cumulative_iterations_per_solve <=
                  snapshot->original_max_iterations &&
              recognized_certificate && recognized_candidate_source &&
              snapshot->last_candidate_iteration > 0 &&
              snapshot->last_terminal_iteration >=
                  snapshot->last_candidate_iteration,
          "the real recovery owner records the failed attempt, retries within the original budget, and publishes candidate provenance plus a certificate");
    check(std::isfinite(static_cast<double>(rhs_norm)) &&
              std::isfinite(static_cast<double>(residual_norm)) &&
              residual_norm <= unchanged_threshold &&
              snapshot != nullptr && snapshot->final_residual_available &&
              std::abs(snapshot->final_residual - residual_norm) <=
                  std::numeric_limits<PetscReal>::epsilon() *
                      std::max<PetscReal>(1.0, residual_norm) * 8.0,
          "independent final b-Ax residual satisfies the unchanged 1e-12 relative threshold and matches the owner report");

    check(VecDestroy(&independent_residual) == PETSC_SUCCESS &&
              KSPDestroy(&fixture.outer) == PETSC_SUCCESS &&
              KSPDestroy(&fixture.inner) == PETSC_SUCCESS,
          "destroy the recovery owner and callback without transferring context ownership");
    fixture.true_context.reset();
    check(VecDestroy(&fixture.rhs) == PETSC_SUCCESS &&
              VecDestroy(&fixture.solution) == PETSC_SUCCESS &&
              MatDestroy(&fixture.operator_matrix) == PETSC_SUCCESS &&
              MatDestroy(&fixture.preconditioner_matrix) == PETSC_SUCCESS,
          "release the independently owned algebraic fixture resources");
    if (initialized_here) {
        check(fullmag::fem::runtime::petsc_slepc_global_finalization_allowed_locked() &&
                  PetscFinalize() == PETSC_SUCCESS,
              "finalize PETSc only when this test initialized it and the runtime permits finalization");
    }
    std::printf(
        "PASS: algebraic_certified_recovery_controlled_breakdown mode=test_only_default_candidate_rejected_by_true_gate attempt=%llu iteration=%d residual=%.17g threshold=%.17g\n",
        static_cast<unsigned long long>(trigger.attempt_id),
        static_cast<int>(trigger.iteration),
        static_cast<double>(trigger.residual_norm),
        static_cast<double>(trigger.threshold));
}

#endif

} // namespace

int main(int argc, char **argv)
{
    if (argc == 2 &&
        std::strcmp(argv[1], "--poisson-validation-bounded-stack") == 0) {
        modal_poisson_airbox_validation_fits_bounded_thread_stack();
        return 0;
    }
    if (argc == 2 &&
        std::strcmp(argv[1], "--floquet-budget-partial-policy") == 0) {
        native_floquet_best_effort_budget_partial_policy_is_narrow();
        std::printf("PASS: native_floquet_best_effort_budget_partial_policy\n");
        return 0;
    }
    if (argc == 2 &&
        std::strcmp(argv[1], "--floquet-certified-recovery-mixed") == 0) {
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
        modal_shared_domain_floquet_mixed_dense_real_split_contract(true);
        modal_certified_recovery_controlled_breakdown_contract();
        std::printf("PASS: native_floquet_mixed_4x4_certified_recovery\n");
        return 0;
#else
        std::fprintf(stderr, "FAIL: certified recovery requires MFEM and SLEPc\n");
        return 3;
#endif
    }
    if (argc == 2 &&
        std::strcmp(argv[1], "--floquet-certified-recovery-budget") == 0) {
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
        modal_certified_recovery_exhausted_budget_contract();
        return 0;
#else
        std::fprintf(stderr, "FAIL: certified recovery requires MFEM and SLEPc\n");
        return 3;
#endif
    }
    if (argc == 2 &&
        std::strcmp(argv[1], "--floquet-certified-recovery-exact-threshold") == 0) {
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
        modal_certified_recovery_exact_threshold_contract();
        return 0;
#else
        std::fprintf(stderr, "FAIL: certified recovery requires MFEM and SLEPc\n");
        return 3;
#endif
    }
    if (argc == 2 &&
        std::strcmp(argv[1], "--textured-tet4-nodal-tangent-lift") == 0) {
        textured_tet4_nodal_tangent_lift_reports_interior_normal_component();
        std::printf("PASS: textured_tet4_nodal_tangent_lift\n");
        return 0;
    }
    if (argc == 2 && std::strcmp(argv[1], "--poisson-iteration-policy") == 0) {
        modal_poisson_iteration_policy_preserves_lane_defaults();
        return 0;
    }
    if (argc == 2 && std::strcmp(argv[1], "--modal-damping-admission") == 0) {
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
        modal_damping_policy_tokens_and_nonshared_matrices();
        modal_shared_domain_damping_policy_fails_before_all_aliases();
        std::printf("PASS: modal_damping_policy_admission_contract\n");
        return 0;
#else
        std::fprintf(
            stderr,
            "FAIL: --modal-damping-admission requires MFEM and SLEPc\n");
        return 3;
#endif
    }
    borrowed_pmat_copy_serializer_optional_shift_fields();
    live_pclu_monitor_observation_serializer_states();
    if (argc > 1) {
        if (argc == 2 && std::strcmp(argv[1], "--floquet-gamma-admission") == 0) {
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
            modal_gamma_cabi_route_preserves_authored_k();
            production_cpu_modal_eigen_direct_entry_validates_floquet_k();
            modal_floquet_wavevector_validation_precedes_tiny_dispatch();
            std::printf("PASS: native_floquet_gamma_admission_cabi_contract\n");
            return 0;
#else
            std::fprintf(stderr,
                         "FAIL: --floquet-gamma-admission requires MFEM and SLEPc\n");
            return 3;
#endif
        }
        if (argc == 2 &&
            std::strcmp(
                argv[1],
                "--floquet-shared-domain-mixed-dense-real-split") == 0) {
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
            FloquetContourSharedDomainFixture contour_fixture{};
            CsrOwned contour_magnetic_stiffness{};
            initialize_floquet_original_descriptor_fixture(
                contour_fixture, contour_magnetic_stiffness);
            modal_floquet_shared_domain_contour_original_k_certification(
                contour_fixture, contour_magnetic_stiffness);
            modal_shared_domain_floquet_mixed_dense_real_split_contract();
            std::printf(
                "PASS: modal_shared_domain_floquet_mixed_dense_real_split_contract\n");
            return 0;
#else
            std::fprintf(
                stderr,
                "FAIL: --floquet-shared-domain-mixed-dense-real-split requires MFEM and SLEPc\n");
            return 3;
#endif
        }
        if (argc == 2 &&
            std::strcmp(argv[1], "--modal-slepc-phase-convention") == 0) {
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
            generic_slepc_phase_convention_cabi();
            std::printf("PASS: modal_slepc_phase_convention_contract\n");
            return 0;
#else
            std::fprintf(
                stderr,
                "FAIL: --modal-slepc-phase-convention requires MFEM and SLEPc\n");
            return 3;
#endif
        }
        if (argc == 2 && std::strcmp(argv[1], "--typed-cpu-mode-transport") == 0) {
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
            modal_frequency_window_production_payload_contour_accepts_multiple_modes();
            modal_poisson_airbox_tail_payload_resolves_augmented_gauge_schur_solver();
            std::printf("PASS: typed_cpu_mode_transport_contract\n");
            return 0;
#else
            std::fprintf(stderr, "FAIL: --typed-cpu-mode-transport requires MFEM and SLEPc\n");
            return 3;
#endif
        }
        if (argc == 2 && std::strcmp(argv[1], "--generic-mass-refill") == 0) {
            modal_shift_invert_sparse_payload_can_be_assembled_from_mfem_operator();
            generic_dense_window_refills_after_search_filtering();
            std::printf("PASS: generic_modal_mass_refill_contract\n");
            return 0;
        }
        if (argc == 2 && std::strcmp(argv[1], "--floquet-live-shift-configuration") == 0) {
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
            floquet_live_shift_configuration_uses_native_count_fixture();
            std::printf("PASS: floquet_live_factor_shift_configuration_contract\n");
            return 0;
#else
            std::fprintf(stderr, "FAIL: live factor configuration contract requires MFEM and SLEPc\n");
            return 3;
#endif
        }
        if (argc == 2 && std::strcmp(argv[1], "--floquet-count-certificate") == 0) {
            modal_nonzero_k_floquet_shared_domain_nearest_reports_shifted_ksp_diagnostics(true);
            return 0;
        }
        FloquetHardKspProbeCase hard_ksp_probe_case = FloquetHardKspProbeCase::none;
        if (argc == 2 && std::strcmp(argv[1], "--floquet-hard-ksp-opt-out") == 0) {
            hard_ksp_probe_case = FloquetHardKspProbeCase::diagnostics_opt_out;
        } else if (argc == 2 && std::strcmp(argv[1], "--floquet-hard-ksp-nearest") == 0) {
            hard_ksp_probe_case = FloquetHardKspProbeCase::nearest_diagnostics;
        } else if (argc == 2 && std::strcmp(argv[1], "--floquet-hard-ksp-fresh-setup-fault") == 0) {
            hard_ksp_probe_case = FloquetHardKspProbeCase::fresh_setup_fault;
        } else if (argc == 2 && std::strcmp(argv[1], "--floquet-hard-ksp-window") == 0) {
            hard_ksp_probe_case = FloquetHardKspProbeCase::window;
        }
        if (hard_ksp_probe_case != FloquetHardKspProbeCase::none) {
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
            modal_nonzero_k_floquet_shared_domain_nearest_reports_shifted_ksp_diagnostics(
                false, false, false, false, false, false, hard_ksp_probe_case);
            return 0;
#else
            std::fprintf(stderr, "FAIL: hard-KSP failure probes require MFEM and SLEPc\n");
            return 3;
#endif
        }
        if (argc == 2 &&
            std::strcmp(
                argv[1],
                "--floquet-borrowed-pmat-pattern-mismatch-fixture-probe") == 0) {
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
            modal_nonzero_k_floquet_shared_domain_nearest_reports_shifted_ksp_diagnostics(
                false, false, false, false, true);
            return 0;
#else
            std::fprintf(
                stderr,
                "FAIL: --floquet-borrowed-pmat-pattern-mismatch-fixture-probe requires MFEM and SLEPc\n");
            return 3;
#endif
        }
        if (argc == 2 &&
            (std::strcmp(argv[1], "--floquet-row-restore-production-phi-backing-bytes-probe") == 0 ||
             std::strcmp(argv[1], "--floquet-row-primary-cleanup-production-phi-backing-bytes-probe") == 0)) {
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
            const bool primary_cleanup = std::strcmp(
                argv[1], "--floquet-row-primary-cleanup-production-phi-backing-bytes-probe") == 0;
            modal_nonzero_k_floquet_shared_domain_nearest_reports_shifted_ksp_diagnostics(
                false, false, !primary_cleanup, primary_cleanup, false, true);
            return 0;
#else
            std::fprintf(stderr, "FAIL: production phi backing-byte probes require MFEM and SLEPc\n");
            return 3;
#endif
        }
        if (argc == 2 &&
            std::strcmp(
                argv[1],
                "--floquet-borrowed-pmat-row-primary-cleanup-fault-quarantine-probe") == 0) {
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
            modal_nonzero_k_floquet_shared_domain_nearest_reports_shifted_ksp_diagnostics(
                false, false, false, true);
            return 0;
#else
            std::fprintf(
                stderr,
                "FAIL: --floquet-borrowed-pmat-row-primary-cleanup-fault-quarantine-probe requires MFEM and SLEPc\n");
            return 3;
#endif
        }
        if (argc == 2 &&
            std::strcmp(
                argv[1],
                "--floquet-borrowed-pmat-row-restore-fault-quarantine-probe") == 0) {
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
            modal_nonzero_k_floquet_shared_domain_nearest_reports_shifted_ksp_diagnostics(
                false, false, true);
            return 0;
#else
            std::fprintf(
                stderr,
                "FAIL: --floquet-borrowed-pmat-row-restore-fault-quarantine-probe requires MFEM and SLEPc\n");
            return 3;
#endif
        }
        if (argc == 2 &&
            std::strcmp(
                argv[1],
                "--floquet-live-pc-apply-fault-quarantine-probe") == 0) {
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
            modal_nonzero_k_floquet_shared_domain_nearest_reports_shifted_ksp_diagnostics(
                false, true);
            std::printf("PASS: Floquet live PC apply fault quarantine contract\n");
            return 0;
#else
            std::fprintf(
                stderr,
                "FAIL: --floquet-live-pc-apply-fault-quarantine-probe requires MFEM and SLEPc\n");
            return 3;
#endif
        }
        std::fprintf(stderr, "FAIL: unknown modal eigen contract test argument\n");
        return 2;
    }
    native_floquet_best_effort_budget_partial_policy_is_narrow();
    modal_poisson_airbox_validation_fits_bounded_thread_stack();
    modal_poisson_iteration_policy_preserves_lane_defaults();
    textured_tet4_nodal_tangent_lift_reports_interior_normal_component();
    modal_shared_domain_provider_terminal_status_fails_closed();
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
    modal_shared_domain_damping_policy_fails_before_all_aliases();
#endif
    modal_shared_domain_provider_failure_status_is_consistent();
    nonfinite_json_sanitizer_has_bounded_fail_closed_semantics();
    FullmagFemFrequencyDomainResult zeroed{};
    fullmag_fem_frequency_domain_result_destroy(&zeroed);
    check(zeroed.status == static_cast<FullmagFemFrequencyDomainStatus>(0),
          "destroy on zeroed result must be idempotent");

    modal_dependency_info_is_reported();
    modal_damping_policy_tokens_and_nonshared_matrices();
    modal_invalid_abi_returns_validation_error();
    modal_v13_extension_rejects_unknown_enum_and_releases_zero_result();
    modal_v16_extension_rejects_unknown_spectral_transform_and_short_prefix();
    modal_abi_layout_publishes_versioned_modal_structs();
    modal_certificate_boundary_rejects_stale_and_mismatched_identity();
    modal_v17_certificate_preimage_validation_is_fail_closed();
    modal_v6_c_abi_relation_views_accept_golden_and_reject_digest_tamper();
    modal_v18_is_fail_closed_and_v19_descriptor_validation_is_preserved();
    modal_result_provenance_is_resolved_or_explicitly_unavailable();
    modal_result_destroy_is_safe_for_partial_allocation_and_repeated_calls();
    modal_v18_result_is_frozen_and_strict_gpu_requires_v20_attestation();
    modal_v20_short_envelope_is_rejected_before_any_write();
    modal_v20_strict_gpu_attestation_is_present_complete_and_known();
    modal_v20_tiny_validation_rejects_forced_production_gpu();
    modal_v20_destroy_is_safe_for_partial_allocation_and_repeated_calls();
    modal_shift_invert_finds_macrospin_mode();
    modal_shift_invert_residual_below_tolerance();
    modal_shift_invert_validation_reports_slepc_adapter_configuration();
    modal_shift_invert_reports_ksp_iterations();
    modal_shift_invert_cancel_returns_interrupted();
    frequency_window_reports_unresolved_subwindow();
    frequency_window_wide_auto_selects_contour_interval_solver();
    modal_frequency_window_production_payload_contour_accepts_multiple_modes();
    modal_floquet_shared_domain_original_descriptor_certification_is_fail_closed();
    modal_shared_domain_floquet_mixed_dense_real_split_contract();
    modal_gamma_cabi_route_preserves_authored_k();
    production_cpu_modal_eigen_direct_entry_validates_floquet_k();
    modal_dynamic_demag_materialization_preserves_legacy_s_sign();
    modal_shift_invert_dense_full_2x2_payload_accepts_k0_kittel_macrospin();
    modal_shift_invert_sparse_payload_can_be_assembled_from_mfem_operator();
    generic_dense_window_refills_after_search_filtering();
    modal_without_validation_problem_stays_unavailable();
    modal_sparse_validation_error_preserves_explicit_k_vector();
    modal_diagnostics_preserve_explicit_k_vector();
    modal_floquet_wavevector_validation_precedes_tiny_dispatch();
    modal_nonzero_k_floquet_payload_rejects_until_production_operator_exists();
    modal_nonzero_k_floquet_never_enters_k0_poisson_path();
    modal_nonzero_k_floquet_legacy_poisson_block_never_enters_k0_solver();
    modal_k0_shared_domain_without_mfem_is_unavailable();
    modal_nonzero_k_floquet_tail_payload_preserves_periodic_pair_contract();
    modal_nonzero_k_floquet_bloch_payload_reaches_production_solver();
    modal_nonzero_k_floquet_bloch_payload_rejects_gated_operator_terms();
    modal_nonzero_k_floquet_bloch_payload_with_demag_is_unavailable();
    modal_nonzero_k_floquet_dynamic_demag_matrix_admission_fails_closed_without_phi_transport();
    modal_nonzero_k_floquet_dynamic_demag_k_rejects_malformed_payload();
    modal_poisson_airbox_tail_payload_resolves_augmented_gauge_schur_solver();
    modal_poisson_airbox_tail_shift_invert_action_writes_artifact();
    modal_poisson_airbox_tail_gpu_shift_invert_action_writes_artifact();
    modal_nonzero_k_floquet_shared_domain_nearest_reports_shifted_ksp_diagnostics();
    return 0;
}
