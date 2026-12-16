#include "frequency_domain/canonical_digest.hpp"
#include "frequency_domain/floquet_dynamic_demag_k.hpp"
#include "frequency_domain/modal_eigen_solver.hpp"
#include "frequency_domain/mode_kinematics.hpp"
#include "fullmag_fem_mtj_eigen.h"

#include "cpu/frequency_domain/contour_interval_solver.hpp"
#include "cpu/frequency_domain/mode_deduplication.hpp"
#include "cpu/frequency_domain/mode_filter.hpp"
#include "cpu/frequency_domain/poisson_airbox_modal_eigen.hpp"
#include "cpu/frequency_domain/floquet_airbox_operator.hpp"
#include "cpu/frequency_domain/floquet_k_classification.hpp"
#include "cpu/frequency_domain/modal/floquet_modal_solver.hpp"
#include "cpu/frequency_domain/operators/poisson_airbox_shared_domain.hpp"
#include "cpu/frequency_domain/modal_shared_domain_provider_status.hpp"
#include "cpu/frequency_domain/slepc_modal_eigen.hpp"
#include "frequency_domain/modal_gpu_krylov.hpp"
#include "fem_common.hpp"
#if FULLMAG_FEM_CUDSS_SHIFT_ENABLED
#include "gpu/frequency_domain/modal_augmented_pencil.hpp"
#include "gpu/frequency_domain/modal_augmented_window.hpp"
#endif
#include "cpu/frequency_domain/window_partition.hpp"
#include "frequency_domain/solver_progress.hpp"
#include "frequency_domain/linearized_dynamic_pencil.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <complex>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <limits>
#include <memory>
#include <string>
#include <vector>

#if FULLMAG_HAS_CUDA_RUNTIME
extern "C" int fullmag_fem_frequency_domain_apply_modal_shift_invert_gpu_action(
    const fullmag::fem::frequency_domain::PoissonAirboxEigenBlockProblem *problem,
    double sigma_real,
    double sigma_imag,
    const double *v_q_real,
    const double *v_q_imag,
    unsigned long long v_q_count,
    double *out_q_real,
    double *out_q_imag,
    unsigned long long out_q_count,
    char *diagnostics_json,
    unsigned long long diagnostics_json_len,
    char *error_message,
    unsigned long long error_message_len);
#endif

namespace fullmag::fem::frequency_domain {

namespace {

const char *phase_convention_json_label(
    FrequencyDomainPhaseConvention phase_convention) noexcept
{
    switch (phase_convention) {
    case FrequencyDomainPhaseConvention::exp_i_omega_t:
        return "exp_i_omega_t";
    case FrequencyDomainPhaseConvention::exp_minus_i_omega_t:
        return "exp_minus_i_omega_t";
    }
    return "unknown";
}

bool supported_frequency_domain_abi(std::uint32_t version) noexcept
{
    return version == kFrequencyDomainAbiVersion ||
        version == kFrequencyDomainV18AbiVersion ||
        version == kFrequencyDomainV17AbiVersion ||
        version == kFrequencyDomainV16AbiVersion ||
        version == kFrequencyDomainV15AbiVersion ||
        version == kFrequencyDomainPreviousAbiVersion ||
        version == kFrequencyDomainPriorAbiVersion ||
        version == kFrequencyDomainLegacyAbiVersion;
}

bool valid_modal_request_enums(const ModalEigenRequest &request) noexcept
{
    const bool valid_execution_target =
        request.execution_target == ModalExecutionTarget::auto_select ||
        request.execution_target == ModalExecutionTarget::production_cpu ||
        request.execution_target == ModalExecutionTarget::production_gpu;
    const bool valid_scalar_representation =
        request.scalar_representation == ModalScalarRepresentation::real_split ||
        request.scalar_representation == ModalScalarRepresentation::complex_double;
    const bool valid_result_representation =
        request.result_field_representation == ModalResultFieldRepresentation::tangent_q ||
        request.result_field_representation == ModalResultFieldRepresentation::cartesian_delta_m ||
        request.result_field_representation ==
            ModalResultFieldRepresentation::tangent_q_and_cartesian_delta_m;
    return valid_execution_target && valid_scalar_representation && valid_result_representation;
}

bool modal_request_floquet_k_vector(
    const ModalEigenRequest &request,
    std::array<double, 3> &out_k) noexcept
{
    const double *k_vector = request.operator_request.k_vector_rad_m;
    int k_vector_len = request.operator_request.k_vector_len;
    if ((k_vector == nullptr || k_vector_len <= 0) && request.has_floquet_k_vector) {
        k_vector = request.floquet_k_vector_rad_per_m;
        k_vector_len = 3;
    }
    if (k_vector == nullptr || k_vector_len != 3) {
        return false;
    }
    for (int index = 0; index < 3; ++index) {
        if (!std::isfinite(k_vector[index])) {
            return false;
        }
        out_k[static_cast<std::size_t>(index)] = k_vector[index];
    }
    return true;
}

bool modal_request_has_explicit_floquet_k_vector(
    const ModalEigenRequest &request) noexcept
{
    return request.has_floquet_k_vector ||
        request.operator_request.k_vector_len != 0;
}

floquet_k::Classification modal_request_floquet_k_classification(
    const ModalEigenRequest &request) noexcept
{
    if (request.operator_request.spin_wave_bc_kind == nullptr ||
        std::strcmp(request.operator_request.spin_wave_bc_kind, "floquet") != 0) {
        return floquet_k::Classification::invalid;
    }
    if (!modal_request_has_explicit_floquet_k_vector(request)) {
        // Preserve the legacy omitted-vector representation as implicit Gamma.
        return floquet_k::Classification::gamma;
    }
    std::array<double, 3> k_vector{};
    if (!modal_request_floquet_k_vector(request, k_vector)) {
        return floquet_k::Classification::invalid;
    }
    return floquet_k::classify(k_vector);
}

bool modal_request_floquet_k_vector_is_valid_if_declared(
    const ModalEigenRequest &request) noexcept
{
    if (request.operator_request.spin_wave_bc_kind == nullptr ||
        std::strcmp(request.operator_request.spin_wave_bc_kind, "floquet") != 0 ||
        !modal_request_has_explicit_floquet_k_vector(request)) {
        // Older callers may omit the vector for Floquet Gamma.  Preserve that
        // implicit-k=0 representation and validate only declared vectors.
        return true;
    }
    return modal_request_floquet_k_classification(request) !=
        floquet_k::Classification::invalid;
}

// The legacy Poisson-airbox modal path is assembled with real, k=0 blocks.
// Route only the shared componentwise nonzero class to nonzero-k providers.
bool modal_request_is_nonzero_k_floquet(const ModalEigenRequest &request) noexcept
{
    if (request.operator_request.spin_wave_bc_kind == nullptr ||
        std::strcmp(request.operator_request.spin_wave_bc_kind, "floquet") != 0) {
        return false;
    }
    return modal_request_floquet_k_classification(request) ==
        floquet_k::Classification::nonzero;
}

std::string escape_json_string(const char *value)
{
    if (value == nullptr) {
        return "";
    }
    std::string escaped;
    for (const char *it = value; *it != '\0'; ++it) {
        switch (*it) {
        case '\\':
            escaped += "\\\\";
            break;
        case '"':
            escaped += "\\\"";
            break;
        case '\n':
            escaped += "\\n";
            break;
        case '\r':
            escaped += "\\r";
            break;
        case '\t':
            escaped += "\\t";
            break;
        default:
            escaped += *it;
            break;
        }
    }
    return escaped;
}

std::string with_operator_diagnostics(
    std::string diagnostics_json,
    const char *operator_diagnostics_json)
{
    if (operator_diagnostics_json == nullptr || operator_diagnostics_json[0] == '\0') {
        return diagnostics_json;
    }
    if (diagnostics_json.empty() || diagnostics_json.back() != '}') {
        return diagnostics_json;
    }
    diagnostics_json.pop_back();
    diagnostics_json += ",\"operator_diagnostics\":";
    if (operator_diagnostics_json[0] == '{' || operator_diagnostics_json[0] == '[') {
        diagnostics_json += operator_diagnostics_json;
    } else {
        diagnostics_json += "\"";
        diagnostics_json += escape_json_string(operator_diagnostics_json);
        diagnostics_json += "\"";
    }
    diagnostics_json += "}";
    return diagnostics_json;
}

std::string format_double(double value) noexcept;

std::uint64_t required_modal_mode_vector_count(
    const PoissonAirboxModalEigenResult &result) noexcept
{
    const std::uint64_t max_count = std::numeric_limits<std::uint64_t>::max();
    if (result.q_dof_count > max_count - result.phi_dof_count) {
        return max_count;
    }
    const std::uint64_t base_count = result.q_dof_count + result.phi_dof_count;
    if (result.gauge_augmented && base_count == max_count) {
        return max_count;
    }
    return base_count + (result.gauge_augmented ? 1u : 0u);
}

bool accepted_modal_mode_vectors_valid(
    const PoissonAirboxModalEigenResult &result) noexcept
{
    const std::uint64_t required_count = required_modal_mode_vector_count(result);
    for (const PoissonAirboxModalEigenResult::AcceptedMode &mode : result.accepted_modes) {
        if (mode.full_vector.size() < required_count) {
            return false;
        }
    }
    return true;
}

bool accepted_modal_mode_payload_finite(
    const PoissonAirboxModalEigenResult &result) noexcept
{
    for (const PoissonAirboxModalEigenResult::AcceptedMode &mode : result.accepted_modes) {
        if (!std::isfinite(mode.eigenvalue_real) ||
            !std::isfinite(mode.eigenvalue_imag) ||
            !std::isfinite(mode.relative_residual) || mode.relative_residual < 0.0) {
            return false;
        }
        for (const std::complex<double> &value : mode.full_vector) {
            if (!std::isfinite(value.real()) || !std::isfinite(value.imag())) {
                return false;
            }
        }
    }
    return true;
}

void replace_json_status(std::string &json, const char *status)
{
    const std::string key = "\"status\":\"";
    const std::size_t key_begin = json.find(key);
    if (key_begin == std::string::npos) {
        return;
    }
    const std::size_t value_begin = key_begin + key.size();
    const std::size_t value_end = json.find('"', value_begin);
    if (value_end != std::string::npos) {
        json.replace(value_begin, value_end - value_begin, status);
    }
}

DynamicPencilMetadata magnetic_pencil_metadata(
    const ModalEigenRequest &request) noexcept
{
    if (request.mfem_linearized_pencil_gamma0_m_per_a_s > 0.0) {
        return dynamic_pencil_metadata_from_legacy_gamma0(
            request.mfem_linearized_pencil_gamma0_m_per_a_s,
            request.phase_convention);
    }
    return dynamic_pencil_metadata_from_legacy_operator_request(
        request.operator_request, request.phase_convention);
}

std::string with_magnetic_pencil_digest(
    std::string json,
    const ModalEigenRequest &request,
    const char *field_name)
{
    if (!request.mfem_operator_enabled ||
        request.mfem_stiffness_matrix_row_major == nullptr ||
        request.mfem_gyrotropic_matrix_row_major == nullptr ||
        request.mfem_tangent_dof_count == 0 ||
        request.mfem_linearized_pencil_dependency_digest == nullptr ||
        json.empty() || json.back() != '}') {
        return json;
    }
    const std::uint64_t tangent_dof_count = request.mfem_tangent_dof_count;
    if (tangent_dof_count >
        std::numeric_limits<std::uint64_t>::max() / tangent_dof_count) {
        return json;
    }
    const std::uint64_t entry_count = tangent_dof_count * tangent_dof_count;
    const bool dynamic_demag_k_declared =
        request.dynamic_demag_k_tangent_matrix_row_major != nullptr ||
        request.dynamic_demag_k_tangent_matrix_value_count != 0u;
    if (dynamic_demag_k_declared &&
        (request.dynamic_demag_k_tangent_matrix_row_major == nullptr ||
         request.dynamic_demag_k_tangent_matrix_value_count != entry_count ||
         entry_count > static_cast<std::uint64_t>(std::numeric_limits<std::size_t>::max()))) {
        return json;
    }
    if (dynamic_demag_k_declared) {
        for (std::uint64_t i = 0; i < entry_count; ++i) {
            if (!std::isfinite(request.dynamic_demag_k_tangent_matrix_row_major[i])) {
                return json;
            }
        }
    }
    DynamicPencilMetadata canonical_metadata{};
    char metadata_error[128]{};
    const DynamicPencilMetadata request_metadata =
        request.poisson_airbox_block_enabled != 0
        ? dynamic_pencil_metadata_from_legacy_operator_request(
              request.operator_request, request.phase_convention)
        : magnetic_pencil_metadata(request);
    if (canonicalize_dynamic_pencil_metadata(
            request_metadata,
            &canonical_metadata,
            metadata_error,
            sizeof(metadata_error)) != FrequencyDomainStatus::ok) {
        return json;
    }
    // `pencil.digest()` depends only on canonical metadata, dimension, and
    // dependency_digest (see linearized_dynamic_pencil.cpp::semantic_digest).
    // Computing it directly avoids materializing two N^2 complex matrices and
    // formatting 4*N^2 strings for an unused dense representation digest
    // (~98 GB on COMSOL C0 at N=14 848).
    CanonicalDigestBuilder semantic("linearized_dynamic_pencil.identity.v1");
    semantic.add_u64("dimension", request.mfem_tangent_dof_count);
    semantic.add_double("gamma0_m_per_a_s", canonical_metadata.gamma0_m_per_a_s);
    semantic.add_u64(
        "phase_convention",
        static_cast<std::uint64_t>(canonical_metadata.phase_convention));
    semantic.add_string(
        "dependency_digest",
        request.mfem_linearized_pencil_dependency_digest);
    const std::string pencil_digest = semantic.sha256_hex();
    json.pop_back();
    json += ",\"" + std::string(field_name) + "\":\"" + pencil_digest + "\",";
    json += "\"linearized_dynamic_pencil_dependency_digest\":\"" +
        std::string(request.mfem_linearized_pencil_dependency_digest) + "\",";
    json += "\"linearized_dynamic_pencil_gamma0_m_per_a_s\":" +
        format_double(canonical_metadata.gamma0_m_per_a_s) + "}";
    return json;
}

FrequencyDomainContractResult validation_error_result(
    const char *study_product,
    const char *message,
    const char *reason,
    const char *operator_diagnostics_json = nullptr) noexcept
{
    FrequencyDomainContractResult result{};
    result.status = FrequencyDomainStatus::validation_error;
    result.error_message = message != nullptr ? message : "";
    result.diagnostics_json =
        "{\"schema_version\":\"frequency_domain_contract_diagnostics.v1\","
        "\"study_product\":\"" +
        std::string(study_product != nullptr ? study_product : "") +
        "\",\"status\":\"validation_error\","
        "\"complete\":false,"
        "\"reason\":\"" +
        std::string(reason != nullptr ? reason : "validation_error") +
        "\"}";
    result.diagnostics_json = with_operator_diagnostics(
        result.diagnostics_json,
        operator_diagnostics_json);
    result.result_json =
        "{\"schema_version\":\"frequency_domain_contract_result.v1\","
        "\"study_product\":\"" +
        std::string(study_product != nullptr ? study_product : "") +
        "\",\"status\":\"validation_error\"}";
    result.modal_execution.execution_target =
        FULLMAG_FEM_MODAL_EXECUTION_VALIDATION;
    result.modal_execution.scalar_representation =
        static_cast<std::uint32_t>(ModalScalarRepresentation::complex_double);
    result.modal_execution.spectral_transform_kind =
        static_cast<std::uint32_t>(ModalSpectralTransformKind::auto_select);
    result.modal_execution.fallback_state = ModalResolvedFallbackState::none;
    result.modal_execution.engine_id = "validation_error";
    result.modal_execution.fallback_reason = "none";
    return result;
}

FrequencyDomainContractResult shared_domain_provider_failure_result(
    FrequencyDomainStatus status,
    const char *study_product,
    const char *message,
    const char *reason,
    const char *operator_diagnostics_json = nullptr) noexcept
{
    if (status == FrequencyDomainStatus::validation_error) {
        return validation_error_result(
            study_product,
            message,
            reason,
            operator_diagnostics_json);
    }

    FrequencyDomainContractResult result = validation_error_result(
        study_product,
        message,
        reason,
        operator_diagnostics_json);
    result.status = status;
    const std::string status_label = status_to_string(status);
    result.diagnostics_json =
        "{\"schema_version\":\"frequency_domain_contract_diagnostics.v1\","
        "\"study_product\":\"" +
        std::string(study_product != nullptr ? study_product : "") +
        "\",\"status\":\"" + status_label +
        "\",\"complete\":false,\"reason\":\"" +
        std::string(reason != nullptr ? reason : "shared_domain_provider_failed") +
        "\"}";
    result.diagnostics_json = with_operator_diagnostics(
        result.diagnostics_json,
        operator_diagnostics_json);
    result.result_json =
        "{\"schema_version\":\"frequency_domain_contract_result.v1\","
        "\"study_product\":\"" +
        std::string(study_product != nullptr ? study_product : "") +
        "\",\"status\":\"" + status_label + "\"}";
    return result;
}

void set_modal_execution(
    FrequencyDomainContractResult &result,
    ModalExecutionTarget target,
    ModalSpectralTransformKind transform,
    const char *engine_id) noexcept
{
    result.modal_execution.execution_target = static_cast<std::uint32_t>(target);
    result.modal_execution.scalar_representation =
        static_cast<std::uint32_t>(ModalScalarRepresentation::complex_double);
    result.modal_execution.spectral_transform_kind = static_cast<std::uint32_t>(transform);
    result.modal_execution.fallback_state = ModalResolvedFallbackState::none;
    result.modal_execution.engine_id = engine_id != nullptr ? engine_id : "unavailable";
    result.modal_execution.fallback_reason = "none";
}

FrequencyDomainContractResult nonzero_k_floquet_k0_poisson_path_unavailable(
    const ModalEigenRequest &request) noexcept
{
    FrequencyDomainContractResult result{};
    result.status = FrequencyDomainStatus::unavailable;
    result.error_message =
        "native FEM modal_eigen nonzero-k Floquet requests cannot use the real k=0 Poisson-airbox path";
    result.diagnostics_json =
        "{\"schema_version\":\"frequency_domain_modal_diagnostics.v1\","
        "\"study_product\":\"modal_eigen\","
        "\"status\":\"unavailable\","
        "\"complete\":false,"
        "\"solver_adapter_status\":\"unsupported\","
        "\"unsupported_reason\":\"nonzero_k_floquet_k0_poisson_path\","
        "\"production_cpu_rejection_reason\":\"nonzero_k_floquet_k0_poisson_path\","
        "\"production_cpu_rejection_scope\":\"selected_spectrum_nonzero_k_floquet_modal\","
        "\"required_operator_contract\":\"bloch_floquet_airbox_shared_domain_operator\","
        "\"required_operator_payload_kind\":\"floquet_airbox_shared_domain_operator\","
        "\"requested_poisson_path\":\"k0_real_shared_domain\","
        "\"spectral_transform\":\"shift_invert\","
        "\"phasor_convention\":\"" +
        std::string(phase_convention_json_label(request.phase_convention)) + "\"}";
    result.diagnostics_json = with_operator_diagnostics(
        std::move(result.diagnostics_json),
        request.operator_request.operator_diagnostics_json);
    result.result_json =
        "{\"schema_version\":\"frequency_domain_modal_result.v1\","
        "\"study_product\":\"modal_eigen\","
        "\"status\":\"unavailable\","
        "\"accepted_mode_count\":0,"
        "\"unsupported_reason\":\"nonzero_k_floquet_k0_poisson_path\","
        "\"required_operator_contract\":\"bloch_floquet_airbox_shared_domain_operator\"}";
    result.result_json = with_operator_diagnostics(
        std::move(result.result_json),
        request.operator_request.operator_diagnostics_json);
    result.artifact_manifest_path.clear();
    return result;
}

bool output_directory_required(int write_partial_artifacts, const char *output_directory) noexcept
{
    return write_partial_artifacts != 0 &&
           (output_directory == nullptr || output_directory[0] == '\0');
}

bool write_text_file(
    const std::filesystem::path &path,
    const char *text,
    std::string &error_message) noexcept
{
    std::error_code error_code;
    std::filesystem::create_directories(path.parent_path(), error_code);
    if (error_code) {
        error_message = "failed to create modal eigen artifact directory: ";
        error_message += error_code.message();
        return false;
    }

    std::ofstream file(path, std::ios::out | std::ios::trunc);
    if (!file) {
        error_message = "failed to open modal eigen artifact for writing";
        return false;
    }
    file << (text != nullptr ? text : "");
    file << "\n";
    if (!file) {
        error_message = "failed to write modal eigen artifact";
        return false;
    }
    return true;
}

bool cancel_requested(const ModalEigenRequest &request) noexcept
{
    return request.cancel_requested != nullptr &&
        request.cancel_requested(request.cancel_user_data) != 0;
}

std::string format_double(double value) noexcept
{
    // JSON has no NaN/Infinity literals. A failed or incomplete modal solve
    // may leave a diagnostic quantity non-finite; encode that state as null
    // so the scientific finite-value gate can reject it explicitly.
    if (!std::isfinite(value)) {
        return "null";
    }
    char buffer[64]{};
    const int written = std::snprintf(buffer, sizeof(buffer), "%.17g", value);
    if (written <= 0 || static_cast<std::size_t>(written) >= sizeof(buffer)) {
        return "0";
    }
    return buffer;
}

std::string k0_demag_operator_probe_json_field(
    const PoissonAirboxK0DemagProbeResult &probe)
{
    if (!probe.requested) {
        return {};
    }
    const auto sample_json = [](const char *name,
                                const PoissonAirboxK0DemagProbeSample &sample) {
        return "\"" + std::string(name) + "\":{" +
            "\"attempted\":" + (sample.attempted ? "true" : "false") +
            ",\"passed\":" + (sample.passed ? "true" : "false") +
            ",\"q_l2_norm\":" + format_double(sample.q_l2_norm) +
            ",\"potential_relative_residual\":" +
                format_double(sample.potential_relative_residual) +
            ",\"potential_residual_normalization\":\"componentwise_absolute_csr_action\"" +
            ",\"potential_action_relative_residual\":" +
                format_double(sample.potential_action_relative_residual) +
            ",\"gauge_constraint_abs\":" +
                format_double(sample.gauge_constraint_abs) +
            ",\"mean_field_a_per_m\":" +
                format_double(sample.mean_field_a_per_m) +
            ",\"mean_magnetization_a_per_m\":" +
                format_double(sample.mean_magnetization_a_per_m) +
            ",\"demag_factor\":" + format_double(sample.demag_factor) +
            ",\"potential_energy_j\":" +
                format_double(sample.potential_energy_j) +
            ",\"magnetic_energy_j\":" +
                format_double(sample.magnetic_energy_j) +
            ",\"energy_form_relative_defect\":" +
                format_double(sample.energy_form_relative_defect) + "}";
    };
    const char *status = probe.passed
        ? "passed"
        : probe.available ? "failed" : "not_observable";
    return std::string("\"poisson_airbox_k0_demag_operator_probe\":{") +
        "\"schema_version\":\"poisson_airbox_k0_demag_operator_probe.v1\"," +
        "\"status\":\"" + std::string(status) + "\"," +
        "\"potential_equation\":\"P_phi_plus_A_phiq_q_equals_zero\"," +
        "\"potential_coefficient_unit\":\"A\"," +
        "\"field_unit\":\"A/m\"," +
        "\"energy_unit\":\"J\"," +
        "\"relative_tolerance\":1e-8," +
        "\"outer_boundary_kind\":\"" +
            escape_json_string(probe.outer_boundary_kind) + "\"," +
        "\"robin_beta\":" + format_double(probe.robin_beta) + "," +
        "\"mu0_t_m_a\":" + format_double(probe.mu0_t_m_a) + "," +
        "\"magnetic_volume_m3\":" +
            format_double(probe.magnetic_volume_m3) + "," +
        sample_json("global_y", probe.global_y) + "," +
        sample_json("global_z", probe.global_z) + "," +
        "\"failure_reason\":\"" +
        escape_json_string(probe.failure_reason) + "\"}";
}

std::string append_json_field(std::string json, const std::string &field)
{
    if (field.empty() || json.empty()) {
        return json;
    }
    const auto is_json_whitespace = [](char value) noexcept {
        return value == ' ' || value == '\t' || value == '\n' || value == '\r';
    };
    std::size_t json_end = json.size();
    while (json_end > 0u && is_json_whitespace(json[json_end - 1u])) {
        --json_end;
    }
    if (json_end == 0u || json[json_end - 1u] != '}') {
        return json;
    }
    std::size_t object_begin = 0u;
    while (object_begin < json_end && is_json_whitespace(json[object_begin])) {
        ++object_begin;
    }
    if (object_begin >= json_end || json[object_begin] != '{') {
        return json;
    }
    std::size_t object_content_end = json_end - 1u;
    while (object_content_end > object_begin + 1u &&
           is_json_whitespace(json[object_content_end - 1u])) {
        --object_content_end;
    }
    const bool object_has_members = object_content_end > object_begin + 1u;
    const std::string trailing_whitespace = json.substr(json_end);
    json.resize(json_end);
    json.pop_back();
    if (object_has_members) {
        json += ',';
    }
    json += field;
    json += '}';
    json += trailing_whitespace;
    return json;
}

std::string modal_request_k_vector_json_field(const ModalEigenRequest &request)
{
    const double *values = request.operator_request.k_vector_rad_m;
    int count = request.operator_request.k_vector_len;
    if ((values == nullptr || count <= 0) && request.has_floquet_k_vector) {
        values = request.floquet_k_vector_rad_per_m;
        count = 3;
    }
    if (values == nullptr || count <= 0) {
        return "";
    }
    std::string field = "\"k_vector_len\":" + std::to_string(count) +
        ",\"k_vector_rad_m\":[";
    for (int index = 0; index < count; ++index) {
        if (index != 0) {
            field += ',';
        }
        field += format_double(values[index]);
    }
    field += ']';
    return field;
}

bool json_has_top_level_field(
    const std::string &json,
    const char *field_name) noexcept
{
    if (json.empty() || field_name == nullptr || field_name[0] == '\0') {
        return false;
    }
    std::size_t first = 0u;
    while (first < json.size()) {
        const char value = json[first];
        if (value != ' ' && value != '\t' && value != '\n' && value != '\r') {
            break;
        }
        ++first;
    }
    if (first == json.size() || json[first] != '{') {
        return false;
    }

    int depth = 0;
    bool in_string = false;
    bool escaped = false;
    for (std::size_t index = first; index < json.size(); ++index) {
        const char value = json[index];
        if (in_string) {
            if (escaped) {
                escaped = false;
            } else if (value == '\\') {
                escaped = true;
            } else if (value == '"') {
                in_string = false;
            }
            continue;
        }
        if (value == '"') {
            if (depth == 1) {
                const std::size_t key_begin = index + 1u;
                std::size_t key_end = key_begin;
                bool key_escaped = false;
                for (; key_end < json.size(); ++key_end) {
                    if (json[key_end] == '\\') {
                        key_escaped = true;
                        ++key_end;
                        continue;
                    }
                    if (json[key_end] == '"') {
                        break;
                    }
                }
                if (key_end == json.size()) {
                    return false;
                }
                std::size_t colon = key_end + 1u;
                while (colon < json.size()) {
                    const char whitespace = json[colon];
                    if (whitespace != ' ' && whitespace != '\t' &&
                        whitespace != '\n' && whitespace != '\r') {
                        break;
                    }
                    ++colon;
                }
                const std::size_t field_length = std::strlen(field_name);
                if (!key_escaped && key_end - key_begin == field_length &&
                    std::strncmp(
                        json.data() + key_begin,
                        field_name,
                        field_length) == 0 &&
                    colon < json.size() && json[colon] == ':') {
                    return true;
                }
                index = key_end;
                continue;
            }
            in_string = true;
            continue;
        }
        if (value == '{' || value == '[') {
            ++depth;
        } else if (value == '}' || value == ']') {
            if (depth == 0) {
                return false;
            }
            --depth;
        }
    }
    return false;
}

#if FULLMAG_HAS_MFEM_STACK
const FullmagFemModalInteractionsExtensionV1 *extract_modal_interactions_extension(
    const FullmagFemModalSharedDomainPayload *payload) noexcept
{
    if (payload == nullptr) {
        return nullptr;
    }
    constexpr std::size_t kMinV20Size =
        offsetof(FullmagFemModalSharedDomainPayload, interactions_extension) +
        sizeof(payload->interactions_extension);
    if (payload->struct_size < kMinV20Size ||
        payload->interactions_extension == nullptr) {
        return nullptr;
    }
    return payload->interactions_extension;
}

bool modal_request_uses_perturbative_damping(
    const ModalEigenRequest &request,
    bool include_gilbert_damping) noexcept
{
    if (!include_gilbert_damping || request.poisson_airbox_shared_domain_enabled == 0) {
        return false;
    }
    const FullmagFemModalInteractionsExtensionV1 *ext =
        extract_modal_interactions_extension(request.poisson_airbox_shared_domain_payload);
    return ext != nullptr &&
        ((ext->flags & FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_DAMPING_PERTURBATIVE_FIRST_ORDER) != 0u);
}

bool compute_perturbative_damping_rate_real_csr(
    const PoissonAirboxSharedDomainCsrMatrix &d_qq,
    const PoissonAirboxSharedDomainCsrMatrix &b_qq,
    const std::complex<double> *q,
    std::size_t q_count,
    double omega_rad_s,
    double *out_gamma_rad_s) noexcept
{
    if (out_gamma_rad_s == nullptr || q == nullptr || q_count == 0u ||
        d_qq.row_count != q_count || d_qq.column_count != q_count ||
        b_qq.row_count != q_count || b_qq.column_count != q_count ||
        !std::isfinite(omega_rad_s) || omega_rad_s <= 0.0) {
        return false;
    }
    std::complex<double> d_quad(0.0, 0.0);
    std::complex<double> b_quad(0.0, 0.0);
    for (std::size_t r = 0u; r < q_count; ++r) {
        std::complex<double> d_row(0.0, 0.0);
        for (std::uint32_t e = d_qq.row_offsets[r]; e < d_qq.row_offsets[r + 1u]; ++e) {
            d_row += d_qq.values[e] * q[d_qq.column_indices[e]];
        }
        d_quad += std::conj(q[r]) * d_row;

        std::complex<double> b_row(0.0, 0.0);
        for (std::uint32_t e = b_qq.row_offsets[r]; e < b_qq.row_offsets[r + 1u]; ++e) {
            b_row += b_qq.values[e] * q[b_qq.column_indices[e]];
        }
        b_quad += std::conj(q[r]) * b_row;
    }
    const double b_imag = std::abs(b_quad.imag());
    if (!std::isfinite(d_quad.real()) || !std::isfinite(b_imag) || b_imag <= 1.0e-300) {
        return false;
    }
    const double gamma_rate = omega_rad_s * std::max(0.0, d_quad.real()) / b_imag;
    if (!std::isfinite(gamma_rate)) {
        return false;
    }
    *out_gamma_rad_s = gamma_rate;
    return true;
}

bool compute_perturbative_damping_rate_complex_csr(
    const PoissonAirboxSharedDomainComplexCsrMatrix &d_qq,
    const PoissonAirboxSharedDomainComplexCsrMatrix &b_qq,
    const std::complex<double> *q,
    std::size_t q_count,
    double omega_rad_s,
    double *out_gamma_rad_s) noexcept
{
    if (out_gamma_rad_s == nullptr || q == nullptr || q_count == 0u ||
        d_qq.row_count != q_count || d_qq.column_count != q_count ||
        b_qq.row_count != q_count || b_qq.column_count != q_count ||
        !std::isfinite(omega_rad_s) || omega_rad_s <= 0.0) {
        return false;
    }
    std::complex<double> d_quad(0.0, 0.0);
    std::complex<double> b_quad(0.0, 0.0);
    for (std::size_t r = 0u; r < q_count; ++r) {
        std::complex<double> d_row(0.0, 0.0);
        for (std::uint32_t e = d_qq.row_offsets[r]; e < d_qq.row_offsets[r + 1u]; ++e) {
            d_row += d_qq.values[e] * q[d_qq.column_indices[e]];
        }
        d_quad += std::conj(q[r]) * d_row;

        std::complex<double> b_row(0.0, 0.0);
        for (std::uint32_t e = b_qq.row_offsets[r]; e < b_qq.row_offsets[r + 1u]; ++e) {
            b_row += b_qq.values[e] * q[b_qq.column_indices[e]];
        }
        b_quad += std::conj(q[r]) * b_row;
    }
    const double b_imag = std::abs(b_quad.imag());
    if (!std::isfinite(d_quad.real()) || !std::isfinite(b_imag) || b_imag <= 1.0e-300) {
        return false;
    }
    const double gamma_rate = omega_rad_s * std::max(0.0, d_quad.real()) / b_imag;
    if (!std::isfinite(gamma_rate)) {
        return false;
    }
    *out_gamma_rad_s = gamma_rate;
    return true;
}

std::string shared_domain_operator_provenance_json(
    const PoissonAirboxSharedDomainAssemblyResult &assembly,
    const char *scope)
{
    if (assembly.operator_digest[0] == '\0' ||
        scope == nullptr || scope[0] == '\0' ||
        assembly.quadrature_provenance_json.empty()) {
        return {};
    }
    const char *damping_mode =
        assembly.damping_mode[0] != '\0' ? assembly.damping_mode : "ignore";
    return "\"shared_domain_operator_provenance\":{"
        "\"schema_version\":\"poisson_airbox_shared_domain_operator_provenance.v1\","
        "\"publisher_lane\":\"fem_cpu\","
        "\"scope\":\"" + escape_json_string(scope) + "\","
        "\"operator_digest\":\"" +
        escape_json_string(assembly.operator_digest) +
        "\",\"damping_mode\":\"" + escape_json_string(damping_mode) +
        "\",\"magnetization_order\":" +
        std::to_string(assembly.magnetization_order) +
        ",\"potential_order\":" +
        std::to_string(assembly.potential_order) +
        ",\"q_dof_count\":" +
        std::to_string(assembly.q_dof_count) +
        ",\"phi_dof_count\":" +
        std::to_string(assembly.phi_dof_count) +
        ",\"static_demag_p1_computed\":" +
        std::string(assembly.static_demag_p1_computed ? "true" : "false") +
        ",\"static_demag_p1_cache_hit\":" +
        std::string(assembly.static_demag_p1_cache_hit ? "true" : "false") +
        ",\"static_demag_p1_max_transverse_torque_a_per_m\":" +
        format_double(assembly.static_demag_p1_max_transverse_torque_a_per_m) +
        ",\"static_demag_max_transverse_torque_node\":" +
        std::to_string(assembly.static_demag_max_transverse_torque_node) +
        ",\"static_demag_max_transverse_torque_xyz\":[" +
        format_double(assembly.static_demag_max_transverse_torque_xyz[0]) + "," +
        format_double(assembly.static_demag_max_transverse_torque_xyz[1]) + "," +
        format_double(assembly.static_demag_max_transverse_torque_xyz[2]) + "]" +
        ",\"quadrature\":" + assembly.quadrature_provenance_json + "}";
}
#endif

void append_shared_domain_operator_provenance(
    FrequencyDomainContractResult &result,
    const std::string &provenance_json)
{
    if (provenance_json.empty()) {
        return;
    }
    constexpr const char *kFieldName = "shared_domain_operator_provenance";
    if (!json_has_top_level_field(result.diagnostics_json, kFieldName)) {
        result.diagnostics_json = append_json_field(
            std::move(result.diagnostics_json), provenance_json);
    }
    if (!json_has_top_level_field(result.result_json, kFieldName)) {
        result.result_json = append_json_field(
            std::move(result.result_json), provenance_json);
    }
}

bool append_shared_domain_cartesian_modes(
    const FullmagFemModalSharedDomainPayload &payload,
    const PoissonAirboxModalEigenResult &poisson_result,
    ModalEigenTypedResult *out_result,
    std::string &error_message)
{
    if (out_result == nullptr || payload.equilibrium_m0_xyz == nullptr ||
        payload.equilibrium_m0_xyz_count == 0u ||
        payload.magnetic_reduced_node == nullptr ||
        payload.magnetic_reduced_node_count == 0u) {
        error_message = "shared-domain modal result is missing the equilibrium or magnetic class payload";
        return false;
    }
    if (payload.equilibrium_m0_xyz_count % 3u != 0u) {
        error_message = "shared-domain equilibrium payload is not xyz-packed";
        return false;
    }
    const std::uint64_t node_count = payload.equilibrium_m0_xyz_count / 3u;
    if (payload.magnetic_reduced_node_count == 0u ||
        payload.magnetic_reduced_node_count > node_count ||
        poisson_result.q_dof_count != 2u * payload.magnetic_reduced_node_count) {
        error_message = "shared-domain modal q dimensions do not match the magnetic class map";
        return false;
    }

    const std::uint32_t inactive_class = std::numeric_limits<std::uint32_t>::max();
    std::vector<double> equilibrium_for_frames(
        payload.equilibrium_m0_xyz,
        payload.equilibrium_m0_xyz + payload.equilibrium_m0_xyz_count);
    for (std::uint64_t node = 0; node < node_count; ++node) {
        const std::uint32_t reduced_node = payload.magnetic_reduced_node[node];
        if (reduced_node == inactive_class) {
            // Shared magnetic/airbox meshes carry zero magnetisation in airbox
            // nodes.  Use the same neutral frame as the operator assembly for
            // those nodes; their tangent amplitudes remain zero below.
            equilibrium_for_frames[3u * node] = 0.0;
            equilibrium_for_frames[3u * node + 1u] = 0.0;
            equilibrium_for_frames[3u * node + 2u] = 1.0;
        } else if (reduced_node >= payload.magnetic_reduced_node_count) {
            error_message = "shared-domain magnetic class map contains an out-of-range node";
            return false;
        }
    }

    std::vector<TangentFrameNode> frames(static_cast<std::size_t>(node_count));
    TangentFrameDiagnostics frame_diagnostics{};
    if (build_tangent_frame(
            equilibrium_for_frames.data(),
            node_count,
            frames.data(),
            &frame_diagnostics) != FrequencyDomainStatus::ok) {
        error_message = frame_diagnostics.error_message;
        return false;
    }

    const std::uint64_t q_dof_count = poisson_result.q_dof_count;
    out_result->mode_delta_m_xyz_complex.clear();
    out_result->mode_delta_m_xyz_complex.reserve(
        poisson_result.accepted_modes.size() * 3u * node_count);
    for (const PoissonAirboxModalEigenResult::AcceptedMode &mode :
         poisson_result.accepted_modes) {
        if (mode.full_vector.size() < q_dof_count + poisson_result.phi_dof_count) {
            error_message = "shared-domain accepted mode vector is shorter than q+phi dimensions";
            return false;
        }
        std::vector<double> tangent_real(static_cast<std::size_t>(2u * node_count), 0.0);
        std::vector<double> tangent_imag(static_cast<std::size_t>(2u * node_count), 0.0);
        for (std::uint64_t node = 0; node < node_count; ++node) {
            const std::uint32_t reduced_node = payload.magnetic_reduced_node[node];
            if (reduced_node == inactive_class) {
                continue;
            }
            if (reduced_node >= payload.magnetic_reduced_node_count) {
                error_message = "shared-domain magnetic class map contains an out-of-range node";
                return false;
            }
            const std::uint64_t reduced_offset = 2u * reduced_node;
            const std::uint64_t node_offset = 2u * node;
            tangent_real[node_offset] = mode.full_vector[reduced_offset].real();
            tangent_real[node_offset + 1u] = mode.full_vector[reduced_offset + 1u].real();
            tangent_imag[node_offset] = mode.full_vector[reduced_offset].imag();
            tangent_imag[node_offset + 1u] = mode.full_vector[reduced_offset + 1u].imag();
        }
        std::vector<double> cartesian_real(static_cast<std::size_t>(3u * node_count), 0.0);
        std::vector<double> cartesian_imag(static_cast<std::size_t>(3u * node_count), 0.0);
        lift_tangent_complex_to_cartesian(
            frames.data(),
            tangent_real.data(),
            tangent_imag.data(),
            node_count,
            cartesian_real.data(),
            cartesian_imag.data());
        for (std::uint64_t component = 0; component < 3u * node_count; ++component) {
            out_result->mode_delta_m_xyz_complex.emplace_back(
                cartesian_real[component], cartesian_imag[component]);
        }
    }
    return true;
}

std::string format_poisson_airbox_modes_json(
    const PoissonAirboxModalEigenResult &result,
    bool metadata_only)
{
    // Keep the serializer fail-closed even if a future caller bypasses the
    // contract-result validation below.  Never index an accepted mode vector
    // until the complete q+phi(+gauge) extent has been checked.
    if (!accepted_modal_mode_vectors_valid(result) ||
        (metadata_only && !accepted_modal_mode_payload_finite(result))) {
        return "[]";
    }
    std::string modes = "[";
    for (std::size_t mode_index = 0; mode_index < result.accepted_modes.size(); ++mode_index) {
        const PoissonAirboxModalEigenResult::AcceptedMode &mode =
            result.accepted_modes[mode_index];
        if (mode_index != 0) {
            modes += ",";
        }
        modes +=
            "{\"mode_index\":" + std::to_string(mode_index) +
            ",\"eigenpair_index\":" + std::to_string(mode.eigenpair_index) +
            ",\"eigenvalue_real\":" + format_double(mode.eigenvalue_real) +
            ",\"eigenvalue_imag\":" + format_double(mode.eigenvalue_imag) +
            ",\"omega_rad_s\":" + format_double(mode.omega_rad_s) +
            ",\"frequency_hz\":" + format_double(mode.frequency_hz) +
            ",\"relative_residual\":" + format_double(mode.relative_residual) +
            ",\"slepc_reported_backward_error\":" +
            format_double(mode.slepc_reported_backward_error) +
            ",\"slepc_reported_relative_error\":" +
            format_double(mode.slepc_reported_relative_error) +
            ",\"full_residual_reconstruction_relative_error\":" +
            format_double(mode.full_residual_reconstruction_relative_error) +
            ",\"magnetic_block_backward_error\":" +
            format_double(mode.magnetic_block_backward_error) +
            ",\"poisson_block_backward_error\":" +
            format_double(mode.poisson_block_backward_error) +
            ",\"gauge_constraint_backward_error\":" +
            format_double(mode.gauge_constraint_backward_error) +
            ",\"magnetic_residual_l2\":" +
            format_double(mode.magnetic_residual_l2) +
            ",\"poisson_residual_l2\":" +
            format_double(mode.poisson_residual_l2) +
            ",\"gauge_residual_abs\":" +
            format_double(mode.gauge_residual_abs) +
            ",\"gauge_mean_abs\":" + format_double(mode.gauge_mean_abs);
        modes += ",\"q_layout\":\"" +
            std::string(result.q_layout_interleaved_node_component
                            ? "interleaved_node_component"
                            : "block_component_node") +
            "\"";
        const std::uint64_t q_count = result.q_dof_count;
        const std::uint64_t phi_count = result.phi_dof_count;
        if (metadata_only) {
            modes += ",\"mode_vector_transport\":\"typed_abi_v18\","
                "\"q_dof_count\":" + std::to_string(q_count) +
                ",\"phi_dof_count\":" + std::to_string(phi_count);
            modes += phi_count == 0
                ? ",\"phi_layout\":null"
                : ",\"phi_layout\":\"native_complex_dof\"";
        } else {
            modes += ",\"mode_vector_real\":[";
            for (std::uint64_t index = 0; index < q_count; ++index) {
                if (index != 0) {
                    modes += ",";
                }
                modes += format_double(mode.full_vector[static_cast<std::size_t>(index)].real());
            }
            modes += "],\"mode_vector_imag\":[";
            for (std::uint64_t index = 0; index < q_count; ++index) {
                if (index != 0) {
                    modes += ",";
                }
                modes += format_double(mode.full_vector[static_cast<std::size_t>(index)].imag());
            }
            modes += "],\"mode_q_real\":[";
            for (std::uint64_t index = 0; index < q_count; ++index) {
                if (index != 0) {
                    modes += ",";
                }
                modes += format_double(mode.full_vector[static_cast<std::size_t>(index)].real());
            }
            modes += "],\"mode_q_imag\":[";
            for (std::uint64_t index = 0; index < q_count; ++index) {
                if (index != 0) {
                    modes += ",";
                }
                modes += format_double(mode.full_vector[static_cast<std::size_t>(index)].imag());
            }
            modes += "],\"mode_phi_real\":[";
            for (std::uint64_t index = 0; index < phi_count; ++index) {
                if (index != 0) {
                    modes += ",";
                }
                modes += format_double(mode.full_vector[static_cast<std::size_t>(q_count + index)].real());
            }
            modes += "],\"mode_phi_imag\":[";
            for (std::uint64_t index = 0; index < phi_count; ++index) {
                if (index != 0) {
                    modes += ",";
                }
                modes += format_double(mode.full_vector[static_cast<std::size_t>(q_count + index)].imag());
            }
            modes += "]";
        }
        // Gauge coefficients are scalar metadata, not bulk vector payloads.
        // Preserve them on both lanes when the descriptor is augmented.
        if (result.gauge_augmented) {
            const std::size_t gauge_index = static_cast<std::size_t>(q_count + phi_count);
            modes += ",\"mode_gauge_real\":" +
                format_double(mode.full_vector[gauge_index].real()) +
                ",\"mode_gauge_imag\":" +
                format_double(mode.full_vector[gauge_index].imag());
        }
        modes += "}";
    }
    modes += "]";
    return modes;
}

void emit_progress(
    const ModalEigenRequest &request,
    double shift_frequency_hz,
    std::uint64_t candidate_mode_count,
    std::uint64_t accepted_mode_count,
    double relative_residual,
    const char *stop_reason = nullptr) noexcept
{
    if (request.progress_callback == nullptr) {
        return;
    }
    const std::string stop_reason_json = stop_reason == nullptr ?
        "null" :
        std::string("\"") + escape_json_string(stop_reason) + "\"";
    char progress_json[1024]{};
    const int written = std::snprintf(
        progress_json,
        sizeof(progress_json),
        "{\"schema_version\":\"fem_frequency_domain_progress.v1\","
        "\"study_product\":\"modal_eigen\","
        "\"solver_phase\":\"solving_shift_invert\","
        "\"execution_lane\":\"validation\","
        "\"requested_mode_count\":%d,"
        "\"accepted_mode_count\":%llu,"
        "\"candidate_mode_count\":%llu,"
        "\"current_shift_hz\":%.17g,"
        "\"shift_frequency_hz\":%.17g,"
        "\"shift_omega_rad_s\":%.17g,"
        "\"outer_iteration\":1,"
        "\"max_outer_iterations\":%d,"
        "\"linear_iteration\":1,"
        "\"max_linear_iterations\":%d,"
        "\"current_residual_relative_l2\":%.17g,"
        "\"target_residual_relative_l2\":%.17g,"
        "\"partial_artifacts_available\":false,"
        "\"latest_artifact_manifest_path\":\"\","
        "\"stop_reason\":%s}",
        request.requested_mode_count,
        static_cast<unsigned long long>(accepted_mode_count),
        static_cast<unsigned long long>(candidate_mode_count),
        shift_frequency_hz,
        shift_frequency_hz,
        2.0 * 3.14159265358979323846264338327950288 * shift_frequency_hz,
        request.max_outer_iterations,
        request.max_linear_iterations,
        relative_residual,
        request.residual_tolerance,
        stop_reason_json.c_str());
    if (written <= 0 || static_cast<std::size_t>(written) >= sizeof(progress_json)) {
        return;
    }
    request.progress_callback(request.progress_user_data, progress_json);
}

void emit_contour_progress(
    const ModalEigenRequest &request,
    const ContourIntervalSolveResult &contour_result) noexcept
{
    if (request.progress_callback == nullptr) {
        return;
    }
    for (const ContourPointSolveDiagnostic &point : contour_result.contour_points) {
        SolverProgressState state{};
        state.study_product = "modal_eigen";
        state.solver_phase = "solving_contour_interval";
        state.execution_lane = "validation";
        state.stop_reason = nullptr;
        state.contour_point_index = static_cast<int>(point.index);
        state.contour_point_count = contour_result.contour_point_count;
        state.linear_iteration = point.linear_iterations;
        state.max_linear_iterations = request.max_linear_iterations;
        char progress_json[1024];
        if (solver_progress_json(state, progress_json, sizeof(progress_json)) == 0) {
            continue;
        }
        request.progress_callback(request.progress_user_data, progress_json);
    }
}

double target_shift_frequency_hz(const ModalEigenRequest &request) noexcept
{
    const char *target_kind = request.target_kind != nullptr ? request.target_kind : "";
    if (std::strcmp(target_kind, "nearest_frequency") == 0) {
        return request.target_frequency_hz;
    }
    if (std::strcmp(target_kind, "frequency_window") == 0) {
        return 0.5 * (request.frequency_min_hz + request.frequency_max_hz);
    }
    return 0.0;
}

bool is_frequency_window(const ModalEigenRequest &request) noexcept
{
    const char *target_kind = request.target_kind != nullptr ? request.target_kind : "";
    return std::strcmp(target_kind, "frequency_window") == 0;
}

FrequencyWindowPartitionRequest partition_request_from_modal_request(
    const ModalEigenRequest &request) noexcept
{
    FrequencyWindowPartitionRequest partition_request{};
    partition_request.frequency_min_hz = request.frequency_min_hz;
    partition_request.frequency_max_hz = request.frequency_max_hz;
    partition_request.requested_mode_count = request.requested_mode_count;
    partition_request.completeness_policy = request.completeness_policy;
    return partition_request;
}

std::string window_completeness_status(
    const FrequencyWindowPartition &partition,
    bool unresolved,
    bool truncated_by_requested_count) noexcept
{
    if (unresolved) {
        return "partial_convergence";
    }
    if (truncated_by_requested_count) {
        return "truncated_by_requested_count";
    }
    if (!partition.uncertified_subwindows.empty() ||
        std::strcmp(partition.certification_method, "none") == 0) {
        return "not_certified";
    }
    return "certified";
}

std::string window_diagnostics_json(
    const ModalEigenRequest &request,
    const FrequencyWindowPartition &partition,
    double accepted_frequency_hz,
    double residual,
    std::uint64_t accepted_mode_count,
    bool unresolved,
    bool truncated_by_requested_count)
{
    if (partition.subwindows.empty()) {
        return "";
    }
    const std::string completeness_status =
        window_completeness_status(partition, unresolved, truncated_by_requested_count);
    double resolved_min_hz = partition.subwindows.front().search_min_hz;
    double resolved_max_hz = partition.subwindows.front().search_max_hz;
    for (const FrequencySubwindow &subwindow : partition.subwindows) {
        resolved_min_hz = std::min(resolved_min_hz, subwindow.search_min_hz);
        resolved_max_hz = std::max(resolved_max_hz, subwindow.search_max_hz);
    }
    const char *additional_modes_may_exist =
        std::strcmp(partition.completeness_policy, "best_effort") == 0 ||
                unresolved || truncated_by_requested_count ?
            "true" :
            "false";

    std::string json =
        "\"requested_window_hz\":[" +
        format_double(request.frequency_min_hz) + "," +
        format_double(request.frequency_max_hz) + "],"
        "\"resolved_search_window_hz\":[" +
        format_double(resolved_min_hz) + "," +
        format_double(resolved_max_hz) + "],"
        "\"window_completeness\":{"
        "\"policy\":\"" +
        std::string(partition.completeness_policy) +
        "\",\"status\":\"" +
        completeness_status +
        "\",\"certification_method\":\"" +
        std::string(partition.certification_method) +
        "\",\"estimated_modes_in_window\":" +
        std::to_string(partition.estimated_modes_in_window) +
        ",\"certified_modes_in_window\":" +
        std::to_string(partition.certified_modes_in_window) +
        ",\"additional_modes_may_exist\":" +
        std::string(additional_modes_may_exist) +
        "},\"subwindows\":[";

    for (std::size_t i = 0; i < partition.subwindows.size(); ++i) {
        const FrequencySubwindow &subwindow = partition.subwindows[i];
        const bool candidate_in_search =
            std::isfinite(accepted_frequency_hz) &&
            accepted_frequency_hz >= subwindow.search_min_hz &&
            accepted_frequency_hz <= subwindow.search_max_hz;
        const bool accepted_in_requested =
            accepted_mode_count > 0 &&
            std::isfinite(accepted_frequency_hz) &&
            accepted_frequency_hz >= subwindow.requested_min_hz &&
            accepted_frequency_hz <= subwindow.requested_max_hz;
        const char *stop_reason = unresolved ?
            "max_iterations" :
            (accepted_in_requested ? "converged" : "window_exhausted");
        if (i > 0) {
            json += ",";
        }
        json +=
            "{\"index\":" +
            std::to_string(subwindow.index) +
            ",\"requested_hz\":[" +
            format_double(subwindow.requested_min_hz) + "," +
            format_double(subwindow.requested_max_hz) +
            "],\"search_hz\":[" +
            format_double(subwindow.search_min_hz) + "," +
            format_double(subwindow.search_max_hz) +
            "],\"shift_hz\":" +
            format_double(subwindow.shift_hz) +
            ",\"outer_iterations\":" +
            std::to_string(unresolved ? 0 : 1) +
            ",\"linear_iterations_total\":" +
            std::to_string(unresolved ? 0 : 1) +
            ",\"candidate_modes\":" +
            std::to_string(candidate_in_search ? 1 : 0) +
            ",\"accepted_modes\":" +
            std::to_string(accepted_in_requested ? 1 : 0) +
            ",\"residual_max\":" +
            format_double(candidate_in_search ? residual : 0.0) +
            ",\"stop_reason\":\"" +
            stop_reason +
            "\"}";
    }
    json += "]";
    return json;
}

void apply_contour_certification_to_partition(
    FrequencyWindowPartition &partition,
    const ContourIntervalSolveResult &contour_result) noexcept
{
    partition.certification_method =
        contour_result.count_certificate ?
            "contour_interval_count" :
            "contour_interval_best_effort";
    partition.estimated_modes_in_window = contour_result.estimated_mode_count;
    partition.certified_modes_in_window =
        contour_result.count_certificate ? contour_result.estimated_mode_count : 0;
    if (contour_result.count_certificate) {
        partition.uncertified_subwindows.clear();
    }
}

bool load_tiny_validation_matrix(
    const double *matrix_row_major,
    const double *diagonal,
    double out_matrix[4]) noexcept
{
    if (matrix_row_major != nullptr) {
        for (int i = 0; i < 4; ++i) {
            out_matrix[i] = matrix_row_major[i];
        }
        return true;
    }
    if (diagonal != nullptr) {
        out_matrix[0] = diagonal[0];
        out_matrix[1] = 0.0;
        out_matrix[2] = 0.0;
        out_matrix[3] = diagonal[1];
        return true;
    }
    return false;
}

double complex_vector_norm2(const std::complex<double> v[2]) noexcept
{
    return std::sqrt(std::norm(v[0]) + std::norm(v[1]));
}

FrequencyDomainContractResult unresolved_window_result(
    const ModalEigenRequest &request,
    const FrequencyWindowPartition &partition) noexcept
{
    FrequencyDomainContractResult result{};
    result.status = FrequencyDomainStatus::solve_error;
    result.error_message =
        "native FEM modal_eigen frequency window did not resolve before max_outer_iterations";
    std::string diagnostics =
        "{\"schema_version\":\"frequency_domain_modal_diagnostics.v1\","
        "\"study_product\":\"modal_eigen\","
        "\"status\":\"solve_error\","
        "\"complete\":false,"
        "\"execution_lane\":\"validation\","
        "\"progress_schema_version\":\"fem_frequency_domain_progress.v1\","
        "\"tiny_validation_solver\":true,"
        "\"stop_reason\":\"max_iterations\",";
    diagnostics += window_diagnostics_json(
        request,
        partition,
        std::numeric_limits<double>::quiet_NaN(),
        0.0,
        0,
        true,
        false);
    diagnostics += "}";
    result.diagnostics_json = with_operator_diagnostics(
        diagnostics,
        request.operator_request.operator_diagnostics_json);
    result.result_json =
        "{\"schema_version\":\"frequency_domain_modal_result.v1\","
        "\"study_product\":\"modal_eigen\","
        "\"status\":\"solve_error\","
        "\"accepted_mode_count\":0,"
        "\"window_completeness\":\"partial_convergence\"}";
    return result;
}

FrequencyDomainContractResult contour_interval_error_result(
    const ModalEigenRequest &request,
    FrequencyWindowPartition partition,
    const ModalSolverSelection &selection,
    const ContourIntervalSolveResult &contour_result) noexcept
{
    apply_contour_certification_to_partition(partition, contour_result);
    FrequencyDomainContractResult result{};
    result.status = FrequencyDomainStatus::solve_error;
    const char *stop_reason = contour_result.stop_reason != nullptr ?
        contour_result.stop_reason :
        "partial_convergence";
    result.error_message =
        std::strcmp(stop_reason, "linear_solver_unavailable") == 0 ?
            "native FEM modal_eigen contour interval solver requires a positive linear iteration budget" :
            "native FEM modal_eigen contour interval solver did not certify the requested window";
    const bool unresolved =
        std::strcmp(stop_reason, "max_iterations") == 0;
    std::string diagnostics =
        "{\"schema_version\":\"frequency_domain_modal_diagnostics.v1\","
        "\"study_product\":\"modal_eigen\","
        "\"status\":\"solve_error\","
        "\"complete\":false,"
        "\"execution_lane\":\"validation\","
        "\"progress_schema_version\":\"fem_frequency_domain_progress.v1\","
        "\"production_solver_available\":false,"
        "\"tiny_validation_solver\":true,"
        "\"resolved_solver_family\":\"" +
        std::string(selection.family) +
        "\",\"solver_selection_reason\":\"" +
        std::string(selection.reason) +
        "\",\"solver_family\":\"contour_interval_validation\","
        "\"stop_reason\":\"" +
        std::string(stop_reason) +
        "\",";
    diagnostics += window_diagnostics_json(
        request,
        partition,
        std::numeric_limits<double>::quiet_NaN(),
        0.0,
        0,
        unresolved,
        false);
    diagnostics += ",";
    diagnostics += contour_interval_diagnostics_json(contour_result);
    diagnostics += "}";
    result.diagnostics_json = with_operator_diagnostics(
        diagnostics,
        request.operator_request.operator_diagnostics_json);
    result.result_json =
        "{\"schema_version\":\"frequency_domain_modal_result.v1\","
        "\"study_product\":\"modal_eigen\","
        "\"status\":\"solve_error\","
        "\"accepted_mode_count\":0,"
        "\"window_completeness\":\"" +
        window_completeness_status(partition, unresolved, false) +
        "\"}";
    return result;
}

FrequencyDomainContractResult contour_interval_ok_result(
    const ModalEigenRequest &request,
    FrequencyWindowPartition partition,
    const ModalSolverSelection &selection,
    const ContourIntervalSolveResult &contour_result) noexcept
{
    apply_contour_certification_to_partition(partition, contour_result);
    FrequencyDomainContractResult result{};
    const ContourIntervalMode &mode = contour_result.modes.front();
    emit_contour_progress(request, contour_result);
    const std::string window_diagnostics = window_diagnostics_json(
        request,
        partition,
        mode.frequency_hz,
        mode.relative_residual,
        static_cast<std::uint64_t>(contour_result.accepted_mode_count),
        false,
        false);
    const std::string completeness_status =
        window_completeness_status(partition, false, false);

    result.status = FrequencyDomainStatus::ok;
    result.error_message.clear();
    result.diagnostics_json =
        "{\"schema_version\":\"frequency_domain_modal_diagnostics.v1\","
        "\"study_product\":\"modal_eigen\","
        "\"status\":\"ok\","
        "\"complete\":true,"
        "\"execution_lane\":\"validation\","
        "\"progress_schema_version\":\"fem_frequency_domain_progress.v1\","
        "\"production_solver_available\":false,"
        "\"tiny_validation_solver\":true,"
        "\"algebraic_form\":\"first_order_complex\","
        "\"resolved_solver_family\":\"" +
        std::string(selection.family) +
        "\",\"solver_selection_reason\":\"" +
        std::string(selection.reason) +
        "\",\"solver_family\":\"contour_interval_validation\","
        "\"slepc_problem_type\":\"validation_not_slepc\","
        "\"conjugate_pair_policy\":\"keep_positive_frequency_partner\","
        "\"requested_mode_count\":" +
        std::to_string(request.requested_mode_count) +
        ",\"accepted_mode_count\":" +
        std::to_string(contour_result.accepted_mode_count) +
        ",\"candidate_mode_count\":" +
        std::to_string(contour_result.estimated_mode_count) +
        ",\"relative_residual_max\":" +
        format_double(mode.relative_residual) +
        ",";
    result.diagnostics_json += window_diagnostics;
    result.diagnostics_json += ",";
    result.diagnostics_json += contour_interval_diagnostics_json(contour_result);
    result.diagnostics_json += "}";
    result.diagnostics_json = with_operator_diagnostics(
        result.diagnostics_json,
        request.operator_request.operator_diagnostics_json);
    result.result_json =
        "{\"schema_version\":\"frequency_domain_modal_result.v1\","
        "\"study_product\":\"modal_eigen\","
        "\"status\":\"ok\","
        "\"accepted_mode_count\":" +
        std::to_string(contour_result.accepted_mode_count) + ","
        "\"frequency_hz\":" +
        format_double(mode.frequency_hz) +
        ",\"omega_rad_s\":" +
        format_double(mode.omega_rad_s) +
        ",\"eigenvalue_real\":" +
        format_double(std::real(mode.eigenvalue)) +
        ",\"eigenvalue_imag\":" +
        format_double(std::imag(mode.eigenvalue)) + ","
        "\"relative_residual\":" +
        format_double(mode.relative_residual) +
        ",\"shift_frequency_hz\":" +
        format_double(target_shift_frequency_hz(request)) +
        ",\"window_completeness\":\"" +
        completeness_status +
        "\"}";
    result.artifact_manifest_path.clear();
    return result;
}

FrequencyDomainContractResult interrupted_result(
    const ModalEigenRequest &request,
    const char *message,
    const char *stop_reason) noexcept
{
    FrequencyDomainContractResult result{};
    result.status = FrequencyDomainStatus::interrupted;
    result.error_message = message != nullptr ? message : "";
    result.diagnostics_json =
        "{\"schema_version\":\"frequency_domain_modal_diagnostics.v1\","
        "\"study_product\":\"modal_eigen\","
        "\"status\":\"interrupted\","
        "\"complete\":false,"
        "\"execution_lane\":\"validation\","
        "\"progress_schema_version\":\"fem_frequency_domain_progress.v1\","
        "\"tiny_validation_solver\":true,"
        "\"stop_reason\":\"" +
        std::string(stop_reason != nullptr ? stop_reason : "cancel_requested") +
        "\"}";
    result.diagnostics_json = with_operator_diagnostics(
        result.diagnostics_json,
        request.operator_request.operator_diagnostics_json);
    result.result_json =
        "{\"schema_version\":\"frequency_domain_modal_result.v1\","
        "\"study_product\":\"modal_eigen\","
        "\"status\":\"interrupted\","
        "\"accepted_mode_count\":0}";
    return result;
}

FrequencyDomainContractResult slepc_tiny_validation_result(
    const ModalEigenRequest &request,
    const double stiffness[4],
    const double gyrotropic_mass[4]) noexcept
{
    constexpr double kTwoPi = 2.0 * 3.14159265358979323846264338327950288;
    const double shift_frequency_hz = target_shift_frequency_hz(request);
    SLEPcTinyGyrotropicModalEigenRequest slepc_request{};
    slepc_request.tangent_dof_count =
        static_cast<int>(request.tiny_validation_tangent_dof_count);
    slepc_request.stiffness_matrix_row_major = stiffness;
    slepc_request.gyrotropic_matrix_row_major = gyrotropic_mass;
    // This adapter is restricted to two toy tangent coordinates. Its explicit
    // positive reference metric is separate from the gyrotropic pencil mass;
    // generic production callers must still supply their physical FE metric.
    constexpr double toy_tangent_mass[4] = {1.0, 0.0, 0.0, 1.0};
    slepc_request.tangent_mass_matrix_row_major = toy_tangent_mass;
    slepc_request.requested_mode_count = request.requested_mode_count;
    slepc_request.target_frequency_hz = shift_frequency_hz;
    slepc_request.frequency_min_hz = request.frequency_min_hz;
    slepc_request.frequency_max_hz = request.frequency_max_hz;
    slepc_request.residual_tolerance = request.residual_tolerance;
    slepc_request.max_outer_iterations = request.max_outer_iterations;
    slepc_request.max_linear_iterations = request.max_linear_iterations;
    slepc_request.phase_convention = request.phase_convention;

    const SLEPcTinyGyrotropicModalEigenResult slepc_result =
        solve_slepc_tiny_gyrotropic_modal_eigen(slepc_request);
    FrequencyDomainContractResult result{};
    const char *status = slepc_result.ok ? "ok" : "solve_error";
    result.status = slepc_result.ok ?
        FrequencyDomainStatus::ok :
        FrequencyDomainStatus::solve_error;
    result.error_message = slepc_result.ok ?
        "" :
        "native FEM modal_eigen validation SLEPc shift-invert solve failed";
    if (slepc_result.ok) {
        emit_progress(
            request,
            shift_frequency_hz,
            static_cast<std::uint64_t>(slepc_result.converged_eigenpair_count),
            static_cast<std::uint64_t>(slepc_result.accepted_mode_count),
            slepc_result.max_relative_residual);
    }
    result.diagnostics_json =
        "{\"schema_version\":\"frequency_domain_modal_diagnostics.v1\","
        "\"study_product\":\"modal_eigen\","
        "\"status\":\"" +
        std::string(status) +
        "\",\"complete\":" +
        std::string(slepc_result.ok ? "true" : "false") +
        ",\"execution_lane\":\"validation\","
        "\"progress_schema_version\":\"fem_frequency_domain_progress.v1\","
        "\"production_solver_available\":false,"
        "\"tiny_validation_solver\":true,"
        "\"solver_adapter\":\"" +
        std::string(slepc_result.solver_adapter) +
        "\",\"solver_family\":\"slepc_shift_invert_validation\","
        "\"eps_type\":\"" +
        std::string(slepc_result.eps_type) +
        "\",\"slepc_problem_type\":\"" +
        std::string(slepc_result.problem_type) +
        "\",\"spectral_transform\":\"" +
        std::string(slepc_result.spectral_transform) +
        "\",\"which_eigenpairs\":\"" +
        std::string(slepc_result.which_eigenpairs) +
        "\",\"ksp_type\":\"" +
        std::string(slepc_result.ksp_type) +
        "\",\"pc_type\":\"" +
        std::string(slepc_result.pc_type) +
        "\",\"ksp_rtol\":" +
        format_double(slepc_result.ksp_rtol) +
        ",\"ksp_atol\":" +
        format_double(slepc_result.ksp_atol) +
        ",\"ksp_max_iterations\":" +
        std::to_string(slepc_result.ksp_max_iterations) +
        ",\"ksp_final_residual\":" +
        format_double(slepc_result.ksp_final_residual) +
        ",\"positive_frequency_filter\":\"select_positive_frequency_mode(map_eigenvalue(lambda, phase_convention), exclude_zero_frequency)\","
        "\"zero_frequency_mode_policy\":\"exclude_zero_frequency\","
        "\"eigenvalue_representation\":\"canonical_complex_lambda\","
        "\"eigenvalue_to_frequency\":\"map_eigenvalue(lambda, phase_convention).frequency_hz\","
        "\"conjugate_pair_policy\":\"keep_positive_frequency_partner\","
        "\"requested_mode_count\":" +
        std::to_string(request.requested_mode_count) +
        ",\"accepted_mode_count\":" +
        std::to_string(slepc_result.accepted_mode_count) +
        ",\"candidate_mode_count\":" +
        std::to_string(slepc_result.converged_eigenpair_count) +
        ",\"shift_frequency_hz\":" +
        format_double(shift_frequency_hz) +
        ",\"shift_omega_rad_s\":" +
        format_double(kTwoPi * shift_frequency_hz) +
        ",\"outer_iteration\":" +
        std::to_string(slepc_result.outer_iterations) +
        ",\"linear_iteration\":1,"
        "\"relative_residual_max\":" +
        format_double(slepc_result.max_relative_residual);
    if (!slepc_result.ok) {
        result.diagnostics_json +=
            ",\"stop_reason\":\"" +
            std::string(
                slepc_result.unsupported_reason != nullptr &&
                        slepc_result.unsupported_reason[0] != '\0' ?
                    slepc_result.unsupported_reason :
                    "slepc_validation_solve_failed") +
            "\"";
    }
    result.diagnostics_json += "}";
    result.diagnostics_json = with_operator_diagnostics(
        result.diagnostics_json,
        request.operator_request.operator_diagnostics_json);

    result.result_json =
        "{\"schema_version\":\"frequency_domain_modal_result.v1\","
        "\"study_product\":\"modal_eigen\","
        "\"status\":\"" +
        std::string(status) +
        "\",\"solver_adapter\":\"" +
        std::string(slepc_result.solver_adapter) +
        "\",\"eigenvalue_representation\":\"canonical_complex_lambda\","
        "\"eigenvalue_to_frequency\":\"map_eigenvalue(lambda, phase_convention).frequency_hz\","
        "\"accepted_mode_count\":" +
        std::to_string(slepc_result.accepted_mode_count);
    if (slepc_result.ok) {
        const ModeKinematics kinematics = map_eigenvalue(
            {slepc_result.lambda_real, slepc_result.lambda_imag},
            request.phase_convention);
        result.result_json +=
            ",\"frequency_hz\":" +
            format_double(kinematics.frequency_hz) +
            ",\"omega_rad_s\":" +
            format_double(kinematics.omega_rad_s) +
            ",\"eigenvalue_real\":" +
            format_double(slepc_result.lambda_real) +
            ",\"eigenvalue_imag\":" +
            format_double(slepc_result.lambda_imag) +
            ",\"relative_residual\":" +
            format_double(slepc_result.relative_residual);
    }
    result.result_json +=
        ",\"shift_frequency_hz\":" +
        format_double(shift_frequency_hz) +
        ",\"shift_omega_rad_s\":" +
        format_double(kTwoPi * shift_frequency_hz) +
        "}";
    result.artifact_manifest_path.clear();
    set_modal_execution(
        result,
        ModalExecutionTarget::validation,
        ModalSpectralTransformKind::shift_invert,
        "slepc_tiny_validation");
    return result;
}

FrequencyDomainContractResult solve_tiny_validation_modal_problem(
    const ModalEigenRequest &request) noexcept
{
    FrequencyDomainContractResult result{};
    if (request.tiny_validation_tangent_dof_count != 2) {
        return validation_error_result(
            "modal_eigen",
            "modal tiny validation currently requires exactly two tangent DOFs",
            "tiny_validation_requires_two_dofs",
            request.operator_request.operator_diagnostics_json);
    }
    if (cancel_requested(request)) {
        return interrupted_result(
            request,
            "native FEM modal_eigen validation solve was interrupted before shift-invert",
            "cancel_requested");
    }

    double stiffness[4]{};
    double gyrotropic_mass[4]{};
    if (!load_tiny_validation_matrix(
            request.tiny_validation_stiffness_matrix_row_major,
            request.tiny_validation_stiffness_diagonal,
            stiffness) ||
        !load_tiny_validation_matrix(
            request.tiny_validation_mass_matrix_row_major,
            request.tiny_validation_mass_diagonal,
            gyrotropic_mass)) {
        return validation_error_result(
            "modal_eigen",
            "modal tiny validation requires stiffness and gyrotropic mass matrices",
            "tiny_validation_missing_matrices",
            request.operator_request.operator_diagnostics_json);
    }
    FrequencyWindowPartition partition{};
    if (is_frequency_window(request)) {
        partition = partition_frequency_window(partition_request_from_modal_request(request));
        if (partition.subwindows.empty()) {
            return validation_error_result(
                "modal_eigen",
                "modal frequency_window requires finite ordered non-negative bounds",
                "invalid_frequency_window",
                request.operator_request.operator_diagnostics_json);
        }
        const ModalSolverSelection selection =
            select_modal_solver_for_frequency_window(
                request.frequency_min_hz,
                request.frequency_max_hz,
                request.eigensolver_family);
        if (std::strcmp(selection.family, "contour_interval") == 0) {
            ContourIntervalSolverRequest contour_request{};
            contour_request.frequency_min_hz = request.frequency_min_hz;
            contour_request.frequency_max_hz = request.frequency_max_hz;
            contour_request.requested_mode_count = request.requested_mode_count;
            contour_request.residual_tolerance = request.residual_tolerance;
            contour_request.max_outer_iterations = request.max_outer_iterations;
            contour_request.max_linear_iterations = request.max_linear_iterations;
            contour_request.eigensolver_family = request.eigensolver_family;
            contour_request.completeness_policy = request.completeness_policy;
            contour_request.contour_point_count = 16;
            contour_request.tangent_dof_count = request.tiny_validation_tangent_dof_count;
            contour_request.stiffness_matrix_row_major = stiffness;
            contour_request.gyrotropic_mass_matrix_row_major = gyrotropic_mass;
            const ContourIntervalSolveResult contour_result =
                solve_tiny_contour_interval(contour_request);
            if (!contour_result.ok || contour_result.modes.empty()) {
                return contour_interval_error_result(
                    request,
                    partition,
                    selection,
                    contour_result);
            }
            return contour_interval_ok_result(
                request,
                partition,
                selection,
                contour_result);
        }
        if (request.max_outer_iterations <= 0) {
            return unresolved_window_result(request, partition);
        }
    }

#if FULLMAG_FEM_WITH_SLEPC
    if (!is_frequency_window(request)) {
        return slepc_tiny_validation_result(request, stiffness, gyrotropic_mass);
    }
#endif

    const double det_g =
        gyrotropic_mass[0] * gyrotropic_mass[3] -
        gyrotropic_mass[1] * gyrotropic_mass[2];
    const double coeff_linear =
        -stiffness[0] * gyrotropic_mass[3] -
        stiffness[3] * gyrotropic_mass[0] +
        stiffness[1] * gyrotropic_mass[2] +
        stiffness[2] * gyrotropic_mass[1];
    const double det_k =
        stiffness[0] * stiffness[3] -
        stiffness[1] * stiffness[2];
    if (!std::isfinite(det_g) || std::abs(det_g) <= 1.0e-18) {
        result.status = FrequencyDomainStatus::solve_error;
        result.error_message =
            "modal tiny validation gyrotropic mass matrix is singular";
        result.diagnostics_json =
            "{\"schema_version\":\"frequency_domain_modal_diagnostics.v1\","
            "\"study_product\":\"modal_eigen\","
            "\"status\":\"solve_error\","
            "\"complete\":false,"
            "\"execution_lane\":\"validation\","
            "\"tiny_validation_solver\":true,"
            "\"tiny_validation_gyrotropic_mass_matrix_row_major\":[" +
            format_double(gyrotropic_mass[0]) + "," +
            format_double(gyrotropic_mass[1]) + "," +
            format_double(gyrotropic_mass[2]) + "," +
            format_double(gyrotropic_mass[3]) +
            "],\"tiny_validation_gyrotropic_mass_determinant\":" +
            format_double(det_g) + ",\"stop_reason\":null}";
        result.diagnostics_json = with_operator_diagnostics(
            result.diagnostics_json,
            request.operator_request.operator_diagnostics_json);
        result.result_json =
            "{\"schema_version\":\"frequency_domain_modal_result.v1\","
            "\"study_product\":\"modal_eigen\","
            "\"status\":\"solve_error\","
            "\"accepted_mode_count\":0}";
        return result;
    }

    const std::complex<double> discriminant(
        coeff_linear * coeff_linear - 4.0 * det_g * det_k,
        0.0);
    const std::complex<double> sqrt_discriminant = std::sqrt(discriminant);
    const std::complex<double> lambda_candidates[2] = {
        (-coeff_linear - sqrt_discriminant) / (2.0 * det_g),
        (-coeff_linear + sqrt_discriminant) / (2.0 * det_g),
    };
    const double shift_frequency_hz = target_shift_frequency_hz(request);
    const bool canonical_complex_lambda_representation =
        request.tiny_validation_stiffness_matrix_row_major != nullptr ||
        request.tiny_validation_mass_matrix_row_major != nullptr;
    const char *const eigenvalue_representation =
        canonical_complex_lambda_representation ?
            "canonical_complex_lambda" :
            "legacy_real_angular_frequency_diagonal";
    const char *const eigenvalue_to_frequency =
        canonical_complex_lambda_representation ?
            "map_eigenvalue(lambda, phase_convention).frequency_hz" :
            "legacy_real_angular_frequency_to_canonical_lambda_then_map_eigenvalue";
    std::complex<double> chosen_lambda(
        std::numeric_limits<double>::quiet_NaN(),
        std::numeric_limits<double>::quiet_NaN());
    double chosen_omega = std::numeric_limits<double>::quiet_NaN();
    double chosen_frequency_hz = std::numeric_limits<double>::quiet_NaN();
    double best_shift_distance = std::numeric_limits<double>::infinity();
    std::uint64_t candidate_mode_count = 0;
    for (std::complex<double> lambda_candidate : lambda_candidates) {
        if (!std::isfinite(lambda_candidate.real()) ||
            !std::isfinite(lambda_candidate.imag())) {
            continue;
        }
        const ComplexEigenvalue canonical_lambda =
            canonical_complex_lambda_representation ?
                ComplexEigenvalue{std::real(lambda_candidate), std::imag(lambda_candidate)} :
                ComplexEigenvalue{
                    0.0,
                    request.phase_convention == FrequencyDomainPhaseConvention::exp_i_omega_t ?
                        std::real(lambda_candidate) :
                        -std::real(lambda_candidate)};
        const ModeKinematics kinematics = map_eigenvalue(
            canonical_lambda,
            request.phase_convention);
        if (!select_positive_frequency_mode(
                kinematics,
                ZeroFrequencyModePolicy::exclude)) {
            continue;
        }
        const double omega_candidate = kinematics.omega_rad_s;
        const double frequency_hz = kinematics.frequency_hz;
        ++candidate_mode_count;
        const char *target_kind = request.target_kind != nullptr ? request.target_kind : "";
        bool in_target = true;
        if (std::strcmp(target_kind, "frequency_window") == 0) {
            in_target =
                frequency_hz >= request.frequency_min_hz &&
                frequency_hz <= request.frequency_max_hz;
        }
        if (!in_target) {
            continue;
        }
        const double shift_distance = std::abs(frequency_hz - shift_frequency_hz);
        if (!std::isfinite(chosen_omega) || shift_distance < best_shift_distance) {
            best_shift_distance = shift_distance;
            chosen_lambda = lambda_candidate;
            chosen_omega = omega_candidate;
            chosen_frequency_hz = frequency_hz;
        }
    }
    if (!std::isfinite(chosen_omega)) {
        result.status = FrequencyDomainStatus::solve_error;
        result.error_message =
            "modal tiny validation found no positive-frequency mode in the requested target";
        result.diagnostics_json =
            "{\"schema_version\":\"frequency_domain_modal_diagnostics.v1\","
            "\"study_product\":\"modal_eigen\","
            "\"status\":\"solve_error\","
            "\"complete\":false,"
            "\"execution_lane\":\"validation\","
            "\"tiny_validation_solver\":true,"
            "\"eigenvalue_representation\":\"" +
            std::string(eigenvalue_representation) + "\","
            "\"zero_frequency_mode_policy\":\"exclude_zero_frequency\","
            "\"eigenvalue_to_frequency\":\"" +
            std::string(eigenvalue_to_frequency) + "\","
            "\"stop_reason\":null}";
        result.diagnostics_json = with_operator_diagnostics(
            result.diagnostics_json,
            request.operator_request.operator_diagnostics_json);
        result.result_json =
            "{\"schema_version\":\"frequency_domain_modal_result.v1\","
            "\"study_product\":\"modal_eigen\","
            "\"status\":\"solve_error\","
            "\"eigenvalue_representation\":\"" +
            std::string(eigenvalue_representation) + "\","
            "\"accepted_mode_count\":0}";
        return result;
    }

    const std::complex<double> pencil[4] = {
        stiffness[0] - chosen_lambda * gyrotropic_mass[0],
        stiffness[1] - chosen_lambda * gyrotropic_mass[1],
        stiffness[2] - chosen_lambda * gyrotropic_mass[2],
        stiffness[3] - chosen_lambda * gyrotropic_mass[3],
    };
    std::complex<double> eigenvector[2] = {-pencil[1], pencil[0]};
    if (std::fmax(std::abs(eigenvector[0]), std::abs(eigenvector[1])) <= 1.0e-15) {
        eigenvector[0] = -pencil[3];
        eigenvector[1] = pencil[2];
    }
    const double eigenvector_norm = complex_vector_norm2(eigenvector);
    if (!(eigenvector_norm > 0.0) || !std::isfinite(eigenvector_norm)) {
        result.status = FrequencyDomainStatus::solve_error;
        result.error_message =
            "modal tiny validation failed to construct an eigenvector";
        result.diagnostics_json =
            "{\"schema_version\":\"frequency_domain_modal_diagnostics.v1\","
            "\"study_product\":\"modal_eigen\","
            "\"status\":\"solve_error\","
            "\"complete\":false,"
            "\"execution_lane\":\"validation\","
            "\"tiny_validation_solver\":true,"
            "\"stop_reason\":null}";
        result.diagnostics_json = with_operator_diagnostics(
            result.diagnostics_json,
            request.operator_request.operator_diagnostics_json);
        result.result_json =
            "{\"schema_version\":\"frequency_domain_modal_result.v1\","
            "\"study_product\":\"modal_eigen\","
            "\"status\":\"solve_error\","
            "\"accepted_mode_count\":0}";
        return result;
    }
    eigenvector[0] /= eigenvector_norm;
    eigenvector[1] /= eigenvector_norm;

    const std::complex<double> k_phi[2] = {
        stiffness[0] * eigenvector[0] + stiffness[1] * eigenvector[1],
        stiffness[2] * eigenvector[0] + stiffness[3] * eigenvector[1],
    };
    const std::complex<double> g_phi[2] = {
        gyrotropic_mass[0] * eigenvector[0] + gyrotropic_mass[1] * eigenvector[1],
        gyrotropic_mass[2] * eigenvector[0] + gyrotropic_mass[3] * eigenvector[1],
    };
    const std::complex<double> residual[2] = {
        k_phi[0] - chosen_lambda * g_phi[0],
        k_phi[1] - chosen_lambda * g_phi[1],
    };
    const double residual_norm = complex_vector_norm2(residual);
    const double denom =
        complex_vector_norm2(k_phi) +
        std::abs(chosen_lambda) * complex_vector_norm2(g_phi);
    const double relative_residual =
        denom > 0.0 ? residual_norm / denom : std::numeric_limits<double>::infinity();
    if (!(relative_residual <= request.residual_tolerance)) {
        result.status = FrequencyDomainStatus::solve_error;
        result.error_message =
            "modal tiny validation found a mode but residual exceeded tolerance";
        result.diagnostics_json =
            "{\"schema_version\":\"frequency_domain_modal_diagnostics.v1\","
            "\"study_product\":\"modal_eigen\","
            "\"status\":\"solve_error\","
            "\"complete\":false,"
            "\"execution_lane\":\"validation\","
            "\"tiny_validation_solver\":true,"
            "\"stop_reason\":null}";
        result.diagnostics_json = with_operator_diagnostics(
            result.diagnostics_json,
            request.operator_request.operator_diagnostics_json);
        result.result_json =
            "{\"schema_version\":\"frequency_domain_modal_result.v1\","
            "\"study_product\":\"modal_eigen\","
            "\"status\":\"solve_error\","
            "\"accepted_mode_count\":0}";
        return result;
    }

    std::uint64_t accepted_mode_count = 1;
    bool truncated_by_requested_count = false;
    if (is_frequency_window(request)) {
        ModalCandidate candidate{};
        candidate.frequency_hz = chosen_frequency_hz;
        candidate.relative_residual = relative_residual;
        candidate.mode = {eigenvector[0], eigenvector[1]};
        const std::vector<ModalCandidate> filtered = filter_modes_for_window(
            std::vector<ModalCandidate>{candidate},
            request.frequency_min_hz,
            request.frequency_max_hz,
            request.residual_tolerance);
        constexpr double identity_mass[4] = {
            1.0, 0.0,
            0.0, 1.0,
        };
        std::vector<ModalCandidate> deduplicated =
            deduplicate_modes_by_frequency_and_overlap(
                filtered,
                identity_mass,
                2,
                1.0e-6,
                1.0e3,
                0.90);
        if (request.requested_mode_count > 0 &&
            static_cast<int>(deduplicated.size()) > request.requested_mode_count) {
            deduplicated.resize(static_cast<std::size_t>(request.requested_mode_count));
            truncated_by_requested_count = true;
        }
        accepted_mode_count = deduplicated.size();
        if (deduplicated.empty()) {
            result.status = FrequencyDomainStatus::solve_error;
            result.error_message =
                "modal tiny validation found no accepted mode in the requested frequency window";
            result.diagnostics_json =
                "{\"schema_version\":\"frequency_domain_modal_diagnostics.v1\","
                "\"study_product\":\"modal_eigen\","
                "\"status\":\"solve_error\","
                "\"complete\":false,"
                "\"execution_lane\":\"validation\","
                "\"tiny_validation_solver\":true,"
                "\"stop_reason\":\"window_exhausted\",";
            result.diagnostics_json += window_diagnostics_json(
                request,
                partition,
                chosen_frequency_hz,
                relative_residual,
                0,
                false,
                false);
            result.diagnostics_json += "}";
            result.diagnostics_json = with_operator_diagnostics(
                result.diagnostics_json,
                request.operator_request.operator_diagnostics_json);
            result.result_json =
                "{\"schema_version\":\"frequency_domain_modal_result.v1\","
                "\"study_product\":\"modal_eigen\","
                "\"status\":\"solve_error\","
                "\"accepted_mode_count\":0,"
                "\"window_completeness\":\"window_exhausted\"}";
            return result;
        }
    }

    if (cancel_requested(request)) {
        return interrupted_result(
            request,
            "native FEM modal_eigen validation solve was interrupted during shift-invert",
            "cancel_requested");
    }

    emit_progress(
        request,
        shift_frequency_hz,
        candidate_mode_count,
        accepted_mode_count,
        relative_residual);

    const std::string window_diagnostics =
        is_frequency_window(request) ?
            window_diagnostics_json(
                request,
                partition,
                chosen_frequency_hz,
                relative_residual,
                accepted_mode_count,
                false,
                truncated_by_requested_count) :
            "";
    const std::string completeness_status =
        is_frequency_window(request) ?
            window_completeness_status(partition, false, truncated_by_requested_count) :
            "";
    result.status = FrequencyDomainStatus::ok;
    result.error_message.clear();
    result.diagnostics_json =
        "{\"schema_version\":\"frequency_domain_modal_diagnostics.v1\","
        "\"study_product\":\"modal_eigen\","
        "\"status\":\"ok\","
        "\"complete\":true,"
        "\"execution_lane\":\"validation\","
        "\"progress_schema_version\":\"fem_frequency_domain_progress.v1\","
        "\"production_solver_available\":false,"
        "\"tiny_validation_solver\":true,"
        "\"algebraic_form\":\"first_order_complex\","
        "\"solver_family\":\"analytic_validation_shift_target\","
        "\"slepc_problem_type\":\"validation_not_slepc\","
        "\"positive_frequency_filter\":\"select_positive_frequency_mode(map_eigenvalue(lambda, phase_convention), exclude_zero_frequency)\","
        "\"zero_frequency_mode_policy\":\"exclude_zero_frequency\","
        "\"eigenvalue_representation\":\"" +
        std::string(eigenvalue_representation) + "\","
        "\"eigenvalue_to_frequency\":\"" +
        std::string(eigenvalue_to_frequency) + "\","
        "\"conjugate_pair_policy\":\"keep_positive_frequency_partner\","
        "\"requested_mode_count\":" +
        std::to_string(request.requested_mode_count) +
        ",\"accepted_mode_count\":" +
        std::to_string(accepted_mode_count) + ","
        "\"candidate_mode_count\":" +
        std::to_string(candidate_mode_count) +
        ",\"shift_frequency_hz\":" +
        format_double(shift_frequency_hz) +
        ",\"shift_omega_rad_s\":" +
        format_double(omega_rad_s_from_frequency_hz(shift_frequency_hz)) +
        ",\"outer_iteration\":1,"
        "\"linear_iteration\":1,"
        "\"relative_residual_max\":" +
        format_double(relative_residual);
    if (!window_diagnostics.empty()) {
        result.diagnostics_json += ",";
        result.diagnostics_json += window_diagnostics;
    }
    result.diagnostics_json += "}";
    result.diagnostics_json = with_operator_diagnostics(
        result.diagnostics_json,
        request.operator_request.operator_diagnostics_json);
    result.result_json =
        "{\"schema_version\":\"frequency_domain_modal_result.v1\","
        "\"study_product\":\"modal_eigen\","
        "\"status\":\"ok\","
        "\"eigenvalue_representation\":\"" +
        std::string(eigenvalue_representation) + "\","
        "\"accepted_mode_count\":" +
        std::to_string(accepted_mode_count) + ","
        "\"frequency_hz\":" +
        format_double(chosen_frequency_hz) +
        ",\"omega_rad_s\":" +
        format_double(chosen_omega) +
        ",\"eigenvalue_real\":" +
        format_double(std::real(chosen_lambda)) +
        ",\"eigenvalue_imag\":" +
        format_double(std::imag(chosen_lambda)) + ","
        "\"relative_residual\":" +
        format_double(relative_residual) +
        ",\"shift_frequency_hz\":" +
        format_double(shift_frequency_hz) +
        ",\"shift_omega_rad_s\":" +
        format_double(omega_rad_s_from_frequency_hz(shift_frequency_hz));
    if (is_frequency_window(request)) {
        result.result_json += ",\"window_completeness\":\"";
        result.result_json += completeness_status;
        result.result_json += "\"";
    }
    result.result_json += "}";
    result.artifact_manifest_path.clear();
    return result;
}

} // namespace

bool apply_poisson_airbox_iteration_policy(
    PoissonAirboxEigenBlockProblem &problem,
    const ModalEigenRequest &request) noexcept
{
    if (request.max_outer_iterations < 0 || request.max_linear_iterations < 0) {
        return false;
    }
    const bool preserve_omitted =
        request.execution_target == ModalExecutionTarget::production_gpu;
    if (request.max_outer_iterations != 0 || !preserve_omitted) {
        problem.max_outer_iterations =
            static_cast<std::uint32_t>(request.max_outer_iterations);
    }
    if (request.max_linear_iterations != 0 || !preserve_omitted) {
        problem.max_linear_iterations =
            static_cast<std::uint32_t>(request.max_linear_iterations);
    }
    return true;
}

#if FULLMAG_FEM_CUDSS_SHIFT_ENABLED && FULLMAG_HAS_MFEM_STACK
namespace {

constexpr char kFloquetCudssEngine[] =
    "native_fem.frequency_domain.floquet_airbox_gpu_augmented_cudss.v1";

FrequencyDomainContractResult floquet_cudss_request_error(
    const ModalEigenRequest &request, const char *reason, const char *message)
{
    auto result = validation_error_result(
        "modal_eigen", message, reason, request.operator_request.operator_diagnostics_json);
    set_modal_execution(result, ModalExecutionTarget::production_gpu,
                        ModalSpectralTransformKind::shift_invert, kFloquetCudssEngine);
    return result;
}

bool floquet_cudss_request_is_conservative(const ModalEigenRequest &request)
{
    const bool damping_ignored =
        request.operator_request.damping_policy == nullptr ||
        std::strcmp(request.operator_request.damping_policy, "ignore") == 0;
    const bool damping_included =
        request.operator_request.damping_policy != nullptr &&
        std::strcmp(request.operator_request.damping_policy, "include") == 0;
    const bool perturbative_damping =
        modal_request_uses_perturbative_damping(request, damping_included);
    const bool valid_alpha =
        std::isfinite(request.operator_request.alpha) &&
        request.operator_request.alpha >= 0.0;
    const bool nearest_target =
        request.target_kind != nullptr &&
        std::strcmp(request.target_kind, "nearest_frequency") == 0;
    const bool window_target =
        request.target_kind != nullptr &&
        std::strcmp(request.target_kind, "frequency_window") == 0 &&
        std::isfinite(request.frequency_min_hz) &&
        std::isfinite(request.frequency_max_hz) &&
        request.frequency_min_hz >= 0.0 &&
        request.frequency_max_hz > request.frequency_min_hz;
    return valid_alpha &&
        (damping_ignored || perturbative_damping) &&
        request.phase_convention == FrequencyDomainPhaseConvention::exp_i_omega_t &&
        request.scalar_representation == ModalScalarRepresentation::complex_double &&
        (nearest_target || window_target) &&
        request.requested_mode_count > 0;
}

FrequencyDomainContractResult solve_gpu_floquet_shared_domain(
    const ModalEigenRequest &request,
    const FloquetSharedDomainSparseModalOperator &phase_operator,
    const PoissonAirboxSharedDomainAssemblyResult &assembly,
    const std::string &assembly_provenance)
{
    const auto &payload = *request.poisson_airbox_shared_domain_payload;
    const auto &k = phase_operator.k_rad_per_m;
    constexpr double two_pi = 6.283185307179586476925286766559;
    const bool has_nontrivial_magnetic_phase = std::any_of(
        assembly.floquet_periodic_pairs.begin(), assembly.floquet_periodic_pairs.end(),
        [&](const FloquetDescriptorPeriodicPair &pair) {
            const auto phase = k[0] * pair.translation_m[0] + k[1] * pair.translation_m[1] +
                k[2] * pair.translation_m[2];
            return pair.magnetic_active && std::isfinite(phase) &&
                std::abs(std::remainder(phase, two_pi)) > 1.0e-12;
        });
    const bool coercive_boundary =
        std::strcmp(assembly.boundary_kind, "poisson_robin") == 0 ||
        std::strcmp(assembly.boundary_kind, "poisson_dtn_robin") == 0 ||
        std::strcmp(assembly.boundary_kind, "poisson_robin_local") == 0 ||
        std::strcmp(assembly.boundary_kind, "poisson_dirichlet") == 0;
    const bool gauge_supported = coercive_boundary
        ? std::strcmp(assembly.gauge_policy, "none") == 0
        : std::strcmp(assembly.boundary_kind, "pure_neumann") == 0 &&
          std::strcmp(assembly.gauge_policy, "require_invertible") == 0;
    if ((!coercive_boundary && !has_nontrivial_magnetic_phase) || !gauge_supported) {
        return floquet_cudss_request_error(
            request, "cudss_floquet_phase_or_gauge_unsupported",
            "FEM GPU cuDSS Floquet needs a coercive outer boundary or a nontrivial signed phase on a magnetic seam, and an invertible potential block");
    }

    const bool is_window =
        request.target_kind != nullptr &&
        std::strcmp(request.target_kind, "frequency_window") == 0;
    PoissonAirboxEigenBlockProblem problem;
    problem.q_dof_count = phase_operator.q_complex_dof_count;
    problem.phi_dof_count = phase_operator.phi_dof_count;
    problem.magnetization_order = assembly.magnetization_order > 0u ? assembly.magnetization_order : 1u;
    problem.potential_order = assembly.potential_order > 0u ? assembly.potential_order : 1u;
    problem.target_kind = is_window ? "frequency_window" : "nearest_frequency";
    problem.target_frequency_hz = is_window
        ? 0.5 * (request.frequency_min_hz + request.frequency_max_hz)
        : request.target_frequency_hz;
    problem.frequency_min_hz = is_window ? request.frequency_min_hz : 0.0;
    problem.frequency_max_hz = is_window ? request.frequency_max_hz : 0.0;
    problem.requested_mode_count = static_cast<std::uint32_t>(request.requested_mode_count);
    constexpr double descriptor_tolerance = 1.0e-8;
    if (!apply_poisson_airbox_iteration_policy(problem, request) ||
        !std::isfinite(request.residual_tolerance) || request.residual_tolerance < 0.0) {
        return floquet_cudss_request_error(
            request, "cudss_floquet_iteration_policy_invalid", "Invalid GPU Floquet iteration or residual policy");
    }
    if (request.residual_tolerance != 0.0) {
        problem.residual_tolerance = request.residual_tolerance;
    }
    problem.residual_tolerance = std::min(problem.residual_tolerance, descriptor_tolerance);
    problem.demag_kind = "floquet_airbox";
    problem.assembly_kind = "mfem_weak_form_shared_domain";
    problem.outer_boundary_kind = assembly.boundary_kind;
    problem.gauge_policy = assembly.gauge_policy;
    problem.gauge_reason = coercive_boundary ? "coercive_outer_boundary" : "invertible_nonzero_k_phase";
    problem.robin_beta =
        assembly.k0_demag_probe.robin_beta > 0.0 ? assembly.k0_demag_probe.robin_beta : payload.robin_beta;
    problem.production_shared_domain = true;
    problem.mesh_generation_identity = payload.mesh_generation_identity;
    problem.equilibrium_digest = payload.equilibrium_digest;
    problem.bias_field_sample_signature = payload.bias_field_sample_signature;
    problem.boundary_gauge_digest = payload.boundary_gauge_digest;
    problem.operator_input_digest = assembly.operator_digest;
    problem.cancel_requested = request.cancel_requested;
    problem.cancel_user_data = request.cancel_user_data;
    problem.progress_callback = request.progress_callback;
    problem.progress_user_data = request.progress_user_data;

    const gpu::FloquetAirboxAugmentedPencilView blocks{
        *phase_operator.a_qq, *phase_operator.b_qq, *phase_operator.p,
        *phase_operator.a_qphi, *phase_operator.a_phiq};
    auto solved = std::make_unique<PoissonAirboxModalEigenResult>();
    FrequencyDomainContractResult result;
    result.status = solve_floquet_airbox_modal_eigen_gpu_augmented(
        problem, blocks, k, phase_operator.mu0_T_m_A, solved.get());
    set_modal_execution(result, ModalExecutionTarget::production_gpu,
                        ModalSpectralTransformKind::shift_invert, kFloquetCudssEngine);
    result.error_message = solved->error_message;
    result.diagnostics_json = solved->diagnostics_json;
    result.modal_gpu_attestation = std::move(solved->gpu_execution_attestation);
    const std::string k_field = modal_request_k_vector_json_field(request);
    result.diagnostics_json = append_json_field(std::move(result.diagnostics_json), k_field);
    if (result.status != FrequencyDomainStatus::ok) {
        result.result_json = result.diagnostics_json;
        append_shared_domain_operator_provenance(result, assembly_provenance);
        return result;
    }

    const std::size_t q_count = solved->q_dof_count;
    const std::size_t phi_count = solved->phi_dof_count;
    result.modal_eigen.q_dof_count = q_count;
    result.modal_eigen.phi_dof_count = phi_count;
    std::string modes_json = R"json("modes":[)json";
    const auto mode_failure = [&](const char *reason) {
        result.status = FrequencyDomainStatus::operator_error;
        result.modal_eigen = {};
        result.error_message = reason;
        replace_json_status(result.diagnostics_json, "operator_error");
        result.diagnostics_json = append_json_field(
            std::move(result.diagnostics_json), R"json("mode_vector_transport_error":")json" +
                escape_json_string(reason) + '"');
        result.result_json = result.diagnostics_json;
        append_shared_domain_operator_provenance(result, assembly_provenance);
        return result;
    };
    if ((!is_window && solved->accepted_modes.size() != problem.requested_mode_count) ||
        (is_window && solved->accepted_modes.size() > problem.requested_mode_count)) {
        return mode_failure("cudss_floquet_mode_count_mismatch");
    }
    for (const auto &mode : solved->accepted_modes) {
        if (mode.full_vector.size() != q_count + phi_count) {
            return mode_failure("cudss_floquet_mode_shape_invalid");
        }
        const auto phi_begin = mode.full_vector.begin() + static_cast<std::ptrdiff_t>(q_count);
        std::vector<std::complex<double>> q(mode.full_vector.begin(), phi_begin);
        std::vector<std::complex<double>> phi(phi_begin, mode.full_vector.end());
        const std::complex<double> certified_lambda(mode.eigenvalue_real, mode.eigenvalue_imag);
        FloquetDeviceModeCertificate certificate;
        if (!certify_floquet_device_mode(
                phase_operator, q, phi, certified_lambda, problem.residual_tolerance, certificate)) {
            return mode_failure("cudss_floquet_full_descriptor_certificate_failed");
        }
        std::complex<double> lambda = certified_lambda;
        if (phase_operator.perturbative_damping && phase_operator.d_qq != nullptr) {
            double gamma_rate = 0.0;
            if (compute_perturbative_damping_rate_complex_csr(
                    *phase_operator.d_qq,
                    *phase_operator.b_qq,
                    q.data(),
                    q.size(),
                    mode.omega_rad_s,
                    &gamma_rate)) {
                lambda = std::complex<double>(-gamma_rate, certified_lambda.imag());
            }
        }
        const double residual = std::max({mode.relative_residual, certificate.magnetic_relative_residual,
            certificate.potential_relative_residual, certificate.scalar_phase_seam_relative_residual,
            certificate.tangent_frame_seam_relative_residual,
            certificate.cartesian_magnetic_seam_relative_residual, certificate.equilibrium_pair_relative_residual});
        result.modal_eigen.mode_lambda.push_back(lambda);
        result.modal_eigen.mode_residuals.push_back(residual);
        result.modal_eigen.mode_q_complex.insert(result.modal_eigen.mode_q_complex.end(), q.begin(), q.end());
        result.modal_eigen.mode_phi_complex.insert(result.modal_eigen.mode_phi_complex.end(), phi.begin(), phi.end());
        result.modal_eigen.mode_delta_m_xyz_complex.insert(
            result.modal_eigen.mode_delta_m_xyz_complex.end(),
            certificate.cartesian_delta_m.begin(), certificate.cartesian_delta_m.end());
        if (mode.eigenpair_index != 0) {
            modes_json += ',';
        }
        modes_json += R"json({"mode_vector_transport":"typed_abi_v18","mode_index":)json" +
            std::to_string(mode.eigenpair_index) +
            R"json(,"q_dof_count":)json" + std::to_string(q_count) +
            R"json(,"phi_dof_count":)json" + std::to_string(phi_count) +
            R"json(,"potential_dof_count":)json" + std::to_string(phi_count) +
            R"json(,"floquet_mode_vector_physical_complex":true,)json"
            R"json("q_layout":"interleaved_node_component","phi_layout":"complex_coefficients",)json"
            R"json("potential_representation":"complex_coefficients",)json"
            R"json("floquet_descriptor_certified":true,"floquet_full_descriptor_certified":true,)json"
            R"json("floquet_seam_frame_certified":true,"floquet_gauge_policy_satisfied":true,)json"
            R"json("floquet_geometric_bc_certified":false,"gauge_constraint_backward_error":null,)json"
            R"json("gauge_constraint_policy":"nonzero_k_poisson_without_mean_constraint",)json"
            R"json("poisson_boundary_kind":")json" + std::string(assembly.boundary_kind) +
            R"json(","poisson_gauge_policy":")json" + assembly.gauge_policy +
            R"json(","eigenvalue_real":)json" + format_double(lambda.real()) +
            R"json(,"eigenvalue_imag":)json" + format_double(lambda.imag()) +
            R"json(,"omega_rad_s":)json" + format_double(mode.omega_rad_s) +
            R"json(,"frequency_hz":)json" + format_double(mode.frequency_hz) +
            R"json(,"relative_residual":)json" + format_double(residual) +
            R"json(,"magnetic_block_backward_error":)json" + format_double(mode.magnetic_block_backward_error) +
            R"json(,"poisson_block_backward_error":)json" + format_double(mode.poisson_block_backward_error) +
            R"json(,"magnetic_relative_residual":)json" + format_double(mode.magnetic_block_backward_error) +
            R"json(,"potential_relative_residual":)json" + format_double(mode.poisson_block_backward_error) +
            R"json(,"floquet_full_magnetic_relative_residual":)json" +
                format_double(certificate.magnetic_relative_residual) +
            R"json(,"floquet_full_potential_relative_residual":)json" +
                format_double(certificate.potential_relative_residual) +
            R"json(,"floquet_scalar_phase_seam_relative_residual":)json" +
                format_double(certificate.scalar_phase_seam_relative_residual) +
            R"json(,"floquet_tangent_frame_seam_relative_residual":)json" +
                format_double(certificate.tangent_frame_seam_relative_residual) +
            R"json(,"floquet_cartesian_magnetic_seam_relative_residual":)json" +
                format_double(certificate.cartesian_magnetic_seam_relative_residual) +
            R"json(,"floquet_equilibrium_pair_relative_residual":)json" +
                format_double(certificate.equilibrium_pair_relative_residual) + '}';
    }
    modes_json += ']';
    const char *spectrum_completeness = !is_window
        ? "selected_only"
        : (solved->window_complete ? "certified_window" : "incomplete_window");
    result.result_json = R"json({"schema_version":"frequency_domain_modal_result.v1",)json"
        R"json("study_product":"modal_eigen","status":"ok","complete":true,)json"
        R"json("solver_adapter":"floquet_airbox_gpu_augmented_cudss",)json"
        R"json("execution_lane":"production_gpu","cpu_fallback":"disabled",)json"
        R"json("fallback_used":false,"demag_kind":"floquet_airbox",)json"
        R"json("phasor_convention":"exp_i_omega_t","lambda_convention":"lambda_eq_i_omega",)json"
        R"json("spectrum_completeness":")json" + std::string(spectrum_completeness) +
        R"json(","window_complete":)json" + std::string(solved->window_complete ? "true" : "false") +
        R"json(,"accepted_mode_count":)json" + std::to_string(solved->accepted_modes.size()) +
        ',' + modes_json + '}';
    result.result_json = append_json_field(std::move(result.result_json), k_field);
    append_shared_domain_operator_provenance(result, assembly_provenance);
    return result;
}

} // namespace
#endif

FrequencyDomainContractResult solve_modal_eigen_contract(
    const ModalEigenRequest &request) noexcept
{
    if (!supported_frequency_domain_abi(request.abi_version) ||
        !supported_frequency_domain_abi(request.operator_request.abi_version)) {
        return validation_error_result(
            "modal_eigen",
            "native FEM modal_eigen request uses an unsupported ABI version",
            "unsupported_abi_version",
            request.operator_request.operator_diagnostics_json);
    }
    if (!valid_modal_request_enums(request)) {
        return validation_error_result(
            "modal_eigen",
            "native FEM modal_eigen request uses an unknown enum value",
            "unknown_modal_enum",
            request.operator_request.operator_diagnostics_json);
    }
    if (request.poisson_airbox_block_enabled != 0 &&
        (request.max_outer_iterations < 0 || request.max_linear_iterations < 0)) {
        return validation_error_result(
            "modal_eigen", "Poisson-airbox iteration budgets must be non-negative",
            "poisson_airbox_iteration_budget_invalid",
            request.operator_request.operator_diagnostics_json);
    }
    const char *damping_policy = request.operator_request.damping_policy;
    const bool include_gilbert_damping = damping_policy != nullptr &&
        std::strcmp(damping_policy, "include") == 0;
    if (damping_policy != nullptr &&
        std::strcmp(damping_policy, "ignore") != 0 &&
        !include_gilbert_damping) {
        return validation_error_result(
            "modal_eigen",
            "native FEM modal_eigen request uses an invalid damping_policy",
            "invalid_modal_damping_policy",
            request.operator_request.operator_diagnostics_json);
    }
#if FULLMAG_HAS_MFEM_STACK
    const bool perturbative_damping =
        modal_request_uses_perturbative_damping(request, include_gilbert_damping);
#else
    const bool perturbative_damping = false;
#endif
    if (request.poisson_airbox_shared_domain_enabled != 0 &&
        include_gilbert_damping &&
        request.execution_target == ModalExecutionTarget::production_gpu &&
        !perturbative_damping) {
        FrequencyDomainContractResult result = shared_domain_provider_failure_result(
            FrequencyDomainStatus::unavailable,
            "modal_eigen",
            "native FEM modal_eigen exact damping is unavailable on GPU cuDSS Hermitian shared-domain solvers; use CPU or request first-order perturbative damping",
            "shared_domain_exact_damping_unavailable",
            request.operator_request.operator_diagnostics_json);
        set_modal_execution(
            result,
            request.execution_target,
            request.spectral_transform_kind,
            "shared_domain_exact_damping_unavailable");
        return result;
    }
    const bool wants_cartesian_delta_m =
        request.result_field_representation != ModalResultFieldRepresentation::tangent_q;
    if (wants_cartesian_delta_m &&
        (request.poisson_airbox_shared_domain_enabled == 0 ||
         request.poisson_airbox_shared_domain_payload == nullptr)) {
        return validation_error_result(
            "modal_eigen",
            "native FEM modal_eigen Cartesian delta_m output requires an accepted tangent-to-Cartesian basis",
            "missing_tangent_to_cartesian_basis",
            request.operator_request.operator_diagnostics_json);
    }
    DynamicPencilMetadata canonical_metadata{};
    char metadata_error[128]{};
    if (canonicalize_dynamic_pencil_metadata(
            magnetic_pencil_metadata(request),
            &canonical_metadata,
            metadata_error,
            sizeof(metadata_error)) != FrequencyDomainStatus::ok) {
        const std::string message =
            "native FEM modal_eigen dynamic pencil metadata is invalid: " +
            std::string(metadata_error);
        return validation_error_result(
            "modal_eigen",
            message.c_str(),
            "invalid_dynamic_pencil_metadata",
            request.operator_request.operator_diagnostics_json);
    }
    if (output_directory_required(request.write_partial_artifacts, request.output_directory)) {
        return validation_error_result(
            "modal_eigen",
            "native FEM modal_eigen write_partial_artifacts requires output_directory",
            "missing_output_directory",
            request.operator_request.operator_diagnostics_json);
    }
    if (!modal_request_floquet_k_vector_is_valid_if_declared(request)) {
        FrequencyDomainContractResult result = validation_error_result(
            "modal_eigen",
            "native FEM modal_eigen Floquet wavevector must contain exactly three finite components when supplied",
            "invalid_floquet_wavevector",
            request.operator_request.operator_diagnostics_json);
        return result;
    }
    if (request.tiny_validation_enabled != 0 &&
        request.execution_target == ModalExecutionTarget::production_gpu) {
        FrequencyDomainContractResult result = validation_error_result(
            "modal_eigen",
            "native FEM modal_eigen production_gpu cannot use a tiny validation fixture",
            "tiny_validation_production_gpu_conflict",
            request.operator_request.operator_diagnostics_json);
        set_modal_execution(
            result,
            request.execution_target,
            request.spectral_transform_kind,
            "production_gpu_tiny_validation_rejected");
        return result;
    }
    if (request.tiny_validation_enabled != 0) {
        FrequencyDomainContractResult result = solve_tiny_validation_modal_problem(request);
        set_modal_execution(
            result,
            ModalExecutionTarget::validation,
            ModalSpectralTransformKind::shift_invert,
            "tiny_validation_modal_eigen");
        return result;
    }
    ModalEigenRequest effective_request = request;
    std::vector<double> floquet_dynamic_demag_k_storage;
    bool native_nonzero_k_shared_domain_provider = false;
    std::string k0_shared_domain_provenance;
    std::string assembled_operator_provenance;
#if FULLMAG_HAS_MFEM_STACK
    PoissonAirboxSharedDomainAssemblyResult native_floquet_sparse_assembly{};
    FloquetSharedDomainSparseModalOperator native_floquet_sparse_operator{};
#endif
    std::string floquet_potential_certificate;
    FloquetPotentialReconstruction floquet_reconstruction;
#if FULLMAG_HAS_MFEM_STACK
    /*
     * The runner-owned shared-domain Floquet request intentionally carries
     * no Rust-materialised K/G/M matrices.  Consume that one mesh/material/
     * equilibrium payload directly and retain its sparse complex phase
     * blocks for the native MatShell owner.  The legacy dense provider below
     * remains available only for direct callers that explicitly supplied the
     * old dense magnetic descriptor (including the bounded contour fixture).
     */
    const bool has_legacy_dense_magnetic_descriptor =
        request.mfem_operator_enabled != 0 &&
        request.mfem_tangent_dof_count > 0 &&
        request.mfem_stiffness_matrix_row_major != nullptr &&
        request.mfem_gyrotropic_matrix_row_major != nullptr;
    const bool shared_domain_floquet = modal_request_is_nonzero_k_floquet(request) &&
        request.operator_request.include_demag != 0 &&
        request.poisson_airbox_shared_domain_enabled != 0 &&
        request.poisson_airbox_shared_domain_payload != nullptr &&
        !has_legacy_dense_magnetic_descriptor;
#if FULLMAG_FEM_CUDSS_SHIFT_ENABLED
    const bool gpu_floquet = shared_domain_floquet &&
        request.execution_target == ModalExecutionTarget::production_gpu;
    if (gpu_floquet && !floquet_cudss_request_is_conservative(request)) {
        return floquet_cudss_request_error(
            request, "cudss_floquet_requires_conservative_single_k_nearest",
            "FEM GPU cuDSS Floquet requires one complex FP64 k point, ignored damping, and a nearest-frequency or frequency-window target");
    }
#else
    constexpr bool gpu_floquet = false;
#endif
    if (shared_domain_floquet &&
        (request.execution_target == ModalExecutionTarget::production_cpu ||
         request.execution_target == ModalExecutionTarget::auto_select ||
         gpu_floquet)) {
        if (request.execution_target == ModalExecutionTarget::auto_select) {
            effective_request.execution_target = ModalExecutionTarget::production_cpu;
        }
        std::array<double, 3> floquet_k{};
        if (!modal_request_floquet_k_vector(request, floquet_k)) {
            FrequencyDomainContractResult result = validation_error_result(
                "modal_eigen",
                "native FEM nonzero-k Floquet shared-domain provider requires a finite 3D wavevector",
                "invalid_floquet_wavevector",
                request.operator_request.operator_diagnostics_json);
            set_modal_execution(
                result,
                request.execution_target,
                request.spectral_transform_kind,
                gpu_floquet ? "native_fem.frequency_domain.floquet_airbox_gpu_augmented_cudss.v1"
                            : "production_cpu_floquet_airbox_sparse_shared_domain_validation");
            return result;
        }
        const FrequencyDomainStatus provider_status =
            assemble_poisson_airbox_shared_domain_payload(
                *request.poisson_airbox_shared_domain_payload,
                &native_floquet_sparse_assembly,
                request.floquet_periodic_pairs,
                request.floquet_periodic_pair_count,
                &floquet_k,
                nullptr,
                false,
                nullptr,
                include_gilbert_damping && !perturbative_damping,
                perturbative_damping,
                request.operator_request.alpha);
        const FrequencyDomainStatus terminal_status =
            resolve_shared_domain_provider_terminal_status(
                provider_status,
                native_floquet_sparse_assembly.floquet_sparse_operator_ready);
        if (terminal_status != FrequencyDomainStatus::ok) {
            FrequencyDomainContractResult result = shared_domain_provider_failure_result(
                terminal_status,
                "modal_eigen",
                native_floquet_sparse_assembly.error_message[0] != '\0'
                    ? native_floquet_sparse_assembly.error_message
                    : "native FEM nonzero-k Floquet shared-domain sparse provider failed to assemble",
                "floquet_shared_domain_sparse_assembly_failed",
                request.operator_request.operator_diagnostics_json);
            set_modal_execution(
                result,
                request.execution_target,
                request.spectral_transform_kind,
                gpu_floquet ? "native_fem.frequency_domain.floquet_airbox_gpu_augmented_cudss.v1"
                            : "production_cpu_floquet_airbox_sparse_shared_domain_provider");
            return result;
        }
        assembled_operator_provenance =
            shared_domain_operator_provenance_json(
                native_floquet_sparse_assembly,
                "floquet_sparse_shared_domain_assembly");
        native_floquet_sparse_operator.a_qq =
            &native_floquet_sparse_assembly.floquet_a_qq;
        native_floquet_sparse_operator.b_qq =
            &native_floquet_sparse_assembly.floquet_b_qq;
        native_floquet_sparse_operator.d_qq = perturbative_damping
            ? &native_floquet_sparse_assembly.floquet_d_qq
            : nullptr;
        native_floquet_sparse_operator.perturbative_damping = perturbative_damping;
        native_floquet_sparse_operator.p =
            &native_floquet_sparse_assembly.floquet_p;
        native_floquet_sparse_operator.a_qphi =
            &native_floquet_sparse_assembly.floquet_a_qphi;
        native_floquet_sparse_operator.a_phiq =
            &native_floquet_sparse_assembly.floquet_a_phiq;
        native_floquet_sparse_operator.positive_tangent_mass =
            &native_floquet_sparse_assembly.floquet_positive_tangent_mass;
        native_floquet_sparse_operator.q_complex_dof_count =
            native_floquet_sparse_assembly.floquet_a_qq.row_count;
        native_floquet_sparse_operator.phi_dof_count =
            native_floquet_sparse_assembly.floquet_p.row_count;
        native_floquet_sparse_operator.uniform_transverse_probe_q_y =
            &native_floquet_sparse_assembly.floquet_uniform_transverse_probe_q_y;
        native_floquet_sparse_operator.uniform_transverse_probe_q_z =
            &native_floquet_sparse_assembly.floquet_uniform_transverse_probe_q_z;
        native_floquet_sparse_operator.full_descriptor_assembly =
            &native_floquet_sparse_assembly;
        native_floquet_sparse_operator.k_rad_per_m = floquet_k;
        native_floquet_sparse_operator.mu0_T_m_A = fullmag::fem::kMu0;
        native_floquet_sparse_operator.boundary_kind =
            native_floquet_sparse_assembly.boundary_kind;
        native_floquet_sparse_operator.gauge_policy =
            native_floquet_sparse_assembly.gauge_policy;
#if FULLMAG_FEM_CUDSS_SHIFT_ENABLED
        if (gpu_floquet) {
            return solve_gpu_floquet_shared_domain(
                request, native_floquet_sparse_operator, native_floquet_sparse_assembly,
                assembled_operator_provenance);
        }
#endif
        effective_request.floquet_shared_domain_operator =
            &native_floquet_sparse_operator;
        effective_request.mfem_sparse_operator_enabled = 1;
        effective_request.mfem_operator_enabled = 0;
        effective_request.mfem_tangent_dof_count = 0;
        effective_request.mfem_stiffness_matrix_row_major = nullptr;
        effective_request.mfem_gyrotropic_matrix_row_major = nullptr;
        effective_request.mfem_mass_matrix_row_major = nullptr;
        effective_request.dynamic_demag_k_tangent_matrix_row_major = nullptr;
        effective_request.dynamic_demag_k_tangent_matrix_value_count = 0;
        native_nonzero_k_shared_domain_provider = true;
    }
    if (modal_request_is_nonzero_k_floquet(request) &&
        request.execution_target == ModalExecutionTarget::production_cpu &&
        request.operator_request.include_demag != 0 &&
        request.poisson_airbox_shared_domain_enabled != 0 &&
        request.poisson_airbox_shared_domain_payload != nullptr &&
        has_legacy_dense_magnetic_descriptor &&
        !native_nonzero_k_shared_domain_provider) {
        std::array<double, 3> floquet_k{};
        if (!modal_request_floquet_k_vector(request, floquet_k)) {
            FrequencyDomainContractResult result = validation_error_result(
                "modal_eigen",
                "native FEM nonzero-k Floquet shared-domain provider requires a finite 3D wavevector",
                "invalid_floquet_wavevector",
                request.operator_request.operator_diagnostics_json);
            set_modal_execution(
                result,
                request.execution_target,
                request.spectral_transform_kind,
                "production_cpu_floquet_airbox_dynamic_demag_k_validation");
            return result;
        }
        PoissonAirboxSharedDomainAssemblyResult provider_assembly{};
        FloquetAirboxDynamicDemagKResult provider_result{};
        const FrequencyDomainStatus provider_status =
            assemble_poisson_airbox_shared_domain_payload(
                *request.poisson_airbox_shared_domain_payload,
                &provider_assembly,
                request.floquet_periodic_pairs,
                request.floquet_periodic_pair_count,
                &floquet_k,
                &provider_result);
        const FrequencyDomainStatus terminal_status =
            resolve_shared_domain_provider_terminal_status(
                provider_status,
                !provider_result.real_split_row_major.empty());
        if (terminal_status != FrequencyDomainStatus::ok) {
            FrequencyDomainContractResult result = shared_domain_provider_failure_result(
                terminal_status,
                "modal_eigen",
                provider_assembly.error_message[0] != '\0'
                    ? provider_assembly.error_message
                    : "native FEM nonzero-k Floquet shared-domain provider failed to assemble a dynamic demagnetization operator",
                "floquet_airbox_dynamic_demag_k_assembly_failed",
                request.operator_request.operator_diagnostics_json);
            set_modal_execution(
                result,
                request.execution_target,
                request.spectral_transform_kind,
                "production_cpu_floquet_airbox_dynamic_demag_k_provider");
            return result;
        }

        assembled_operator_provenance =
            shared_domain_operator_provenance_json(
                provider_assembly,
                "floquet_legacy_dynamic_demag_k_assembly");
        const std::uint64_t q_dof_count =
            provider_result.reconstruction.q_count;
        const std::uint64_t max_value =
            std::numeric_limits<std::uint64_t>::max();
        const bool q_doubled_is_representable =
            q_dof_count > 0u && q_dof_count <= max_value / 2u;
        const std::uint64_t real_split_tangent_dof_count =
            q_doubled_is_representable ? 2u * q_dof_count : 0u;
        const bool dense_extent_is_representable =
            real_split_tangent_dof_count > 0u &&
            real_split_tangent_dof_count <=
                max_value / real_split_tangent_dof_count;
        const std::uint64_t dense_value_count =
            dense_extent_is_representable
                ? real_split_tangent_dof_count * real_split_tangent_dof_count
                : 0u;
        const bool dense_value_count_fits_size_t =
            dense_extent_is_representable &&
            dense_value_count <= static_cast<std::uint64_t>(
                std::numeric_limits<std::size_t>::max());
        if (!dense_value_count_fits_size_t ||
            request.mfem_tangent_dof_count != real_split_tangent_dof_count ||
            provider_result.diagnostics.q_dof_count != q_dof_count ||
            provider_result.real_split_row_major.size() !=
                static_cast<std::size_t>(dense_value_count)) {
            FrequencyDomainContractResult result = validation_error_result(
                "modal_eigen",
                "native shared-domain Floquet dense descriptor must match the provider's full real-split tangent basis",
                "floquet_shared_domain_dense_real_split_dimension_mismatch",
                request.operator_request.operator_diagnostics_json);
            append_shared_domain_operator_provenance(
                result, assembled_operator_provenance);
            set_modal_execution(
                result,
                request.execution_target,
                request.spectral_transform_kind,
                "production_cpu_floquet_airbox_dynamic_demag_k_dimension_validation");
            return result;
        }
        const auto &certificate = provider_result.diagnostics;
        if (!certificate.potential_solve_certified ||
            certificate.certified_rhs_count != certificate.q_dof_count) {
            FrequencyDomainContractResult result = validation_error_result(
                "modal_eigen", "Floquet potential solve has no complete certificate",
                "floquet_potential_certificate_missing",
                request.operator_request.operator_diagnostics_json);
            append_shared_domain_operator_provenance(
                result, assembled_operator_provenance);
            return result;
        }
        floquet_potential_certificate =
            "{\"potential_solve_certified\":true,"
            "\"full_modal_residual_certified\":false,"
            "\"certified_rhs_count\":" + std::to_string(certificate.certified_rhs_count) +
            ",\"relative_residual_max\":" +
            format_double(certificate.max_relative_potential_solve_residual) +
            ",\"relative_residual_tolerance\":1e-8,"
            "\"norm\":\"original_potential_rhs_relative_linf\","
            "\"includes_pinned_equation\":true}";
        floquet_reconstruction=std::move(provider_result.reconstruction);
        floquet_reconstruction.magnetic_stiffness_real_split=request.mfem_stiffness_matrix_row_major;
        floquet_reconstruction.magnetic_stiffness_real_split_value_count =
            provider_result.real_split_row_major.size();
        floquet_dynamic_demag_k_storage = std::move(provider_result.real_split_row_major);
        effective_request.dynamic_demag_k_tangent_matrix_row_major =
            floquet_dynamic_demag_k_storage.data();
        effective_request.dynamic_demag_k_tangent_matrix_value_count =
            floquet_dynamic_demag_k_storage.size();
        // The shared-domain payload has now been consumed by the k-aware
        // provider.  Route the resulting real-split tangent operator through
        // the ordinary native modal adapter instead of the legacy real k=0
        // Poisson descriptor branch below.
        effective_request.poisson_airbox_shared_domain_enabled = 0;
        effective_request.poisson_airbox_shared_domain_payload = nullptr;
        native_nonzero_k_shared_domain_provider = true;
    }
#endif
    if (modal_request_is_nonzero_k_floquet(request) &&
        (request.poisson_airbox_shared_domain_enabled != 0 ||
         request.poisson_airbox_block_enabled != 0) &&
        !native_nonzero_k_shared_domain_provider) {
        FrequencyDomainContractResult result =
            nonzero_k_floquet_k0_poisson_path_unavailable(request);
        const ModalExecutionTarget unavailable_target =
            request.execution_target == ModalExecutionTarget::production_gpu
                ? ModalExecutionTarget::production_gpu
                : request.execution_target == ModalExecutionTarget::production_cpu
                    ? ModalExecutionTarget::production_cpu
                    : ModalExecutionTarget::auto_select;
        set_modal_execution(
            result,
            unavailable_target,
            request.spectral_transform_kind,
            unavailable_target == ModalExecutionTarget::production_gpu
                ? "production_gpu_nonzero_k_floquet_k0_poisson_path_unavailable"
                : "production_cpu_nonzero_k_floquet_k0_poisson_path_unavailable");
        return result;
    }
#if FULLMAG_HAS_MFEM_STACK
    PoissonAirboxSharedDomainAssemblyResult shared_domain_assembly{};
#endif
    if (request.poisson_airbox_shared_domain_enabled != 0 &&
        !native_nonzero_k_shared_domain_provider) {
        if (request.poisson_airbox_shared_domain_payload == nullptr) {
            return validation_error_result(
                "modal_eigen",
                "native FEM modal_eigen shared-domain payload is missing",
                "missing_shared_domain_payload",
                request.operator_request.operator_diagnostics_json);
        }
#if FULLMAG_HAS_MFEM_STACK
        const bool allow_mtj_surface_terms = request.mtj_extension != nullptr;
        const FrequencyDomainStatus assembly_status =
            assemble_poisson_airbox_shared_domain_payload(
                *request.poisson_airbox_shared_domain_payload,
                &shared_domain_assembly,
                nullptr,
                0u,
                nullptr,
                nullptr,
                true,
                request.mtj_extension,
                include_gilbert_damping && !perturbative_damping,
                perturbative_damping,
                request.operator_request.alpha);
        if (assembly_status != FrequencyDomainStatus::ok) {
            const std::string failed_diag =
                shared_domain_operator_provenance_json(
                    shared_domain_assembly,
                    "k0_shared_domain_assembly_failed");
            return validation_error_result(
                "modal_eigen",
                shared_domain_assembly.error_message,
                "shared_domain_assembly_failed",
                !failed_diag.empty()
                    ? failed_diag.c_str()
                    : request.operator_request.operator_diagnostics_json);
        }
        k0_shared_domain_provenance =
            shared_domain_operator_provenance_json(
                shared_domain_assembly,
                "k0_shared_domain_assembly");
        const FullmagFemModalSharedDomainPayload &payload =
            *request.poisson_airbox_shared_domain_payload;
        effective_request.poisson_airbox_block_enabled = 1;
        effective_request.poisson_airbox_q_dof_count = shared_domain_assembly.q_dof_count;
        effective_request.poisson_airbox_phi_dof_count = shared_domain_assembly.phi_dof_count;
        effective_request.poisson_airbox_magnetization_order =
            shared_domain_assembly.magnetization_order;
        effective_request.poisson_airbox_potential_order =
            shared_domain_assembly.potential_order;
        effective_request.poisson_airbox_a_qq_csr = shared_domain_assembly.a_qq.view();
        effective_request.poisson_airbox_a_qphi_csr = shared_domain_assembly.a_qphi.view();
        effective_request.poisson_airbox_a_phiq_csr = shared_domain_assembly.a_phiq.view();
        effective_request.poisson_airbox_a_phiphi_csr = shared_domain_assembly.p.view();
        effective_request.poisson_airbox_b_qq_csr = shared_domain_assembly.b_qq.view();
        effective_request.poisson_airbox_phi_mean_weights =
            shared_domain_assembly.phi_mean_weights.empty()
                ? nullptr
                : shared_domain_assembly.phi_mean_weights.data();
        effective_request.poisson_airbox_phi_mean_weights_count =
            shared_domain_assembly.phi_mean_weights.size();
        effective_request.poisson_airbox_periodic_mesh_certificate_schema =
            payload.mesh_certificate_schema;
        effective_request.poisson_airbox_magnetic_pair_count = payload.magnetic_pair_count;
        effective_request.poisson_airbox_airbox_pair_count = payload.airbox_pair_count;
        effective_request.poisson_airbox_outer_boundary_kind =
            shared_domain_assembly.boundary_kind;
        effective_request.poisson_airbox_robin_beta =
            shared_domain_assembly.k0_demag_probe.robin_beta > 0.0
                ? shared_domain_assembly.k0_demag_probe.robin_beta
                : payload.robin_beta;
        effective_request.poisson_airbox_gauge_policy = shared_domain_assembly.gauge_policy;
        effective_request.poisson_airbox_gauge_reason =
            std::strcmp(shared_domain_assembly.gauge_policy, "none") == 0
                ? "coercive_outer_boundary"
                : "pure_neumann_nullspace";
        effective_request.poisson_airbox_assembly_kind =
            shared_domain_assembly.assembly_kind;
        effective_request.poisson_airbox_target_frequency_hz =
            request.target_frequency_hz;
#else
        FrequencyDomainContractResult result{};
        result.status = FrequencyDomainStatus::unavailable;
        result.error_message =
            "native FEM modal_eigen shared-domain assembly requires an MFEM-enabled build";
        result.diagnostics_json =
            "{\"schema_version\":\"frequency_domain_modal_diagnostics.v1\","
            "\"study_product\":\"modal_eigen\","
            "\"status\":\"unavailable\","
            "\"complete\":false,"
            "\"solver_adapter_status\":\"unsupported\","
            "\"unsupported_reason\":\"shared_domain_requires_mfem_stack\"}";
        result.diagnostics_json = with_operator_diagnostics(
            std::move(result.diagnostics_json),
            request.operator_request.operator_diagnostics_json);
        result.result_json =
            "{\"schema_version\":\"frequency_domain_modal_result.v1\","
            "\"study_product\":\"modal_eigen\","
            "\"status\":\"unavailable\","
            "\"accepted_mode_count\":0,"
            "\"unsupported_reason\":\"shared_domain_requires_mfem_stack\"}";
        result.result_json = with_operator_diagnostics(
            std::move(result.result_json),
            request.operator_request.operator_diagnostics_json);
        set_modal_execution(
            result,
            request.execution_target,
            request.spectral_transform_kind,
            "shared_domain_requires_mfem_stack");
        return result;
#endif
    }
    {
    const ModalEigenRequest &request = effective_request;
    if (request.poisson_airbox_block_enabled != 0) {
        PoissonAirboxEigenBlockProblem problem{};
        problem.q_dof_count = request.poisson_airbox_q_dof_count;
        problem.phi_dof_count = request.poisson_airbox_phi_dof_count;
        problem.magnetization_order = request.poisson_airbox_magnetization_order > 0u
            ? request.poisson_airbox_magnetization_order
            : 1u;
        problem.potential_order = request.poisson_airbox_potential_order > 0u
            ? request.poisson_airbox_potential_order
            : 1u;
        problem.A_qq = request.poisson_airbox_a_qq_csr;
        problem.A_qphi = request.poisson_airbox_a_qphi_csr;
        problem.A_phiq = request.poisson_airbox_a_phiq_csr;
        problem.A_phiphi = request.poisson_airbox_a_phiphi_csr;
        problem.B_qq = request.poisson_airbox_b_qq_csr;
#if FULLMAG_HAS_MFEM_STACK
        if (request.execution_target != ModalExecutionTarget::production_gpu &&
            !shared_domain_assembly.k0_demag_probe.q_global_y.empty()) {
            problem.k0_demag_probe = &shared_domain_assembly.k0_demag_probe;
        }
#endif
        problem.phi_mean_weights = request.poisson_airbox_phi_mean_weights;
        problem.phi_mean_weights_count =
            request.poisson_airbox_phi_mean_weights_count;
        problem.target_frequency_hz =
            request.poisson_airbox_target_frequency_hz;
        problem.target_kind = request.target_kind;
        problem.frequency_min_hz = request.frequency_min_hz;
        problem.frequency_max_hz = request.frequency_max_hz;
        problem.expected_reference_frequency_hz =
            request.poisson_airbox_expected_reference_frequency_hz;
        problem.periodic_mesh_certificate_schema =
            request.poisson_airbox_periodic_mesh_certificate_schema;
        problem.magnetic_pair_count =
            request.poisson_airbox_magnetic_pair_count;
        problem.airbox_pair_count =
            request.poisson_airbox_airbox_pair_count;
        problem.outer_boundary_kind =
            request.poisson_airbox_outer_boundary_kind;
        problem.robin_beta = request.poisson_airbox_robin_beta;
        problem.gauge_policy = request.poisson_airbox_gauge_policy;
        problem.gauge_reason = request.poisson_airbox_gauge_reason;
        problem.assembly_kind = request.poisson_airbox_assembly_kind;
        // A shared-domain payload with zero periodic pairs is the isolated
        // open-airbox K0 lane (note 0830): the importer already proved the
        // identity certificate and the Robin outer boundary.
        if (std::strcmp(problem.assembly_kind, "mfem_weak_form_shared_domain") == 0 &&
            problem.magnetic_pair_count == 0u && problem.airbox_pair_count == 0u) {
            problem.demag_kind = "open_airbox_k0";
        }
        problem.solver_adapter =
            request.execution_target == ModalExecutionTarget::production_gpu ?
                "k0_poisson_airbox_gpu_petsc_slepc" :
                (std::strcmp(problem.assembly_kind, "mfem_weak_form_shared_domain") == 0
                     ? "k0_poisson_airbox_cpu_schur_slepc"
                     : "k0_poisson_airbox_cpu_full_coupled_slepc");
        if (request.execution_target == ModalExecutionTarget::production_gpu) {
            problem.test_id = "pa_e2_poisson_airbox_modal_eigen_gpu_petsc_slepc";
        }
        // Zero is the public ABI sentinel for an omitted residual policy.
        // Keep the Poisson problem's existing default; explicit nonzero values,
        // including invalid ones, remain subject to the adapter validator.
        if (request.residual_tolerance != 0.0) {
            problem.residual_tolerance = request.residual_tolerance;
        }
        problem.requested_mode_count =
            static_cast<std::uint32_t>(request.requested_mode_count);
        if (!apply_poisson_airbox_iteration_policy(problem, request)) {
            return validation_error_result(
                "modal_eigen", "Poisson-airbox iteration budgets must be non-negative",
                "poisson_airbox_iteration_budget_invalid",
                request.operator_request.operator_diagnostics_json);
        }
        problem.production_shared_domain =
            request.poisson_airbox_shared_domain_enabled != 0;
        problem.cancel_user_data = request.cancel_user_data;
        problem.cancel_requested = request.cancel_requested;
        problem.progress_user_data = request.progress_user_data;
        problem.progress_callback = request.progress_callback;
        if (request.poisson_airbox_shared_domain_payload != nullptr) {
            const FullmagFemModalSharedDomainPayload &payload =
                *request.poisson_airbox_shared_domain_payload;
            problem.mesh_generation_identity = payload.mesh_generation_identity;
            problem.equilibrium_digest = payload.equilibrium_digest;
            problem.bias_field_sample_signature =
                payload.bias_field_sample_signature;
            problem.boundary_gauge_digest = payload.boundary_gauge_digest;
            problem.operator_input_digest =
                payload.linearization_descriptor != nullptr
                    ? payload.linearization_descriptor->operator_input_digest
                    : nullptr;
        }
#if FULLMAG_HAS_MFEM_STACK
        if (request.mtj_extension != nullptr) {
            const bool mtj_non_hermitian = shared_domain_assembly.non_hermitian ||
                ((request.mtj_extension->mtj_flags & FULLMAG_FEM_MODAL_MTJ_FLAG_NON_HERMITIAN) != 0u);
            problem.alpha_zero_required = !mtj_non_hermitian;
            problem.require_cudss_general =
                (request.mtj_extension->mtj_flags & FULLMAG_FEM_MODAL_MTJ_FLAG_REQUIRE_CUDSS_GENERAL) != 0u;
            if (mtj_non_hermitian && request.execution_target != ModalExecutionTarget::production_gpu) {
                problem.solver_adapter = "k0_poisson_airbox_cpu_full_coupled_slepc";
            }
        }
#endif

        if (request.poisson_airbox_shift_invert_action_enabled != 0) {
            if (request.poisson_airbox_shift_invert_action_device != 0 &&
                request.poisson_airbox_shift_invert_action_device != 1) {
                FrequencyDomainContractResult result{};
                result.status = FrequencyDomainStatus::validation_error;
                result.error_message =
                    "Poisson-airbox shift-invert action device must be 0=cpu or 1=gpu_hidden_action";
                result.diagnostics_json =
                    "{\"schema_version\":\"frequency_domain_contract_diagnostics.v1\","
                    "\"study_product\":\"modal_eigen\","
                    "\"status\":\"validation_error\","
                    "\"reason\":\"poisson_airbox_shift_invert_action_invalid_device\"}";
                result.result_json =
                    "{\"schema_version\":\"frequency_domain_modal_result.v1\","
                    "\"study_product\":\"modal_eigen\","
                    "\"status\":\"validation_error\"}";
                set_modal_execution(
                    result,
                    request.execution_target,
                    ModalSpectralTransformKind::shift_invert,
                    "validation_error");
                append_shared_domain_operator_provenance(
                    result, k0_shared_domain_provenance);
                return result;
            }
            if (request.poisson_airbox_shift_invert_action_device == 1) {
                std::vector<double> out_q_real(problem.q_dof_count, 0.0);
                std::vector<double> out_q_imag(problem.q_dof_count, 0.0);
                char diagnostics_json[4096]{};
                char error_message[256]{};
                FrequencyDomainContractResult result{};
                set_modal_execution(
                    result,
                    ModalExecutionTarget::production_gpu,
                    ModalSpectralTransformKind::shift_invert,
                    "gpu_device_dense_modal_shift_invert_action_contract");
#if FULLMAG_HAS_CUDA_RUNTIME
                const int gpu_status =
                    fullmag_fem_frequency_domain_apply_modal_shift_invert_gpu_action(
                        &problem,
                        request.poisson_airbox_shift_sigma_real,
                        request.poisson_airbox_shift_sigma_imag,
                        request.poisson_airbox_shift_action_vector_real,
                        request.poisson_airbox_shift_action_vector_imag,
                        request.poisson_airbox_shift_action_vector_count,
                        out_q_real.data(),
                        out_q_imag.data(),
                        problem.q_dof_count,
                        diagnostics_json,
                        sizeof(diagnostics_json),
                        error_message,
                        sizeof(error_message));
                result.status =
                    gpu_status == 0 ? FrequencyDomainStatus::ok : FrequencyDomainStatus::solve_error;
                result.error_message = error_message;
                result.diagnostics_json = diagnostics_json;
#else
                result.status = FrequencyDomainStatus::unavailable;
                result.error_message =
                    "PA-G3 GPU modal shift-invert action requires CUDA runtime support";
                result.diagnostics_json =
                    "{\"schema_version\":\"gpu_modal_shift_invert_action.v1\","
                    "\"status\":\"unavailable\","
                    "\"study_product\":\"modal_eigen\","
                    "\"lane\":\"gpu_poisson_airbox_k0\","
                    "\"reason\":\"cuda_runtime_unavailable\","
                    "\"fallback_used\":false,"
                    "\"operator_family\":\"full_modal_shift_invert\","
                    "\"algebraic_action\":\"(A - sigma B)^-1 Bv\","
                    "\"rhs_family\":\"modal_mass_times_vector\","
                    "\"full_modal_shift_invert_claim\":false,"
                    "\"frequency_response_proxy\":false}";
#endif

                append_shared_domain_operator_provenance(
                    result, k0_shared_domain_provenance);

                std::string artifact_path_string;
                if (result.status == FrequencyDomainStatus::ok &&
                    request.write_partial_artifacts != 0) {
                    const std::filesystem::path artifact_path =
                        std::filesystem::path(request.output_directory) /
                        "eigen" / "diagnostics" /
                        "gpu_modal_shift_invert_action.v1.json";
                    std::string artifact_error;
                    if (!write_text_file(
                            artifact_path,
                            result.diagnostics_json.c_str(),
                            artifact_error)) {
                        result.status = FrequencyDomainStatus::artifact_error;
                        result.error_message = artifact_error;
                        result.diagnostics_json =
                            "{\"schema_version\":\"frequency_domain_contract_diagnostics.v1\","
                            "\"study_product\":\"modal_eigen\","
                            "\"status\":\"artifact_error\","
                            "\"reason\":\"gpu_modal_shift_invert_action_artifact_write_failed\"}";
                        result.result_json =
                            "{\"schema_version\":\"frequency_domain_modal_result.v1\","
                            "\"study_product\":\"modal_eigen\","
                            "\"status\":\"artifact_error\"}";
                        result.artifact_manifest_path.clear();
                        append_shared_domain_operator_provenance(
                            result, k0_shared_domain_provenance);
                        return result;
                    }
                    artifact_path_string = artifact_path.string();
                    result.artifact_manifest_path = artifact_path_string;
                }

                const char *status_text =
                    result.status == FrequencyDomainStatus::ok ? "ok" :
                    (result.status == FrequencyDomainStatus::artifact_error ?
                         "artifact_error" :
                         (result.status == FrequencyDomainStatus::unavailable ?
                              "unavailable" :
                              "solve_error"));
                result.result_json =
                    "{\"schema_version\":\"frequency_domain_modal_result.v1\","
                    "\"study_product\":\"modal_eigen\","
                    "\"status\":\"" +
                    std::string(status_text) +
                    "\",\"solver_adapter\":\"gpu_device_dense_modal_shift_invert_action_contract\","
                    "\"execution_lane\":\"gpu_operator_host_modal_eigen_compatibility\","
                    "\"demag_kind\":\"periodic_airbox_k0\","
                    "\"operator_family\":\"full_modal_shift_invert\","
                    "\"algebraic_action\":\"(A - sigma B)^-1 Bv\","
                    "\"rhs_family\":\"modal_mass_times_vector\","
                    "\"full_modal_shift_invert_claim\":" +
                    std::string(result.status == FrequencyDomainStatus::ok ? "true" : "false") +
                    ",\"frequency_response_proxy\":false,"
                    "\"gpu_device_resident_modal_eigensolver\":false,"
                    "\"artifact_manifest_path\":\"" +
                    escape_json_string(artifact_path_string.c_str()) +
                    "\"}";
                append_shared_domain_operator_provenance(
                    result, k0_shared_domain_provenance);
                return result;
            }

            std::vector<double> out_q_real(problem.q_dof_count, 0.0);
            std::vector<double> out_q_imag(problem.q_dof_count, 0.0);
            PoissonAirboxModalShiftInvertActionResult action_result{};
            const FrequencyDomainStatus status =
                apply_poisson_airbox_modal_shift_invert_action_cpu_reference(
                    problem,
                    request.poisson_airbox_shift_sigma_real,
                    request.poisson_airbox_shift_sigma_imag,
                    request.poisson_airbox_shift_action_vector_real,
                    request.poisson_airbox_shift_action_vector_imag,
                    request.poisson_airbox_shift_action_vector_count,
                    out_q_real.data(),
                    out_q_imag.data(),
                    problem.q_dof_count,
                    &action_result);

            FrequencyDomainContractResult result{};
            set_modal_execution(
                result,
                ModalExecutionTarget::production_cpu,
                ModalSpectralTransformKind::shift_invert,
                "k0_poisson_airbox_cpu_full_coupled_shift_invert_reference");
            result.status = status;
            result.error_message = action_result.error_message;
            result.diagnostics_json = action_result.diagnostics_json;
            append_shared_domain_operator_provenance(
                result, k0_shared_domain_provenance);

            std::string artifact_path_string;
            if (status == FrequencyDomainStatus::ok &&
                request.write_partial_artifacts != 0) {
                const std::filesystem::path artifact_path =
                    std::filesystem::path(request.output_directory) /
                    "eigen" / "diagnostics" /
                    "poisson_airbox_modal_shift_invert_action.v1.json";
                std::string artifact_error;
                if (!write_text_file(
                        artifact_path,
                        result.diagnostics_json.c_str(),
                        artifact_error)) {
                    result.status = FrequencyDomainStatus::artifact_error;
                    result.error_message = artifact_error;
                    result.diagnostics_json =
                        "{\"schema_version\":\"frequency_domain_contract_diagnostics.v1\","
                        "\"study_product\":\"modal_eigen\","
                        "\"status\":\"artifact_error\","
                        "\"reason\":\"poisson_airbox_shift_invert_action_artifact_write_failed\"}";
                    result.result_json =
                        "{\"schema_version\":\"frequency_domain_modal_result.v1\","
                        "\"study_product\":\"modal_eigen\","
                        "\"status\":\"artifact_error\"}";
                    result.artifact_manifest_path.clear();
                    append_shared_domain_operator_provenance(
                        result, k0_shared_domain_provenance);
                    return result;
                }
                artifact_path_string = artifact_path.string();
                result.artifact_manifest_path = artifact_path_string;
            }

            const char *status_text =
                result.status == FrequencyDomainStatus::ok ? "ok" :
                (result.status == FrequencyDomainStatus::artifact_error ?
                     "artifact_error" :
                     "validation_error");
            result.result_json =
                "{\"schema_version\":\"frequency_domain_modal_result.v1\","
                "\"study_product\":\"modal_eigen\","
                "\"status\":\"" +
                std::string(status_text) +
                "\",\"solver_adapter\":\"k0_poisson_airbox_cpu_full_coupled_shift_invert_reference\","
                "\"demag_kind\":\"periodic_airbox_k0\","
                "\"operator_family\":\"full_modal_shift_invert\","
                "\"algebraic_action\":\"(A - sigma B)^-1 Bv\","
                "\"full_modal_shift_invert_claim\":" +
                std::string(action_result.full_modal_shift_invert_claim ? "true" : "false") +
                ",\"q_dof_count\":" +
                std::to_string(action_result.q_dof_count) +
                ",\"phi_dof_count\":" +
                std::to_string(action_result.phi_dof_count) +
                ",\"augmented_dof_count\":" +
                std::to_string(action_result.augmented_dof_count) +
                ",\"shifted_system_relative_residual\":" +
                format_double(action_result.shifted_system_relative_residual) +
                ",\"artifact_manifest_path\":\"" +
                escape_json_string(artifact_path_string.c_str()) +
                "\"}";
            append_shared_domain_operator_provenance(
                result, k0_shared_domain_provenance);
            return result;
        }

        // The complete-window diagnostics make this result substantially
        // larger than a typical Rust worker stack can safely nest with the
        // native window solver's own state. Keep the production result on the
        // heap and retain a reference so the existing result mapping remains
        // explicit and unchanged.
        auto poisson_result_storage =
            std::make_unique<PoissonAirboxModalEigenResult>();
        FrequencyDomainStatus status = FrequencyDomainStatus::unavailable;
        const char *gpu_adapter = "k0_poisson_airbox_gpu_petsc_slepc";
#if FULLMAG_FEM_CUDSS_SHIFT_ENABLED
        const bool open_robin =
            request.execution_target == ModalExecutionTarget::production_gpu &&
            std::strcmp(problem.demag_kind, "open_airbox_k0") == 0 &&
            problem.alpha_zero_required &&
            !problem.require_cudss_general;
        const bool periodic_robin_eligible =
            request.execution_target == ModalExecutionTarget::production_gpu &&
            std::strcmp(problem.demag_kind, "periodic_airbox_k0") == 0 &&
            problem.production_shared_domain &&
            !problem.validation_only_adapter &&
            problem.alpha_zero_required &&
            !problem.require_cudss_general &&
            gpu::k0_airbox_augmented_pencil_eligible(problem, fullmag::fem::kMu0);
        if (open_robin) {
            gpu_adapter = kAugmentedRobinGpuAdapter;
            status = solve_poisson_airbox_modal_eigen_gpu_augmented_robin(
                problem, fullmag::fem::kMu0, poisson_result_storage.get());
        } else if (periodic_robin_eligible) {
            gpu_adapter = kAugmentedRobinGpuAdapter;
            status = solve_poisson_airbox_modal_eigen_gpu_augmented_robin(
                problem, fullmag::fem::kMu0, poisson_result_storage.get());
#if FULLMAG_HAS_CUDA_RUNTIME && FULLMAG_FEM_WITH_SLEPC
            if (status != FrequencyDomainStatus::ok &&
                status != FrequencyDomainStatus::interrupted) {
                poisson_result_storage = std::make_unique<PoissonAirboxModalEigenResult>();
                gpu_adapter = "k0_poisson_airbox_gpu_petsc_slepc";
                status = solve_poisson_airbox_modal_eigen_gpu_petsc_slepc(
                    problem,
                    poisson_result_storage.get());
            }
#endif
        } else
#endif
#if FULLMAG_HAS_CUDA_RUNTIME && FULLMAG_FEM_WITH_SLEPC
        if (request.execution_target == ModalExecutionTarget::production_gpu) {
            status = solve_poisson_airbox_modal_eigen_gpu_petsc_slepc(
                problem,
                poisson_result_storage.get());
        } else {
            status = solve_poisson_airbox_modal_eigen_cpu_slepc(
                problem,
                poisson_result_storage.get());
        }
#elif FULLMAG_HAS_CUDA_RUNTIME
        if (request.execution_target == ModalExecutionTarget::production_gpu) {
            poisson_result_storage->status = FrequencyDomainStatus::unavailable;
            poisson_result_storage->q_dof_count = problem.q_dof_count;
            poisson_result_storage->phi_dof_count = problem.phi_dof_count;
            poisson_result_storage->augmented_dof_count = problem.q_dof_count + problem.phi_dof_count;
            std::strncpy(
                poisson_result_storage->error_message,
                "GPU modal K0 requires PETSc/SLEPc support",
                sizeof(poisson_result_storage->error_message) - 1u);
            std::snprintf(
                poisson_result_storage->diagnostics_json,
                sizeof(poisson_result_storage->diagnostics_json),
                "{\"schema_version\":\"poisson_airbox_modal_eigen_gpu.v1\","
                "\"status\":\"unavailable\","
                "\"reason\":\"slepc_unavailable\","
                "\"execution_lane\":\"production_gpu\","
                "\"cpu_fallback\":\"disabled\",\"fallback_used\":false}");
            status = poisson_result_storage->status;
        } else {
            status = solve_poisson_airbox_modal_eigen_cpu_slepc(
                problem,
                poisson_result_storage.get());
        }
#else
        if (request.execution_target == ModalExecutionTarget::production_gpu) {
            poisson_result_storage->status = FrequencyDomainStatus::unavailable;
            poisson_result_storage->q_dof_count = problem.q_dof_count;
            poisson_result_storage->phi_dof_count = problem.phi_dof_count;
            poisson_result_storage->augmented_dof_count = problem.q_dof_count + problem.phi_dof_count;
            std::strncpy(
                poisson_result_storage->error_message,
                "GPU modal K0 requires CUDA runtime support",
                sizeof(poisson_result_storage->error_message) - 1u);
            std::snprintf(
                poisson_result_storage->diagnostics_json,
                sizeof(poisson_result_storage->diagnostics_json),
                "{\"schema_version\":\"poisson_airbox_modal_eigen_gpu.v1\","
                "\"status\":\"unavailable\","
                "\"reason\":\"cuda_runtime_unavailable\","
                "\"execution_lane\":\"production_gpu\","
                "\"cpu_fallback\":\"disabled\",\"fallback_used\":false}");
            status = poisson_result_storage->status;
        } else {
            status = solve_poisson_airbox_modal_eigen_cpu_slepc(
                problem,
                poisson_result_storage.get());
        }
#endif
        PoissonAirboxModalEigenResult &poisson_result = *poisson_result_storage;
#if FULLMAG_HAS_MFEM_STACK
        if (perturbative_damping &&
            (status == FrequencyDomainStatus::ok ||
             status == FrequencyDomainStatus::interrupted) &&
            !poisson_result.accepted_modes.empty() &&
            shared_domain_assembly.d_qq.row_count == poisson_result.q_dof_count &&
            shared_domain_assembly.b_qq.row_count == poisson_result.q_dof_count) {
            for (auto &mode : poisson_result.accepted_modes) {
                if (mode.full_vector.size() >= poisson_result.q_dof_count) {
                    double gamma_rate = 0.0;
                    if (compute_perturbative_damping_rate_real_csr(
                            shared_domain_assembly.d_qq,
                            shared_domain_assembly.b_qq,
                            mode.full_vector.data(),
                            static_cast<std::size_t>(poisson_result.q_dof_count),
                            mode.omega_rad_s,
                            &gamma_rate)) {
                        mode.eigenvalue_real = -gamma_rate;
                    }
                }
            }
            poisson_result.eigenvalue_real =
                poisson_result.accepted_modes.front().eigenvalue_real;
        }
#endif
        poisson_result.q_layout_interleaved_node_component =
            problem.assembly_kind != nullptr &&
            std::strcmp(problem.assembly_kind, "mfem_weak_form_shared_domain") == 0;
        const std::uint64_t augmented_phi_dof_count =
            poisson_result.augmented_dof_count >= poisson_result.q_dof_count
                ? (poisson_result.augmented_dof_count -
                   poisson_result.q_dof_count)
                : 0;
        const bool requested_gpu =
            request.execution_target == ModalExecutionTarget::production_gpu;
        std::string mode_transport_error;
        if (!poisson_result.accepted_modes.empty()) {
            if (!accepted_modal_mode_vectors_valid(poisson_result)) {
                mode_transport_error = "invalid_mode_vector_extent";
            } else if (!accepted_modal_mode_payload_finite(poisson_result)) {
                mode_transport_error = "nonfinite_mode_payload";
            } else if (!poisson_result.accepted_modes.empty()) {
                const std::size_t mode_count = poisson_result.accepted_modes.size();
                const std::uintmax_t size_limit =
                    static_cast<std::uintmax_t>(std::numeric_limits<std::size_t>::max());
                const std::uintmax_t q_count = poisson_result.q_dof_count;
                const std::uintmax_t phi_count = poisson_result.phi_dof_count;
                const std::size_t typed_limit =
                    std::vector<std::complex<double>>{}.max_size();
                if (poisson_result.q_dof_count == 0 ||
                    poisson_result.phi_dof_count == 0 ||
                    q_count > size_limit || phi_count > size_limit ||
                    static_cast<std::uintmax_t>(mode_count) >
                        std::numeric_limits<std::uint64_t>::max() ||
                    q_count > size_limit / mode_count ||
                    phi_count > size_limit / mode_count ||
                    q_count * mode_count > typed_limit ||
                    phi_count * mode_count > typed_limit) {
                    mode_transport_error = "typed_mode_count_overflow";
                }
            }
            if (!mode_transport_error.empty()) {
                status = FrequencyDomainStatus::operator_error;
            }
        }

        FrequencyDomainContractResult result{};
        result.status = status;
        result.error_message = mode_transport_error.empty()
            ? poisson_result.error_message
            : "native FEM modal_eigen typed mode transport failed: " +
                mode_transport_error;
        result.diagnostics_json = poisson_result.diagnostics_json;
        if (!mode_transport_error.empty()) {
            replace_json_status(result.diagnostics_json, "operator_error");
        }
        const std::string request_k_vector_field = modal_request_k_vector_json_field(request);
        result.diagnostics_json = append_json_field(
            std::move(result.diagnostics_json), request_k_vector_field);
        append_shared_domain_operator_provenance(
            result, k0_shared_domain_provenance);
        const std::string k0_demag_probe_json =
            k0_demag_operator_probe_json_field(
                poisson_result.k0_demag_operator_probe);
        result.diagnostics_json = append_json_field(
            std::move(result.diagnostics_json),
            k0_demag_probe_json);
        if (requested_gpu) {
            result.modal_gpu_attestation =
                poisson_result.gpu_execution_attestation;
        }
        result.modal_gpu_attestation.hypre_policy_observed =
            poisson_result.hypre_device_policy_observed;
        result.modal_gpu_attestation.hypre_policy_configured =
            poisson_result.hypre_device_policy_configured;
        result.modal_gpu_attestation.hypre_memory_location_device =
            poisson_result.hypre_memory_location_device;
        result.modal_gpu_attestation.hypre_execution_policy_device =
            poisson_result.hypre_execution_policy_device;
        result.modal_gpu_attestation.hypre_vendor_sptrans_enabled =
            poisson_result.hypre_vendor_sptrans_enabled;
        result.modal_gpu_attestation.hypre_vendor_spmv_enabled =
            poisson_result.hypre_vendor_spmv_enabled;
        result.modal_gpu_attestation.hypre_vendor_spgemm_enabled =
            poisson_result.hypre_vendor_spgemm_enabled;
        result.modal_gpu_attestation.hypre_first_error_code =
            poisson_result.hypre_first_error_code;
        result.modal_gpu_attestation.hypre_failure_reason =
            poisson_result.hypre_failure_reason;
        if (requested_gpu && problem.boundary_gauge_digest != nullptr) {
            result.modal_gpu_attestation.boundary_gauge_digest =
                problem.boundary_gauge_digest;
        }
        const char *modal_status_text =
            status == FrequencyDomainStatus::ok ? "ok" :
            status == FrequencyDomainStatus::interrupted ? "interrupted" :
            status == FrequencyDomainStatus::unavailable ? "unavailable" :
            status == FrequencyDomainStatus::validation_error ? "validation_error" :
            status == FrequencyDomainStatus::operator_error ? "operator_error" :
            status == FrequencyDomainStatus::artifact_error ? "artifact_error" :
            "solve_error";
        const char *requested_execution = requested_gpu ? "production_gpu" : "production_cpu";
        const char *requested_solver_adapter = requested_gpu
            ? gpu_adapter
            : "k0_poisson_airbox_cpu_full_coupled_slepc";
        const bool resolves_to_cpu_schur =
            !requested_gpu &&
            problem.alpha_zero_required &&
            (std::strcmp(problem.assembly_kind, "mfem_weak_form_shared_domain") == 0 ||
             (std::strcmp(problem.solver_adapter, "k0_poisson_airbox_cpu_full_coupled_slepc") == 0 &&
              std::strcmp(problem.gauge_policy, "mean_zero_augmented") == 0));
        const char *resolved_solver_adapter = requested_gpu || resolves_to_cpu_schur
            ? (requested_gpu
                   ? gpu_adapter
                   : "k0_poisson_airbox_cpu_schur_slepc")
            : "k0_poisson_airbox_cpu_full_coupled_slepc";
        set_modal_execution(
            result,
            requested_gpu ? ModalExecutionTarget::production_gpu
                          : ModalExecutionTarget::production_cpu,
            request.spectral_transform_kind,
            resolved_solver_adapter);
        if (!accepted_modal_mode_vectors_valid(poisson_result)) {
            result.status = FrequencyDomainStatus::operator_error;
            result.error_message =
                "native FEM modal_eigen accepted mode vector is shorter than q+phi+gauge dimensions";
            result.diagnostics_json =
                "{\"schema_version\":\"frequency_domain_modal_diagnostics.v1\","
                "\"study_product\":\"modal_eigen\","
                "\"status\":\"operator_error\","
                "\"reason\":\"accepted_mode_vector_short\"}";
            result.result_json =
                "{\"schema_version\":\"frequency_domain_modal_result.v1\","
                "\"study_product\":\"modal_eigen\","
                "\"status\":\"operator_error\","
                "\"accepted_mode_count\":0,\"modes\":[]}";
            append_shared_domain_operator_provenance(
                result, k0_shared_domain_provenance);
            return result;
        }
        result.result_json =
            "{\"schema_version\":\"frequency_domain_modal_result.v1\","
            "\"study_product\":\"modal_eigen\","
            "\"status\":\"" +
            std::string(modal_status_text) +
            "\",\"complete\":" +
            std::string(status == FrequencyDomainStatus::ok ? "true" : "false") +
            ","
            "\"requested_execution\":\"" +
            std::string(requested_execution) +
            "\",\"resolved_execution\":\"" +
            std::string(requested_execution) +
            "\","
            "\"requested_solver_adapter\":\"" +
            std::string(requested_solver_adapter) +
            "\","
            "\"solver_adapter\":\"" +
            std::string(resolved_solver_adapter) +
            "\","
            "\"execution_lane\":\"" +
            std::string(requested_gpu ?
                            "production_gpu" :
                            "production_cpu") +
            "\","
            "\"demag_kind\":\"" +
            escape_json_string(problem.demag_kind != nullptr ? problem.demag_kind : "") +
            "\",\"boundary_gauge_digest\":\"" +
            escape_json_string(
                problem.boundary_gauge_digest != nullptr
                    ? problem.boundary_gauge_digest
                    : "") +
            "\",\"outer_boundary_kind\":\"" +
            escape_json_string(
                problem.outer_boundary_kind != nullptr
                    ? problem.outer_boundary_kind
                    : "") +
            "\","
            "\"accepted_mode_count\":" +
            std::to_string(poisson_result.accepted_mode_count) +
            ",\"q_dof_count\":" +
            std::to_string(poisson_result.q_dof_count) +
            ",\"phi_dof_count\":" +
            std::to_string(poisson_result.phi_dof_count) +
            ",\"augmented_phi_dof_count\":" +
            std::to_string(augmented_phi_dof_count) +
            ",\"frequency_hz\":" +
            format_double(poisson_result.frequency_hz) +
            ",\"omega_rad_s\":" +
            format_double(poisson_result.omega_rad_s) +
            ",\"poisson_constraint_relative_residual\":" +
            format_double(poisson_result.poisson_constraint_relative_residual) +
            ",\"relative_reference_frequency_error\":" +
            format_double(poisson_result.relative_reference_frequency_error) +
            ",\"periodic_mesh_certificate\":{\"schema_version\":\"" +
            std::string(request.poisson_airbox_periodic_mesh_certificate_schema != nullptr
                            ? request.poisson_airbox_periodic_mesh_certificate_schema
                            : "periodic_mesh_certificate.v5") +
            "\",\"magnetic_pair_count\":" +
            std::to_string(poisson_result.magnetic_pair_count) +
            ",\"airbox_pair_count\":" +
            std::to_string(poisson_result.airbox_pair_count) +
            "},\"modes\":" +
            format_poisson_airbox_modes_json(poisson_result, /*metadata_only=*/true) +
            "}";
        result.result_json = append_json_field(
            std::move(result.result_json),
            k0_demag_probe_json);
        append_shared_domain_operator_provenance(
            result, k0_shared_domain_provenance);
        const bool publish_typed_mode_prefix =
            !poisson_result.accepted_modes.empty() &&
            mode_transport_error.empty() &&
            (!requested_gpu ||
             status == FrequencyDomainStatus::ok ||
             status == FrequencyDomainStatus::interrupted);
        if (publish_typed_mode_prefix) {
            result.modal_eigen.q_dof_count = poisson_result.q_dof_count;
            result.modal_eigen.phi_dof_count = poisson_result.phi_dof_count;
            result.modal_eigen.mode_lambda.reserve(poisson_result.accepted_modes.size());
            result.modal_eigen.mode_residuals.reserve(poisson_result.accepted_modes.size());
            result.modal_eigen.mode_cluster_ids.reserve(poisson_result.accepted_modes.size());
            result.modal_eigen.mode_q_complex.reserve(
                poisson_result.accepted_modes.size() * poisson_result.q_dof_count);
            result.modal_eigen.mode_phi_complex.reserve(
                poisson_result.accepted_modes.size() * poisson_result.phi_dof_count);
            for (std::size_t mode_index = 0;
                 mode_index < poisson_result.accepted_modes.size();
                 ++mode_index) {
                const PoissonAirboxModalEigenResult::AcceptedMode &mode =
                    poisson_result.accepted_modes[mode_index];
                result.modal_eigen.mode_lambda.emplace_back(
                    mode.eigenvalue_real, mode.eigenvalue_imag);
                result.modal_eigen.mode_residuals.push_back(mode.relative_residual);
                if (requested_gpu) {
                    result.modal_eigen.mode_cluster_ids.push_back(
                        static_cast<std::uint64_t>(mode_index));
                }
                if (mode.full_vector.size() < required_modal_mode_vector_count(poisson_result)) {
                    result.modal_eigen = ModalEigenTypedResult{};
                    result.status = FrequencyDomainStatus::operator_error;
                    result.error_message =
                        "native FEM modal_eigen accepted mode vector is shorter than q+phi+gauge dimensions";
                    result.diagnostics_json =
                        "{\"schema_version\":\"frequency_domain_modal_diagnostics.v1\","
                        "\"study_product\":\"modal_eigen\","
                        "\"status\":\"operator_error\","
                        "\"reason\":\"accepted_mode_vector_short\"}";
                    result.result_json =
                        "{\"schema_version\":\"frequency_domain_modal_result.v1\","
                        "\"study_product\":\"modal_eigen\","
                        "\"status\":\"operator_error\","
                        "\"accepted_mode_count\":0}";
                    append_shared_domain_operator_provenance(
                        result, k0_shared_domain_provenance);
                    return result;
                }
                result.modal_eigen.mode_q_complex.insert(
                    result.modal_eigen.mode_q_complex.end(),
                    mode.full_vector.begin(),
                    mode.full_vector.begin() +
                        static_cast<std::ptrdiff_t>(poisson_result.q_dof_count));
                result.modal_eigen.mode_phi_complex.insert(
                    result.modal_eigen.mode_phi_complex.end(),
                    mode.full_vector.begin() +
                        static_cast<std::ptrdiff_t>(poisson_result.q_dof_count),
                    mode.full_vector.begin() + static_cast<std::ptrdiff_t>(
                        poisson_result.q_dof_count + poisson_result.phi_dof_count));
            }
            if ((status == FrequencyDomainStatus::ok ||
                 status == FrequencyDomainStatus::interrupted) &&
                request.poisson_airbox_shared_domain_enabled != 0) {
                std::string cartesian_error;
                if (!append_shared_domain_cartesian_modes(
                        *request.poisson_airbox_shared_domain_payload,
                        poisson_result,
                        &result.modal_eigen,
                        cartesian_error)) {
                    result.modal_eigen = ModalEigenTypedResult{};
                    result.status = FrequencyDomainStatus::operator_error;
                    result.error_message = cartesian_error;
                    result.diagnostics_json =
                        "{\"schema_version\":\"frequency_domain_modal_diagnostics.v1\","
                        "\"study_product\":\"modal_eigen\","
                        "\"status\":\"operator_error\","
                        "\"reason\":\"shared_domain_cartesian_mode_reconstruction_failed\"}";
                    result.result_json =
                        "{\"schema_version\":\"frequency_domain_modal_result.v1\","
                        "\"study_product\":\"modal_eigen\","
                        "\"status\":\"operator_error\","
                        "\"accepted_mode_count\":0}";
                    append_shared_domain_operator_provenance(
                        result, k0_shared_domain_provenance);
                    return result;
                }
            }
        }
        result.result_json = append_json_field(
            std::move(result.result_json), request_k_vector_field);
        if (!mode_transport_error.empty()) {
            const std::string error_field =
                "\"mode_vector_transport_error\":\"" +
                escape_json_string(mode_transport_error.c_str()) + "\"";
            result.diagnostics_json = append_json_field(
                std::move(result.diagnostics_json), error_field);
            result.result_json = append_json_field(
                std::move(result.result_json), error_field);
        }
        return result;
    }
    // The nonzero-k Floquet provider materializes a dense real-split
    // demag-k matrix into effective_request.  Pass that effective envelope
    // into the production CPU modal adapter; using the original request here
    // would silently discard the assembled k-dependent operator and fall back
    // to the pending/missing-payload contract.
    FrequencyDomainContractResult result =
        production_cpu_modal_eigen_unavailable(effective_request,
            native_nonzero_k_shared_domain_provider ? &floquet_reconstruction : nullptr);
    if (!floquet_potential_certificate.empty()) {
        for (std::string *json : {&result.diagnostics_json, &result.result_json}) {
            if (json->empty()) *json = "{}";
            if (json->back() == '}') {
                json->pop_back();
                if (json->size() > 1) *json += ",";
                *json += "\"floquet_potential_certificate\":" + floquet_potential_certificate + "}";
            }
        }
    }
    // Magnetic MFEM payloads consume and publish this pencil identity.  The
    // descriptor-Poisson branch above returns before this point deliberately.
    result.diagnostics_json = with_magnetic_pencil_digest(
        std::move(result.diagnostics_json), effective_request, "linearized_dynamic_pencil_digest");
    result.result_json = with_magnetic_pencil_digest(
        std::move(result.result_json), effective_request, "linearized_dynamic_pencil_digest");
    append_shared_domain_operator_provenance(
        result, assembled_operator_provenance);
    const ModalExecutionTarget unavailable_target =
        request.execution_target == ModalExecutionTarget::production_gpu
            ? ModalExecutionTarget::production_gpu
            : request.execution_target == ModalExecutionTarget::production_cpu
                ? ModalExecutionTarget::production_cpu
                : ModalExecutionTarget::auto_select;
    const bool supplied_nonzero_k_dynamic_demag =
        modal_request_is_nonzero_k_floquet(effective_request) &&
        effective_request.operator_request.include_demag != 0 &&
        (effective_request.dynamic_demag_k_tangent_matrix_row_major != nullptr ||
         effective_request.dynamic_demag_k_tangent_matrix_value_count != 0u);
    // The production dense adapter also solves a pure magnetic Bloch pencil.
    // Gamma retains the Floquet pair map with unit phase in this case.
    const bool solved_magnetic_floquet =
        unavailable_target == ModalExecutionTarget::production_cpu &&
        (result.status == FrequencyDomainStatus::ok ||
         result.status == FrequencyDomainStatus::interrupted) &&
        effective_request.operator_request.include_demag == 0 &&
        effective_request.operator_request.spin_wave_bc_kind != nullptr &&
        std::strcmp(effective_request.operator_request.spin_wave_bc_kind, "floquet") == 0;
    set_modal_execution(
        result,
        unavailable_target,
        effective_request.spectral_transform_kind,
        unavailable_target == ModalExecutionTarget::production_gpu
            ? "production_gpu_modal_eigen_unavailable"
            : (native_nonzero_k_shared_domain_provider || supplied_nonzero_k_dynamic_demag
                   ? "floquet_airbox_cpu_schur_slepc"
                   : (solved_magnetic_floquet ? "floquet_cpu_slepc"
                                              : "production_cpu_modal_eigen_unavailable")));
    return result;
    }
}

FrequencyDomainContractResult solve_driven_response_contract(
    const DrivenResponseContractRequest &request) noexcept
{
    if (!supported_frequency_domain_abi(request.abi_version) ||
        !supported_frequency_domain_abi(request.operator_request.abi_version)) {
        return validation_error_result(
            "driven_response",
            "native FEM driven_response request uses an unsupported ABI version",
            "unsupported_abi_version",
            request.operator_request.operator_diagnostics_json);
    }
    if (output_directory_required(request.write_partial_artifacts, request.output_directory)) {
        return validation_error_result(
            "driven_response",
            "native FEM driven_response write_partial_artifacts requires output_directory",
            "missing_output_directory",
            request.operator_request.operator_diagnostics_json);
    }

    return validation_error_result(
        "driven_response",
        "native FEM driven_response legacy contract does not carry the FEM operator payload required for solving; use DrivenFrequencyResponseSolveRequest v10",
        "legacy_driven_response_contract_without_operator_payload",
        request.operator_request.operator_diagnostics_json);
}

} // namespace fullmag::fem::frequency_domain
