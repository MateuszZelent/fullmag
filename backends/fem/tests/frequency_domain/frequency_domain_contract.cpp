/*
 * frequency_domain_contract.cpp - native FEM frequency-domain contract tests.
 */

#include "frequency_domain/frequency_domain_contract.hpp"
#include "frequency_domain/anisotropy_operator.hpp"
#include "frequency_domain/checked_extent.hpp"
#include "frequency_domain/driven_response_solver.hpp"
#include "frequency_domain/dense_full_coupled_oracle.hpp"
#include "frequency_domain/equilibrium_state.hpp"
#include "frequency_domain/excitation.hpp"
#include "frequency_domain/gpu_device_krylov.hpp"
#include "frequency_domain/linearization_state.hpp"
#include "frequency_domain/mesh_symmetry_certificate.hpp"
#include "frequency_domain/modal_basis.hpp"
#include "frequency_domain/operator_contract.hpp"
#include "frequency_domain/operator_terms.hpp"
#include "frequency_domain/planner/frequency_solve_plan.hpp"
#include "frequency_domain/planner/frequency_solve_planner.hpp"
#include "frequency_domain/solver_progress.hpp"
#include "frequency_domain/tangent_frame.hpp"
#include "frequency_domain/zeeman_operator.hpp"
#include "fullmag_fem.h"
#include "cpu/frequency_domain/mfem_exchange_operator.hpp"
#include "cpu/frequency_domain/mfem_dmi_operator.hpp"
#include "cpu/frequency_domain/dense_driven_response.hpp"
#include "cpu/frequency_domain/mfem_driven_response_validation.hpp"
#include "cpu/frequency_domain/mfem_linearized_operator.hpp"
#include "cpu/frequency_domain/mfem_operator_context.hpp"
#include "cpu/frequency_domain/mfem_tangent_space.hpp"
#include "cpu/frequency_domain/mfem_zeeman_operator.hpp"
#include "cpu/frequency_domain/modal_response.hpp"
#include "cpu/frequency_domain/production_cpu_driven_response.hpp"
#include "cpu/frequency_domain/engines/field_split/full_coupled_field_split_engine.hpp"
#include "cpu/frequency_domain/engines/sparse_direct/cpu_sparse_direct_engine.hpp"

#include <algorithm>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cmath>
#include <cstdint>
#include <cstddef>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iterator>
#include <limits>
#include <new>
#include <stdexcept>
#include <string>
#include <type_traits>
#include <utility>
#include <vector>

#ifndef FULLMAG_FEM_WITH_SLEPC
#define FULLMAG_FEM_WITH_SLEPC 0
#endif

namespace fd = fullmag::fem::frequency_domain;

namespace {

void check(bool condition, const char *msg)
{
    if (!condition) {
        std::fprintf(stderr, "FAIL: %s\n", msg);
        std::exit(1);
    }
}

bool contains(const char *haystack, const char *needle)
{
    return std::strstr(haystack, needle) != nullptr;
}

std::string read_text_file(const char *path)
{
    std::ifstream input(path);
    check(input.good(), "expected text file is readable");
    return std::string(
        std::istreambuf_iterator<char>(input),
        std::istreambuf_iterator<char>());
}

std::string read_source_text_file(const char *path)
{
    std::string source = read_text_file(path);
    source.erase(
        std::remove(source.begin(), source.end(), '\r'),
        source.end());
    return source;
}

bool file_exists(const char *path)
{
    FILE *input = std::fopen(path, "r");
    if (input == nullptr) {
        return false;
    }
    std::fclose(input);
    return true;
}

bool extract_m_complex_values(
    const std::string &json,
    double *values,
    std::size_t value_count)
{
    const std::size_t start = json.find("\"m_complex\":[");
    if (start == std::string::npos) {
        return false;
    }
    const char *cursor = json.c_str() + start;
    std::size_t count = 0;
    while (*cursor != '\0' && count < value_count) {
        char *end = nullptr;
        const double value = std::strtod(cursor, &end);
        if (end != cursor) {
            values[count++] = value;
            cursor = end;
        } else {
            ++cursor;
        }
    }
    return count == value_count;
}

bool nearly_equal(double lhs, double rhs, double tolerance)
{
    return std::fabs(lhs - rhs) <= tolerance;
}

std::uint64_t extract_json_u64(const char *json, const char *key)
{
    const char *position = std::strstr(json, key);
    check(position != nullptr, "expected JSON key is present");
    position = std::strchr(position, ':');
    check(position != nullptr, "expected JSON key has value separator");
    char *end = nullptr;
    const unsigned long long value = std::strtoull(position + 1, &end, 10);
    check(end != position + 1, "expected JSON unsigned integer value");
    return static_cast<std::uint64_t>(value);
}

double extract_json_double(const char *json, const char *key)
{
    const char *position = std::strstr(json, key);
    check(position != nullptr, "expected JSON key is present");
    position = std::strchr(position, ':');
    check(position != nullptr, "expected JSON key has value separator");
    char *end = nullptr;
    const double value = std::strtod(position + 1, &end);
    check(end != position + 1, "expected JSON floating-point value");
    return value;
}

long file_size_bytes(const char *path)
{
    FILE *input = std::fopen(path, "rb");
    check(input != nullptr, "expected binary file is readable");
    check(std::fseek(input, 0, SEEK_END) == 0, "expected binary file is seekable");
    const long size = std::ftell(input);
    std::fclose(input);
    return size;
}

struct CancelAfterFirstPoll {
    int poll_count = 0;
};

struct DiagonalProductionOperator {
    const double *stiffness = nullptr;
    const double *mass = nullptr;
    std::uint64_t tangent_dof_count = 0;
    std::uint64_t stiffness_call_count = 0;
    std::uint64_t mass_call_count = 0;
    std::uint64_t preconditioner_call_count = 0;
};

struct DemagTangentCallbackOperator {
    const double *matrix = nullptr;
    std::uint64_t tangent_dof_count = 0;
    std::uint64_t phi_dof_count = 0;
    std::uint64_t call_count = 0;
};

struct FirstKrylovApplyOnlyOperator {
    std::uint64_t tangent_dof_count = 0;
    std::uint64_t good_stiffness_call_count = 2;
    std::uint64_t stiffness_call_count = 0;
    std::uint64_t mass_call_count = 0;
    std::uint64_t preconditioner_call_count = 0;
};

struct OneShotResidualGapOperator {
    std::uint64_t tangent_dof_count = 0;
    std::uint64_t settled_stiffness_call = 3;
    std::uint64_t stiffness_call_count = 0;
    std::uint64_t mass_call_count = 0;
};

struct TwoDofSkewProductionOperator {
    std::uint64_t stiffness_call_count = 0;
    std::uint64_t mass_call_count = 0;
};

struct ProductionProgressRecorder {
    std::uint64_t event_count = 0;
    std::uint64_t last_frequency_index = 0;
    std::uint64_t last_completed_frequency_count = 0;
    std::uint64_t last_total_frequency_count = 0;
    std::uint64_t last_iteration_count = 0;
    std::uint64_t positive_iteration_event_count = 0;
    double last_frequency_hz = 0.0;
    double last_relative_residual_l2_norm = 0.0;
    bool saw_converged = false;
    bool saw_iteration_one = false;
    bool saw_iteration_two = false;
};

struct CancelAfterCompletedProductionPoint {
    bool cancel_requested = false;
};

struct CAbiProgressRecorder {
    std::uint64_t event_count = 0;
    std::uint64_t last_frequency_index = 0;
    std::uint64_t last_completed_frequency_count = 0;
    std::uint64_t last_total_frequency_count = 0;
    std::uint64_t last_iteration_count = 0;
    double last_frequency_hz = 0.0;
    double last_relative_residual_l2_norm = 0.0;
    bool saw_converged = false;
};

struct CAbiCancelAfterCompletedPoint {
    bool cancel_requested = false;
};

struct ScopedEnvVar {
    const char *name = nullptr;
    bool had_old_value = false;
    std::string old_value;

    ScopedEnvVar(const char *env_name, const char *value)
        : name(env_name)
    {
        const char *old = std::getenv(name);
        if (old != nullptr) {
            had_old_value = true;
            old_value = old;
        }
        setenv(name, value, 1);
    }

    ~ScopedEnvVar()
    {
        if (had_old_value) {
            setenv(name, old_value.c_str(), 1);
        } else {
            unsetenv(name);
        }
    }
};

fd::FrequencyDomainStatus apply_diagonal_stiffness(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128])
{
    auto *op = static_cast<DiagonalProductionOperator *>(user_data);
    if (op == nullptr || op->stiffness == nullptr || in == nullptr || out == nullptr) {
        std::snprintf(error_message, 128, "missing diagonal stiffness operator buffers");
        return fd::FrequencyDomainStatus::validation_error;
    }
    ++op->stiffness_call_count;
    for (std::uint64_t index = 0; index < op->tangent_dof_count; ++index) {
        out[index] = op->stiffness[index] * in[index];
    }
    return fd::FrequencyDomainStatus::ok;
}

fd::FrequencyDomainStatus apply_diagonal_mass(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128])
{
    auto *op = static_cast<DiagonalProductionOperator *>(user_data);
    if (op == nullptr || op->mass == nullptr || in == nullptr || out == nullptr) {
        std::snprintf(error_message, 128, "missing diagonal mass operator buffers");
        return fd::FrequencyDomainStatus::validation_error;
    }
    ++op->mass_call_count;
    for (std::uint64_t index = 0; index < op->tangent_dof_count; ++index) {
        out[index] = op->mass[index] * in[index];
    }
    return fd::FrequencyDomainStatus::ok;
}

fd::FrequencyDomainStatus apply_complex_diagonal_stiffness(
    void *user_data,
    const double *in_real,
    const double *in_imag,
    double *out_real,
    double *out_imag,
    char error_message[128])
{
    auto *op = static_cast<DiagonalProductionOperator *>(user_data);
    if (op == nullptr ||
        op->stiffness == nullptr ||
        in_real == nullptr ||
        in_imag == nullptr ||
        out_real == nullptr ||
        out_imag == nullptr) {
        std::snprintf(error_message, 128, "missing complex diagonal stiffness operator buffers");
        return fd::FrequencyDomainStatus::validation_error;
    }
    ++op->stiffness_call_count;
    for (std::uint64_t index = 0; index < op->tangent_dof_count; ++index) {
        out_real[index] = op->stiffness[index] * in_real[index];
        out_imag[index] = op->stiffness[index] * in_imag[index];
    }
    return fd::FrequencyDomainStatus::ok;
}

fd::FrequencyDomainStatus apply_complex_diagonal_mass(
    void *user_data,
    const double *in_real,
    const double *in_imag,
    double *out_real,
    double *out_imag,
    char error_message[128])
{
    auto *op = static_cast<DiagonalProductionOperator *>(user_data);
    if (op == nullptr ||
        op->mass == nullptr ||
        in_real == nullptr ||
        in_imag == nullptr ||
        out_real == nullptr ||
        out_imag == nullptr) {
        std::snprintf(error_message, 128, "missing complex diagonal mass operator buffers");
        return fd::FrequencyDomainStatus::validation_error;
    }
    ++op->mass_call_count;
    for (std::uint64_t index = 0; index < op->tangent_dof_count; ++index) {
        out_real[index] = op->mass[index] * in_real[index];
        out_imag[index] = op->mass[index] * in_imag[index];
    }
    return fd::FrequencyDomainStatus::ok;
}

fd::FrequencyDomainStatus apply_exact_diagonal_harmonic_response_preconditioner(
    void *user_data,
    double omega,
    const double *in,
    double *out,
    std::uint64_t tangent_dof_count,
    char error_message[128])
{
    auto *op = static_cast<DiagonalProductionOperator *>(user_data);
    if (op == nullptr ||
        op->stiffness == nullptr ||
        op->mass == nullptr ||
        in == nullptr ||
        out == nullptr ||
        tangent_dof_count != op->tangent_dof_count) {
        std::snprintf(error_message, 128, "missing diagonal preconditioner buffers");
        return fd::FrequencyDomainStatus::validation_error;
    }
    ++op->preconditioner_call_count;
    for (std::uint64_t index = 0; index < tangent_dof_count; ++index) {
        const double stiffness = op->stiffness[index];
        const double omega_mass = omega * op->mass[index];
        const double denominator = stiffness * stiffness + omega_mass * omega_mass;
        if (!(denominator > 0.0) || !std::isfinite(denominator)) {
            std::snprintf(error_message, 128, "invalid diagonal preconditioner pivot");
            return fd::FrequencyDomainStatus::validation_error;
        }
        const double real_in = in[index];
        const double imag_in = in[index + tangent_dof_count];
        out[index] = (stiffness * real_in - omega_mass * imag_in) / denominator;
        out[index + tangent_dof_count] =
            (omega_mass * real_in + stiffness * imag_in) / denominator;
    }
    return fd::FrequencyDomainStatus::ok;
}

fd::FrequencyDomainStatus apply_harmful_diagonal_harmonic_response_preconditioner(
    void *user_data,
    double omega,
    const double *in,
    double *out,
    std::uint64_t tangent_dof_count,
    char error_message[128])
{
    auto *op = static_cast<DiagonalProductionOperator *>(user_data);
    if (op == nullptr ||
        in == nullptr ||
        out == nullptr ||
        tangent_dof_count != op->tangent_dof_count) {
        std::snprintf(error_message, 128, "missing harmful preconditioner buffers");
        return fd::FrequencyDomainStatus::validation_error;
    }
    (void)omega;
    ++op->preconditioner_call_count;
    for (std::uint64_t index = 0; index < tangent_dof_count * 2; ++index) {
        out[index] = 100.0 * in[index];
    }
    return fd::FrequencyDomainStatus::ok;
}

fd::FrequencyDomainStatus apply_half_exact_diagonal_harmonic_response_preconditioner(
    void *user_data,
    double omega,
    const double *in,
    double *out,
    std::uint64_t tangent_dof_count,
    char error_message[128])
{
    const fd::FrequencyDomainStatus status =
        apply_exact_diagonal_harmonic_response_preconditioner(
            user_data,
            omega,
            in,
            out,
            tangent_dof_count,
            error_message);
    if (status != fd::FrequencyDomainStatus::ok) {
        return status;
    }
    for (std::uint64_t index = 0; index < tangent_dof_count * 2; ++index) {
        out[index] *= 0.5;
    }
    return fd::FrequencyDomainStatus::ok;
}

fd::FrequencyDomainStatus apply_first_krylov_stiffness_then_zero(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128])
{
    auto *op = static_cast<FirstKrylovApplyOnlyOperator *>(user_data);
    if (op == nullptr || in == nullptr || out == nullptr) {
        std::snprintf(error_message, 128, "missing first-Krylov stiffness operator buffers");
        return fd::FrequencyDomainStatus::validation_error;
    }
    ++op->stiffness_call_count;
    for (std::uint64_t index = 0; index < op->tangent_dof_count; ++index) {
        out[index] =
            op->stiffness_call_count <= op->good_stiffness_call_count ? in[index] : 0.0;
    }
    return fd::FrequencyDomainStatus::ok;
}

fd::FrequencyDomainStatus apply_one_shot_residual_gap_stiffness(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128])
{
    auto *op = static_cast<OneShotResidualGapOperator *>(user_data);
    if (op == nullptr || in == nullptr || out == nullptr) {
        std::snprintf(error_message, 128, "missing one-shot residual-gap stiffness operator buffers");
        return fd::FrequencyDomainStatus::validation_error;
    }
    ++op->stiffness_call_count;
    for (std::uint64_t index = 0; index < op->tangent_dof_count; ++index) {
        out[index] = op->stiffness_call_count < op->settled_stiffness_call
            ? in[index]
            : 2.0 * in[index];
    }
    return fd::FrequencyDomainStatus::ok;
}

fd::FrequencyDomainStatus apply_identity_first_krylov_preconditioner(
    void *user_data,
    double omega,
    const double *in,
    double *out,
    std::uint64_t tangent_dof_count,
    char error_message[128])
{
    auto *op = static_cast<FirstKrylovApplyOnlyOperator *>(user_data);
    if (op == nullptr ||
        in == nullptr ||
        out == nullptr ||
        tangent_dof_count != op->tangent_dof_count) {
        std::snprintf(error_message, 128, "missing first-Krylov preconditioner buffers");
        return fd::FrequencyDomainStatus::validation_error;
    }
    (void)omega;
    ++op->preconditioner_call_count;
    for (std::uint64_t index = 0; index < tangent_dof_count * 2; ++index) {
        out[index] = in[index];
    }
    return fd::FrequencyDomainStatus::ok;
}

fd::FrequencyDomainStatus apply_zero_mass(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128])
{
    auto *op = static_cast<FirstKrylovApplyOnlyOperator *>(user_data);
    if (op == nullptr || in == nullptr || out == nullptr) {
        std::snprintf(error_message, 128, "missing zero mass operator buffers");
        return fd::FrequencyDomainStatus::validation_error;
    }
    ++op->mass_call_count;
    for (std::uint64_t index = 0; index < op->tangent_dof_count; ++index) {
        out[index] = 0.0;
    }
    return fd::FrequencyDomainStatus::ok;
}

fd::FrequencyDomainStatus apply_one_shot_zero_mass(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128])
{
    auto *op = static_cast<OneShotResidualGapOperator *>(user_data);
    if (op == nullptr || in == nullptr || out == nullptr) {
        std::snprintf(error_message, 128, "missing one-shot residual-gap mass operator buffers");
        return fd::FrequencyDomainStatus::validation_error;
    }
    ++op->mass_call_count;
    for (std::uint64_t index = 0; index < op->tangent_dof_count; ++index) {
        out[index] = 0.0;
    }
    return fd::FrequencyDomainStatus::ok;
}

fd::FrequencyDomainStatus apply_two_dof_skew_stiffness(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128])
{
    auto *op = static_cast<TwoDofSkewProductionOperator *>(user_data);
    if (op == nullptr || in == nullptr || out == nullptr) {
        std::snprintf(error_message, 128, "missing two-DOF skew stiffness buffers");
        return fd::FrequencyDomainStatus::validation_error;
    }
    ++op->stiffness_call_count;
    out[0] = -in[1];
    out[1] = in[0];
    return fd::FrequencyDomainStatus::ok;
}

fd::FrequencyDomainStatus apply_two_dof_zero_mass(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128])
{
    auto *op = static_cast<TwoDofSkewProductionOperator *>(user_data);
    if (op == nullptr || in == nullptr || out == nullptr) {
        std::snprintf(error_message, 128, "missing two-DOF zero mass buffers");
        return fd::FrequencyDomainStatus::validation_error;
    }
    ++op->mass_call_count;
    out[0] = 0.0;
    out[1] = 0.0;
    return fd::FrequencyDomainStatus::ok;
}

fd::FrequencyDomainStatus apply_demag_tangent_callback(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128])
{
    auto *op = static_cast<DemagTangentCallbackOperator *>(user_data);
    if (op == nullptr || op->matrix == nullptr || in == nullptr || out == nullptr) {
        std::snprintf(error_message, 128, "missing demag tangent callback buffers");
        return fd::FrequencyDomainStatus::validation_error;
    }
    ++op->call_count;
    for (std::uint64_t row = 0; row < op->tangent_dof_count; ++row) {
        double value = 0.0;
        for (std::uint64_t column = 0; column < op->tangent_dof_count; ++column) {
            value += op->matrix[row * op->tangent_dof_count + column] * in[column];
        }
        out[row] = value;
    }
    return fd::FrequencyDomainStatus::ok;
}

fd::FrequencyDomainStatus apply_demag_tangent_with_potential_callback(
    void *user_data,
    const double *in,
    double *out,
    double *out_phi,
    std::uint64_t out_phi_len,
    char error_message[128])
{
    auto *op = static_cast<DemagTangentCallbackOperator *>(user_data);
    if (op == nullptr || out_phi == nullptr) {
        std::snprintf(error_message, 128, "missing demag tangent-with-potential callback buffers");
        return fd::FrequencyDomainStatus::validation_error;
    }
    if (out_phi_len != op->phi_dof_count) {
        std::snprintf(error_message, 128, "demag tangent-with-potential callback phi length mismatch");
        return fd::FrequencyDomainStatus::validation_error;
    }
    const fd::FrequencyDomainStatus status =
        apply_demag_tangent_callback(user_data, in, out, error_message);
    if (status != fd::FrequencyDomainStatus::ok) {
        return status;
    }
    for (std::uint64_t index = 0; index < out_phi_len; ++index) {
        const double source =
            in == nullptr || op->tangent_dof_count == 0
                ? 0.0
                : in[index % op->tangent_dof_count];
        out_phi[index] = 0.125 * static_cast<double>(index + 1) + 0.01 * source;
    }
    return fd::FrequencyDomainStatus::ok;
}

bool cancel_after_first_poll(void *user_data)
{
    auto *state = static_cast<CancelAfterFirstPoll *>(user_data);
    ++state->poll_count;
    return state->poll_count > 2;
}

bool cancel_immediately(void *)
{
    return true;
}

bool cancel_after_completed_production_point(void *user_data)
{
    auto *state = static_cast<CancelAfterCompletedProductionPoint *>(user_data);
    return state != nullptr && state->cancel_requested;
}

fullmag_fem_frequency_domain_status c_abi_apply_diagonal_stiffness(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128])
{
    auto *op = static_cast<DiagonalProductionOperator *>(user_data);
    if (op == nullptr || op->stiffness == nullptr || in == nullptr || out == nullptr) {
        std::snprintf(error_message, 128, "missing C ABI diagonal stiffness operator buffers");
        return FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR;
    }
    ++op->stiffness_call_count;
    for (std::uint64_t index = 0; index < op->tangent_dof_count; ++index) {
        out[index] = op->stiffness[index] * in[index];
    }
    return FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK;
}

fullmag_fem_frequency_domain_status c_abi_apply_diagonal_mass(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128])
{
    auto *op = static_cast<DiagonalProductionOperator *>(user_data);
    if (op == nullptr || op->mass == nullptr || in == nullptr || out == nullptr) {
        std::snprintf(error_message, 128, "missing C ABI diagonal mass operator buffers");
        return FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR;
    }
    ++op->mass_call_count;
    for (std::uint64_t index = 0; index < op->tangent_dof_count; ++index) {
        out[index] = op->mass[index] * in[index];
    }
    return FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK;
}

fullmag_fem_frequency_domain_status c_abi_apply_complex_diagonal_stiffness(
    void *user_data,
    const double *in_real,
    const double *in_imag,
    double *out_real,
    double *out_imag,
    char error_message[128])
{
    auto *op = static_cast<DiagonalProductionOperator *>(user_data);
    if (op == nullptr ||
        op->stiffness == nullptr ||
        in_real == nullptr ||
        in_imag == nullptr ||
        out_real == nullptr ||
        out_imag == nullptr) {
        std::snprintf(error_message, 128, "missing C ABI complex diagonal stiffness operator buffers");
        return FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR;
    }
    ++op->stiffness_call_count;
    for (std::uint64_t index = 0; index < op->tangent_dof_count; ++index) {
        out_real[index] = op->stiffness[index] * in_real[index];
        out_imag[index] = op->stiffness[index] * in_imag[index];
    }
    return FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK;
}

fullmag_fem_frequency_domain_status c_abi_apply_complex_diagonal_mass(
    void *user_data,
    const double *in_real,
    const double *in_imag,
    double *out_real,
    double *out_imag,
    char error_message[128])
{
    auto *op = static_cast<DiagonalProductionOperator *>(user_data);
    if (op == nullptr ||
        op->mass == nullptr ||
        in_real == nullptr ||
        in_imag == nullptr ||
        out_real == nullptr ||
        out_imag == nullptr) {
        std::snprintf(error_message, 128, "missing C ABI complex diagonal mass operator buffers");
        return FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR;
    }
    ++op->mass_call_count;
    for (std::uint64_t index = 0; index < op->tangent_dof_count; ++index) {
        out_real[index] = op->mass[index] * in_real[index];
        out_imag[index] = op->mass[index] * in_imag[index];
    }
    return FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK;
}

fullmag_fem_frequency_domain_status c_abi_apply_demag_tangent(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128])
{
    auto *op = static_cast<DemagTangentCallbackOperator *>(user_data);
    if (op == nullptr || op->matrix == nullptr || in == nullptr || out == nullptr) {
        std::snprintf(error_message, 128, "missing C ABI demag tangent callback buffers");
        return FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR;
    }
    ++op->call_count;
    for (std::uint64_t row = 0; row < op->tangent_dof_count; ++row) {
        double value = 0.0;
        for (std::uint64_t column = 0; column < op->tangent_dof_count; ++column) {
            value += op->matrix[row * op->tangent_dof_count + column] * in[column];
        }
        out[row] = value;
    }
    return FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK;
}

void record_production_progress(
    void *user_data,
    const fd::ProductionCpuDrivenResponseProgress &progress)
{
    auto *recorder = static_cast<ProductionProgressRecorder *>(user_data);
    ++recorder->event_count;
    recorder->last_frequency_index = progress.frequency_index;
    recorder->last_completed_frequency_count = progress.completed_frequency_count;
    recorder->last_total_frequency_count = progress.total_frequency_count;
    recorder->last_iteration_count = progress.iteration_count;
    if (progress.iteration_count > 0) {
        ++recorder->positive_iteration_event_count;
    }
    recorder->saw_iteration_one =
        recorder->saw_iteration_one || progress.iteration_count == 1;
    recorder->saw_iteration_two =
        recorder->saw_iteration_two || progress.iteration_count == 2;
    recorder->last_frequency_hz = progress.frequency_hz;
    recorder->last_relative_residual_l2_norm = progress.relative_residual_l2_norm;
    recorder->saw_converged = recorder->saw_converged || progress.converged;
}

void request_cancel_after_completed_production_point(
    void *user_data,
    const fd::ProductionCpuDrivenResponseProgress &progress)
{
    auto *state = static_cast<CancelAfterCompletedProductionPoint *>(user_data);
    if (state != nullptr && progress.completed_frequency_count >= 1) {
        state->cancel_requested = true;
    }
}

int c_abi_cancel_immediately(void *)
{
    return 1;
}

void c_abi_record_progress(
    void *user_data,
    const fullmag_fem_frequency_domain_progress *progress)
{
    auto *recorder = static_cast<CAbiProgressRecorder *>(user_data);
    check(progress != nullptr, "C ABI progress callback receives progress");
    ++recorder->event_count;
    recorder->last_frequency_index = progress->frequency_index;
    recorder->last_completed_frequency_count = progress->completed_frequency_count;
    recorder->last_total_frequency_count = progress->total_frequency_count;
    recorder->last_iteration_count = progress->iteration_count;
    recorder->last_frequency_hz = progress->frequency_hz;
    recorder->last_relative_residual_l2_norm = progress->relative_residual_l2_norm;
    recorder->saw_converged = recorder->saw_converged || progress->converged != 0;
}

int c_abi_cancel_after_completed_point(void *user_data)
{
    auto *state = static_cast<CAbiCancelAfterCompletedPoint *>(user_data);
    return state != nullptr && state->cancel_requested ? 1 : 0;
}

void c_abi_request_cancel_after_completed_point(
    void *user_data,
    const fullmag_fem_frequency_domain_progress *progress)
{
    auto *state = static_cast<CAbiCancelAfterCompletedPoint *>(user_data);
    if (state != nullptr &&
        progress != nullptr &&
        progress->completed_frequency_count >= 1) {
        state->cancel_requested = true;
    }
}

void fill_bulk_dmi_tetra_element(fd::MfemDmiElementTangentData &element, double d, double volume);

void enum_strings_are_stable()
{
    check(
        std::strcmp(fd::status_to_string(fd::FrequencyDomainStatus::ok), "ok") == 0,
        "ok status string is stable");
    check(
        std::strcmp(
            fd::status_to_string(fd::FrequencyDomainStatus::unavailable),
            "unavailable") == 0,
        "unavailable status string is stable");
    check(
        std::strcmp(
            fd::study_kind_to_string(fd::FrequencyDomainStudyKind::driven_frequency_response),
            "frequency_response") == 0,
        "driven response study kind string is stable");
    check(
        std::strcmp(
            fd::study_kind_to_string(fd::FrequencyDomainStudyKind::modal_dynamic_matrix),
            "eigenmodes") == 0,
        "modal study kind string is stable");
    check(
        static_cast<int>(FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T) == 0,
        "C ABI exp(+i omega t) phase convention discriminant is stable");
    check(
        static_cast<int>(FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_MINUS_I_OMEGA_T) == 1,
        "C ABI exp(-i omega t) phase convention discriminant is stable");
}

void availability_probe_is_noexcept()
{
    using Request = fd::FrequencyDomainAvailabilityRequest;
    static_assert(
        noexcept(fd::frequency_domain_availability(std::declval<const Request &>())),
        "frequency-domain availability probe must not throw across native boundaries");
    static_assert(
        noexcept(fd::initial_sweep_progress(0)),
        "frequency-domain progress initialization must not throw across native boundaries");
    static_assert(
        std::is_trivially_copyable_v<fd::FrequencyDomainAvailabilityResult>,
        "frequency-domain availability result must remain plain data");
    static_assert(
        std::is_trivially_copyable_v<fd::FrequencyDomainSweepProgress>,
        "frequency-domain sweep progress must remain plain data");
}

void solver_progress_json_buffer_is_noexcept_and_escapes_strings()
{
    fd::SolverProgressState state{};
    state.study_product = "modal_eigen";
    state.solver_phase = "solving_contour_interval";
    state.execution_lane = "production_cpu";
    state.stop_reason = "GMRES \"stalled\"\nretry";
    state.contour_point_index = 2;
    state.contour_point_count = 5;
    state.linear_iteration = 17;
    state.max_linear_iterations = 64;

    char json[512];
    static_assert(
        noexcept(fd::solver_progress_json(state, json, sizeof(json))),
        "buffered solver progress serialization must not throw from progress paths");
    static_assert(
        !noexcept(fd::solver_progress_json(state)),
        "string solver progress serialization is a C++ convenience wrapper, not a no-throw ABI");

    const std::size_t written = fd::solver_progress_json(state, json, sizeof(json));
    check(written > 0, "buffered solver progress serialization succeeds");
    check(contains(json, "\"schema_version\":\"fem_frequency_domain_progress.v1\""), "progress schema is present");
    check(contains(json, "\"stop_reason\":\"GMRES \\\"stalled\\\"\\nretry\""), "progress strings are JSON escaped");
    check(contains(json, "\"linear_iteration\":17"), "progress linear iteration is serialized");
}

void solver_progress_json_buffer_rejects_too_small_buffer()
{
    fd::SolverProgressState state{};
    char json[8] = {'x', '\0'};
    const std::size_t written = fd::solver_progress_json(state, json, sizeof(json));
    check(written == 0, "too-small progress JSON buffer is rejected");
    check(json[0] == '\0', "too-small progress JSON buffer is cleared");
}

void initial_sweep_progress_reports_not_started_contract()
{
    const fd::FrequencyDomainSweepProgress progress = fd::initial_sweep_progress(37);

    check(progress.total_frequency_points == 37, "progress keeps total frequency count");
    check(progress.completed_frequency_points == 0, "progress starts with no completed points");
    check(
        progress.written_frequency_point_artifacts == 0,
        "progress starts with no written frequency-point artifacts");
    check(progress.current_frequency_hz == 0.0, "progress starts without active frequency");
    check(!progress.partial_artifacts_available, "initial progress has no partial artifacts");
    check(
        contains(progress.progress_json, "frequency_domain_sweep_progress.v1"),
        "progress JSON reports schema");
    check(
        contains(progress.progress_json, "\"status\":\"running\""),
        "initial progress JSON mirrors running status");
    check(
        contains(progress.progress_json, "\"complete\":false"),
        "initial progress JSON mirrors incomplete state");
}

void interrupted_sweep_progress_preserves_partial_artifacts()
{
    const fd::FrequencyDomainSweepProgress progress =
        fd::interrupted_sweep_progress(9, 4, 4, 2.5e9, "frequency_domain/manifest.v1.json");

    check(progress.total_frequency_points == 9, "interrupted progress keeps total count");
    check(progress.completed_frequency_points == 4, "interrupted progress keeps completed count");
    check(
        progress.written_frequency_point_artifacts == 4,
        "interrupted progress keeps durable artifact count");
    check(progress.current_frequency_hz == 2.5e9, "interrupted progress keeps current frequency");
    check(progress.partial_artifacts_available, "interrupted progress exposes partial artifacts");
    check(
        contains(progress.latest_artifact_manifest_path, "manifest"),
        "interrupted progress keeps latest manifest path");
    check(contains(progress.progress_json, "interrupted"), "progress JSON reports interruption");
}

void interrupted_sweep_progress_reports_no_partial_artifacts_before_first_point()
{
    const fd::FrequencyDomainSweepProgress progress =
        fd::interrupted_sweep_progress(9, 0, 0, 0.0, "frequency_domain/manifest.v1.json");

    check(progress.total_frequency_points == 9, "pre-first interrupt keeps total count");
    check(progress.completed_frequency_points == 0, "pre-first interrupt has no completed points");
    check(
        progress.written_frequency_point_artifacts == 0,
        "pre-first interrupt has no durable point artifacts");
    check(!progress.partial_artifacts_available, "pre-first interrupt has no partial artifacts");
    check(contains(progress.progress_json, "interrupted"), "progress JSON reports interruption");
    check(
        contains(progress.progress_json, "\"partial_artifacts_available\":false"),
        "progress JSON reports no partial artifacts");
}

void cancelling_sweep_progress_preserves_cancel_request_state()
{
    const fd::FrequencyDomainSweepProgress progress =
        fd::cancelling_sweep_progress(9, 4, 4, 2.5e9, "frequency_domain/manifest.v1.json");

    check(progress.total_frequency_points == 9, "cancelling progress keeps total count");
    check(progress.completed_frequency_points == 4, "cancelling progress keeps completed count");
    check(
        progress.written_frequency_point_artifacts == 4,
        "cancelling progress keeps durable artifact count");
    check(progress.current_frequency_hz == 2.5e9, "cancelling progress keeps current frequency");
    check(progress.partial_artifacts_available, "cancelling progress exposes partial artifacts");
    check(
        contains(progress.latest_artifact_manifest_path, "manifest"),
        "cancelling progress keeps latest manifest path");
    check(
        contains(progress.progress_json, "cancel_requested"),
        "progress JSON reports cancel request before interruption");
}

void cancelling_sweep_progress_reports_no_partial_artifacts_before_first_point()
{
    const fd::FrequencyDomainSweepProgress progress =
        fd::cancelling_sweep_progress(9, 0, 0, 0.0, "frequency_domain/manifest.v1.json");

    check(progress.total_frequency_points == 9, "pre-first cancel keeps total count");
    check(progress.completed_frequency_points == 0, "pre-first cancel has no completed points");
    check(
        progress.written_frequency_point_artifacts == 0,
        "pre-first cancel has no durable point artifacts");
    check(!progress.partial_artifacts_available, "pre-first cancel has no partial artifacts");
    check(
        contains(progress.progress_json, "cancel_requested"),
        "progress JSON reports cancel request");
    check(
        contains(progress.progress_json, "\"partial_artifacts_available\":false"),
        "cancel JSON reports no partial artifacts");
}

void completed_sweep_progress_preserves_completed_artifacts()
{
    const fd::FrequencyDomainSweepProgress progress =
        fd::completed_sweep_progress(9, 9, 9, 8.5e9, "response/artifact_manifest.json");

    check(progress.total_frequency_points == 9, "completed progress keeps total count");
    check(progress.completed_frequency_points == 9, "completed progress keeps completed count");
    check(
        progress.written_frequency_point_artifacts == 9,
        "completed progress keeps durable artifact count");
    check(progress.current_frequency_hz == 8.5e9, "completed progress keeps final frequency");
    check(progress.partial_artifacts_available, "completed progress exposes written artifacts");
    check(
        contains(progress.latest_artifact_manifest_path, "artifact_manifest"),
        "completed progress keeps manifest path");
    check(contains(progress.progress_json, "completed"), "progress JSON reports completion");
}

void driven_response_cpu_slice_is_available()
{
    fd::FrequencyDomainAvailabilityRequest request{};
    request.study_kind = fd::FrequencyDomainStudyKind::driven_frequency_response;
    request.requires_driven_solver = true;

    const fd::FrequencyDomainAvailabilityResult result =
        fd::frequency_domain_availability(request);

    check(result.status == fd::FrequencyDomainStatus::ok, "driven CPU status is available");
    check(!fd::status_is_error(result.status), "available driven CPU status is not an error");
    check(result.driven_response_available, "driven response CPU slice is marked available");
    check(!result.modal_solver_available, "modal solver is not marked available");
    check(
        result.static_periodic_response_available,
        "static-periodic response CPU slice is marked available");
    check(result.error_message[0] == '\0', "available driven response has no error reason");
    check(
        contains(result.diagnostics_json, "frequency_domain_availability.v1"),
        "diagnostics schema is reported");
    check(
        contains(result.diagnostics_json, "\"driven_response_available\":true"),
        "diagnostics mark driven response available");
    check(
        contains(result.diagnostics_json, "gamma_free_or_static_periodic_magnetic_response"),
        "diagnostics identify the limited CPU response scope");
}

void static_periodic_driven_response_is_explicitly_available()
{
    fd::FrequencyDomainAvailabilityRequest request{};
    request.study_kind = fd::FrequencyDomainStudyKind::driven_frequency_response;
    request.requires_driven_solver = true;
    request.requires_static_periodic_boundary = true;

    const fd::FrequencyDomainAvailabilityResult result =
        fd::frequency_domain_availability(request);

    check(
        result.status == fd::FrequencyDomainStatus::ok,
        "static-periodic driven response status is available");
    check(result.driven_response_available, "static-periodic response keeps driven response available");
    check(
        result.static_periodic_response_available,
        "static-periodic response capability is marked available");
    check(
        contains(result.diagnostics_json, "\"static_periodic_response_available\":true"),
        "diagnostics mark static-periodic response available");
}

void driven_response_solver_accepts_fmr_env_aliases_source_contract()
{
    const std::string source =
        read_source_text_file("backends/fem/src/frequency_domain/driven_response_solver.cpp");

    check(
        contains(source.c_str(), "env_positive_double_alias"),
        "driven response solver keeps double env alias helper");
    check(
        contains(source.c_str(), "env_positive_u64_alias"),
        "driven response solver keeps u64 env alias helper");
    check(
        contains(source.c_str(), "FULLMAG_FMR_RESPONSE_RTOL"),
        "driven response solver accepts FMR rtol alias");
    check(
        contains(source.c_str(), "FULLMAG_FMR_RESPONSE_MAX_ITERATIONS"),
        "driven response solver accepts FMR max-iterations alias");
    check(
        contains(source.c_str(), "FULLMAG_FMR_RESPONSE_RESTART_ITERATIONS"),
        "driven response solver accepts FMR restart-iterations alias");
    check(
        contains(source.c_str(), "FULLMAG_FMR_RESPONSE_PROGRESS_INTERVAL"),
        "driven response solver accepts FMR progress-interval alias");
    check(
        contains(source.c_str(), "FULLMAG_FMR_RESPONSE_PRECONDITIONER_AUTO_PILOT_ITERATIONS"),
        "driven response solver accepts FMR preconditioner auto-pilot alias");
}

void periodic_airbox_reduced_response_keeps_block_jacobi_fallback_source_contract()
{
    const std::string source =
        read_source_text_file("backends/fem/src/frequency_domain/driven_response_solver.cpp");

    check(
        !contains(source.c_str(), "!static_periodic_reduced_magnetic_solve &&\n"
                                  "        production_problem.auto_disable_harmful_right_preconditioner"),
        "periodic-airbox reduced magnetic solve must not disable block-Jacobi fallback after a harmful graph preconditioner probe");
    check(
        contains(source.c_str(), "apply_static_periodic_reduced_mfem_block_jacobi_right_preconditioner"),
        "periodic-airbox reduced magnetic solve must expose a reduced block-Jacobi fallback preconditioner");
}

void periodic_airbox_reduced_response_uses_schur_residual_preconditioner_source_contract()
{
    const std::string source =
        read_source_text_file("backends/fem/src/frequency_domain/driven_response_solver.cpp");

    check(
        contains(source.c_str(), "apply_static_periodic_reduced_mfem_schur_residual_right_preconditioner"),
        "periodic-airbox reduced magnetic solve must expose a Schur residual-correction preconditioner");
    check(
        contains(source.c_str(), "apply_static_periodic_reduced_split_operator"),
        "Schur residual-correction preconditioner must evaluate the actual reduced frequency-domain operator");
    check(
        contains(source.c_str(), "context->adapter.graph_preconditioner_relaxation"),
        "Schur residual-correction preconditioner must use the configured fixed relaxation");
    check(
        contains(source.c_str(), "apply_static_periodic_reduced_mfem_right_preconditioner(\n"
                                  "            context,\n"
                                  "            omega_rad_per_s,\n"
                                  "            in,\n"
                                  "            context->reduced_preconditioner_trial.data()"),
        "Schur residual-correction preconditioner must initialize with the requested reduced graph/demag/block variant");
    check(
        contains(source.c_str(), "apply_static_periodic_reduced_mfem_right_preconditioner(\n"
                                  "            context,\n"
                                  "            omega_rad_per_s,\n"
                                  "            context->reduced_preconditioner_residual.data(),\n"
                                  "            context->reduced_preconditioner_correction.data()"),
        "Schur residual-correction preconditioner must correct residuals with the requested reduced graph/demag/block variant");
    check(
        !contains(source.c_str(), "numerator / denominator"),
        "Schur residual-correction preconditioner must not use an input-dependent line-search scale inside GMRES right preconditioning");
    check(
        contains(source.c_str(), "static_periodic_reduced_mfem_schur_residual_right"),
        "periodic-airbox reduced magnetic solve must report the Schur residual preconditioner identity");
    check(
        contains(source.c_str(), "retry_improved_failed_solve"),
        "periodic-airbox auto-disable retry must keep the lower-residual failed solve for diagnostics");
    check(
        contains(source.c_str(), "solve_error_retry_without_right_preconditioner_improved_residual"),
        "periodic-airbox auto-disable retry must report when an unpreconditioned retry improves a failed solve");
}

void frequency_solve_plan_names_solver_tree_lanes_without_runtime_side_effects()
{
    fd::FrequencySolvePlan plan{};
    fd::FrequencyBackendCapabilities capabilities{};
    fd::FrequencySolverPolicy policy{};

    check(
        plan.lane == fd::FrequencyExecutionLane::dense_reference,
        "default frequency solve plan starts as dense reference");
    check(
        plan.operator_representation == fd::FrequencyOperatorRepresentation::dense_tiny,
        "default frequency solve plan starts with dense tiny representation");
    check(
        !plan.use_full_coupled_system,
        "default frequency solve plan does not silently request full coupled solve");
    check(
        !plan.use_schur_reduction,
        "default frequency solve plan does not silently request Schur reduction");
    check(
        !plan.allow_device_resident_krylov,
        "default frequency solve plan does not silently claim device-resident Krylov");
    check(
        !capabilities.gpu_device_krylov_available,
        "default backend capabilities do not claim device-resident Krylov");
    check(
        !capabilities.schur_certified,
        "default backend capabilities do not claim Schur certification");
    check(
        policy.prefer_existing_host_krylov,
        "default solver policy preserves current host GMRES fallback");
    check(
        !policy.allow_device_resident_krylov,
        "default solver policy does not allow future GPU device Krylov");
    check(
        policy.progress_interval_iterations == 128,
        "default solver policy keeps throttled progress interval");
    fd::SchurCertificationState default_certificate{};
    check(
        !fd::schur_certification_passes(default_certificate),
        "default Schur certification state does not certify the fast path");
    fd::SchurCertificationState good_certificate{};
    good_certificate.quality_diagnostics_available = true;
    good_certificate.full_reduced_residual_reconstruction_passed = true;
    good_certificate.full_reduced_relative_residual_error = 1.0e-12;
    good_certificate.observed_residual_contraction = 0.25;
    check(
        fd::schur_certification_passes(good_certificate),
        "Schur certification passes when reconstruction and residual-quality thresholds pass");
    fd::SchurCertificationState bad_certificate = good_certificate;
    bad_certificate.full_reduced_relative_residual_error = 1.0e-3;
    check(
        !fd::schur_certification_passes(bad_certificate),
        "Schur certification rejects excessive full-vs-reduced residual mismatch");
    good_certificate.mesh_signature = 17;
    good_certificate.material_signature = 23;
    good_certificate.physics_signature = 31;
    check(
        fd::schur_certification_passes_for_problem(good_certificate, 17, 23, 31),
        "Schur certification accepts matching mesh/material/physics signatures");
    check(
        !fd::schur_certification_passes_for_problem(good_certificate, 18, 23, 31),
        "Schur certification invalidates on mesh signature mismatch");
    check(
        !fd::schur_certification_passes_for_problem(good_certificate, 17, 24, 31),
        "Schur certification invalidates on material signature mismatch");
    check(
        !fd::schur_certification_passes_for_problem(good_certificate, 17, 23, 32),
        "Schur certification invalidates on physics signature mismatch");
    fd::FrequencyBackendCapabilities certified_capabilities{};
    fd::apply_schur_certification(good_certificate, &certified_capabilities);
    check(
        certified_capabilities.schur_certified,
        "accepted Schur certificate sets backend capability schur_certified");
    check(
        certified_capabilities.schur_quality_good,
        "accepted Schur certificate sets backend capability schur_quality_good");
    fd::FrequencyBackendCapabilities rejected_capabilities{};
    rejected_capabilities.schur_certified = true;
    rejected_capabilities.schur_quality_good = true;
    fd::apply_schur_certification(bad_certificate, &rejected_capabilities);
    check(
        !rejected_capabilities.schur_certified,
        "rejected Schur certificate clears backend capability schur_certified");
    check(
        !rejected_capabilities.schur_quality_good,
        "rejected Schur certificate clears backend capability schur_quality_good");
    check(
        std::strcmp(
            fd::frequency_execution_lane_name(fd::FrequencyExecutionLane::dense_reference),
            "dense_reference") == 0,
        "dense reference lane name is canonical");
    check(
        std::strcmp(
            fd::frequency_execution_lane_name(fd::FrequencyExecutionLane::cpu_sparse_direct),
            "cpu_sparse_direct") == 0,
        "CPU sparse direct lane name is canonical");
    check(
        std::strcmp(
            fd::frequency_execution_lane_name(fd::FrequencyExecutionLane::full_coupled_field_split),
            "full_coupled_field_split") == 0,
        "full coupled field-split lane name is canonical");
    check(
        std::strcmp(
            fd::frequency_execution_lane_name(fd::FrequencyExecutionLane::schur_reduced),
            "schur_reduced") == 0,
        "Schur reduced lane name is canonical");
    check(
        std::strcmp(
            fd::frequency_execution_lane_name(fd::FrequencyExecutionLane::modal_reduced),
            "modal_reduced") == 0,
        "modal reduced lane name is canonical");
    check(
        std::strcmp(
            fd::frequency_execution_lane_name(fd::FrequencyExecutionLane::gpu_operator_host_krylov),
            "gpu_operator_host_krylov") == 0,
        "GPU operator host Krylov lane name is canonical");
    check(
        std::strcmp(
            fd::frequency_execution_lane_name(fd::FrequencyExecutionLane::gpu_device_krylov),
            "gpu_device_krylov") == 0,
        "GPU device Krylov lane name is canonical");
    check(
        std::strcmp(
            fd::frequency_operator_representation_name(
                fd::FrequencyOperatorRepresentation::coupled_block_matnest),
            "coupled_block_matnest") == 0,
        "coupled block representation name is canonical");
    check(
        std::strcmp(
            fd::frequency_operator_representation_name(
                fd::FrequencyOperatorRepresentation::schur_reduced_matrix_free),
            "schur_reduced_matrix_free") == 0,
        "Schur reduced matrix-free representation name is canonical");
}

void frequency_solve_planner_selects_first_real_backend_without_runtime_side_effects()
{
    fd::FrequencySolvePlannerInput direct_input{};
    direct_input.tiny_problem = false;
    direct_input.single_frequency = true;
    direct_input.sparse_direct_memory_ok = true;

    const fd::FrequencySolvePlan direct_plan =
        fd::plan_frequency_response(direct_input);

    check(
        direct_plan.lane == fd::FrequencyExecutionLane::cpu_sparse_direct,
        "single-frequency sparse-direct-capable requests select cpu_sparse_direct");
    check(
        direct_plan.operator_representation == fd::FrequencyOperatorRepresentation::sparse_csr,
        "cpu_sparse_direct uses a sparse operator representation");
    check(
        direct_plan.linear_solver == fd::FrequencyLinearSolverFamily::sparse_direct,
        "cpu_sparse_direct uses sparse direct linear solver family");
    check(
        !direct_plan.use_schur_reduction,
        "cpu_sparse_direct does not silently use Schur reduction");

    fd::FrequencySolvePlannerInput gpu_operator_input{};
    gpu_operator_input.tiny_problem = false;
    gpu_operator_input.requested_gpu = true;
    gpu_operator_input.gpu_operator_backend_available = true;
    gpu_operator_input.device_resident_krylov_available = false;

    const fd::FrequencySolvePlan gpu_operator_plan =
        fd::plan_frequency_response(gpu_operator_input);

    check(
        gpu_operator_plan.lane == fd::FrequencyExecutionLane::gpu_operator_host_krylov,
        "GPU operator-only requests select gpu_operator_host_krylov");
    check(
        gpu_operator_plan.allow_gpu_operator_backend,
        "gpu_operator_host_krylov records GPU operator backend permission");
    check(
        !gpu_operator_plan.allow_device_resident_krylov,
        "gpu_operator_host_krylov does not claim device-resident Krylov");

    fd::FrequencySolvePlannerInput premature_device_input{};
    premature_device_input.tiny_problem = false;
    premature_device_input.requested_gpu = true;
    premature_device_input.gpu_operator_backend_available = true;
    premature_device_input.device_resident_krylov_available = true;
    premature_device_input.preconditioner_certified = false;

    const fd::FrequencySolvePlan premature_device_plan =
        fd::plan_frequency_response(premature_device_input);

    check(
        premature_device_plan.lane == fd::FrequencyExecutionLane::gpu_operator_host_krylov,
        "GPU device Krylov is gated until preconditioner contraction is certified");
    check(
        !premature_device_plan.allow_device_resident_krylov,
        "uncertified GPU device Krylov request does not claim device-resident Krylov");

    fd::FrequencySolvePlannerInput certified_device_input = premature_device_input;
    certified_device_input.preconditioner_certified = true;

    const fd::FrequencySolvePlan certified_device_plan =
        fd::plan_frequency_response(certified_device_input);

    check(
        certified_device_plan.lane == fd::FrequencyExecutionLane::gpu_device_krylov,
        "GPU device Krylov can be selected after explicit preconditioner certification");
    check(
        certified_device_plan.allow_device_resident_krylov,
        "certified GPU device Krylov plan records device residency");
    check(
        certified_device_plan.require_preconditioner_contraction_certificate,
        "certified GPU device Krylov plan records the contraction certificate requirement");

    fd::FrequencySolvePlannerInput schur_input{};
    schur_input.tiny_problem = false;
    schur_input.periodic_airbox_k0 = true;
    schur_input.periodic_mesh_symmetry_certified = true;
    schur_input.schur_certified = true;

    const fd::FrequencySolvePlan schur_plan =
        fd::plan_frequency_response(schur_input);

    check(
        schur_plan.lane != fd::FrequencyExecutionLane::schur_reduced,
        "certified Schur must not be auto-selected without an explicit Schur request");
    check(
        !schur_plan.use_schur_reduction,
        "implicit certified Schur request does not record Schur reduction");

    schur_input.schur_reduced_explicitly_requested = true;

    const fd::FrequencySolvePlan explicit_schur_plan =
        fd::plan_frequency_response(schur_input);

    check(
        explicit_schur_plan.lane == fd::FrequencyExecutionLane::schur_reduced,
        "explicit certified Schur requests select schur_reduced after full-coupled availability is absent");
    check(
        explicit_schur_plan.use_schur_reduction,
        "schur_reduced records Schur reduction");
    check(
        explicit_schur_plan.require_true_residual_verification,
        "schur_reduced requires true residual verification");

    fd::FrequencySolvePlannerInput uncertified_periodic_input{};
    uncertified_periodic_input.tiny_problem = false;
    uncertified_periodic_input.periodic_airbox_k0 = true;
    uncertified_periodic_input.periodic_mesh_symmetry_certified = true;
    uncertified_periodic_input.schur_certified = false;

    const fd::FrequencySolvePlan uncertified_periodic_plan =
        fd::plan_frequency_response(uncertified_periodic_input);

    check(
        uncertified_periodic_plan.lane != fd::FrequencyExecutionLane::schur_reduced,
        "uncertified periodic-airbox requests must not select schur_reduced fast path");
    check(
        !uncertified_periodic_plan.use_schur_reduction,
        "uncertified periodic-airbox requests must not enable Schur reduction");

    fd::FrequencySolvePlannerInput uncertified_full_coupled_input =
        uncertified_periodic_input;
    uncertified_full_coupled_input.full_coupled_blocks_available = true;

    const fd::FrequencySolvePlan uncertified_full_coupled_plan =
        fd::plan_frequency_response(uncertified_full_coupled_input);

    check(
        uncertified_full_coupled_plan.lane == fd::FrequencyExecutionLane::full_coupled_field_split,
        "uncertified periodic-airbox requests fall back to full_coupled_field_split when full blocks are available");
    check(
        uncertified_full_coupled_plan.use_full_coupled_system,
        "uncertified periodic-airbox full-coupled fallback records full coupled system use");
    check(
        !uncertified_full_coupled_plan.use_schur_reduction,
        "uncertified periodic-airbox full-coupled fallback does not enable Schur reduction");

    fd::FrequencySolvePlannerInput missing_mesh_certificate_input{};
    missing_mesh_certificate_input.tiny_problem = false;
    missing_mesh_certificate_input.periodic_airbox_k0 = true;
    missing_mesh_certificate_input.periodic_mesh_symmetry_certified = false;
    missing_mesh_certificate_input.full_coupled_blocks_available = true;
    missing_mesh_certificate_input.schur_certified = true;

    const fd::FrequencySolvePlan missing_mesh_certificate_plan =
        fd::plan_frequency_response(missing_mesh_certificate_input);

    check(
        missing_mesh_certificate_plan.lane != fd::FrequencyExecutionLane::full_coupled_field_split,
        "periodic-airbox requests without mesh symmetry certificate must not select full coupled field-split");
    check(
        missing_mesh_certificate_plan.lane != fd::FrequencyExecutionLane::schur_reduced,
        "periodic-airbox requests without mesh symmetry certificate must not select schur_reduced");
    check(
        !missing_mesh_certificate_plan.use_full_coupled_system,
        "periodic-airbox requests without mesh symmetry certificate must not enable full coupled system");
    check(
        !missing_mesh_certificate_plan.use_schur_reduction,
        "periodic-airbox requests without mesh symmetry certificate must not enable Schur reduction");

    fd::FrequencySolvePlannerInput missing_linearization_input{};
    missing_linearization_input.tiny_problem = false;
    missing_linearization_input.relaxed_texture_linearization_required = true;
    missing_linearization_input.accepted_linearization_state_available = false;
    missing_linearization_input.periodic_airbox_k0 = true;
    missing_linearization_input.periodic_mesh_symmetry_certified = true;
    missing_linearization_input.full_coupled_blocks_available = true;
    missing_linearization_input.schur_certified = true;
    missing_linearization_input.requested_gpu = true;
    missing_linearization_input.gpu_operator_backend_available = true;
    missing_linearization_input.device_resident_krylov_available = true;
    missing_linearization_input.preconditioner_certified = true;

    const fd::FrequencySolvePlan missing_linearization_plan =
        fd::plan_frequency_response(missing_linearization_input);

    check(
        missing_linearization_plan.rejected,
        "planner rejects frequency response when relaxed texture requires accepted LinearizationState");
    check(
        missing_linearization_plan.require_relaxed_texture_gate,
        "planner records relaxed texture gate requirement");
    check(
        std::strcmp(
            missing_linearization_plan.rejection_reason,
            "equilibrium_artifact_missing") == 0,
        "planner reports exact missing equilibrium artifact rejection reason");
    check(
        missing_linearization_plan.lane != fd::FrequencyExecutionLane::full_coupled_field_split,
        "missing LinearizationState must not select full-coupled field-split");
    check(
        missing_linearization_plan.lane != fd::FrequencyExecutionLane::schur_reduced,
        "missing LinearizationState must not select Schur fast path");
    check(
        missing_linearization_plan.lane != fd::FrequencyExecutionLane::gpu_device_krylov,
        "missing LinearizationState must not select GPU device Krylov");

    fd::FrequencySolvePlannerInput accepted_linearization_input =
        missing_linearization_input;
    accepted_linearization_input.accepted_linearization_state_available = true;

    const fd::FrequencySolvePlan accepted_linearization_plan =
        fd::plan_frequency_response(accepted_linearization_input);

    check(
        !accepted_linearization_plan.rejected,
        "accepted LinearizationState allows planner to continue backend selection");
    check(
        accepted_linearization_plan.require_relaxed_texture_gate,
        "accepted LinearizationState keeps relaxed texture gate visible in plan diagnostics");
    check(
        accepted_linearization_plan.lane == fd::FrequencyExecutionLane::full_coupled_field_split,
        "accepted LinearizationState permits full-coupled periodic-airbox selection");

    fd::FrequencyBackendCapabilities existing_capabilities{};
    existing_capabilities.gpu_operator_backend_available = true;
    existing_capabilities.gpu_device_krylov_available = false;
    existing_capabilities.schur_certified = false;

    fd::FrequencySolverPolicy existing_policy{};
    existing_policy.request_gpu = true;
    existing_policy.prefer_existing_host_krylov = true;
    existing_policy.allow_device_resident_krylov = false;

    const fd::FrequencySolvePlan existing_plan =
        fd::plan_frequency_response(existing_capabilities, existing_policy);

    check(
        existing_plan.lane == fd::FrequencyExecutionLane::gpu_operator_host_krylov,
        "capability/policy descriptor planner preserves existing host GMRES path");
    check(
        existing_plan.linear_solver == fd::FrequencyLinearSolverFamily::host_gmres,
        "descriptor planner keeps current host GMRES solver family");
    check(
        existing_plan.allow_gpu_operator_backend,
        "descriptor planner records GPU operator availability");
    check(
        !existing_plan.allow_device_resident_krylov,
        "descriptor planner does not enable device Krylov without policy and capability");

    fd::FrequencyBackendCapabilities uncertified_device_capabilities{};
    uncertified_device_capabilities.gpu_operator_backend_available = true;
    uncertified_device_capabilities.gpu_device_krylov_available = true;
    uncertified_device_capabilities.preconditioner_certified = false;

    fd::FrequencySolverPolicy device_policy{};
    device_policy.request_gpu = true;
    device_policy.prefer_existing_host_krylov = false;
    device_policy.allow_device_resident_krylov = true;
    device_policy.prefer_sparse_direct_for_single_frequency = false;

    const fd::FrequencySolvePlan uncertified_device_descriptor_plan =
        fd::plan_frequency_response(uncertified_device_capabilities, device_policy);

    check(
        uncertified_device_descriptor_plan.lane == fd::FrequencyExecutionLane::gpu_operator_host_krylov,
        "descriptor planner blocks GPU device Krylov without preconditioner certification");
    check(
        !uncertified_device_descriptor_plan.allow_device_resident_krylov,
        "descriptor planner does not claim device residency without preconditioner certification");

    fd::FrequencyBackendCapabilities certified_device_capabilities =
        uncertified_device_capabilities;
    certified_device_capabilities.preconditioner_certified = true;

    const fd::FrequencySolvePlan certified_device_descriptor_plan =
        fd::plan_frequency_response(certified_device_capabilities, device_policy);

    check(
        certified_device_descriptor_plan.lane == fd::FrequencyExecutionLane::gpu_device_krylov,
        "descriptor planner enables GPU device Krylov only after capability, policy, and certification agree");
    check(
        certified_device_descriptor_plan.require_preconditioner_contraction_certificate,
        "descriptor GPU device Krylov plan records preconditioner contraction certificate requirement");

    fd::FrequencyBackendCapabilities linearization_capabilities{};
    linearization_capabilities.full_coupled_blocks_available = true;
    linearization_capabilities.periodic_mesh_symmetry_certified = true;
    linearization_capabilities.accepted_linearization_state_available = false;

    fd::FrequencySolverPolicy linearization_policy{};
    linearization_policy.validation_mode = false;
    linearization_policy.require_relaxed_texture_linearization = true;
    linearization_policy.prefer_sparse_direct_for_single_frequency = false;
    linearization_policy.prefer_existing_host_krylov = false;

    const fd::FrequencySolvePlan descriptor_missing_linearization_plan =
        fd::plan_frequency_response(
            linearization_capabilities,
            linearization_policy);

    check(
        descriptor_missing_linearization_plan.rejected,
        "descriptor planner rejects missing accepted LinearizationState when policy requires it");
    check(
        std::strcmp(
            descriptor_missing_linearization_plan.rejection_reason,
            "equilibrium_artifact_missing") == 0,
        "descriptor planner preserves missing equilibrium rejection reason");
}

void driven_response_diagnostics_publish_honest_krylov_residency()
{
    const std::string source =
        read_source_text_file("backends/fem/src/frequency_domain/driven_response_solver.cpp");

    check(
        contains(source.c_str(), "\"krylov_vector_location\":\"host\""),
        "current driven-response diagnostics must report host Krylov vectors");
    check(
        contains(source.c_str(), "\"operator_buffer_location\":\"gpu_if_enabled\""),
        "current driven-response diagnostics must report GPU-backed operator buffers honestly");
    check(
        contains(source.c_str(), "\"preconditioner_buffer_location\":\"host_or_gpu_operator\""),
        "current driven-response diagnostics must report mixed preconditioner residency honestly");
    check(
        contains(source.c_str(), "\"gpu_device_resident_solver\":false"),
        "current driven-response diagnostics must not claim a device-resident GPU solver");
}

void gpu_device_krylov_api_names_device_resident_vectors_and_callbacks()
{
    double real[3]{};
    double imag[3]{};
    fd::DeviceComplexVectorView vector{real, imag, 3};
    fd::GpuFrequencyOperatorContext context{};

    context.device_operator_data = reinterpret_cast<void *>(0x1);
    context.stream = reinterpret_cast<void *>(0x2);
    context.tangent_dof_count = 3;

    fd::ApplyAomegaGpu apply_aomega =
        [](fd::GpuFrequencyOperatorContext *ctx,
           double omega_rad_s,
           fd::DeviceComplexVectorView x,
           fd::DeviceComplexVectorView y) noexcept -> fd::FrequencyDomainStatus {
            return ctx != nullptr &&
                    omega_rad_s > 0.0 &&
                    x.n == y.n &&
                    x.real != nullptr &&
                    y.real != nullptr ?
                fd::FrequencyDomainStatus::ok :
                fd::FrequencyDomainStatus::validation_error;
        };
    fd::ApplyRightPreconditionerGpu apply_preconditioner =
        [](fd::GpuFrequencyOperatorContext *ctx,
           double omega_rad_s,
           fd::DeviceComplexVectorView r,
           fd::DeviceComplexVectorView z) noexcept -> fd::FrequencyDomainStatus {
            return ctx != nullptr &&
                    omega_rad_s > 0.0 &&
                    r.n == z.n &&
                    r.imag != nullptr &&
                    z.imag != nullptr ?
                fd::FrequencyDomainStatus::ok :
                fd::FrequencyDomainStatus::validation_error;
        };

    check(vector.real == real, "device complex vector keeps device real pointer");
    check(vector.imag == imag, "device complex vector keeps device imag pointer");
    check(vector.n == 3, "device complex vector keeps element count");
    check(
        context.tangent_dof_count == vector.n,
        "GPU frequency operator context records tangent DOF count");
    check(
        apply_aomega(&context, 1.0, vector, vector) == fd::FrequencyDomainStatus::ok,
        "GPU apply_Aomega callback type accepts device vector views");
    check(
        apply_preconditioner(&context, 1.0, vector, vector) ==
            fd::FrequencyDomainStatus::ok,
        "GPU right-preconditioner callback type accepts device vector views");
}

void gpu_device_krylov_transfer_diagnostics_reject_per_iteration_readback()
{
    fd::GpuDeviceKrylovTransferDiagnostics diagnostics{};
    diagnostics.gpu_device_resident_solver = true;
    diagnostics.krylov_vector_location = fd::GpuKrylovVectorLocation::device;
    diagnostics.operator_buffer_location = fd::GpuKrylovBufferLocation::device;
    diagnostics.preconditioner_buffer_location = fd::GpuKrylovBufferLocation::device;
    diagnostics.iteration_count = 64;
    diagnostics.setup_h2d_transfer_count = 3;
    diagnostics.final_d2h_transfer_count = 1;
    diagnostics.per_iteration_h2d_transfer_count = 0;
    diagnostics.per_iteration_d2h_transfer_count = 0;

    check(
        fd::gpu_device_krylov_residency_contract_passes(diagnostics),
        "GPU device Krylov diagnostics accept device-resident vectors with no per-iteration transfers");

    fd::GpuDeviceKrylovTransferDiagnostics per_iteration_d2h = diagnostics;
    per_iteration_d2h.per_iteration_d2h_transfer_count = 1;
    check(
        !fd::gpu_device_krylov_residency_contract_passes(per_iteration_d2h),
        "GPU device Krylov diagnostics reject per-iteration D2H readback");

    fd::GpuDeviceKrylovTransferDiagnostics host_vectors = diagnostics;
    host_vectors.krylov_vector_location = fd::GpuKrylovVectorLocation::host;
    check(
        !fd::gpu_device_krylov_residency_contract_passes(host_vectors),
        "GPU device Krylov diagnostics reject host Krylov vectors");
}

fd::GpuFusedAomegaDiagnostics certified_fused_aomega_diagnostics()
{
    fd::GpuFusedAomegaDiagnostics diagnostics{};
    diagnostics.fused_operator = true;
    diagnostics.stiffness_or_jacobian_term_included = true;
    diagnostics.gyrotropic_frequency_term_included = true;
    diagnostics.damping_term_required = true;
    diagnostics.damping_term_included = true;
    diagnostics.dynamic_demag_term_required = true;
    diagnostics.dynamic_demag_term_included = true;
    diagnostics.operator_input_location = fd::GpuKrylovBufferLocation::device;
    diagnostics.operator_output_location = fd::GpuKrylovBufferLocation::device;
    diagnostics.operator_scratch_location = fd::GpuKrylovBufferLocation::device;
    diagnostics.apply_count = 1;
    diagnostics.kernel_launch_count = 1;
    diagnostics.host_side_term_apply_count = 0;
    diagnostics.per_apply_h2d_transfer_count = 0;
    diagnostics.per_apply_d2h_transfer_count = 0;
    diagnostics.omega_rad_s = 2.0;
    return diagnostics;
}

void fgmres_device_engine_requires_fused_aomega_device_operator_contract()
{
    fd::GpuFusedAomegaDiagnostics diagnostics =
        certified_fused_aomega_diagnostics();
    check(
        fd::gpu_fused_aomega_contract_passes(diagnostics),
        "fused GPU Aomega contract accepts a device-resident single apply callback with required terms");

    fd::GpuFusedAomegaDiagnostics split_terms = diagnostics;
    split_terms.fused_operator = false;
    split_terms.host_side_term_apply_count = 2;
    check(
        !fd::gpu_fused_aomega_contract_passes(split_terms),
        "fused GPU Aomega contract rejects split host-side term application");

    fd::GpuFusedAomegaDiagnostics host_input = diagnostics;
    host_input.operator_input_location = fd::GpuKrylovBufferLocation::host;
    check(
        !fd::gpu_fused_aomega_contract_passes(host_input),
        "fused GPU Aomega contract rejects host operator input buffers");

    fd::GpuFusedAomegaDiagnostics missing_demag = diagnostics;
    missing_demag.dynamic_demag_term_included = false;
    check(
        !fd::gpu_fused_aomega_contract_passes(missing_demag),
        "fused GPU Aomega contract rejects missing required dynamic demag term");

    fd::GpuFusedAomegaDiagnostics readback = diagnostics;
    readback.per_apply_d2h_transfer_count = 1;
    check(
        !fd::gpu_fused_aomega_contract_passes(readback),
        "fused GPU Aomega contract rejects per-apply device-to-host readback");

    double real[2]{};
    double imag[2]{};
    fd::DeviceComplexVectorView vector{real, imag, 2};
    fd::GpuFrequencyOperatorContext context{};
    context.device_operator_data = reinterpret_cast<void *>(0x1);
    context.tangent_dof_count = 2;

    fd::GpuDeviceKrylovTransferDiagnostics transfers{};
    transfers.gpu_device_resident_solver = true;
    transfers.krylov_vector_location = fd::GpuKrylovVectorLocation::device;
    transfers.operator_buffer_location = fd::GpuKrylovBufferLocation::device;
    transfers.preconditioner_buffer_location = fd::GpuKrylovBufferLocation::device;
    transfers.iteration_count = 256;

    fd::FGMRESDeviceResidualDiagnostics residuals{};
    residuals.bounded_64_run_available = true;
    residuals.bounded_256_run_available = true;
    residuals.iterations_64 = 64;
    residuals.iterations_256 = 256;
    residuals.initial_relative_residual_l2_norm = 1.0;
    residuals.relative_residual_after_64_l2_norm = 2.5e-1;
    residuals.relative_residual_after_256_l2_norm = 6.0e-2;
    residuals.cpu_reference_relative_residual_after_64_l2_norm = 2.0e-1;
    residuals.cpu_reference_relative_residual_after_256_l2_norm = 5.0e-2;
    residuals.tracked_final_relative_residual_l2_norm = 6.0e-2;
    residuals.recomputed_final_relative_residual_l2_norm = 6.00000001e-2;
    residuals.max_tracked_recomputed_relative_mismatch = 1.0e-6;
    residuals.max_device_to_cpu_residual_ratio = 1.5;

    fd::FGMRESDeviceEngineConfig config{};
    config.context = &context;
    config.apply_aomega =
        [](fd::GpuFrequencyOperatorContext *,
           double,
           fd::DeviceComplexVectorView,
           fd::DeviceComplexVectorView) noexcept -> fd::FrequencyDomainStatus {
            return fd::FrequencyDomainStatus::ok;
        };
    config.apply_right_preconditioner =
        [](fd::GpuFrequencyOperatorContext *,
           double,
           fd::DeviceComplexVectorView,
           fd::DeviceComplexVectorView) noexcept -> fd::FrequencyDomainStatus {
            return fd::FrequencyDomainStatus::ok;
        };
    config.solution = vector;
    config.rhs = vector;
    config.workspace_vector_count = 8;
    config.max_iterations = 256;
    config.transfer_diagnostics = transfers;
    config.residual_diagnostics = residuals;
    config.fused_aomega_diagnostics = diagnostics;

    fd::FGMRESDeviceEngineState state{};
    check(
        fd::validate_fgmres_device_engine_config(config, &state) ==
            fd::FrequencyDomainStatus::ok,
        "FGMRES device engine config requires fused Aomega diagnostics");
    check(
        state.fused_aomega_contract_passed,
        "FGMRES device engine state records fused Aomega contract");

    fd::FGMRESDeviceEngineConfig missing_fused_aomega = config;
    missing_fused_aomega.fused_aomega_diagnostics =
        fd::GpuFusedAomegaDiagnostics{};
    check(
        fd::validate_fgmres_device_engine_config(missing_fused_aomega, &state) ==
            fd::FrequencyDomainStatus::validation_error,
        "FGMRES device engine config rejects missing fused Aomega diagnostics");
}

void fgmres_device_engine_requires_callbacks_workspace_and_residency_contract()
{
    double real[2]{};
    double imag[2]{};
    fd::DeviceComplexVectorView vector{real, imag, 2};
    fd::GpuFrequencyOperatorContext context{};
    context.device_operator_data = reinterpret_cast<void *>(0x1);
    context.tangent_dof_count = 2;

    fd::ApplyAomegaGpu apply_aomega =
        [](fd::GpuFrequencyOperatorContext *ctx,
           double omega_rad_s,
           fd::DeviceComplexVectorView x,
           fd::DeviceComplexVectorView y) noexcept -> fd::FrequencyDomainStatus {
            return ctx != nullptr &&
                    omega_rad_s > 0.0 &&
                    x.n == y.n &&
                    x.real != nullptr &&
                    x.imag != nullptr &&
                    y.real != nullptr &&
                    y.imag != nullptr ?
                fd::FrequencyDomainStatus::ok :
                fd::FrequencyDomainStatus::validation_error;
        };
    fd::ApplyRightPreconditionerGpu apply_preconditioner =
        [](fd::GpuFrequencyOperatorContext *ctx,
           double omega_rad_s,
           fd::DeviceComplexVectorView r,
           fd::DeviceComplexVectorView z) noexcept -> fd::FrequencyDomainStatus {
            return ctx != nullptr &&
                    omega_rad_s > 0.0 &&
                    r.n == z.n &&
                    r.real != nullptr &&
                    r.imag != nullptr &&
                    z.real != nullptr &&
                    z.imag != nullptr ?
                fd::FrequencyDomainStatus::ok :
                fd::FrequencyDomainStatus::validation_error;
        };

    fd::GpuDeviceKrylovTransferDiagnostics diagnostics{};
    diagnostics.gpu_device_resident_solver = true;
    diagnostics.krylov_vector_location = fd::GpuKrylovVectorLocation::device;
    diagnostics.operator_buffer_location = fd::GpuKrylovBufferLocation::device;
    diagnostics.preconditioner_buffer_location = fd::GpuKrylovBufferLocation::device;
    diagnostics.iteration_count = 1;

    fd::FGMRESDeviceResidualDiagnostics residuals{};
    residuals.bounded_64_run_available = true;
    residuals.bounded_256_run_available = true;
    residuals.iterations_64 = 64;
    residuals.iterations_256 = 256;
    residuals.initial_relative_residual_l2_norm = 1.0;
    residuals.relative_residual_after_64_l2_norm = 2.5e-1;
    residuals.relative_residual_after_256_l2_norm = 6.0e-2;
    residuals.cpu_reference_relative_residual_after_64_l2_norm = 2.0e-1;
    residuals.cpu_reference_relative_residual_after_256_l2_norm = 5.0e-2;
    residuals.tracked_final_relative_residual_l2_norm = 6.0e-2;
    residuals.recomputed_final_relative_residual_l2_norm = 6.00000001e-2;
    residuals.max_tracked_recomputed_relative_mismatch = 1.0e-6;
    residuals.max_device_to_cpu_residual_ratio = 1.5;

    fd::FGMRESDeviceEngineConfig config{};
    config.context = &context;
    config.apply_aomega = apply_aomega;
    config.apply_right_preconditioner = apply_preconditioner;
    config.solution = vector;
    config.rhs = vector;
    config.workspace_vector_count = 8;
    config.max_iterations = 64;
    config.transfer_diagnostics = diagnostics;
    config.residual_diagnostics = residuals;
    config.fused_aomega_diagnostics = certified_fused_aomega_diagnostics();

    fd::FGMRESDeviceEngineState state{};
    check(
        fd::validate_fgmres_device_engine_config(config, &state) ==
            fd::FrequencyDomainStatus::ok,
        "FGMRES device engine config accepts callbacks, workspace, and residency diagnostics");
    check(state.ready, "FGMRES device engine state records ready config");
    check(
        state.transfer_contract_passed,
        "FGMRES device engine state records transfer contract");
    check(
        fd::probe_fgmres_device_engine_callbacks(config, 2.0, vector, &state) ==
            fd::FrequencyDomainStatus::ok,
        "FGMRES device engine probe invokes GPU callbacks on device vector views");
    check(
        state.apply_aomega_probe_passed,
        "FGMRES device engine state records apply_Aomega probe");
    check(
        state.right_preconditioner_probe_passed,
        "FGMRES device engine state records right-preconditioner probe");

    fd::FGMRESDeviceEngineConfig missing_callback = config;
    missing_callback.apply_aomega = nullptr;
    check(
        fd::validate_fgmres_device_engine_config(missing_callback, &state) ==
            fd::FrequencyDomainStatus::validation_error,
        "FGMRES device engine config rejects missing apply_Aomega callback");

    fd::FGMRESDeviceEngineConfig insufficient_workspace = config;
    insufficient_workspace.workspace_vector_count = 2;
    check(
        fd::validate_fgmres_device_engine_config(insufficient_workspace, &state) ==
            fd::FrequencyDomainStatus::validation_error,
        "FGMRES device engine config rejects insufficient device workspace");

    fd::FGMRESDeviceEngineConfig host_residency = config;
    host_residency.transfer_diagnostics.krylov_vector_location =
        fd::GpuKrylovVectorLocation::host;
    check(
        fd::validate_fgmres_device_engine_config(host_residency, &state) ==
            fd::FrequencyDomainStatus::validation_error,
        "FGMRES device engine config rejects failed residency contract");

    fd::FGMRESDeviceEngineConfig failing_callback = config;
    failing_callback.apply_aomega =
        [](fd::GpuFrequencyOperatorContext *,
           double,
           fd::DeviceComplexVectorView,
           fd::DeviceComplexVectorView) noexcept -> fd::FrequencyDomainStatus {
            return fd::FrequencyDomainStatus::solve_error;
        };
    check(
        fd::probe_fgmres_device_engine_callbacks(failing_callback, 2.0, vector, &state) ==
            fd::FrequencyDomainStatus::solve_error,
        "FGMRES device engine probe forwards GPU callback failure");
}

void fgmres_device_engine_requires_device_algebra_callbacks_for_orthogonalization_contract()
{
    double basis_real[8]{};
    double basis_imag[8]{};
    double z_basis_real[8]{};
    double z_basis_imag[8]{};
    double work_real[2]{};
    double work_imag[2]{};
    double hessenberg_real[5]{};
    double hessenberg_imag[5]{};

    fd::GpuFrequencyOperatorContext context{};
    context.device_operator_data = reinterpret_cast<void *>(0x1);
    context.tangent_dof_count = 2;

    fd::DeviceComplexVectorView krylov_basis{basis_real, basis_imag, 8};
    fd::DeviceComplexVectorView preconditioned_basis{
        z_basis_real,
        z_basis_imag,
        8};
    fd::DeviceComplexVectorView work_vector{work_real, work_imag, 2};
    fd::DeviceComplexVectorView hessenberg_column{
        hessenberg_real,
        hessenberg_imag,
        5};

    fd::ApplyFGMRESDeviceOrthogonalizationGpu orthogonalize =
        [](fd::GpuFrequencyOperatorContext *ctx,
           fd::DeviceComplexVectorView basis,
           std::uint64_t basis_vector_count,
           fd::DeviceComplexVectorView work,
           fd::DeviceComplexVectorView h_column) noexcept -> fd::FrequencyDomainStatus {
            return ctx != nullptr &&
                    ctx->tangent_dof_count > 0 &&
                    basis_vector_count > 0 &&
                    basis.n == ctx->tangent_dof_count * basis_vector_count &&
                    work.n == ctx->tangent_dof_count &&
                    h_column.n == basis_vector_count + 1 &&
                    basis.real != nullptr &&
                    basis.imag != nullptr &&
                    work.real != nullptr &&
                    work.imag != nullptr &&
                    h_column.real != nullptr &&
                    h_column.imag != nullptr ?
                fd::FrequencyDomainStatus::ok :
                fd::FrequencyDomainStatus::validation_error;
        };

    fd::GpuDeviceKrylovTransferDiagnostics diagnostics{};
    diagnostics.gpu_device_resident_solver = true;
    diagnostics.krylov_vector_location = fd::GpuKrylovVectorLocation::device;
    diagnostics.operator_buffer_location = fd::GpuKrylovBufferLocation::device;
    diagnostics.preconditioner_buffer_location = fd::GpuKrylovBufferLocation::device;
    diagnostics.iteration_count = 4;

    fd::FGMRESDeviceAlgebraConfig config{};
    config.context = &context;
    config.apply_orthogonalization = orthogonalize;
    config.krylov_basis = krylov_basis;
    config.preconditioned_basis = preconditioned_basis;
    config.work_vector = work_vector;
    config.hessenberg_column = hessenberg_column;
    config.restart_dimension = 4;
    config.transfer_diagnostics = diagnostics;

    fd::FGMRESDeviceAlgebraState state{};
    check(
        fd::validate_fgmres_device_algebra_config(config, &state) ==
            fd::FrequencyDomainStatus::ok,
        "FGMRES device algebra accepts device bases, Hessenberg column, and orthogonalization callback");
    check(
        state.device_orthogonalization_required,
        "FGMRES device algebra state records device orthogonalization requirement");
    check(
        fd::probe_fgmres_device_algebra_callbacks(config, 4, &state) ==
            fd::FrequencyDomainStatus::ok,
        "FGMRES device algebra probe invokes orthogonalization on device views");
    check(
        state.orthogonalization_probe_passed,
        "FGMRES device algebra state records orthogonalization probe");

    fd::FGMRESDeviceAlgebraConfig missing_callback = config;
    missing_callback.apply_orthogonalization = nullptr;
    check(
        fd::validate_fgmres_device_algebra_config(missing_callback, &state) ==
            fd::FrequencyDomainStatus::validation_error,
        "FGMRES device algebra rejects missing orthogonalization callback");

    fd::FGMRESDeviceAlgebraConfig host_basis = config;
    host_basis.transfer_diagnostics.krylov_vector_location =
        fd::GpuKrylovVectorLocation::host;
    check(
        fd::validate_fgmres_device_algebra_config(host_basis, &state) ==
            fd::FrequencyDomainStatus::validation_error,
        "FGMRES device algebra rejects host Krylov basis residency");

    fd::FGMRESDeviceAlgebraConfig short_hessenberg = config;
    short_hessenberg.hessenberg_column.n = 4;
    check(
        fd::validate_fgmres_device_algebra_config(short_hessenberg, &state) ==
            fd::FrequencyDomainStatus::validation_error,
        "FGMRES device algebra rejects missing Hessenberg row for restart column");

    fd::FGMRESDeviceAlgebraConfig failing_callback = config;
    failing_callback.apply_orthogonalization =
        [](fd::GpuFrequencyOperatorContext *,
           fd::DeviceComplexVectorView,
           std::uint64_t,
           fd::DeviceComplexVectorView,
           fd::DeviceComplexVectorView) noexcept -> fd::FrequencyDomainStatus {
            return fd::FrequencyDomainStatus::solve_error;
        };
    check(
        fd::probe_fgmres_device_algebra_callbacks(failing_callback, 4, &state) ==
            fd::FrequencyDomainStatus::solve_error,
        "FGMRES device algebra probe forwards orthogonalization callback failure");
}

void fgmres_device_engine_requires_bounded_residual_trend_contract()
{
    fd::FGMRESDeviceResidualDiagnostics residuals{};
    residuals.bounded_64_run_available = true;
    residuals.bounded_256_run_available = true;
    residuals.iterations_64 = 64;
    residuals.iterations_256 = 256;
    residuals.initial_relative_residual_l2_norm = 1.0;
    residuals.relative_residual_after_64_l2_norm = 2.5e-1;
    residuals.relative_residual_after_256_l2_norm = 6.0e-2;
    residuals.cpu_reference_relative_residual_after_64_l2_norm = 2.0e-1;
    residuals.cpu_reference_relative_residual_after_256_l2_norm = 5.0e-2;
    residuals.tracked_final_relative_residual_l2_norm = 6.0e-2;
    residuals.recomputed_final_relative_residual_l2_norm = 6.00000001e-2;
    residuals.max_tracked_recomputed_relative_mismatch = 1.0e-6;
    residuals.max_device_to_cpu_residual_ratio = 1.5;

    check(
        fd::fgmres_device_residual_contract_passes(residuals),
        "FGMRES device residual contract accepts bounded 64/256 residual decline matching CPU reference");

    fd::FGMRESDeviceResidualDiagnostics stagnant = residuals;
    stagnant.relative_residual_after_256_l2_norm =
        stagnant.relative_residual_after_64_l2_norm;
    check(
        !fd::fgmres_device_residual_contract_passes(stagnant),
        "FGMRES device residual contract rejects 256-iteration stagnation");

    fd::FGMRESDeviceResidualDiagnostics mismatched = residuals;
    mismatched.recomputed_final_relative_residual_l2_norm = 1.0e-1;
    check(
        !fd::fgmres_device_residual_contract_passes(mismatched),
        "FGMRES device residual contract rejects tracked-vs-recomputed residual mismatch");

    fd::FGMRESDeviceResidualDiagnostics worse_than_cpu = residuals;
    worse_than_cpu.relative_residual_after_256_l2_norm =
        worse_than_cpu.cpu_reference_relative_residual_after_256_l2_norm * 2.0;
    check(
        !fd::fgmres_device_residual_contract_passes(worse_than_cpu),
        "FGMRES device residual contract rejects a device trend much worse than CPU reference");

    double real[2]{};
    double imag[2]{};
    fd::DeviceComplexVectorView vector{real, imag, 2};
    fd::GpuFrequencyOperatorContext context{};
    context.device_operator_data = reinterpret_cast<void *>(0x1);
    context.tangent_dof_count = 2;

    fd::GpuDeviceKrylovTransferDiagnostics transfers{};
    transfers.gpu_device_resident_solver = true;
    transfers.krylov_vector_location = fd::GpuKrylovVectorLocation::device;
    transfers.operator_buffer_location = fd::GpuKrylovBufferLocation::device;
    transfers.preconditioner_buffer_location = fd::GpuKrylovBufferLocation::device;
    transfers.iteration_count = 256;

    fd::FGMRESDeviceEngineConfig config{};
    config.context = &context;
    config.apply_aomega =
        [](fd::GpuFrequencyOperatorContext *,
           double,
           fd::DeviceComplexVectorView,
           fd::DeviceComplexVectorView) noexcept -> fd::FrequencyDomainStatus {
            return fd::FrequencyDomainStatus::ok;
        };
    config.apply_right_preconditioner =
        [](fd::GpuFrequencyOperatorContext *,
           double,
           fd::DeviceComplexVectorView,
           fd::DeviceComplexVectorView) noexcept -> fd::FrequencyDomainStatus {
            return fd::FrequencyDomainStatus::ok;
        };
    config.solution = vector;
    config.rhs = vector;
    config.workspace_vector_count = 8;
    config.max_iterations = 256;
    config.transfer_diagnostics = transfers;
    config.residual_diagnostics = residuals;
    config.fused_aomega_diagnostics = certified_fused_aomega_diagnostics();

    fd::FGMRESDeviceEngineState state{};
    check(
        fd::validate_fgmres_device_engine_config(config, &state) ==
            fd::FrequencyDomainStatus::ok,
        "FGMRES device engine config requires transfer and residual certification");
    check(
        state.residual_contract_passed,
        "FGMRES device engine state records bounded residual certification");

    fd::FGMRESDeviceEngineConfig missing_residuals = config;
    missing_residuals.residual_diagnostics =
        fd::FGMRESDeviceResidualDiagnostics{};
    check(
        fd::validate_fgmres_device_engine_config(missing_residuals, &state) ==
            fd::FrequencyDomainStatus::validation_error,
        "FGMRES device engine config rejects missing bounded residual certification");
}

void fgmres_device_engine_requires_owned_device_workspace_contract()
{
    double x_real[2]{};
    double x_imag[2]{};
    double scratch_real[16]{};
    double scratch_imag[16]{};
    double basis_real[8]{};
    double basis_imag[8]{};
    double z_basis_real[8]{};
    double z_basis_imag[8]{};
    double work_real[2]{};
    double work_imag[2]{};
    double hessenberg_real[5]{};
    double hessenberg_imag[5]{};

    fd::GpuFrequencyOperatorContext context{};
    context.device_operator_data = reinterpret_cast<void *>(0x1);
    context.tangent_dof_count = 2;

    fd::GpuDeviceKrylovTransferDiagnostics transfers{};
    transfers.gpu_device_resident_solver = true;
    transfers.krylov_vector_location = fd::GpuKrylovVectorLocation::device;
    transfers.operator_buffer_location = fd::GpuKrylovBufferLocation::device;
    transfers.preconditioner_buffer_location = fd::GpuKrylovBufferLocation::device;
    transfers.iteration_count = 256;

    fd::FGMRESDeviceResidualDiagnostics residuals{};
    residuals.bounded_64_run_available = true;
    residuals.bounded_256_run_available = true;
    residuals.iterations_64 = 64;
    residuals.iterations_256 = 256;
    residuals.initial_relative_residual_l2_norm = 1.0;
    residuals.relative_residual_after_64_l2_norm = 2.5e-1;
    residuals.relative_residual_after_256_l2_norm = 6.0e-2;
    residuals.cpu_reference_relative_residual_after_64_l2_norm = 2.0e-1;
    residuals.cpu_reference_relative_residual_after_256_l2_norm = 5.0e-2;
    residuals.tracked_final_relative_residual_l2_norm = 6.0e-2;
    residuals.recomputed_final_relative_residual_l2_norm = 6.00000001e-2;
    residuals.max_tracked_recomputed_relative_mismatch = 1.0e-6;
    residuals.max_device_to_cpu_residual_ratio = 1.5;

    fd::FGMRESDeviceEngineConfig engine_config{};
    engine_config.context = &context;
    engine_config.apply_aomega =
        [](fd::GpuFrequencyOperatorContext *,
           double,
           fd::DeviceComplexVectorView,
           fd::DeviceComplexVectorView) noexcept -> fd::FrequencyDomainStatus {
            return fd::FrequencyDomainStatus::ok;
        };
    engine_config.apply_right_preconditioner =
        [](fd::GpuFrequencyOperatorContext *,
           double,
           fd::DeviceComplexVectorView,
           fd::DeviceComplexVectorView) noexcept -> fd::FrequencyDomainStatus {
            return fd::FrequencyDomainStatus::ok;
        };
    engine_config.solution = fd::DeviceComplexVectorView{x_real, x_imag, 2};
    engine_config.rhs = fd::DeviceComplexVectorView{x_real, x_imag, 2};
    engine_config.workspace_vector_count = 8;
    engine_config.max_iterations = 256;
    engine_config.transfer_diagnostics = transfers;
    engine_config.residual_diagnostics = residuals;
    engine_config.fused_aomega_diagnostics =
        certified_fused_aomega_diagnostics();

    fd::FGMRESDeviceAlgebraConfig algebra_config{};
    algebra_config.context = &context;
    algebra_config.apply_orthogonalization =
        [](fd::GpuFrequencyOperatorContext *,
           fd::DeviceComplexVectorView,
           std::uint64_t,
           fd::DeviceComplexVectorView,
           fd::DeviceComplexVectorView) noexcept -> fd::FrequencyDomainStatus {
            return fd::FrequencyDomainStatus::ok;
        };
    algebra_config.krylov_basis =
        fd::DeviceComplexVectorView{basis_real, basis_imag, 8};
    algebra_config.preconditioned_basis =
        fd::DeviceComplexVectorView{z_basis_real, z_basis_imag, 8};
    algebra_config.work_vector =
        fd::DeviceComplexVectorView{work_real, work_imag, 2};
    algebra_config.hessenberg_column =
        fd::DeviceComplexVectorView{hessenberg_real, hessenberg_imag, 5};
    algebra_config.restart_dimension = 4;
    algebra_config.transfer_diagnostics = transfers;

    fd::FGMRESDeviceWorkspace workspace{};
    workspace.owned_by_engine = true;
    workspace.buffer_location = fd::GpuKrylovBufferLocation::device;
    workspace.scratch_vectors =
        fd::DeviceComplexVectorView{scratch_real, scratch_imag, 16};
    workspace.workspace_vector_count = 8;
    workspace.restart_dimension = 4;

    fd::FGMRESDeviceEngine engine{};
    engine.engine_config = engine_config;
    engine.algebra_config = algebra_config;
    engine.workspace = workspace;

    fd::FGMRESDeviceEngineReadiness readiness{};
    check(
        fd::validate_fgmres_device_engine_readiness(engine, &readiness) ==
            fd::FrequencyDomainStatus::ok,
        "FGMRES device engine readiness accepts owned device workspace with matching engine and algebra configs");
    check(
        readiness.contract_ready,
        "FGMRES device engine readiness records contract readiness");
    check(
        readiness.workspace_contract_passed,
        "FGMRES device engine readiness records workspace ownership contract");
    check(
        !readiness.production_loop_available,
        "FGMRES device engine readiness does not claim production loop availability");

    fd::FGMRESDeviceEngine host_workspace = engine;
    host_workspace.workspace.buffer_location = fd::GpuKrylovBufferLocation::host;
    check(
        fd::validate_fgmres_device_engine_readiness(host_workspace, &readiness) ==
            fd::FrequencyDomainStatus::validation_error,
        "FGMRES device engine readiness rejects host workspace buffers");

    fd::FGMRESDeviceEngine unowned_workspace = engine;
    unowned_workspace.workspace.owned_by_engine = false;
    check(
        fd::validate_fgmres_device_engine_readiness(unowned_workspace, &readiness) ==
            fd::FrequencyDomainStatus::validation_error,
        "FGMRES device engine readiness rejects unowned workspace buffers");

    fd::GpuFrequencyOperatorContext other_context = context;
    fd::FGMRESDeviceEngine context_mismatch = engine;
    context_mismatch.algebra_config.context = &other_context;
    check(
        fd::validate_fgmres_device_engine_readiness(context_mismatch, &readiness) ==
            fd::FrequencyDomainStatus::validation_error,
        "FGMRES device engine readiness rejects engine/algebra context mismatch");
}

void driven_response_gamma_floquet_boundary_maps_to_static_periodic_slice()
{
    fd::FrequencyDomainAvailabilityRequest request{};
    request.study_kind = fd::FrequencyDomainStudyKind::driven_frequency_response;
    request.requires_driven_solver = true;
    request.requires_floquet_boundary = true;

    const fd::FrequencyDomainAvailabilityResult result =
        fd::frequency_domain_availability(request);

    check(
        result.status == fd::FrequencyDomainStatus::ok,
        "gamma-equivalent Floquet driven response maps to the static-periodic slice");
    check(result.driven_response_available, "gamma Floquet keeps driven response available");
    check(
        result.static_periodic_response_available,
        "gamma Floquet response advertises static-periodic capability");
    check(!result.floquet_response_available, "gamma Floquet does not claim nonzero-k response");
    check(result.error_message[0] == '\0', "gamma Floquet response has no unavailable reason");
}

void driven_response_floquet_k_metadata_reports_projected_response_slice()
{
    fd::FrequencyDomainAvailabilityRequest request{};
    request.study_kind = fd::FrequencyDomainStudyKind::driven_frequency_response;
    request.requires_driven_solver = true;
    request.has_floquet_k_vector = true;
    request.floquet_k_vector_rad_per_m[0] = 1.0e6;

    const fd::FrequencyDomainAvailabilityResult result =
        fd::frequency_domain_availability(request);

    check(
        result.status == fd::FrequencyDomainStatus::ok,
        "Floquet k-vector metadata has a projected no-demag response slice");
    check(result.driven_response_available, "Floquet k metadata keeps driven response available");
    check(result.floquet_response_available, "Floquet response capability reports projected slice");
    check(result.error_message[0] == '\0', "Floquet projected response has no unavailable reason");
    check(
        contains(result.diagnostics_json, "nonzero_k_floquet_no_demag_phase_projection"),
        "Floquet availability diagnostics report projected no-demag scope");
}

void driven_response_gamma_floquet_k_metadata_keeps_response_available()
{
    fd::FrequencyDomainAvailabilityRequest request{};
    request.study_kind = fd::FrequencyDomainStudyKind::driven_frequency_response;
    request.requires_driven_solver = true;
    request.has_floquet_k_vector = true;
    request.floquet_k_vector_rad_per_m[0] = 0.0;
    request.floquet_k_vector_rad_per_m[1] = 0.0;
    request.floquet_k_vector_rad_per_m[2] = 0.0;

    const fd::FrequencyDomainAvailabilityResult result =
        fd::frequency_domain_availability(request);

    check(
        result.status == fd::FrequencyDomainStatus::ok,
        "gamma-Floquet k metadata keeps driven response available");
    check(result.driven_response_available, "gamma-Floquet keeps driven response capability");
    check(
        !contains(result.error_message, "nonzero-k"),
        "gamma-Floquet availability does not claim nonzero-k");
}

void modal_solver_is_explicitly_unavailable()
{
    fd::FrequencyDomainAvailabilityRequest request{};
    request.study_kind = fd::FrequencyDomainStudyKind::modal_dynamic_matrix;
    request.requires_modal_solver = true;

    const fd::FrequencyDomainAvailabilityResult result =
        fd::frequency_domain_availability(request);

#if FULLMAG_FEM_WITH_SLEPC
    check(result.status == fd::FrequencyDomainStatus::ok, "modal status is available when SLEPc is built");
    check(result.modal_solver_available, "modal solver is marked available when SLEPc is built");
    check(contains(result.diagnostics_json, "slepc_shift_invert_operator_payload"), "modal availability reports SLEPc payload scope");
#else
    check(result.status == fd::FrequencyDomainStatus::unavailable, "modal status is unavailable");
    check(!result.modal_solver_available, "modal solver is not marked available");
    check(contains(result.error_message, "SLEPc"), "modal unavailable reason names SLEPc");
#endif
}

void floquet_dynamic_demag_k_is_blocked()
{
    fd::FrequencyDomainAvailabilityRequest driven_request{};
    driven_request.study_kind = fd::FrequencyDomainStudyKind::driven_frequency_response;
    driven_request.requires_driven_solver = true;
    driven_request.requires_floquet_boundary = true;
    driven_request.requires_nonzero_k_dynamic_demag = true;

    const fd::FrequencyDomainAvailabilityResult driven_result =
        fd::frequency_domain_availability(driven_request);

    check(
        driven_result.status == fd::FrequencyDomainStatus::unavailable,
        "driven nonzero-k dynamic demag status is unavailable");
    check(!driven_result.dynamic_demag_k_available, "driven dynamic demag-k is not marked available");
    check(contains(driven_result.error_message, "nonzero-k"), "driven unavailable reason names nonzero-k");
    check(contains(driven_result.error_message, "dynamic demag"), "driven unavailable reason names demag-k");

    fd::FrequencyDomainAvailabilityRequest modal_request{};
    modal_request.study_kind = fd::FrequencyDomainStudyKind::modal_dynamic_matrix;
    modal_request.requires_modal_solver = true;
    modal_request.requires_floquet_boundary = true;
    modal_request.requires_nonzero_k_dynamic_demag = true;

    const fd::FrequencyDomainAvailabilityResult modal_result =
        fd::frequency_domain_availability(modal_request);
#if FULLMAG_FEM_WITH_SLEPC
    check(
        modal_result.status == fd::FrequencyDomainStatus::ok,
        "modal nonzero-k dynamic demag status is available when SLEPc is built");
    check(modal_result.modal_solver_available, "modal solver is marked available");
    check(modal_result.floquet_modal_available, "Floquet modal solver is marked available");
    check(modal_result.dynamic_demag_k_available, "modal dynamic demag-k is marked available");
#else
    check(
        modal_result.status == fd::FrequencyDomainStatus::unavailable,
        "modal nonzero-k dynamic demag status is unavailable without SLEPc");
    check(!modal_result.dynamic_demag_k_available, "modal dynamic demag-k is unavailable without SLEPc");
#endif

    fd::FrequencyDomainAvailabilityRequest modal_gpu_request = modal_request;
    modal_gpu_request.requires_gpu = true;
    modal_gpu_request.strict_device = true;
    const fd::FrequencyDomainAvailabilityResult modal_gpu_result =
        fd::frequency_domain_availability(modal_gpu_request);
    if (modal_gpu_result.status == fd::FrequencyDomainStatus::ok) {
        check(
            modal_gpu_result.modal_solver_available &&
                modal_gpu_result.floquet_modal_available &&
                modal_gpu_result.dynamic_demag_k_available &&
                modal_gpu_result.gpu_available,
            "strict modal GPU availability sets all modal/Floquet/GPU flags");
        check(
            contains(modal_gpu_result.diagnostics_json, "native_fem_modal_gpu_cudss"),
            "strict modal GPU diagnostics name the cuDSS modal lane");
    } else {
        check(!modal_gpu_result.gpu_available, "unavailable modal GPU does not claim GPU support");
        check(
            contains(modal_gpu_result.error_message, "cuDSS"),
            "unavailable modal GPU reason names cuDSS");
    }
}

void strict_gpu_lane_reports_no_demag_capability_when_cuda_runtime_is_available()
{
    fd::FrequencyDomainAvailabilityRequest request{};
    request.study_kind = fd::FrequencyDomainStudyKind::driven_frequency_response;
    request.requires_driven_solver = true;
    request.requires_gpu = true;
    request.strict_device = true;

    const fd::FrequencyDomainAvailabilityResult result =
        fd::frequency_domain_availability(request);

#if FULLMAG_HAS_CUDA_RUNTIME
    check(result.status == fd::FrequencyDomainStatus::ok, "strict GPU no-demag response is available");
    check(result.driven_response_available, "strict GPU marks driven response available");
    check(result.gpu_available, "strict GPU lane is marked available");
    check(
        contains(result.diagnostics_json, "\"execution_lane\":\"native_fem_mfem_frequency_domain_gpu\""),
        "strict GPU availability diagnostics report GPU lane");
    check(
        !result.static_periodic_response_available,
        "strict GPU availability does not advertise static-periodic projection");
#else
    check(result.status == fd::FrequencyDomainStatus::unavailable, "strict GPU is unavailable without CUDA runtime");
    check(!result.gpu_available, "GPU lane is not marked available");
    check(contains(result.error_message, "GPU"), "unavailable reason names GPU lane");
#endif
}

void strict_gpu_static_periodic_response_is_available_when_cuda_runtime_is_available()
{
    fd::FrequencyDomainAvailabilityRequest request{};
    request.study_kind = fd::FrequencyDomainStudyKind::driven_frequency_response;
    request.requires_driven_solver = true;
    request.requires_gpu = true;
    request.strict_device = true;
    request.requires_static_periodic_boundary = true;

    const fd::FrequencyDomainAvailabilityResult result =
        fd::frequency_domain_availability(request);

#if FULLMAG_HAS_CUDA_RUNTIME
    check(
        result.status == fd::FrequencyDomainStatus::ok,
        "strict GPU static-periodic response is available with CUDA runtime");
    check(result.gpu_available, "strict GPU static-periodic marks GPU available");
    check(
        result.static_periodic_response_available,
        "strict GPU static-periodic capability is advertised");
    check(
        contains(result.diagnostics_json, "\"static_periodic_response_available\":true"),
        "strict GPU static-periodic diagnostics advertise static-periodic support");
    check(
        contains(result.diagnostics_json, "\"execution_lane\":\"native_fem_mfem_frequency_domain_gpu\""),
        "strict GPU static-periodic diagnostics report GPU frequency-domain lane");
#else
    check(
        result.status == fd::FrequencyDomainStatus::unavailable,
        "strict GPU static-periodic response is unavailable without CUDA runtime");
    check(!result.static_periodic_response_available, "GPU static-periodic capability remains false");
    check(contains(result.error_message, "static-periodic"), "GPU static-periodic reason names projection");
#endif
}

void c_abi_reports_frequency_domain_availability()
{
    fullmag_fem_frequency_domain_availability_request request{};
    request.study_kind = FULLMAG_FEM_FREQUENCY_DOMAIN_STUDY_RESPONSE;
    request.requires_driven_solver = 1;

    fullmag_fem_frequency_domain_availability_info info{};
    const int status =
        fullmag_fem_get_frequency_domain_availability_info(&request, &info);

    check(status == FULLMAG_FEM_OK, "C ABI frequency-domain availability query succeeds");
    check(
        info.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK,
        "C ABI reports available status");
    check(
        std::strcmp(info.status_name, "ok") == 0,
        "C ABI reports status string");
    check(
        std::strcmp(info.study_kind_name, "frequency_response") == 0,
        "C ABI reports study kind string");
    check(
        info.driven_response_available == 1,
        "C ABI marks driven response CPU slice available");
    check(
        info.static_periodic_response_available == 1,
        "C ABI marks static-periodic response CPU slice available");
    check(info.reason[0] == '\0', "C ABI reports no reason for available driven response");
    check(
        contains(info.diagnostics_json, "frequency_domain_availability.v1"),
        "C ABI diagnostics JSON reports schema");
    check(
        contains(info.diagnostics_json, "\"driven_response_available\":true"),
        "C ABI diagnostics mark driven response available");
    check(
        contains(info.diagnostics_json, "\"static_periodic_response_available\":true"),
        "C ABI diagnostics mark static-periodic response available");
}

void c_abi_reports_floquet_k_metadata_as_projected_response_slice()
{
    fullmag_fem_frequency_domain_availability_request request{};
    request.study_kind = FULLMAG_FEM_FREQUENCY_DOMAIN_STUDY_RESPONSE;
    request.requires_driven_solver = 1;
    request.has_floquet_k_vector = 1;
    request.floquet_k_vector_rad_per_m[0] = 1.0e6;
    request.phase_convention = FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_MINUS_I_OMEGA_T;

    fullmag_fem_frequency_domain_availability_info info{};
    const int status =
        fullmag_fem_get_frequency_domain_availability_info(&request, &info);

    check(status == FULLMAG_FEM_OK, "C ABI Floquet availability query succeeds");
    check(
        info.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK,
        "C ABI Floquet metadata reports projected response status");
    check(info.driven_response_available == 1, "C ABI Floquet keeps driven response available");
    check(info.floquet_response_available == 1, "C ABI Floquet response capability reports projected slice");
    check(info.reason[0] == '\0', "C ABI Floquet projected response has no unavailable reason");
    check(
        contains(info.diagnostics_json, "nonzero_k_floquet_no_demag_phase_projection"),
        "C ABI Floquet diagnostics report projected no-demag scope");
}

void c_abi_reports_gamma_floquet_k_metadata_as_available_static_periodic()
{
    fullmag_fem_frequency_domain_availability_request request{};
    request.study_kind = FULLMAG_FEM_FREQUENCY_DOMAIN_STUDY_RESPONSE;
    request.requires_driven_solver = 1;
    request.has_floquet_k_vector = 1;
    request.floquet_k_vector_rad_per_m[0] = 0.0;
    request.floquet_k_vector_rad_per_m[1] = 0.0;
    request.floquet_k_vector_rad_per_m[2] = 0.0;
    request.phase_convention = FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_MINUS_I_OMEGA_T;

    fullmag_fem_frequency_domain_availability_info info{};
    const int status =
        fullmag_fem_get_frequency_domain_availability_info(&request, &info);

    check(status == FULLMAG_FEM_OK, "C ABI gamma-Floquet availability query succeeds");
    check(
        info.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK,
        "C ABI gamma-Floquet metadata reports ok status");
    check(info.driven_response_available == 1, "C ABI gamma-Floquet keeps driven response available");
    check(
        contains(info.diagnostics_json, "\"static_periodic_response_available\":true"),
        "C ABI gamma-Floquet diagnostics mark static-periodic response available");
    check(!contains(info.reason, "nonzero-k"), "C ABI gamma-Floquet reason does not name nonzero-k");
}

void c_abi_reports_strict_gpu_no_demag_availability()
{
    fullmag_fem_frequency_domain_availability_request request{};
    request.study_kind = FULLMAG_FEM_FREQUENCY_DOMAIN_STUDY_RESPONSE;
    request.requires_driven_solver = 1;
    request.requires_gpu = 1;
    request.strict_device = 1;
    request.phase_convention = FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_MINUS_I_OMEGA_T;

    fullmag_fem_frequency_domain_availability_info info{};
    const int status =
        fullmag_fem_get_frequency_domain_availability_info(&request, &info);

    check(status == FULLMAG_FEM_OK, "C ABI strict GPU availability query succeeds");
#if FULLMAG_HAS_CUDA_RUNTIME
    check(
        info.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK,
        "C ABI strict GPU no-demag response reports ok");
    check(info.driven_response_available == 1, "C ABI strict GPU marks driven response available");
    check(info.gpu_available == 1, "C ABI strict GPU marks GPU available");
    check(
        contains(info.diagnostics_json, "\"execution_lane\":\"native_fem_mfem_frequency_domain_gpu\""),
        "C ABI strict GPU diagnostics report GPU lane");
#else
    check(
        info.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_UNAVAILABLE,
        "C ABI strict GPU response is unavailable without CUDA runtime");
    check(info.gpu_available == 0, "C ABI strict GPU remains unavailable without CUDA runtime");
#endif
}

void c_abi_frequency_domain_availability_rejects_unknown_study_kind()
{
    fullmag_fem_frequency_domain_availability_request request{};
    request.study_kind = static_cast<fullmag_fem_frequency_domain_study_kind>(99);
    request.requires_driven_solver = 1;

    fullmag_fem_frequency_domain_availability_info info{};
    const int status =
        fullmag_fem_get_frequency_domain_availability_info(&request, &info);

    check(
        status == FULLMAG_FEM_ERR_INVALID,
        "C ABI availability rejects unknown study kind");
}

void c_abi_frequency_domain_availability_rejects_unknown_phase_convention()
{
    fullmag_fem_frequency_domain_availability_request request{};
    request.study_kind = FULLMAG_FEM_FREQUENCY_DOMAIN_STUDY_RESPONSE;
    request.requires_driven_solver = 1;
    request.phase_convention =
        static_cast<fullmag_fem_frequency_domain_phase_convention>(99);

    fullmag_fem_frequency_domain_availability_info info{};
    const int status =
        fullmag_fem_get_frequency_domain_availability_info(&request, &info);

    check(
        status == FULLMAG_FEM_ERR_INVALID,
        "C ABI availability rejects unknown phase convention");
}

void c_abi_frequency_domain_abi_layout_reports_solver_option_offsets()
{
    fullmag_fem_frequency_domain_abi_layout layout{};
    check(
        fullmag_fem_get_frequency_domain_abi_layout(&layout) == FULLMAG_FEM_OK,
        "C ABI frequency-domain layout query succeeds");
    check(
        layout.driven_response_request_size ==
            sizeof(fullmag_fem_frequency_domain_driven_response_request),
        "C ABI layout reports driven response request size");
    check(
        layout.driven_response_request_solver_relative_tolerance_offset ==
            offsetof(fullmag_fem_frequency_domain_driven_response_request, solver_relative_tolerance),
        "C ABI layout reports solver relative tolerance offset");
    check(
        layout.driven_response_request_solver_absolute_tolerance_offset ==
            offsetof(fullmag_fem_frequency_domain_driven_response_request, solver_absolute_tolerance),
        "C ABI layout reports solver absolute tolerance offset");
    check(
        layout.driven_response_request_solver_max_iterations_offset ==
            offsetof(fullmag_fem_frequency_domain_driven_response_request, solver_max_iterations),
        "C ABI layout reports solver max iterations offset");
    check(
        layout.driven_response_request_solver_restart_iterations_offset ==
            offsetof(fullmag_fem_frequency_domain_driven_response_request, solver_restart_iterations),
        "C ABI layout reports solver restart iterations offset");
    check(
        layout.driven_response_request_solver_progress_interval_iterations_offset ==
            offsetof(fullmag_fem_frequency_domain_driven_response_request, solver_progress_interval_iterations),
        "C ABI layout reports solver progress interval offset");
    check(
        layout.driven_response_request_drive_kind_offset ==
            offsetof(fullmag_fem_frequency_domain_driven_response_request, drive_kind),
        "C ABI layout reports driven response drive kind offset");
    check(
        layout.driven_response_request_require_nonzero_rhs_offset ==
            offsetof(fullmag_fem_frequency_domain_driven_response_request, require_nonzero_rhs),
        "C ABI layout reports driven response nonzero RHS policy offset");
}

void driven_response_drive_policy_names_comsol_physical_drive_and_benchmark_rhs()
{
    check(
        static_cast<std::uint32_t>(fd::FrequencyDriveKind::dynamic_field_phasor_a_per_m) == 1u,
        "native drive kind names COMSOL dynamic field phasor");
    check(
        static_cast<std::uint32_t>(fd::FrequencyDriveKind::tangent_rhs) == 2u,
        "native drive kind names tangent RHS benchmark mode");
    check(
        static_cast<std::uint32_t>(FULLMAG_FEM_FREQUENCY_DOMAIN_DRIVE_DYNAMIC_FIELD_PHASOR_A_PER_M) ==
            static_cast<std::uint32_t>(fd::FrequencyDriveKind::dynamic_field_phasor_a_per_m),
        "C ABI drive kind matches native dynamic field discriminant");
    check(
        static_cast<std::uint32_t>(FULLMAG_FEM_FREQUENCY_DOMAIN_DRIVE_TANGENT_RHS) ==
            static_cast<std::uint32_t>(fd::FrequencyDriveKind::tangent_rhs),
        "C ABI drive kind matches native tangent RHS discriminant");

    fd::DrivenFrequencyResponseSolveRequest request{};
    check(
        request.drive_kind == fd::FrequencyDriveKind::dynamic_field_phasor_a_per_m,
        "driven response defaults to COMSOL physical dynamic-field drive");
    check(
        !request.require_nonzero_rhs,
        "driven response physical drive does not require nonzero RHS by default");
    request.drive_kind = fd::FrequencyDriveKind::tangent_rhs;
    request.require_nonzero_rhs = true;
    check(
        request.drive_kind == fd::FrequencyDriveKind::tangent_rhs,
        "driven response can opt into benchmark tangent RHS drive");
    check(
        request.require_nonzero_rhs,
        "driven response can opt into benchmark nonzero RHS requirement");

    fullmag_fem_frequency_domain_driven_response_request c_request{};
    c_request.drive_kind = FULLMAG_FEM_FREQUENCY_DOMAIN_DRIVE_TANGENT_RHS;
    c_request.require_nonzero_rhs = 1;
    check(
        c_request.drive_kind == FULLMAG_FEM_FREQUENCY_DOMAIN_DRIVE_TANGENT_RHS,
        "C ABI carries driven response drive kind");
    check(
        c_request.require_nonzero_rhs == 1,
        "C ABI carries driven response nonzero RHS requirement");
}

void c_abi_rejects_null_arguments()
{
    fullmag_fem_frequency_domain_availability_request request{};
    request.study_kind = FULLMAG_FEM_FREQUENCY_DOMAIN_STUDY_EIGENMODES;

    fullmag_fem_frequency_domain_availability_info info{};
    check(
        fullmag_fem_get_frequency_domain_availability_info(nullptr, &info) ==
            FULLMAG_FEM_ERR_INVALID,
        "C ABI rejects null frequency-domain request");
    check(
        fullmag_fem_get_frequency_domain_availability_info(&request, nullptr) ==
            FULLMAG_FEM_ERR_INVALID,
        "C ABI rejects null frequency-domain output");
    check(
        fullmag_fem_frequency_domain_initial_sweep_progress(1, nullptr) ==
            FULLMAG_FEM_ERR_INVALID,
        "C ABI rejects null initial progress output");
    check(
        fullmag_fem_frequency_domain_interrupted_sweep_progress(
            3,
            1,
            1,
            1.0e9,
            "frequency_domain/manifest.v1.json",
            nullptr) == FULLMAG_FEM_ERR_INVALID,
        "C ABI rejects null interrupted progress output");
    check(
        fullmag_fem_frequency_domain_cancelling_sweep_progress(
            3,
            1,
            1,
            1.0e9,
            "frequency_domain/manifest.v1.json",
            nullptr) == FULLMAG_FEM_ERR_INVALID,
        "C ABI rejects null cancelling progress output");
    check(
        fullmag_fem_frequency_domain_completed_sweep_progress(
            3,
            3,
            3,
            1.0e9,
            "response/artifact_manifest.json",
            nullptr) == FULLMAG_FEM_ERR_INVALID,
        "C ABI rejects null completed progress output");
}

void c_abi_reports_frequency_domain_progress()
{
    fullmag_fem_frequency_domain_sweep_progress initial{};
    check(
        fullmag_fem_frequency_domain_initial_sweep_progress(11, &initial) ==
            FULLMAG_FEM_OK,
        "C ABI initial progress query succeeds");
    check(initial.total_frequency_points == 11, "C ABI initial progress keeps total");
    check(initial.completed_frequency_points == 0, "C ABI initial progress starts empty");
    check(initial.partial_artifacts_available == 0, "C ABI initial progress has no partials");
    check(
        contains(initial.progress_json, "not_started"),
        "C ABI initial progress JSON reports not started");
    check(
        contains(initial.progress_json, "\"status\":\"running\""),
        "C ABI initial progress JSON mirrors running status");
    check(
        contains(initial.progress_json, "\"complete\":false"),
        "C ABI initial progress JSON mirrors incomplete state");
    check(
        contains(initial.progress_json, "\"total_frequency_points\":11"),
        "C ABI initial progress JSON mirrors total count");
    check(
        contains(initial.progress_json, "\"completed_frequency_points\":0"),
        "C ABI initial progress JSON mirrors completed count");
    check(
        contains(initial.progress_json, "\"written_frequency_point_artifacts\":0"),
        "C ABI initial progress JSON mirrors written count");

    fullmag_fem_frequency_domain_sweep_progress interrupted{};
    check(
        fullmag_fem_frequency_domain_interrupted_sweep_progress(
            11,
            3,
            3,
            4.2e9,
            "frequency_domain/manifest.v1.json",
            &interrupted) == FULLMAG_FEM_OK,
        "C ABI interrupted progress query succeeds");
    check(interrupted.total_frequency_points == 11, "C ABI interrupted progress keeps total");
    check(
        interrupted.completed_frequency_points == 3,
        "C ABI interrupted progress keeps completed count");
    check(
        interrupted.written_frequency_point_artifacts == 3,
        "C ABI interrupted progress keeps written artifact count");
    check(
        interrupted.partial_artifacts_available == 1,
        "C ABI interrupted progress exposes partial artifacts");
    check(
        contains(interrupted.latest_artifact_manifest_path, "manifest"),
        "C ABI interrupted progress keeps manifest path");
    check(
        contains(interrupted.progress_json, "interrupted"),
        "C ABI interrupted progress JSON reports interrupted");
    check(
        contains(interrupted.progress_json, "\"status\":\"interrupted\""),
        "C ABI interrupted progress JSON mirrors status");
    check(
        contains(interrupted.progress_json, "\"complete\":false"),
        "C ABI interrupted progress JSON mirrors completeness");
    check(
        contains(interrupted.progress_json, "\"total_frequency_points\":11"),
        "C ABI interrupted progress JSON mirrors total count");
    check(
        contains(interrupted.progress_json, "\"completed_frequency_points\":3"),
        "C ABI interrupted progress JSON mirrors completed count");
    check(
        contains(interrupted.progress_json, "\"written_frequency_point_artifacts\":3"),
        "C ABI interrupted progress JSON mirrors written count");
    check(
        contains(
            interrupted.progress_json,
            "\"latest_artifact_manifest_path\":\"frequency_domain/manifest.v1.json\""),
        "C ABI interrupted progress JSON mirrors manifest path");

    fullmag_fem_frequency_domain_sweep_progress pre_first_interrupted{};
    check(
        fullmag_fem_frequency_domain_interrupted_sweep_progress(
            11,
            0,
            0,
            0.0,
            "frequency_domain/manifest.v1.json",
            &pre_first_interrupted) == FULLMAG_FEM_OK,
        "C ABI pre-first interrupted progress query succeeds");
    check(
        pre_first_interrupted.partial_artifacts_available == 0,
        "C ABI pre-first interrupted progress exposes no partial artifacts");
    check(
        contains(pre_first_interrupted.progress_json, "\"partial_artifacts_available\":false"),
        "C ABI pre-first interrupted progress JSON reports no partials");
    check(
        contains(pre_first_interrupted.progress_json, "\"completed_frequency_points\":0"),
        "C ABI pre-first interrupted progress JSON mirrors completed count");

    fullmag_fem_frequency_domain_sweep_progress cancelling{};
    check(
        fullmag_fem_frequency_domain_cancelling_sweep_progress(
            11,
            3,
            3,
            4.2e9,
            "frequency_domain/manifest.v1.json",
            &cancelling) == FULLMAG_FEM_OK,
        "C ABI cancelling progress query succeeds");
    check(cancelling.total_frequency_points == 11, "C ABI cancelling progress keeps total");
    check(
        cancelling.completed_frequency_points == 3,
        "C ABI cancelling progress keeps completed count");
    check(
        cancelling.written_frequency_point_artifacts == 3,
        "C ABI cancelling progress keeps written artifact count");
    check(
        cancelling.partial_artifacts_available == 1,
        "C ABI cancelling progress exposes partial artifacts");
    check(
        contains(cancelling.latest_artifact_manifest_path, "manifest"),
        "C ABI cancelling progress keeps manifest path");
    check(
        contains(cancelling.progress_json, "cancel_requested"),
        "C ABI cancelling progress JSON reports cancel request");
    check(
        contains(cancelling.progress_json, "\"status\":\"cancel_requested\""),
        "C ABI cancelling progress JSON mirrors status");
    check(
        contains(cancelling.progress_json, "\"complete\":false"),
        "C ABI cancelling progress JSON mirrors completeness");
    check(
        contains(cancelling.progress_json, "\"total_frequency_points\":11"),
        "C ABI cancelling progress JSON mirrors total count");
    check(
        contains(cancelling.progress_json, "\"completed_frequency_points\":3"),
        "C ABI cancelling progress JSON mirrors completed count");
    check(
        contains(cancelling.progress_json, "\"written_frequency_point_artifacts\":3"),
        "C ABI cancelling progress JSON mirrors written count");
    check(
        contains(
            cancelling.progress_json,
            "\"latest_artifact_manifest_path\":\"frequency_domain/manifest.v1.json\""),
        "C ABI cancelling progress JSON mirrors manifest path");

    fullmag_fem_frequency_domain_sweep_progress pre_first_cancelling{};
    check(
        fullmag_fem_frequency_domain_cancelling_sweep_progress(
            11,
            0,
            0,
            0.0,
            "frequency_domain/manifest.v1.json",
            &pre_first_cancelling) == FULLMAG_FEM_OK,
        "C ABI pre-first cancelling progress query succeeds");
    check(
        pre_first_cancelling.partial_artifacts_available == 0,
        "C ABI pre-first cancelling progress exposes no partial artifacts");
    check(
        contains(pre_first_cancelling.progress_json, "\"partial_artifacts_available\":false"),
        "C ABI pre-first cancelling progress JSON reports no partials");
    check(
        contains(pre_first_cancelling.progress_json, "\"completed_frequency_points\":0"),
        "C ABI pre-first cancelling progress JSON mirrors completed count");

    fullmag_fem_frequency_domain_sweep_progress completed{};
    check(
        fullmag_fem_frequency_domain_completed_sweep_progress(
            11,
            11,
            11,
            5.5e9,
            "response/artifact_manifest.json",
            &completed) == FULLMAG_FEM_OK,
        "C ABI completed progress query succeeds");
    check(completed.total_frequency_points == 11, "C ABI completed progress keeps total");
    check(
        completed.completed_frequency_points == 11,
        "C ABI completed progress keeps completed count");
    check(
        completed.written_frequency_point_artifacts == 11,
        "C ABI completed progress keeps written artifact count");
    check(
        completed.partial_artifacts_available == 1,
        "C ABI completed progress exposes artifacts");
    check(
        contains(completed.latest_artifact_manifest_path, "artifact_manifest"),
        "C ABI completed progress keeps manifest path");
    check(
        contains(completed.progress_json, "completed"),
        "C ABI completed progress JSON reports completed");
    check(
        contains(completed.progress_json, "\"status\":\"ready\""),
        "C ABI completed progress JSON mirrors ready status");
    check(
        contains(completed.progress_json, "\"complete\":true"),
        "C ABI completed progress JSON mirrors completeness");
    check(
        contains(completed.progress_json, "\"total_frequency_points\":11"),
        "C ABI completed progress JSON mirrors total count");
    check(
        contains(completed.progress_json, "\"completed_frequency_points\":11"),
        "C ABI completed progress JSON mirrors completed count");
    check(
        contains(completed.progress_json, "\"written_frequency_point_artifacts\":11"),
        "C ABI completed progress JSON mirrors written count");
}

void tangent_frame_builds_orthonormal_basis_and_projects_vectors()
{
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        1.0, 0.0, 0.0,
    };
    fd::TangentFrameNode nodes[2]{};
    fd::TangentFrameDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status =
        fd::build_tangent_frame(equilibrium, 2, nodes, &diagnostics);
    const fd::TangentWorkspaceShape shape = fd::tangent_workspace_shape(2);

    check(status == fd::FrequencyDomainStatus::ok, "tangent frame build succeeds");
    check(shape.node_count == 2, "tangent workspace keeps node count");
    check(shape.full_dof_count == 6, "tangent workspace reports full-space DOFs");
    check(shape.tangent_dof_count == 4, "tangent workspace reports tangent-space DOFs");
    check(diagnostics.node_count == 2, "tangent diagnostics keep node count");
    check(diagnostics.max_norm_error < 1.0e-12, "equilibrium vectors are unit length");
    for (const fd::TangentFrameNode &node : nodes) {
        check(std::abs(fd::dot3(node.m, node.e1)) < 1.0e-12, "e1 is tangent to m");
        check(std::abs(fd::dot3(node.m, node.e2)) < 1.0e-12, "e2 is tangent to m");
        check(std::abs(fd::dot3(node.e1, node.e2)) < 1.0e-12, "tangent basis is orthogonal");
        check(std::abs(fd::dot3(node.e1, node.e1) - 1.0) < 1.0e-12, "e1 is unit length");
        check(std::abs(fd::dot3(node.e2, node.e2) - 1.0) < 1.0e-12, "e2 is unit length");
    }

    const double full_delta[] = {
        2.0, -3.0, 9.0,
        4.0, 5.0, 6.0,
    };
    double tangent_delta[4]{};
    double lifted_delta[6]{};

    fd::project_full_to_tangent(nodes, full_delta, 2, tangent_delta);
    const fd::TangentProjectionDiagnostics projection_diagnostics =
        fd::diagnose_tangent_projection(nodes, full_delta, 2);
    fd::lift_tangent_to_full(nodes, tangent_delta, 2, lifted_delta);

    check(
        projection_diagnostics.node_count == 2,
        "projection diagnostics keep node count");
    check(
        projection_diagnostics.max_normal_component_abs == 9.0,
        "projection diagnostics report removed normal component");
    check(
        projection_diagnostics.max_roundtrip_error < 1.0e-12,
        "projection diagnostics report exact tangent roundtrip");
    for (std::uint64_t node_index = 0; node_index < 2; ++node_index) {
        const double *m = nodes[node_index].m;
        const double *lifted = lifted_delta + node_index * 3;
        check(std::abs(fd::dot3(m, lifted)) < 1.0e-12, "lifted perturbation stays tangent");
    }
    check(
        std::abs(lifted_delta[0] - 2.0) < 1.0e-12 &&
            std::abs(lifted_delta[1] + 3.0) < 1.0e-12 &&
            std::abs(lifted_delta[2]) < 1.0e-12,
        "projection removes normal component for z equilibrium");
    check(
        std::abs(lifted_delta[3]) < 1.0e-12 &&
            std::abs(lifted_delta[4] - 5.0) < 1.0e-12 &&
            std::abs(lifted_delta[5] - 6.0) < 1.0e-12,
        "projection removes normal component for x equilibrium");
}

void tangent_frame_lifts_and_projects_complex_cartesian_delta_m()
{
    const double inv_sqrt3 = 1.0 / std::sqrt(3.0);
    const double equilibrium[] = {
        inv_sqrt3, inv_sqrt3, inv_sqrt3,
        0.0, 0.0, 1.0,
    };
    fd::TangentFrameNode nodes[2]{};
    fd::TangentFrameDiagnostics diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 2, nodes, &diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "complex cartesian tangent frame build succeeds");

    const double tangent_real[] = {1.25, -0.5, 2.0, 3.0};
    const double tangent_imag[] = {-0.75, 4.0, -1.0, 0.125};
    double cartesian_real[6]{};
    double cartesian_imag[6]{};
    double roundtrip_real[4]{};
    double roundtrip_imag[4]{};
    fd::TangentOperatorLocalBlock tangent_operator_blocks[2]{};
    double tangent_operator_real[4]{};
    double tangent_operator_imag[4]{};
    double cartesian_operator_real[6]{};
    double cartesian_operator_imag[6]{};
    double projected_operator_real[4]{};
    double projected_operator_imag[4]{};

    fd::lift_tangent_complex_to_cartesian(
        nodes,
        tangent_real,
        tangent_imag,
        2,
        cartesian_real,
        cartesian_imag);
    fd::project_cartesian_complex_to_tangent(
        nodes,
        cartesian_real,
        cartesian_imag,
        2,
        roundtrip_real,
        roundtrip_imag);

    for (std::uint64_t node_index = 0; node_index < 2; ++node_index) {
        const double *m = nodes[node_index].m;
        const double *delta_re = cartesian_real + node_index * 3;
        const double *delta_im = cartesian_imag + node_index * 3;
        check(
            std::abs(fd::dot3(m, delta_re)) < 1.0e-12,
            "complex lifted delta_m real part satisfies m0 dot delta_m equals zero");
        check(
            std::abs(fd::dot3(m, delta_im)) < 1.0e-12,
            "complex lifted delta_m imag part satisfies m0 dot delta_m equals zero");
    }
    for (std::uint64_t dof = 0; dof < 4; ++dof) {
        check(
            std::abs(roundtrip_real[dof] - tangent_real[dof]) < 1.0e-12,
            "complex cartesian-to-tangent real roundtrip preserves tangent DOF");
        check(
            std::abs(roundtrip_imag[dof] - tangent_imag[dof]) < 1.0e-12,
            "complex cartesian-to-tangent imag roundtrip preserves tangent DOF");
    }

    const double cartesian_operator[] = {
        2.0, -0.25, 0.5,
        1.25, 3.0, 0.75,
        -0.5, 1.5, -1.5,
    };
    for (std::uint64_t node_index = 0; node_index < 2; ++node_index) {
        tangent_operator_blocks[node_index] =
            fd::project_cartesian_local_operator_to_tangent(
                nodes[node_index],
                fd::FrequencyDomainOperatorTermKind::local_anisotropy,
                cartesian_operator);
    }
    fd::TangentOperatorDiagnostics operator_diagnostics{};
    check(
        fd::apply_tangent_nodewise_operator(
            tangent_operator_blocks,
            tangent_real,
            fd::tangent_workspace_shape(2),
            tangent_operator_real,
            &operator_diagnostics) == fd::FrequencyDomainStatus::ok,
        "cartesian-projected tangent operator applies to real part");
    check(
        fd::apply_tangent_nodewise_operator(
            tangent_operator_blocks,
            tangent_imag,
            fd::tangent_workspace_shape(2),
            tangent_operator_imag,
            &operator_diagnostics) == fd::FrequencyDomainStatus::ok,
        "cartesian-projected tangent operator applies to imag part");
    for (std::uint64_t node_index = 0; node_index < 2; ++node_index) {
        for (int row = 0; row < 3; ++row) {
            double real_value = 0.0;
            double imag_value = 0.0;
            for (int col = 0; col < 3; ++col) {
                real_value += cartesian_operator[row * 3 + col] *
                    cartesian_real[node_index * 3 + col];
                imag_value += cartesian_operator[row * 3 + col] *
                    cartesian_imag[node_index * 3 + col];
            }
            cartesian_operator_real[node_index * 3 + row] = real_value;
            cartesian_operator_imag[node_index * 3 + row] = imag_value;
        }
    }
    fd::project_cartesian_complex_to_tangent(
        nodes,
        cartesian_operator_real,
        cartesian_operator_imag,
        2,
        projected_operator_real,
        projected_operator_imag);
    for (std::uint64_t dof = 0; dof < 4; ++dof) {
        check(
            std::abs(projected_operator_real[dof] - tangent_operator_real[dof]) < 1.0e-12,
            "cartesian local operator projection matches tangent operator real part");
        check(
            std::abs(projected_operator_imag[dof] - tangent_operator_imag[dof]) < 1.0e-12,
            "cartesian local operator projection matches tangent operator imag part");
    }
}

void dense_full_coupled_oracle_builds_explicit_schur_and_reconstructs_full_residual()
{
    const double a_qq[] = {
        4.0, 1.0,
        2.0, 3.0,
    };
    const double a_qphi[] = {
        1.5,
        -0.5,
    };
    const double a_phiq[] = {
        0.25, 2.0,
    };
    const double a_phiphi[] = {
        5.0,
    };
    const double b_q[] = {7.0, -1.0};
    const double b_phi[] = {3.0};
    const fd::DenseFullCoupledMagnetostaticProblem problem{
        2,
        1,
        a_qq,
        4,
        a_qphi,
        2,
        a_phiq,
        2,
        a_phiphi,
        1,
        b_q,
        2,
        b_phi,
        1,
    };

    double explicit_schur[4]{};
    double reduced_rhs[2]{};
    fd::DenseFullCoupledOracleDiagnostics diagnostics{};
    check(
        fd::build_dense_explicit_schur(
            fd::DenseSchurExplicitBuilder{
                &problem,
                explicit_schur,
                4,
                reduced_rhs,
                2,
            },
            &diagnostics) == fd::FrequencyDomainStatus::ok,
        "dense full-coupled oracle builds explicit Schur complement");
    check(diagnostics.q_dof_count == 2, "dense full-coupled oracle records q DOFs");
    check(diagnostics.phi_dof_count == 1, "dense full-coupled oracle records phi DOFs");
    check(std::abs(explicit_schur[0] - 3.925) < 1.0e-12, "explicit Schur a00");
    check(std::abs(explicit_schur[1] - 0.4) < 1.0e-12, "explicit Schur a01");
    check(std::abs(explicit_schur[2] - 2.025) < 1.0e-12, "explicit Schur a10");
    check(std::abs(explicit_schur[3] - 3.2) < 1.0e-12, "explicit Schur a11");
    check(std::abs(reduced_rhs[0] - 6.1) < 1.0e-12, "explicit Schur reduced rhs q0");
    check(std::abs(reduced_rhs[1] + 0.7) < 1.0e-12, "explicit Schur reduced rhs q1");

    const double q[] = {0.2, -0.4};
    double matrix_free_schur_apply[2]{};
    double explicit_schur_apply[2]{};
    check(
        fd::apply_dense_full_coupled_schur(
            problem,
            q,
            2,
            matrix_free_schur_apply,
            2,
            &diagnostics) == fd::FrequencyDomainStatus::ok,
        "dense full-coupled oracle applies Schur without using only the materialized matrix");
    for (std::uint64_t row = 0; row < 2; ++row) {
        for (std::uint64_t col = 0; col < 2; ++col) {
            explicit_schur_apply[row] += explicit_schur[row * 2 + col] * q[col];
        }
    }
    for (std::uint64_t dof = 0; dof < 2; ++dof) {
        check(
            std::abs(matrix_free_schur_apply[dof] - explicit_schur_apply[dof]) < 1.0e-12,
            "dense full-coupled matrix-free Schur apply matches explicit Schur");
    }

    double reduced_residual[2]{};
    for (std::uint64_t dof = 0; dof < 2; ++dof) {
        reduced_residual[dof] = matrix_free_schur_apply[dof] - reduced_rhs[dof];
    }
    double reconstructed_phi[1]{};
    double full_residual_q[2]{};
    double full_residual_phi[1]{};
    check(
        fd::reconstruct_dense_full_residual_from_schur_solution(
            fd::FullReducedResidualReconstructionTest{
                &problem,
                q,
                2,
                reduced_residual,
                2,
                reconstructed_phi,
                1,
                full_residual_q,
                2,
                full_residual_phi,
                1,
            },
            &diagnostics) == fd::FrequencyDomainStatus::ok,
        "dense full-coupled oracle reconstructs full residual from reduced solution");
    check(std::abs(reconstructed_phi[0] - 0.75) < 1.0e-12, "dense full residual reconstruction solves phi(q)");
    for (std::uint64_t dof = 0; dof < 2; ++dof) {
        check(
            std::abs(full_residual_q[dof] - reduced_residual[dof]) < 1.0e-12,
            "dense full residual magnetic block matches reduced residual");
    }
    check(
        std::abs(full_residual_phi[0]) < 1.0e-12,
        "dense full residual reconstruction leaves Poisson block solved");
}

void dense_full_coupled_oracle_handles_pinned_phi_gauge()
{
    const double a_qq[] = {4.0};
    const double a_qphi[] = {2.0, -2.0};
    const double a_phiq[] = {1.0, -1.0};
    const double a_phiphi[] = {
        1.0, -1.0,
        -1.0, 1.0,
    };
    const double b_q[] = {3.0};
    const double b_phi[] = {1.0, -1.0};
    const fd::DenseFullCoupledMagnetostaticProblem problem{
        1,
        2,
        a_qq,
        1,
        a_qphi,
        2,
        a_phiq,
        2,
        a_phiphi,
        4,
        b_q,
        1,
        b_phi,
        2,
        fd::DensePhiGaugePolicy::pin_first_dof,
    };

    double explicit_schur[1]{};
    double reduced_rhs[1]{};
    fd::DenseFullCoupledOracleDiagnostics diagnostics{};
    check(
        fd::build_dense_explicit_schur(
            fd::DenseSchurExplicitBuilder{
                &problem,
                explicit_schur,
                1,
                reduced_rhs,
                1,
            },
            &diagnostics) == fd::FrequencyDomainStatus::ok,
        "dense full-coupled oracle supports pinned singular phi gauge");
    check(std::abs(explicit_schur[0] - 2.0) < 1.0e-12, "pinned gauge explicit Schur value");
    check(std::abs(reduced_rhs[0] - 1.0) < 1.0e-12, "pinned gauge reduced rhs");

    const double q[] = {0.25};
    double schur_apply[1]{};
    check(
        fd::apply_dense_full_coupled_schur(
            problem,
            q,
            1,
            schur_apply,
            1,
            &diagnostics) == fd::FrequencyDomainStatus::ok,
        "dense full-coupled oracle applies Schur with pinned phi gauge");
    check(std::abs(schur_apply[0] - 0.5) < 1.0e-12, "pinned gauge Schur apply");

    const double reduced_residual[] = {schur_apply[0] - reduced_rhs[0]};
    double phi[2]{};
    double full_residual_q[1]{};
    double full_residual_phi[2]{};
    check(
        fd::reconstruct_dense_full_residual_from_schur_solution(
            fd::FullReducedResidualReconstructionTest{
                &problem,
                q,
                1,
                reduced_residual,
                1,
                phi,
                2,
                full_residual_q,
                1,
                full_residual_phi,
                2,
            },
            &diagnostics) == fd::FrequencyDomainStatus::ok,
        "dense full-coupled oracle reconstructs residual with pinned phi gauge");
    check(std::abs(phi[0]) < 1.0e-12, "pinned gauge fixes first phi dof");
    check(std::abs(phi[1] + 0.75) < 1.0e-12, "pinned gauge reconstructs phi solution");
    check(std::abs(full_residual_q[0] - reduced_residual[0]) < 1.0e-12, "pinned gauge magnetic residual matches Schur residual");
    check(std::abs(full_residual_phi[0]) < 1.0e-12, "pinned gauge phi residual row 0");
    check(std::abs(full_residual_phi[1]) < 1.0e-12, "pinned gauge phi residual row 1");
}

void tangent_frame_rejects_non_unit_equilibrium()
{
    const double equilibrium[] = {0.0, 0.0, 0.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status =
        fd::build_tangent_frame(equilibrium, 1, &node, &diagnostics);

    check(
        status == fd::FrequencyDomainStatus::validation_error,
        "tangent frame rejects zero equilibrium");
    check(diagnostics.max_norm_error > 0.9, "diagnostics report norm error");
    check(contains(diagnostics.error_message, "unit"), "diagnostics explain unit-vector rejection");
}

void tangent_operator_applies_local_blocks_and_reports_diagnostics()
{
    const fd::TangentWorkspaceShape shape = fd::tangent_workspace_shape(2);
    const fd::TangentOperatorLocalBlock terms[] = {
        {
            fd::FrequencyDomainOperatorTermKind::zeeman,
            2.0,
            0.5,
            -0.5,
            2.0,
        },
        {
            fd::FrequencyDomainOperatorTermKind::local_anisotropy,
            1.0,
            0.0,
            0.0,
            -1.0,
        },
    };
    const double tangent_in[] = {
        1.0, 2.0,
        -3.0, 4.0,
    };
    double tangent_out[4]{};
    fd::TangentOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_tangent_local_operator(
        terms,
        2,
        tangent_in,
        shape,
        tangent_out,
        &diagnostics);

    check(status == fd::FrequencyDomainStatus::ok, "tangent operator application succeeds");
    check(diagnostics.node_count == 2, "operator diagnostics keep node count");
    check(diagnostics.tangent_dof_count == 4, "operator diagnostics keep tangent DOFs");
    check(diagnostics.applied_term_count == 2, "operator diagnostics keep term count");
    check(diagnostics.max_abs_output == 7.0, "operator diagnostics report max output");
    check(std::abs(tangent_out[0] - 4.0) < 1.0e-12, "operator output[0] matches local block");
    check(std::abs(tangent_out[1] - 1.5) < 1.0e-12, "operator output[1] matches local block");
    check(std::abs(tangent_out[2] + 7.0) < 1.0e-12, "operator output[2] matches local block");
    check(std::abs(tangent_out[3] - 5.5) < 1.0e-12, "operator output[3] matches local block");
}

void tangent_operator_rejects_unsupported_terms()
{
    const fd::TangentWorkspaceShape shape = fd::tangent_workspace_shape(1);
    const fd::TangentOperatorLocalBlock term{
        fd::FrequencyDomainOperatorTermKind::demag_nonlocal,
        1.0,
        0.0,
        0.0,
        1.0,
    };
    const double tangent_in[] = {1.0, 0.0};
    double tangent_out[2]{};
    fd::TangentOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_tangent_local_operator(
        &term,
        1,
        tangent_in,
        shape,
        tangent_out,
        &diagnostics);

    check(
        status == fd::FrequencyDomainStatus::operator_error,
        "local tangent operator rejects unsupported nonlocal demag term");
    check(diagnostics.unsupported_term_count == 1, "diagnostics count unsupported terms");
    check(contains(diagnostics.error_message, "unsupported"), "diagnostics explain rejection");
}

void tangent_operator_rejects_nonfinite_local_block_coefficients()
{
    const fd::TangentWorkspaceShape shape = fd::tangent_workspace_shape(1);
    const fd::TangentOperatorLocalBlock term{
        fd::FrequencyDomainOperatorTermKind::zeeman,
        std::numeric_limits<double>::infinity(),
        0.0,
        0.0,
        1.0,
    };
    const double tangent_in[] = {1.0, 0.0};
    double tangent_out[2]{};
    fd::TangentOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_tangent_local_operator(
        &term,
        1,
        tangent_in,
        shape,
        tangent_out,
        &diagnostics);

    check(
        status == fd::FrequencyDomainStatus::validation_error,
        "local tangent operator rejects non-finite block coefficients");
    check(
        contains(diagnostics.error_message, "finite"),
        "local tangent operator explains finite block coefficient requirement");
    check(tangent_out[0] == 0.0 && tangent_out[1] == 0.0, "local non-finite block leaves output untouched");
}

void zeeman_tangent_block_uses_parallel_field_and_reports_transverse_residual()
{
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        1.0, 0.0, 0.0,
    };
    fd::TangentFrameNode nodes[2]{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 2, nodes, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "Zeeman test frame build succeeds");

    const double h0[] = {0.0, 0.0, 3.0};
    const double h1[] = {-2.0, 4.0, 0.0};
    fd::TangentOperatorLocalBlock blocks[2]{};
    fd::ZeemanTangentOperatorDiagnostics diagnostics{};

    check(
        fd::build_zeeman_tangent_blocks(nodes, h0, 1, blocks, &diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "Zeeman tangent block for z equilibrium succeeds");
    check(blocks[0].kind == fd::FrequencyDomainOperatorTermKind::zeeman, "Zeeman block kind");
    check(std::abs(blocks[0].a00 + 3.0) < 1.0e-12, "Zeeman z block a00");
    check(std::abs(blocks[0].a11 + 3.0) < 1.0e-12, "Zeeman z block a11");
    check(std::abs(blocks[0].a01) < 1.0e-12, "Zeeman z block a01");
    check(std::abs(blocks[0].a10) < 1.0e-12, "Zeeman z block a10");
    check(diagnostics.node_count == 1, "Zeeman diagnostics node count");
    check(diagnostics.max_transverse_field_abs < 1.0e-12, "parallel field has no transverse residual");

    check(
        fd::build_zeeman_tangent_blocks(nodes + 1, h1, 1, blocks + 1, &diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "Zeeman tangent block for x equilibrium succeeds");
    check(std::abs(blocks[1].a00 - 2.0) < 1.0e-12, "Zeeman x block a00");
    check(std::abs(blocks[1].a11 - 2.0) < 1.0e-12, "Zeeman x block a11");
    check(
        std::abs(diagnostics.max_transverse_field_abs - 4.0) < 1.0e-12,
        "Zeeman diagnostics report transverse field residual");

    const double tangent_in[] = {2.0, -1.0, 3.0, 4.0};
    double tangent_out[4]{};
    fd::TangentOperatorDiagnostics operator_diagnostics{};
    check(
        fd::apply_tangent_nodewise_operator(
            blocks,
            tangent_in,
            fd::tangent_workspace_shape(2),
            tangent_out,
            &operator_diagnostics) == fd::FrequencyDomainStatus::ok,
        "Zeeman blocks apply through tangent local operator");
    check(std::abs(tangent_out[0] + 6.0) < 1.0e-12, "Zeeman output node0 e1");
    check(std::abs(tangent_out[1] - 3.0) < 1.0e-12, "Zeeman output node0 e2");
    check(std::abs(tangent_out[2] - 6.0) < 1.0e-12, "Zeeman output node1 e1");
    check(std::abs(tangent_out[3] - 8.0) < 1.0e-12, "Zeeman output node1 e2");
}

void zeeman_tangent_block_rejects_nonfinite_external_field()
{
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "Zeeman non-finite field test frame build succeeds");

    const double h_ext_a_per_m[] = {0.0, 0.0, std::numeric_limits<double>::infinity()};
    fd::TangentOperatorLocalBlock block{};
    fd::ZeemanTangentOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status =
        fd::build_zeeman_tangent_blocks(&node, h_ext_a_per_m, 1, &block, &diagnostics);

    check(
        status == fd::FrequencyDomainStatus::validation_error,
        "Zeeman tangent block rejects non-finite external field");
    check(contains(diagnostics.error_message, "finite"), "Zeeman non-finite field rejection explains finite field requirement");
}

void uniaxial_anisotropy_tangent_blocks_project_axis_into_tangent_space()
{
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "uniaxial anisotropy test frame succeeds");

    const double axis[] = {1.0, 1.0, 0.0};
    fd::TangentOperatorLocalBlock block{};
    fd::UniaxialAnisotropyTangentOperatorDiagnostics diagnostics{};
    const fd::FrequencyDomainStatus status = fd::build_uniaxial_anisotropy_tangent_blocks(
        &node,
        axis,
        4.0,
        1,
        &block,
        &diagnostics);

    check(status == fd::FrequencyDomainStatus::ok, "uniaxial anisotropy tangent block succeeds");
    check(
        block.kind == fd::FrequencyDomainOperatorTermKind::local_anisotropy,
        "uniaxial anisotropy block kind");
    check(std::abs(block.a00 - 2.0) < 1.0e-12, "uniaxial anisotropy block a00");
    check(std::abs(block.a01 - 2.0) < 1.0e-12, "uniaxial anisotropy block a01");
    check(std::abs(block.a10 - 2.0) < 1.0e-12, "uniaxial anisotropy block a10");
    check(std::abs(block.a11 - 2.0) < 1.0e-12, "uniaxial anisotropy block a11");
    check(
        std::abs(diagnostics.max_abs_block_coeff - 2.0) < 1.0e-12,
        "uniaxial anisotropy diagnostics report max coeff");
}

void exchange_edge_operator_applies_tangent_graph_laplacian()
{
    const fd::TangentWorkspaceShape shape = fd::tangent_workspace_shape(2);
    const fd::TangentOperatorEdgeBlock edge{
        fd::FrequencyDomainOperatorTermKind::exchange,
        0,
        1,
        2.0,
    };
    const double tangent_in[] = {
        1.0, 2.0,
        -3.0, 4.0,
    };
    double tangent_out[4]{};
    fd::TangentEdgeOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status =
        fd::apply_tangent_edge_operator(&edge, 1, tangent_in, shape, tangent_out, &diagnostics);

    check(status == fd::FrequencyDomainStatus::ok, "exchange edge operator succeeds");
    check(diagnostics.node_count == 2, "exchange diagnostics keep node count");
    check(diagnostics.tangent_dof_count == 4, "exchange diagnostics keep tangent DOFs");
    check(diagnostics.edge_count == 1, "exchange diagnostics keep edge count");
    check(diagnostics.invalid_edge_count == 0, "exchange diagnostics report no invalid edges");
    check(diagnostics.max_abs_output == 8.0, "exchange diagnostics report max output");
    check(std::abs(tangent_out[0] - 8.0) < 1.0e-12, "exchange output node0 e1");
    check(std::abs(tangent_out[1] + 4.0) < 1.0e-12, "exchange output node0 e2");
    check(std::abs(tangent_out[2] + 8.0) < 1.0e-12, "exchange output node1 e1");
    check(std::abs(tangent_out[3] - 4.0) < 1.0e-12, "exchange output node1 e2");
}

void exchange_edge_operator_rejects_out_of_range_nodes()
{
    const fd::TangentWorkspaceShape shape = fd::tangent_workspace_shape(2);
    const fd::TangentOperatorEdgeBlock edge{
        fd::FrequencyDomainOperatorTermKind::exchange,
        0,
        2,
        1.0,
    };
    const double tangent_in[] = {1.0, 0.0, 0.0, 1.0};
    double tangent_out[4]{};
    fd::TangentEdgeOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status =
        fd::apply_tangent_edge_operator(&edge, 1, tangent_in, shape, tangent_out, &diagnostics);

    check(status == fd::FrequencyDomainStatus::validation_error, "exchange edge rejects invalid node");
    check(diagnostics.invalid_edge_count == 1, "exchange diagnostics count invalid edge");
    check(contains(diagnostics.error_message, "node"), "exchange diagnostics explain invalid node");
}

void exchange_edge_operator_rejects_nonfinite_stiffness()
{
    const fd::TangentWorkspaceShape shape = fd::tangent_workspace_shape(2);
    const fd::TangentOperatorEdgeBlock edge{
        fd::FrequencyDomainOperatorTermKind::exchange,
        0,
        1,
        std::numeric_limits<double>::infinity(),
    };
    const double tangent_in[] = {1.0, 0.0, 0.0, 1.0};
    double tangent_out[4]{};
    fd::TangentEdgeOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status =
        fd::apply_tangent_edge_operator(&edge, 1, tangent_in, shape, tangent_out, &diagnostics);

    check(status == fd::FrequencyDomainStatus::validation_error, "exchange edge rejects non-finite stiffness");
    check(contains(diagnostics.error_message, "finite"), "exchange diagnostics explain finite stiffness requirement");
    check(tangent_out[0] == 0.0 && tangent_out[1] == 0.0, "exchange non-finite stiffness leaves first node output untouched");
    check(tangent_out[2] == 0.0 && tangent_out[3] == 0.0, "exchange non-finite stiffness leaves second node output untouched");
}

void tangent_operator_applies_combined_nodewise_and_edge_terms()
{
    const fd::TangentWorkspaceShape shape = fd::tangent_workspace_shape(2);
    const fd::TangentOperatorLocalBlock node_blocks[] = {
        {
            fd::FrequencyDomainOperatorTermKind::zeeman,
            3.0,
            0.0,
            0.0,
            3.0,
        },
        {
            fd::FrequencyDomainOperatorTermKind::zeeman,
            3.0,
            0.0,
            0.0,
            3.0,
        },
    };
    const fd::TangentOperatorEdgeBlock edge{
        fd::FrequencyDomainOperatorTermKind::exchange,
        0,
        1,
        2.0,
    };
    const double tangent_in[] = {
        1.0, 2.0,
        -3.0, 4.0,
    };
    double tangent_out[4]{};
    fd::TangentCombinedOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_tangent_combined_operator(
        node_blocks,
        &edge,
        1,
        tangent_in,
        shape,
        tangent_out,
        &diagnostics);

    check(status == fd::FrequencyDomainStatus::ok, "combined tangent operator succeeds");
    check(diagnostics.node_count == 2, "combined diagnostics keep node count");
    check(diagnostics.tangent_dof_count == 4, "combined diagnostics keep tangent DOFs");
    check(diagnostics.node_block_count == 2, "combined diagnostics keep node block count");
    check(diagnostics.edge_count == 1, "combined diagnostics keep edge count");
    check(diagnostics.max_abs_output == 17.0, "combined diagnostics report max output");
    check(std::abs(tangent_out[0] - 11.0) < 1.0e-12, "combined output node0 e1");
    check(std::abs(tangent_out[1] - 2.0) < 1.0e-12, "combined output node0 e2");
    check(std::abs(tangent_out[2] + 17.0) < 1.0e-12, "combined output node1 e1");
    check(std::abs(tangent_out[3] - 16.0) < 1.0e-12, "combined output node1 e2");
}

void tangent_operator_rejects_nonfinite_combined_edge_stiffness()
{
    const fd::TangentWorkspaceShape shape = fd::tangent_workspace_shape(2);
    const fd::TangentOperatorLocalBlock node_blocks[] = {
        {
            fd::FrequencyDomainOperatorTermKind::zeeman,
            1.0,
            0.0,
            0.0,
            1.0,
        },
        {
            fd::FrequencyDomainOperatorTermKind::zeeman,
            1.0,
            0.0,
            0.0,
            1.0,
        },
    };
    const fd::TangentOperatorEdgeBlock edge{
        fd::FrequencyDomainOperatorTermKind::exchange,
        0,
        1,
        std::numeric_limits<double>::infinity(),
    };
    const double tangent_in[] = {1.0, 2.0, 3.0, 4.0};
    double tangent_out[4]{};
    fd::TangentCombinedOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_tangent_combined_operator(
        node_blocks,
        &edge,
        1,
        tangent_in,
        shape,
        tangent_out,
        &diagnostics);

    check(
        status == fd::FrequencyDomainStatus::validation_error,
        "combined tangent operator rejects non-finite edge stiffness");
    check(
        contains(diagnostics.error_message, "finite"),
        "combined tangent operator explains finite edge stiffness requirement");
    check(
        tangent_out[0] == 0.0 && tangent_out[1] == 0.0 &&
            tangent_out[2] == 0.0 && tangent_out[3] == 0.0,
        "combined non-finite edge stiffness leaves output untouched");
}

void tangent_nodewise_operator_rejects_nonfinite_local_block_coefficients()
{
    const fd::TangentWorkspaceShape shape = fd::tangent_workspace_shape(1);
    const fd::TangentOperatorLocalBlock node_block{
        fd::FrequencyDomainOperatorTermKind::local_anisotropy,
        1.0,
        0.0,
        std::numeric_limits<double>::infinity(),
        1.0,
    };
    const double tangent_in[] = {1.0, 2.0};
    double tangent_out[2]{};
    fd::TangentOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_tangent_nodewise_operator(
        &node_block,
        tangent_in,
        shape,
        tangent_out,
        &diagnostics);

    check(
        status == fd::FrequencyDomainStatus::validation_error,
        "nodewise tangent operator rejects non-finite block coefficients");
    check(
        contains(diagnostics.error_message, "finite"),
        "nodewise tangent operator explains finite block coefficient requirement");
    check(tangent_out[0] == 0.0 && tangent_out[1] == 0.0, "nodewise non-finite block leaves output untouched");
}

void tangent_combined_operator_rejects_nonfinite_local_block_coefficients()
{
    const fd::TangentWorkspaceShape shape = fd::tangent_workspace_shape(1);
    const fd::TangentOperatorLocalBlock node_block{
        fd::FrequencyDomainOperatorTermKind::zeeman,
        1.0,
        std::numeric_limits<double>::quiet_NaN(),
        0.0,
        1.0,
    };
    const double tangent_in[] = {1.0, 2.0};
    double tangent_out[2]{};
    fd::TangentCombinedOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_tangent_combined_operator(
        &node_block,
        nullptr,
        0,
        tangent_in,
        shape,
        tangent_out,
        &diagnostics);

    check(
        status == fd::FrequencyDomainStatus::validation_error,
        "combined tangent operator rejects non-finite local block coefficients");
    check(
        contains(diagnostics.error_message, "finite"),
        "combined tangent operator explains finite local block coefficient requirement");
    check(tangent_out[0] == 0.0 && tangent_out[1] == 0.0, "combined non-finite local block leaves output untouched");
}

void tangent_precession_operator_rotates_effective_field_variation()
{
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "precession test frame build succeeds");

    const double effective_field_tangent[] = {2.0, -3.0};
    double rhs_tangent[2]{};
    fd::TangentPrecessionDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_tangent_precession_operator(
        &node,
        effective_field_tangent,
        fd::tangent_workspace_shape(1),
        10.0,
        rhs_tangent,
        &diagnostics);

    check(status == fd::FrequencyDomainStatus::ok, "tangent precession operator succeeds");
    check(diagnostics.node_count == 1, "precession diagnostics keep node count");
    check(diagnostics.tangent_dof_count == 2, "precession diagnostics keep tangent DOFs");
    check(diagnostics.gamma0 == 10.0, "precession diagnostics keep gamma0");
    check(diagnostics.max_abs_rhs == 30.0, "precession diagnostics report max RHS");
    check(std::abs(rhs_tangent[0] + 30.0) < 1.0e-12, "precession output e1");
    check(std::abs(rhs_tangent[1] + 20.0) < 1.0e-12, "precession output e2");
}

void tangent_damping_operator_rotates_perturbation_by_alpha()
{
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "damping test frame build succeeds");

    const double tangent_delta[] = {2.0, -3.0};
    double damping_tangent[2]{};
    fd::TangentDampingDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_tangent_damping_operator(
        &node,
        tangent_delta,
        fd::tangent_workspace_shape(1),
        0.1,
        damping_tangent,
        &diagnostics);

    check(status == fd::FrequencyDomainStatus::ok, "tangent damping operator succeeds");
    check(diagnostics.node_count == 1, "damping diagnostics keep node count");
    check(diagnostics.tangent_dof_count == 2, "damping diagnostics keep tangent DOFs");
    check(diagnostics.alpha == 0.1, "damping diagnostics keep alpha");
    check(std::abs(diagnostics.max_abs_output - 0.3) < 1.0e-12, "damping diagnostics report max output");
    check(std::abs(damping_tangent[0] - 0.3) < 1.0e-12, "damping output e1");
    check(std::abs(damping_tangent[1] - 0.2) < 1.0e-12, "damping output e2");
}

void tangent_frequency_mass_operator_combines_identity_and_damping_rotation()
{
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "frequency mass test frame build succeeds");

    const double tangent_delta[] = {2.0, -3.0};
    double mass_tangent[2]{};
    fd::TangentFrequencyMassDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_tangent_frequency_mass_operator(
        &node,
        tangent_delta,
        fd::tangent_workspace_shape(1),
        0.1,
        nullptr,
        mass_tangent,
        &diagnostics);

    check(status == fd::FrequencyDomainStatus::ok, "tangent frequency mass operator succeeds");
    check(diagnostics.node_count == 1, "frequency mass diagnostics keep node count");
    check(diagnostics.tangent_dof_count == 2, "frequency mass diagnostics keep tangent DOFs");
    check(diagnostics.alpha == 0.1, "frequency mass diagnostics keep alpha");
    check(std::abs(diagnostics.max_abs_output - 3.2) < 1.0e-12, "frequency mass diagnostics report max output");
    check(std::abs(mass_tangent[0] - 1.7) < 1.0e-12, "frequency mass output e1");
    check(std::abs(mass_tangent[1] + 3.2) < 1.0e-12, "frequency mass output e2");
}

void tangent_frequency_mass_operator_uses_nodewise_alpha()
{
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    fd::TangentFrameNode nodes[2]{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 2, nodes, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "nodewise frequency mass test frame build succeeds");

    const double tangent_delta[] = {2.0, -3.0, 4.0, 5.0};
    const double alpha_per_node[] = {0.1, 0.3};
    double mass_tangent[4]{};
    fd::TangentFrequencyMassDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_tangent_frequency_mass_operator(
        nodes,
        tangent_delta,
        fd::tangent_workspace_shape(2),
        0.0,
        alpha_per_node,
        mass_tangent,
        &diagnostics);

    check(status == fd::FrequencyDomainStatus::ok, "nodewise tangent frequency mass operator succeeds");
    check(diagnostics.node_count == 2, "nodewise frequency mass diagnostics keep node count");
    check(diagnostics.tangent_dof_count == 4, "nodewise frequency mass diagnostics keep tangent DOFs");
    check(diagnostics.alpha == 0.0, "nodewise frequency mass diagnostics keep uniform alpha");
    check(std::abs(diagnostics.max_alpha - 0.3) < 1.0e-12, "nodewise frequency mass diagnostics report max alpha");
    check(std::abs(mass_tangent[0] - 1.7) < 1.0e-12, "nodewise frequency mass output node0 e1");
    check(std::abs(mass_tangent[1] + 3.2) < 1.0e-12, "nodewise frequency mass output node0 e2");
    check(std::abs(mass_tangent[2] - 5.5) < 1.0e-12, "nodewise frequency mass output node1 e1");
    check(std::abs(mass_tangent[3] - 3.8) < 1.0e-12, "nodewise frequency mass output node1 e2");
}

void operator_contract_validates_driven_and_modal_requests_separately()
{
    const fd::FrequencyDomainOperatorRequest operator_request{
        2,
        4,
        fd::FrequencyDomainBoundaryKind::open_boundary,
        fd::FrequencyDomainDemagKind::none,
        0.02,
        2.211e5,
        false,
        false,
        false,
    };
    fd::FrequencyDomainOperatorValidationDiagnostics diagnostics{};

    check(
        fd::validate_frequency_domain_operator_request(operator_request, &diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "operator request validation succeeds");
    check(diagnostics.node_count == 2, "operator diagnostics keep node count");
    check(diagnostics.tangent_dof_count == 4, "operator diagnostics keep tangent DOFs");
    check(diagnostics.alpha == 0.02, "operator diagnostics keep alpha");
    check(diagnostics.gamma0 == 2.211e5, "operator diagnostics keep gamma0");

    const double frequencies_hz[] = {1.0e9, 2.0e9};
    const fd::DrivenFrequencyResponseRequest driven_request{
        operator_request,
        frequencies_hz,
        2,
        fd::FrequencyDomainExcitationKind::uniform_field,
        true,
    };
    fd::FrequencyDomainSolveRequestDiagnostics solve_diagnostics{};
    check(
        fd::validate_driven_frequency_response_request(driven_request, &solve_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "driven frequency response request validation succeeds");
    check(
        solve_diagnostics.study_kind == fd::FrequencyDomainStudyKind::driven_frequency_response,
        "driven request keeps driven study kind");
    check(solve_diagnostics.frequency_count == 2, "driven diagnostics keep frequency count");

    const fd::ModalDynamicMatrixRequest modal_request{
        operator_request,
        8,
        2.5e9,
        false,
        true,
    };
    check(
        fd::validate_modal_dynamic_matrix_request(modal_request, &solve_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "modal dynamic matrix request validation succeeds");
    check(
        solve_diagnostics.study_kind == fd::FrequencyDomainStudyKind::modal_dynamic_matrix,
        "modal request keeps modal study kind");
    check(solve_diagnostics.mode_count == 8, "modal diagnostics keep mode count");
}

void operator_contract_rejects_invalid_frequency_sweep()
{
    const fd::FrequencyDomainOperatorRequest operator_request{
        1,
        2,
        fd::FrequencyDomainBoundaryKind::open_boundary,
        fd::FrequencyDomainDemagKind::none,
        0.0,
        2.211e5,
        false,
        false,
        false,
    };
    const double frequencies_hz[] = {1.0e9, -2.0e9};
    const fd::DrivenFrequencyResponseRequest driven_request{
        operator_request,
        frequencies_hz,
        2,
        fd::FrequencyDomainExcitationKind::uniform_field,
        true,
    };
    fd::FrequencyDomainSolveRequestDiagnostics diagnostics{};

    check(
        fd::validate_driven_frequency_response_request(driven_request, &diagnostics) ==
            fd::FrequencyDomainStatus::validation_error,
        "driven request rejects non-positive frequency");
    check(diagnostics.invalid_frequency_count == 1, "driven diagnostics count invalid frequencies");
    check(contains(diagnostics.error_message, "frequency"), "driven diagnostics explain frequency rejection");
}

void operator_contract_rejects_invalid_driven_phase_convention()
{
    const fd::FrequencyDomainOperatorRequest operator_request{
        1,
        2,
        fd::FrequencyDomainBoundaryKind::open_boundary,
        fd::FrequencyDomainDemagKind::none,
        0.0,
        2.211e5,
        false,
        false,
        false,
    };
    const double frequencies_hz[] = {1.0e9};
    fd::DrivenFrequencyResponseRequest driven_request{};
    driven_request.operator_request = operator_request;
    driven_request.frequencies_hz = frequencies_hz;
    driven_request.frequency_count = 1;
    driven_request.phase_convention =
        static_cast<fd::FrequencyDomainPhaseConvention>(99u);
    fd::FrequencyDomainSolveRequestDiagnostics diagnostics{};

    check(
        fd::validate_driven_frequency_response_request(driven_request, &diagnostics) ==
            fd::FrequencyDomainStatus::validation_error,
        "driven request rejects invalid phase convention");
    check(
        contains(diagnostics.error_message, "phase convention"),
        "driven phase-convention rejection names phase convention");
}

void driven_response_solver_boundary_returns_structured_unavailable_result()
{
    const double frequencies_hz[] = {1.0e9, 2.0e9};
    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 3;
    request.solve_request.operator_request.tangent_dof_count = 6;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 2.211e5;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 2;
    request.write_partial_artifacts = true;

    fd::DrivenFrequencyResponseSolveResult result{};
    static_assert(
        noexcept(fd::solve_driven_frequency_response(request, &result)),
        "driven response solver boundary must not throw");
    static_assert(
        noexcept(fd::release_driven_frequency_response_result(&result)),
        "driven response result cleanup must not throw");

    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(status == fd::FrequencyDomainStatus::unavailable, "driven solve boundary reports unavailable");
    check(result.status == fd::FrequencyDomainStatus::unavailable, "driven solve result stores unavailable status");
    check(result.total_frequency_count == 2, "driven solve result preserves requested frequency count");
    check(result.completed_frequency_count == 0, "unavailable driven solve completes no frequencies");
    check(result.written_frequency_point_artifacts == 0, "unavailable driven solve writes no point artifacts");
    check(result.error_message != nullptr, "driven solve result has error message");
    check(contains(result.error_message, "driven"), "driven solve unavailable reason names solver");
    check(result.diagnostics_json != nullptr, "driven solve result has diagnostics JSON");
    check(
        contains(result.diagnostics_json, "frequency_domain_response_diagnostics.v1"),
        "driven solve diagnostics JSON reports schema");
    check(result.result_json != nullptr, "driven solve result has result JSON");
    check(
        contains(result.result_json, "frequency_domain_driven_response_result.v1"),
        "driven solve result JSON reports result schema");
    check(contains(result.result_json, "unavailable"), "driven solve result JSON reports status");
    check(result.artifact_manifest_path != nullptr, "driven solve result has manifest path pointer");
    check(
        std::strcmp(result.artifact_manifest_path, "") == 0,
        "unavailable driven solve does not report manifest path");

    fd::release_driven_frequency_response_result(&result);
    check(result.error_message == nullptr, "driven solve cleanup clears error message");
    check(result.diagnostics_json == nullptr, "driven solve cleanup clears diagnostics JSON");
    check(result.result_json == nullptr, "driven solve cleanup clears result JSON");
    check(result.artifact_manifest_path == nullptr, "driven solve cleanup clears manifest path");
    fd::release_driven_frequency_response_result(&result);
}

void driven_response_solver_boundary_rejects_unsupported_struct_size()
{
    const double frequencies_hz[] = {1.0e9};
    fd::DrivenFrequencyResponseSolveRequest request{};
    request.struct_size = sizeof(fd::DrivenFrequencyResponseSolveRequest) + 8;
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 2.211e5;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(
        status == fd::FrequencyDomainStatus::validation_error,
        "driven response solve rejects unsupported struct_size");
    check(
        contains(result.error_message, "struct_size"),
        "driven response struct_size rejection names struct_size");
    fd::release_driven_frequency_response_result(&result);
}

void driven_response_solver_boundary_rejects_stale_abi_version()
{
    const double frequencies_hz[] = {1.0e9};
    fd::DrivenFrequencyResponseSolveRequest request{};
    request.abi_version = 11u;
    request.struct_size = sizeof(fd::DrivenFrequencyResponseSolveRequest);
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 2.211e5;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(
        status == fd::FrequencyDomainStatus::validation_error,
        "driven response solve rejects stale ABI version");
    check(
        contains(result.error_message, "ABI version"),
        "driven response stale ABI rejection names ABI version");
    fd::release_driven_frequency_response_result(&result);
}

void driven_response_solver_boundary_ignores_identity_for_legacy_prefix()
{
    const double frequencies_hz[] = {1.0e9};
    for (const std::uint32_t version : {0u, 9u, 12u}) {
        fd::DrivenFrequencyResponseSolveRequest request{};
        request.abi_version = version;
        request.struct_size = offsetof(fd::DrivenFrequencyResponseSolveRequest, artifact_identity);
        request.solve_request.operator_request.node_count = 1;
        request.solve_request.operator_request.tangent_dof_count = 2;
        request.solve_request.operator_request.alpha = 0.01;
        request.solve_request.operator_request.gamma0 = 2.211e5;
        request.solve_request.frequencies_hz = frequencies_hz;
        request.solve_request.frequency_count = 1;
        request.artifact_identity = reinterpret_cast<const FullmagFemFrequencyDomainArtifactIdentityV1 *>(1);
        fd::DrivenFrequencyResponseSolveResult result{};
        const auto status = fd::solve_driven_frequency_response(request, &result);
        check(status == fd::FrequencyDomainStatus::unavailable,
              "legacy prefix preserves unavailable solve without reading appended identity");
        check(result.total_frequency_count == 1, "legacy prefix preserves frequency count");
        fd::release_driven_frequency_response_result(&result);
    }
}

void driven_response_solver_boundary_rejects_mismatched_phase_conventions()
{
    const double frequencies_hz[] = {1.0e9};
    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 2.211e5;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.solve_request.phase_convention =
        fd::FrequencyDomainPhaseConvention::exp_i_omega_t;
    request.phase_convention =
        fd::FrequencyDomainPhaseConvention::exp_minus_i_omega_t;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(
        status == fd::FrequencyDomainStatus::validation_error,
        "driven response solve rejects mismatched phase conventions");
    check(
        contains(result.error_message, "phase_convention"),
        "driven response phase-convention mismatch names phase_convention");
    fd::release_driven_frequency_response_result(&result);
}

void driven_response_solver_boundary_rejects_ambiguous_tiny_operator_source()
{
    const double frequencies_hz[] = {1.0e9};
    const double stiffness_matrix[] = {1.0, 0.0, 0.0, 1.0};
    const double mass_matrix[] = {1.0, 0.0, 0.0, 1.0};
    const double stiffness_diagonal[] = {1.0, 1.0};
    const double mass_diagonal[] = {1.0, 1.0};
    const double drive_real[] = {1.0, 0.0};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 2.211e5;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.tiny_validation_problem.enabled = true;
    request.tiny_validation_problem.tangent_dof_count = 2;
    request.tiny_validation_problem.stiffness_matrix_row_major = stiffness_matrix;
    request.tiny_validation_problem.stiffness_matrix_value_count = 4;
    request.tiny_validation_problem.mass_matrix_row_major = mass_matrix;
    request.tiny_validation_problem.mass_matrix_value_count = 4;
    request.tiny_validation_problem.stiffness_diagonal = stiffness_diagonal;
    request.tiny_validation_problem.stiffness_diagonal_value_count = 2;
    request.tiny_validation_problem.mass_diagonal = mass_diagonal;
    request.tiny_validation_problem.mass_diagonal_value_count = 2;
    request.tiny_validation_problem.drive_real = drive_real;
    request.tiny_validation_problem.drive_real_value_count = 2;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(
        status == fd::FrequencyDomainStatus::validation_error,
        "driven response solve rejects ambiguous tiny operator source");
    check(
        contains(result.error_message, "ambiguous"),
        "ambiguous tiny operator source rejection names ambiguity");
    fd::release_driven_frequency_response_result(&result);
}

void driven_response_solver_boundary_rejects_nonzero_length_without_buffer()
{
    const double frequencies_hz[] = {1.0e9};
    const double stiffness_diagonal[] = {1.0, 1.0};
    const double mass_diagonal[] = {1.0, 1.0};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 2.211e5;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.tiny_validation_problem.enabled = true;
    request.tiny_validation_problem.tangent_dof_count = 2;
    request.tiny_validation_problem.stiffness_diagonal = stiffness_diagonal;
    request.tiny_validation_problem.stiffness_diagonal_value_count = 2;
    request.tiny_validation_problem.mass_diagonal = mass_diagonal;
    request.tiny_validation_problem.mass_diagonal_value_count = 2;
    request.tiny_validation_problem.drive_real_value_count = 2;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(
        status == fd::FrequencyDomainStatus::validation_error,
        "driven response solve rejects nonzero length without buffer");
    check(
        contains(result.error_message, "buffer is missing"),
        "nonzero length without buffer rejection names missing buffer");
    fd::release_driven_frequency_response_result(&result);
}

void driven_response_solver_boundary_rejects_nonfinite_tiny_drive()
{
    const double frequencies_hz[] = {1.0e9};
    const double stiffness_diagonal[] = {1.0, 1.0};
    const double mass_diagonal[] = {1.0, 1.0};
    const double drive_real[] = {
        std::numeric_limits<double>::quiet_NaN(),
        0.0,
    };

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 2.211e5;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.tiny_validation_problem.enabled = true;
    request.tiny_validation_problem.tangent_dof_count = 2;
    request.tiny_validation_problem.stiffness_diagonal = stiffness_diagonal;
    request.tiny_validation_problem.stiffness_diagonal_value_count = 2;
    request.tiny_validation_problem.mass_diagonal = mass_diagonal;
    request.tiny_validation_problem.mass_diagonal_value_count = 2;
    request.tiny_validation_problem.drive_real = drive_real;
    request.tiny_validation_problem.drive_real_value_count = 2;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(
        status == fd::FrequencyDomainStatus::validation_error,
        "driven response solve rejects non-finite tiny drive");
    check(
        contains(result.error_message, "non-finite"),
        "non-finite tiny drive rejection explains finite value requirement");
    fd::release_driven_frequency_response_result(&result);
}

void driven_response_solver_boundary_rejects_ambiguous_periodic_airbox_operator_source()
{
    const double frequencies_hz[] = {1.0e9};
    const double stiffness_matrix[] = {
        1.0, 0.0,
        0.0, 1.0,
    };
    const double mass_matrix[] = {
        1.0, 0.0,
        0.0, 1.0,
    };
    const double drive_real[] = {1.0, 0.0};
    DiagonalProductionOperator coupled_operator{stiffness_matrix, mass_matrix, 2};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 2.211e5;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.requires_periodic_airbox_dynamic_demag = true;
    request.periodic_airbox_delta_m_tangent_dof_count = 2;
    request.periodic_airbox_delta_phi_dof_count = 0;
    request.periodic_airbox_coupled_block_problem.enabled = true;
    request.periodic_airbox_coupled_block_problem.delta_m_tangent_dof_count = 2;
    request.periodic_airbox_coupled_block_problem.delta_phi_dof_count = 0;
    request.periodic_airbox_coupled_block_problem.stiffness_matrix_row_major = stiffness_matrix;
    request.periodic_airbox_coupled_block_problem.stiffness_matrix_value_count = 4;
    request.periodic_airbox_coupled_block_problem.mass_matrix_row_major = mass_matrix;
    request.periodic_airbox_coupled_block_problem.mass_matrix_value_count = 4;
    request.periodic_airbox_coupled_block_problem.apply_stiffness = apply_diagonal_stiffness;
    request.periodic_airbox_coupled_block_problem.apply_mass = apply_diagonal_mass;
    request.periodic_airbox_coupled_block_problem.operator_user_data = &coupled_operator;
    request.periodic_airbox_coupled_block_problem.drive_real = drive_real;
    request.periodic_airbox_coupled_block_problem.drive_real_value_count = 2;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(
        status == fd::FrequencyDomainStatus::validation_error,
        "driven response solve rejects ambiguous periodic-airbox operator source");
    fd::release_driven_frequency_response_result(&result);
}

void driven_response_solver_boundary_rejects_nonfinite_periodic_airbox_drive()
{
    const double frequencies_hz[] = {1.0e9};
    const double stiffness_matrix[] = {
        1.0, 0.0,
        0.0, 1.0,
    };
    const double mass_matrix[] = {
        1.0, 0.0,
        0.0, 1.0,
    };
    const double drive_real[] = {
        std::numeric_limits<double>::infinity(),
        0.0,
    };

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 2.211e5;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.requires_periodic_airbox_dynamic_demag = true;
    request.periodic_airbox_delta_m_tangent_dof_count = 2;
    request.periodic_airbox_delta_phi_dof_count = 0;
    request.periodic_airbox_coupled_block_problem.enabled = true;
    request.periodic_airbox_coupled_block_problem.delta_m_tangent_dof_count = 2;
    request.periodic_airbox_coupled_block_problem.delta_phi_dof_count = 0;
    request.periodic_airbox_coupled_block_problem.stiffness_matrix_row_major = stiffness_matrix;
    request.periodic_airbox_coupled_block_problem.stiffness_matrix_value_count = 4;
    request.periodic_airbox_coupled_block_problem.mass_matrix_row_major = mass_matrix;
    request.periodic_airbox_coupled_block_problem.mass_matrix_value_count = 4;
    request.periodic_airbox_coupled_block_problem.drive_real = drive_real;
    request.periodic_airbox_coupled_block_problem.drive_real_value_count = 2;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(
        status == fd::FrequencyDomainStatus::validation_error,
        "driven response solve rejects non-finite periodic-airbox drive");
    check(
        contains(result.error_message, "non-finite"),
        "non-finite periodic-airbox drive rejection explains finite value requirement");
    fd::release_driven_frequency_response_result(&result);
}

void driven_response_solver_writes_failure_artifacts_for_unavailable_run()
{
    const double frequencies_hz[] = {1.0e9, 2.0e9};
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-unavailable-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&frequencies_hz)));

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 3;
    request.solve_request.operator_request.tangent_dof_count = 6;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 2.211e5;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 2;
    request.output_directory = output_directory;
    request.write_partial_artifacts = true;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(status == fd::FrequencyDomainStatus::unavailable, "unavailable artifact run reports unavailable");
    check(result.completed_frequency_count == 0, "unavailable artifact run completes no frequencies");
    check(result.written_frequency_point_artifacts == 0, "unavailable artifact run writes no point artifacts");
    check(
        contains(result.artifact_manifest_path, "frequency_domain/manifest.v1.json"),
        "unavailable artifact run reports manifest path");
    check(
        contains(result.result_json, "frequency_domain/manifest.v1.json"),
        "unavailable artifact run reports manifest path in result JSON");

    const std::string manifest = read_text_file(result.artifact_manifest_path);
    check(contains(manifest.c_str(), "\"schema_version\":\"frequency_domain_manifest.v1\""), "failure manifest schema is written");
    check(contains(manifest.c_str(), "\"stage_kind\":\"frequency_response\""), "failure manifest records response stage");
    check(contains(manifest.c_str(), "\"status\":\"unavailable\""), "failure manifest records unavailable status");
    check(contains(manifest.c_str(), "\"complete\":false"), "failure manifest records incomplete state");
    check(
        contains(manifest.c_str(), "\"frequency_count\":2"),
        "failure manifest records requested frequency count");
    check(contains(manifest.c_str(), "\"production_solver_available\":false"), "failure manifest records production solver unavailable");
    check(
        contains(manifest.c_str(), "\"response_diagnostics_v1_path\":\"response/diagnostics/solver.v1.json\""),
        "failure manifest links response diagnostics artifact");
    check(
        contains(manifest.c_str(), "\"solver_diagnostics_path\":\"response/diagnostics/solver.v1.json\""),
        "failure manifest links solver diagnostics artifact");
    check(
        contains(manifest.c_str(), "\"response_progress_v1_path\":\"response/progress.v1.json\""),
        "failure manifest links response progress artifact");
    check(
        contains(manifest.c_str(), "\"response_cancel_requested_v1_path\":null"),
        "failure manifest records no cancel-request artifact link");
    check(
        contains(manifest.c_str(), "\"response_cancel_requested_resource_key\":null"),
        "failure manifest records no cancel-request resource link");
    check(
        contains(manifest.c_str(), "\"frequency_point_paths\":[]"),
        "failure manifest records no frequency point artifacts");

    char diagnostics_path[256]{};
    std::snprintf(
        diagnostics_path,
        sizeof(diagnostics_path),
        "%s/response/diagnostics/solver.v1.json",
        output_directory);
    const std::string diagnostics = read_text_file(diagnostics_path);
    check(
        contains(diagnostics.c_str(), "\"schema_version\":\"frequency_domain_response_diagnostics.v1\""),
        "failure diagnostics schema is written");
    check(contains(diagnostics.c_str(), "\"status\":\"unavailable\""), "failure diagnostics reports unavailable status");
    check(contains(diagnostics.c_str(), "\"complete\":false"), "failure diagnostics records incomplete state");
    check(
        contains(diagnostics.c_str(), "\"solver_kind\":\"production_unavailable\""),
        "failure diagnostics records unavailable solver kind");
    check(
        contains(diagnostics.c_str(), "\"requested_frequency_count\":2"),
        "failure diagnostics records requested frequency count");
    check(
        contains(diagnostics.c_str(), "\"completed_frequency_point_count\":0"),
        "failure diagnostics records completed frequency point count");
    check(
        contains(diagnostics.c_str(), "native FEM driven frequency-response request did not include a supported solver payload"),
        "failure diagnostics records unavailable reason");

    char progress_path[256]{};
    std::snprintf(
        progress_path,
        sizeof(progress_path),
        "%s/response/progress.v1.json",
        output_directory);
    const std::string progress = read_text_file(progress_path);
    check(
        contains(progress.c_str(), "\"schema_version\":\"frequency_domain_sweep_progress.v1\""),
        "failure progress schema is written");
    check(contains(progress.c_str(), "\"state\":\"unavailable\""), "failure progress records unavailable state");
    check(
        contains(progress.c_str(), "\"partial_artifacts_available\":false"),
        "failure progress reports no partial artifacts");
    check(
        contains(progress.c_str(), "\"total_frequency_points\":2"),
        "failure progress records requested frequency count");
    check(
        contains(progress.c_str(), "\"current_frequency_hz\":null"),
        "failure progress records null current frequency");
    check(
        contains(progress.c_str(), "\"progress_json\":\"{\\\"schema_version\\\":\\\"frequency_domain_sweep_progress.v1\\\""),
        "failure progress carries nested checkpoint JSON");
    check(
        contains(progress.c_str(), "\\\"status\\\":\\\"unavailable\\\""),
        "failure nested checkpoint mirrors unavailable status");
    check(
        contains(progress.c_str(), "\\\"total_frequency_points\\\":2"),
        "failure nested checkpoint mirrors requested frequency count");

    char response_path[256]{};
    std::snprintf(
        response_path,
        sizeof(response_path),
        "%s/response/magnetic_response_sweep.v1.json",
        output_directory);
    FILE *response = std::fopen(response_path, "r");
    check(response == nullptr, "unavailable artifact run does not write fake response sweep");
    if (response != nullptr) {
        std::fclose(response);
    }

    fd::release_driven_frequency_response_result(&result);
}

void production_gpu_unavailable_artifact_reports_gpu_lane()
{
    const double frequencies_hz[] = {1.0e9};
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-gpu-unavailable-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&frequencies_hz)));

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 2.211e5;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_gpu;
    request.output_directory = output_directory;
    request.write_partial_artifacts = true;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(status == fd::FrequencyDomainStatus::unavailable, "GPU unavailable artifact run reports unavailable");
    check(contains(result.error_message, "production GPU"), "GPU unavailable artifact names GPU lane");
    check(
        contains(result.artifact_manifest_path, "frequency_domain/manifest.v1.json"),
        "GPU unavailable artifact run reports manifest path");

    const std::string manifest = read_text_file(result.artifact_manifest_path);
    check(
        contains(manifest.c_str(), "\"requested_execution_lane\":\"production_gpu\""),
        "GPU unavailable manifest records requested lane");
    check(
        contains(manifest.c_str(), "\"lane_classification\":\"fem_gpu_production\""),
        "GPU unavailable manifest records GPU lane classification");
    check(
        contains(manifest.c_str(), "\"frequency_count\":1"),
        "GPU unavailable manifest records requested frequency count");
    check(
        !contains(manifest.c_str(), "\"lane_classification\":\"fem_cpu_production\""),
        "GPU unavailable manifest must not report CPU lane classification");

    char diagnostics_path[256]{};
    std::snprintf(
        diagnostics_path,
        sizeof(diagnostics_path),
        "%s/response/diagnostics/solver.v1.json",
        output_directory);
    const std::string diagnostics = read_text_file(diagnostics_path);
    check(
        contains(diagnostics.c_str(), "\"requested_execution_lane\":\"production_gpu\""),
        "GPU unavailable diagnostics record requested lane");
    check(
        contains(diagnostics.c_str(), "\"validation_fallback_used\":false"),
        "GPU unavailable diagnostics record that validation fallback was not used");
    check(
        contains(diagnostics.c_str(), "\"requested_frequency_count\":1"),
        "GPU unavailable diagnostics record requested frequency count");
    check(
        !contains(diagnostics.c_str(), "\"validation_fallback_used\":true"),
        "GPU unavailable diagnostics must not report validation fallback");
    char progress_path[256]{};
    std::snprintf(
        progress_path,
        sizeof(progress_path),
        "%s/response/progress.v1.json",
        output_directory);
    const std::string progress = read_text_file(progress_path);
    check(contains(progress.c_str(), "\"state\":\"unavailable\""), "GPU unavailable progress records unavailable state");
    check(
        contains(progress.c_str(), "\"total_frequency_points\":1"),
        "GPU unavailable progress records requested frequency count");

    fd::release_driven_frequency_response_result(&result);
}

void production_gpu_static_periodic_no_demag_runs_mfem_response_problem()
{
    const double frequencies_hz[] = {1.0e9};
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    fd::TangentFrameNode nodes[2]{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 2, nodes, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "GPU static-periodic no-demag test builds tangent frame");
    const double drive_real[] = {1.0, 0.0, 1.0, 0.0};
    const std::uint64_t periodic_pairs[] = {0, 1};
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-gpu-static-periodic-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&periodic_pairs)));

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 2;
    descriptor.full_dof_count = 6;
    descriptor.tangent_dof_count = 4;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 2;
    layout.full_dof_count = 6;
    layout.tangent_dof_count = 4;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 2;
    request.solve_request.operator_request.tangent_dof_count = 4;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 2.211e5;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_gpu;
    request.magnetic_periodic_constraint_set_count = 1;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = nodes;
    request.mfem_validation_problem.drive_real = drive_real;
    request.mfem_validation_problem.static_periodic_node_pairs = periodic_pairs;
    request.mfem_validation_problem.static_periodic_node_pair_count = 1;
    request.output_directory = output_directory;
    request.write_partial_artifacts = true;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

#if FULLMAG_HAS_CUDA_RUNTIME
    check(
        status == fd::FrequencyDomainStatus::ok,
        "GPU static-periodic no-demag solve succeeds");
    check(result.completed_frequency_count == 1, "GPU static-periodic no-demag solve completes frequency");
    check(
        contains(result.result_json, "\"requested_execution_lane\":\"production_gpu\""),
        "GPU static-periodic result reports requested GPU lane");
    check(
        contains(result.result_json, "\"resolved_execution_lane\":\"production_gpu\""),
        "GPU static-periodic result reports resolved GPU lane");
    check(
        contains(result.artifact_manifest_path, "frequency_domain/manifest.v1.json"),
        "GPU static-periodic result reports manifest path");

    const std::string manifest = read_text_file(result.artifact_manifest_path);
    check(
        contains(manifest.c_str(), "\"requested_execution_lane\":\"production_gpu\""),
        "GPU static-periodic manifest records requested GPU lane");
    check(
        contains(manifest.c_str(), "\"lane_classification\":\"fem_gpu_production\""),
        "GPU static-periodic manifest records GPU lane classification");
    check(
        contains(manifest.c_str(), "\"periodic_pairs_v1_path\":\"mesh/periodic_pairs.v1.json\""),
        "GPU static-periodic manifest links periodic pairs artifact");
    check(
        contains(manifest.c_str(), "\"static_periodic_projection\":true"),
        "GPU static-periodic manifest records static-periodic projection");
    check(
        contains(manifest.c_str(), "\"validation_fallback_used\":false"),
        "GPU static-periodic manifest rejects validation fallback");

    char diagnostics_path[256]{};
    std::snprintf(
        diagnostics_path,
        sizeof(diagnostics_path),
        "%s/response/diagnostics/solver.v1.json",
        output_directory);
    const std::string diagnostics = read_text_file(diagnostics_path);
    check(
        contains(diagnostics.c_str(), "\"requested_execution_lane\":\"production_gpu\""),
        "GPU static-periodic diagnostics records requested GPU lane");
    check(
        contains(diagnostics.c_str(), "\"resolved_execution_lane\":\"production_gpu\""),
        "GPU static-periodic diagnostics records resolved GPU lane");
    check(
        contains(diagnostics.c_str(), "\"static_periodic_projection\":true"),
        "GPU static-periodic diagnostics records static-periodic projection");
    check(
        contains(diagnostics.c_str(), "\"static_periodic_node_pair_count\":1"),
        "GPU static-periodic diagnostics records periodic node pair count");
    check(
        contains(diagnostics.c_str(), "\"validation_fallback_used\":false"),
        "GPU static-periodic diagnostics rejects validation fallback");

    char periodic_pairs_path[256]{};
    std::snprintf(
        periodic_pairs_path,
        sizeof(periodic_pairs_path),
        "%s/mesh/periodic_pairs.v1.json",
        output_directory);
    const std::string periodic_pair_artifact = read_text_file(periodic_pairs_path);
    check(
        contains(periodic_pair_artifact.c_str(), "\"schema_version\":\"periodic_pairs.v1\""),
        "GPU static-periodic writes periodic pairs schema");
    check(
        contains(periodic_pair_artifact.c_str(), "\"validation_status\":\"ok\""),
        "GPU static-periodic periodic pairs artifact records ok status");
    check(
        contains(periodic_pair_artifact.c_str(), "\"source\":\"native_fem_frequency_domain_static_periodic\""),
        "GPU static-periodic periodic pairs artifact records native source");
    check(
        contains(periodic_pair_artifact.c_str(), "\"paired_node_count\":2"),
        "GPU static-periodic periodic pairs artifact records paired nodes");
#else
    check(status == fd::FrequencyDomainStatus::unavailable, "non-CUDA GPU static-periodic solve is unavailable");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "non-CUDA GPU static-periodic diagnostics reject validation fallback");
#endif

    fd::release_driven_frequency_response_result(&result);
}

void production_cpu_floquet_local_no_demag_runs_phase_constrained_response_problem()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    constexpr double phase_rad = -1.5707963267948966;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    fd::TangentFrameNode nodes[2]{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 2, nodes, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "CPU Floquet local no-demag test builds tangent frames");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 2;
    descriptor.full_dof_count = 6;
    descriptor.tangent_dof_count = 4;
    descriptor.zeeman_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 2;
    layout.full_dof_count = 6;
    layout.tangent_dof_count = 4;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;
    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    const double drive_real[] = {1.0, 0.0, 0.0, 0.0};
    const double drive_imag[] = {0.0, 0.0, -1.0, 0.0};
    fd::FrequencyDomainFloquetPeriodicPair floquet_pair{};
    floquet_pair.pair_id = "x_faces";
    floquet_pair.node_a = 0;
    floquet_pair.node_b = 1;
    floquet_pair.has_translation = true;
    floquet_pair.translation_m[0] = 1.0e-6;
    floquet_pair.has_phase = true;
    floquet_pair.phase_rad = phase_rad;

    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-cpu-floquet-local-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&floquet_pair)));

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 2;
    request.solve_request.operator_request.tangent_dof_count = 4;
    request.solve_request.operator_request.alpha = 0.0;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.operator_request.include_zeeman = true;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.solve_request.write_response_fields = true;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
    request.has_floquet_k_vector = true;
    request.floquet_k_vector_rad_per_m[0] = 1.5707963267948966e6;
    request.floquet_periodic_pairs = &floquet_pair;
    request.floquet_periodic_pair_count = 1;
    request.magnetic_periodic_constraint_set_count = 1;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = nodes;
    request.mfem_validation_problem.h_ext_a_per_m = h_ext_a_per_m;
    request.mfem_validation_problem.drive_real = drive_real;
    request.mfem_validation_problem.drive_imag = drive_imag;
    request.output_directory = output_directory;
    request.write_partial_artifacts = true;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(status == fd::FrequencyDomainStatus::ok, "CPU Floquet local no-demag solve succeeds");
    check(result.completed_frequency_count == 1, "CPU Floquet local no-demag solve completes frequency");
    check(
        contains(result.result_json, "\"requested_execution_lane\":\"production_cpu\""),
        "CPU Floquet local result reports requested CPU lane");
    check(
        contains(result.diagnostics_json, "\"floquet_phase_projection\":true"),
        "CPU Floquet local diagnostics report phase projection");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "CPU Floquet local diagnostics reject validation fallback");

    char point_path[256]{};
    std::snprintf(
        point_path,
        sizeof(point_path),
        "%s/response/frequency_points/frequency_0000.json",
        output_directory);
    const std::string point = read_text_file(point_path);
    double m_complex[8]{};
    check(
        extract_m_complex_values(point, m_complex, 8),
        "CPU Floquet local frequency point exposes tangent complex response");
    const double c = std::cos(phase_rad);
    const double s = std::sin(phase_rad);
    const double expected_dst_real = c * m_complex[0] - s * m_complex[1];
    const double expected_dst_imag = s * m_complex[0] + c * m_complex[1];
    check(
        nearly_equal(m_complex[4], expected_dst_real, 1.0e-7),
        "CPU Floquet local response real part satisfies phase relation");
    check(
        nearly_equal(m_complex[5], expected_dst_imag, 1.0e-7),
        "CPU Floquet local response imaginary part satisfies phase relation");
    fd::release_driven_frequency_response_result(&result);
}

void production_gpu_floquet_local_no_demag_runs_phase_constrained_response_problem()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    constexpr double phase_rad = -1.5707963267948966;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    fd::TangentFrameNode nodes[2]{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 2, nodes, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "GPU Floquet local no-demag test builds tangent frames");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 2;
    descriptor.full_dof_count = 6;
    descriptor.tangent_dof_count = 4;
    descriptor.zeeman_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 2;
    layout.full_dof_count = 6;
    layout.tangent_dof_count = 4;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;
    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    const double drive_real[] = {1.0, 0.0, 0.0, 0.0};
    const double drive_imag[] = {0.0, 0.0, -1.0, 0.0};
    fd::FrequencyDomainFloquetPeriodicPair floquet_pair{};
    floquet_pair.pair_id = "x_faces";
    floquet_pair.node_a = 0;
    floquet_pair.node_b = 1;
    floquet_pair.has_translation = true;
    floquet_pair.translation_m[0] = 1.0e-6;
    floquet_pair.has_phase = true;
    floquet_pair.phase_rad = phase_rad;

    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-gpu-floquet-local-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&floquet_pair)));

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 2;
    request.solve_request.operator_request.tangent_dof_count = 4;
    request.solve_request.operator_request.alpha = 0.0;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.operator_request.include_zeeman = true;
    request.solve_request.operator_request.strict_gpu = true;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.solve_request.write_response_fields = true;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_gpu;
    request.has_floquet_k_vector = true;
    request.floquet_k_vector_rad_per_m[0] = 1.5707963267948966e6;
    request.floquet_periodic_pairs = &floquet_pair;
    request.floquet_periodic_pair_count = 1;
    request.magnetic_periodic_constraint_set_count = 1;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = nodes;
    request.mfem_validation_problem.h_ext_a_per_m = h_ext_a_per_m;
    request.mfem_validation_problem.drive_real = drive_real;
    request.mfem_validation_problem.drive_imag = drive_imag;
    request.output_directory = output_directory;
    request.write_partial_artifacts = true;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

#if FULLMAG_HAS_CUDA_RUNTIME
    check(status == fd::FrequencyDomainStatus::ok, "GPU Floquet local no-demag solve succeeds");
    check(result.completed_frequency_count == 1, "GPU Floquet local no-demag solve completes frequency");
    check(
        contains(result.result_json, "\"requested_execution_lane\":\"production_gpu\""),
        "GPU Floquet local result reports requested GPU lane");
    check(
        contains(result.result_json, "\"resolved_execution_lane\":\"production_gpu\""),
        "GPU Floquet local result reports resolved GPU lane");
    check(
        contains(result.diagnostics_json, "\"floquet_phase_projection\":true"),
        "GPU Floquet local diagnostics report phase projection");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "GPU Floquet local diagnostics reject validation fallback");

    char point_path[256]{};
    std::snprintf(
        point_path,
        sizeof(point_path),
        "%s/response/frequency_points/frequency_0000.json",
        output_directory);
    const std::string point = read_text_file(point_path);
    double m_complex[8]{};
    check(
        extract_m_complex_values(point, m_complex, 8),
        "GPU Floquet local frequency point exposes tangent complex response");
    const double c = std::cos(phase_rad);
    const double s = std::sin(phase_rad);
    const double expected_dst_real = c * m_complex[0] - s * m_complex[1];
    const double expected_dst_imag = s * m_complex[0] + c * m_complex[1];
    check(
        nearly_equal(m_complex[4], expected_dst_real, 1.0e-7),
        "GPU Floquet local response real part satisfies phase relation");
    check(
        nearly_equal(m_complex[5], expected_dst_imag, 1.0e-7),
        "GPU Floquet local response imaginary part satisfies phase relation");
#else
    check(status == fd::FrequencyDomainStatus::unavailable, "non-CUDA GPU Floquet local solve is unavailable");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "non-CUDA GPU Floquet local diagnostics reject validation fallback");
#endif
    fd::release_driven_frequency_response_result(&result);
}

void production_cpu_floquet_exchange_no_demag_runs_phase_constrained_response_problem()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    constexpr double phase_rad = -1.5707963267948966;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    fd::TangentFrameNode nodes[2]{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 2, nodes, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "CPU Floquet exchange no-demag test builds tangent frames");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 2;
    descriptor.full_dof_count = 6;
    descriptor.tangent_dof_count = 4;
    descriptor.exchange_enabled = true;
    descriptor.zeeman_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 2;
    layout.full_dof_count = 6;
    layout.tangent_dof_count = 4;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;
    const fd::TangentOperatorEdgeBlock exchange_edge{
        fd::FrequencyDomainOperatorTermKind::exchange,
        0,
        1,
        0.25,
    };
    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    const double drive_real[] = {1.0, 0.0, 0.0, 0.0};
    const double drive_imag[] = {0.0, 0.0, -1.0, 0.0};
    fd::FrequencyDomainFloquetPeriodicPair floquet_pair{};
    floquet_pair.pair_id = "x_faces";
    floquet_pair.node_a = 0;
    floquet_pair.node_b = 1;
    floquet_pair.has_translation = true;
    floquet_pair.translation_m[0] = 1.0e-6;
    floquet_pair.has_phase = true;
    floquet_pair.phase_rad = phase_rad;

    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-cpu-floquet-exchange-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&exchange_edge)));

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 2;
    request.solve_request.operator_request.tangent_dof_count = 4;
    request.solve_request.operator_request.alpha = 0.0;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.operator_request.include_zeeman = true;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.solve_request.write_response_fields = true;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
    request.has_floquet_k_vector = true;
    request.floquet_k_vector_rad_per_m[0] = 1.5707963267948966e6;
    request.floquet_periodic_pairs = &floquet_pair;
    request.floquet_periodic_pair_count = 1;
    request.magnetic_periodic_constraint_set_count = 1;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = nodes;
    request.mfem_validation_problem.exchange_edges = &exchange_edge;
    request.mfem_validation_problem.exchange_edge_count = 1;
    request.mfem_validation_problem.h_ext_a_per_m = h_ext_a_per_m;
    request.mfem_validation_problem.drive_real = drive_real;
    request.mfem_validation_problem.drive_imag = drive_imag;
    request.output_directory = output_directory;
    request.write_partial_artifacts = true;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(status == fd::FrequencyDomainStatus::ok, "CPU Floquet exchange no-demag solve succeeds");
    check(result.completed_frequency_count == 1, "CPU Floquet exchange no-demag solve completes frequency");
    check(
        contains(result.result_json, "\"requested_execution_lane\":\"production_cpu\""),
        "CPU Floquet exchange no-demag result reports requested CPU lane");
    check(
        contains(result.diagnostics_json, "\"floquet_phase_projection\":true"),
        "CPU Floquet exchange no-demag diagnostics report phase projection");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "CPU Floquet exchange no-demag diagnostics reject validation fallback");

    char point_path[256]{};
    std::snprintf(
        point_path,
        sizeof(point_path),
        "%s/response/frequency_points/frequency_0000.json",
        output_directory);
    const std::string point = read_text_file(point_path);
    double m_complex[8]{};
    check(
        extract_m_complex_values(point, m_complex, 8),
        "CPU Floquet exchange no-demag frequency point exposes tangent complex response");
    const double c = std::cos(phase_rad);
    const double s = std::sin(phase_rad);
    const double expected_dst_real = c * m_complex[0] - s * m_complex[1];
    const double expected_dst_imag = s * m_complex[0] + c * m_complex[1];
    check(
        nearly_equal(m_complex[4], expected_dst_real, 1.0e-7),
        "CPU Floquet exchange no-demag response real part satisfies phase relation");
    check(
        nearly_equal(m_complex[5], expected_dst_imag, 1.0e-7),
        "CPU Floquet exchange no-demag response imaginary part satisfies phase relation");
    fd::release_driven_frequency_response_result(&result);
}

void production_gpu_floquet_exchange_no_demag_runs_phase_constrained_response_problem()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    constexpr double phase_rad = -1.5707963267948966;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    fd::TangentFrameNode nodes[2]{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 2, nodes, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "GPU Floquet exchange no-demag test builds tangent frames");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 2;
    descriptor.full_dof_count = 6;
    descriptor.tangent_dof_count = 4;
    descriptor.exchange_enabled = true;
    descriptor.zeeman_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 2;
    layout.full_dof_count = 6;
    layout.tangent_dof_count = 4;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;
    const fd::TangentOperatorEdgeBlock exchange_edge{
        fd::FrequencyDomainOperatorTermKind::exchange,
        0,
        1,
        0.25,
    };
    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    const double drive_real[] = {1.0, 0.0, 0.0, 0.0};
    const double drive_imag[] = {0.0, 0.0, -1.0, 0.0};
    fd::FrequencyDomainFloquetPeriodicPair floquet_pair{};
    floquet_pair.pair_id = "x_faces";
    floquet_pair.node_a = 0;
    floquet_pair.node_b = 1;
    floquet_pair.has_translation = true;
    floquet_pair.translation_m[0] = 1.0e-6;
    floquet_pair.has_phase = true;
    floquet_pair.phase_rad = phase_rad;

    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-gpu-floquet-exchange-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&exchange_edge)));

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 2;
    request.solve_request.operator_request.tangent_dof_count = 4;
    request.solve_request.operator_request.alpha = 0.0;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.operator_request.include_zeeman = true;
    request.solve_request.operator_request.strict_gpu = true;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.solve_request.write_response_fields = true;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_gpu;
    request.has_floquet_k_vector = true;
    request.floquet_k_vector_rad_per_m[0] = 1.5707963267948966e6;
    request.floquet_periodic_pairs = &floquet_pair;
    request.floquet_periodic_pair_count = 1;
    request.magnetic_periodic_constraint_set_count = 1;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = nodes;
    request.mfem_validation_problem.exchange_edges = &exchange_edge;
    request.mfem_validation_problem.exchange_edge_count = 1;
    request.mfem_validation_problem.h_ext_a_per_m = h_ext_a_per_m;
    request.mfem_validation_problem.drive_real = drive_real;
    request.mfem_validation_problem.drive_imag = drive_imag;
    request.output_directory = output_directory;
    request.write_partial_artifacts = true;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

#if FULLMAG_HAS_CUDA_RUNTIME
    check(status == fd::FrequencyDomainStatus::ok, "GPU Floquet exchange no-demag solve succeeds");
    check(result.completed_frequency_count == 1, "GPU Floquet exchange no-demag solve completes frequency");
    check(
        contains(result.diagnostics_json, "\"operator_terms_included\":[\"exchange\",\"zeeman\"]"),
        "GPU Floquet exchange no-demag diagnostics report exchange and Zeeman terms");
    check(
        contains(result.diagnostics_json, "\"exchange_edge_count\":1"),
        "GPU Floquet exchange no-demag diagnostics report exchange edge count");
    check(
        contains(result.diagnostics_json, "\"floquet_phase_projection\":true"),
        "GPU Floquet exchange no-demag diagnostics report phase projection");
    check(
        contains(result.diagnostics_json, "\"floquet_real_imag_mixing\":true"),
        "GPU Floquet exchange no-demag diagnostics report real/imag phase mixing");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "GPU Floquet exchange no-demag diagnostics reject validation fallback");

    char manifest_path[256]{};
    std::snprintf(
        manifest_path,
        sizeof(manifest_path),
        "%s/frequency_domain/manifest.v1.json",
        output_directory);
    const std::string manifest = read_text_file(manifest_path);
    check(
        contains(manifest.c_str(), "\"spin_wave_bc\":{\"kind\":\"floquet\"}"),
        "GPU Floquet exchange no-demag manifest records Floquet spin-wave boundary");
    check(
        contains(manifest.c_str(), "\"periodic_or_floquet\":true"),
        "GPU Floquet exchange no-demag manifest records periodic_or_floquet");
    check(
        contains(manifest.c_str(), "\"floquet_phase_projection\":true"),
        "GPU Floquet exchange no-demag manifest records phase projection diagnostics");
    check(
        contains(manifest.c_str(), "\"floquet_real_imag_mixing\":true"),
        "GPU Floquet exchange no-demag manifest records real/imag phase mixing diagnostics");
    check(
        contains(manifest.c_str(), "\"floquet_periodic_pair_count\":1"),
        "GPU Floquet exchange no-demag manifest records Floquet pair count");
    check(
        contains(manifest.c_str(), "\"periodic_pairs_v1_path\":\"mesh/periodic_pairs.v1.json\""),
        "GPU Floquet exchange no-demag manifest links Floquet periodic-pair artifact");
    check(
        contains(manifest.c_str(), "\"exchange_edge_count\":1"),
        "GPU Floquet exchange no-demag manifest records exchange edge count");
    check(
        contains(manifest.c_str(), "\"floquet_k_vector_rad_per_m\":[1570796.3267948965,0,0]"),
        "GPU Floquet exchange no-demag manifest records Floquet k vector");

    char diagnostics_path[256]{};
    std::snprintf(
        diagnostics_path,
        sizeof(diagnostics_path),
        "%s/response/diagnostics/solver.v1.json",
        output_directory);
    const std::string diagnostics = read_text_file(diagnostics_path);
    check(
        contains(diagnostics.c_str(), "\"operator_terms_included\":[\"exchange\",\"zeeman\"]"),
        "GPU Floquet exchange no-demag solver diagnostics record exchange and Zeeman terms");
    check(
        contains(diagnostics.c_str(), "\"exchange_edge_count\":1"),
        "GPU Floquet exchange no-demag solver diagnostics record exchange edge count");

    char periodic_pairs_path[256]{};
    std::snprintf(
        periodic_pairs_path,
        sizeof(periodic_pairs_path),
        "%s/mesh/periodic_pairs.v1.json",
        output_directory);
    const std::string periodic_pairs = read_text_file(periodic_pairs_path);
    check(
        contains(periodic_pairs.c_str(), "\"source\":\"native_fem_frequency_domain_floquet_phase_projection\""),
        "GPU Floquet exchange no-demag pair artifact records Floquet projection source");
    check(
        contains(periodic_pairs.c_str(), "\"phase_rad\":-1.5707963267948966"),
        "GPU Floquet exchange no-demag pair artifact records pair phase");

    char point_path[256]{};
    std::snprintf(
        point_path,
        sizeof(point_path),
        "%s/response/frequency_points/frequency_0000.json",
        output_directory);
    const std::string point = read_text_file(point_path);
    double m_complex[8]{};
    check(
        extract_m_complex_values(point, m_complex, 8),
        "GPU Floquet exchange no-demag frequency point exposes tangent complex response");
    const double c = std::cos(phase_rad);
    const double s = std::sin(phase_rad);
    const double expected_dst_real = c * m_complex[0] - s * m_complex[1];
    const double expected_dst_imag = s * m_complex[0] + c * m_complex[1];
    check(
        nearly_equal(m_complex[4], expected_dst_real, 1.0e-7),
        "GPU Floquet exchange no-demag response real part satisfies phase relation");
    check(
        nearly_equal(m_complex[5], expected_dst_imag, 1.0e-7),
        "GPU Floquet exchange no-demag response imaginary part satisfies phase relation");
#else
    check(status == fd::FrequencyDomainStatus::unavailable, "non-CUDA GPU Floquet exchange no-demag solve is unavailable");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "non-CUDA GPU Floquet exchange no-demag diagnostics reject validation fallback");
#endif
    fd::release_driven_frequency_response_result(&result);
}

void driven_response_solver_respects_disabled_partial_failure_artifacts()
{
    const double frequencies_hz[] = {1.0e9, 2.0e9};
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-no-partial-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&frequencies_hz)));

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 3;
    request.solve_request.operator_request.tangent_dof_count = 6;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 2.211e5;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 2;
    request.output_directory = output_directory;
    request.write_partial_artifacts = false;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(status == fd::FrequencyDomainStatus::unavailable, "disabled partial artifact run still reports unavailable");
    check(result.completed_frequency_count == 0, "disabled partial artifact run completes no frequencies");
    check(result.written_frequency_point_artifacts == 0, "disabled partial artifact run writes no point artifacts");
    check(
        std::strcmp(result.artifact_manifest_path, "") == 0,
        "disabled partial artifact run reports no manifest path");
    check(
        contains(result.result_json, "\"artifact_manifest_path\":\"\""),
        "disabled partial artifact run result JSON reports no manifest path");

    char manifest_path[256]{};
    std::snprintf(
        manifest_path,
        sizeof(manifest_path),
        "%s/frequency_domain/manifest.v1.json",
        output_directory);
    check(!file_exists(manifest_path), "disabled partial artifact run does not write failure manifest");

    fd::release_driven_frequency_response_result(&result);
}

void driven_response_solver_boundary_validates_request_before_unavailable_solve()
{
    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 2.211e5;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(status == fd::FrequencyDomainStatus::validation_error, "driven solve validates frequency sweep");
    check(result.status == fd::FrequencyDomainStatus::validation_error, "driven solve result stores validation status");
    check(contains(result.error_message, "frequency"), "driven solve validation error names frequency");
    check(contains(result.diagnostics_json, "frequency_domain_response_diagnostics.v1"), "validation diagnostics has schema");
    check(contains(result.result_json, "frequency_domain_driven_response_result.v1"), "validation result has result schema");
    fd::release_driven_frequency_response_result(&result);
}

void driven_response_solver_runs_tiny_diagonal_validation_problem()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double stiffness_diagonal[] = {2.0, 4.0};
    const double mass_diagonal[] = {1.0, 2.0};
    const double drive_real[] = {1.0, 2.0};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 2.211e5;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.tiny_validation_problem.enabled = true;
    request.tiny_validation_problem.tangent_dof_count = 2;
    request.tiny_validation_problem.stiffness_diagonal = stiffness_diagonal;
    request.tiny_validation_problem.mass_diagonal = mass_diagonal;
    request.tiny_validation_problem.drive_real = drive_real;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(status == fd::FrequencyDomainStatus::ok, "tiny driven response solve succeeds");
    check(result.status == fd::FrequencyDomainStatus::ok, "tiny driven response stores ok status");
    check(result.total_frequency_count == 1, "tiny driven response keeps total frequency count");
    check(result.completed_frequency_count == 1, "tiny driven response completes one frequency");
    check(result.written_frequency_point_artifacts == 0, "tiny driven response writes no artifacts yet");
    check(contains(result.result_json, "\"status\":\"ok\""), "tiny driven response result JSON reports ok");
    check(contains(result.result_json, "\"max_abs_response\""), "tiny driven response reports max response");
    check(contains(result.diagnostics_json, "\"tiny_validation_solver\":true"), "tiny diagnostics name validation solver");
    fd::release_driven_frequency_response_result(&result);
}

void driven_response_solver_runs_tiny_dense_validation_problem()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double stiffness_matrix_row_major[] = {
        2.0, 0.5,
        0.5, 3.0,
    };
    const double mass_matrix_row_major[] = {
        1.0, 0.25,
        0.25, 2.0,
    };
    const double drive_real[] = {1.0, 2.0};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 2.211e5;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.tiny_validation_problem.enabled = true;
    request.tiny_validation_problem.tangent_dof_count = 2;
    request.tiny_validation_problem.stiffness_matrix_row_major = stiffness_matrix_row_major;
    request.tiny_validation_problem.mass_matrix_row_major = mass_matrix_row_major;
    request.tiny_validation_problem.drive_real = drive_real;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(status == fd::FrequencyDomainStatus::ok, "tiny dense driven response solve succeeds");
    check(result.completed_frequency_count == 1, "tiny dense driven response completes one frequency");
    check(
        contains(result.result_json, "\"max_abs_response\":0.504770868968531"),
        "tiny dense driven response reports coupled max response");
    check(contains(result.diagnostics_json, "\"dense_block_real_solver\":true"), "tiny dense diagnostics name dense solver");
    fd::release_driven_frequency_response_result(&result);
}

void driven_response_solver_rejects_zero_tangent_rhs_when_required()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double stiffness_diagonal[] = {2.0, 4.0};
    const double mass_diagonal[] = {1.0, 2.0};
    const double drive_real[] = {0.0, 0.0};
    const double drive_imag[] = {0.0, 0.0};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 2.211e5;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.drive_kind = fd::FrequencyDriveKind::tangent_rhs;
    request.require_nonzero_rhs = true;
    request.tiny_validation_problem.enabled = true;
    request.tiny_validation_problem.tangent_dof_count = 2;
    request.tiny_validation_problem.stiffness_diagonal = stiffness_diagonal;
    request.tiny_validation_problem.mass_diagonal = mass_diagonal;
    request.tiny_validation_problem.drive_real = drive_real;
    request.tiny_validation_problem.drive_imag = drive_imag;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(
        status == fd::FrequencyDomainStatus::validation_error,
        "required nonzero tangent RHS rejects zero tiny validation drive");
    check(
        contains(result.error_message, "nonzero"),
        "required nonzero tangent RHS rejection names nonzero policy");
    fd::release_driven_frequency_response_result(&result);
}

void driven_response_solver_allows_zero_physical_drive_as_zero_response()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double stiffness_diagonal[] = {2.0, 4.0};
    const double mass_diagonal[] = {1.0, 2.0};
    const double drive_real[] = {0.0, 0.0};
    const double drive_imag[] = {0.0, 0.0};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 2.211e5;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.drive_kind = fd::FrequencyDriveKind::dynamic_field_phasor_a_per_m;
    request.require_nonzero_rhs = false;
    request.tiny_validation_problem.enabled = true;
    request.tiny_validation_problem.tangent_dof_count = 2;
    request.tiny_validation_problem.stiffness_diagonal = stiffness_diagonal;
    request.tiny_validation_problem.mass_diagonal = mass_diagonal;
    request.tiny_validation_problem.drive_real = drive_real;
    request.tiny_validation_problem.drive_imag = drive_imag;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(status == fd::FrequencyDomainStatus::ok, "zero physical drive returns ok");
    check(result.status == fd::FrequencyDomainStatus::ok, "zero physical drive stores ok status");
    check(result.completed_frequency_count == 1, "zero physical drive completes requested frequency");
    check(contains(result.result_json, "\"max_abs_response\":0"), "zero physical drive reports zero response");
    check(contains(result.diagnostics_json, "\"zero_drive_warning\":true"), "zero physical drive emits warning diagnostic");
    check(
        contains(result.diagnostics_json, "\"zero_drive_policy\":\"zero_response_allowed\""),
        "zero physical drive reports allowed zero-response policy");
    fd::release_driven_frequency_response_result(&result);
}

void driven_response_solver_preserves_tiny_dense_solve_error_status()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double stiffness_diagonal[] = {0.0, 0.0};
    const double mass_diagonal[] = {0.0, 0.0};
    const double drive_real[] = {1.0, 0.0};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 2.211e5;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.tiny_validation_problem.enabled = true;
    request.tiny_validation_problem.tangent_dof_count = 2;
    request.tiny_validation_problem.stiffness_diagonal = stiffness_diagonal;
    request.tiny_validation_problem.mass_diagonal = mass_diagonal;
    request.tiny_validation_problem.drive_real = drive_real;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(status == fd::FrequencyDomainStatus::solve_error, "tiny dense singular solve reports solve_error");
    check(result.status == fd::FrequencyDomainStatus::solve_error, "tiny dense singular result stores solve_error");
    check(contains(result.error_message, "singular"), "tiny dense singular solve explains singular matrix");
    check(contains(result.result_json, "\"status\":\"solve_error\""), "tiny dense singular result JSON preserves solve_error");
    check(
        contains(result.diagnostics_json, "\"schema_version\":\"frequency_domain_response_diagnostics.v1\""),
        "tiny dense singular diagnostics JSON uses diagnostics schema");
    check(contains(result.diagnostics_json, "\"status\":\"solve_error\""), "tiny dense singular diagnostics JSON preserves solve_error");
    check(!contains(result.result_json, "\"status\":\"artifact_error\""), "tiny dense singular result JSON must not become artifact_error");
    check(!contains(result.diagnostics_json, "\"status\":\"artifact_error\""), "tiny dense singular diagnostics JSON must not become artifact_error");
    fd::release_driven_frequency_response_result(&result);
}

void production_cpu_matrix_free_solver_solves_diagonal_harmonic_response()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double stiffness[] = {2.0, 4.0};
    const double mass[] = {1.0, 2.0};
    const double drive_real[] = {1.0, 2.0};
    double response_real[2]{};
    double response_imag[2]{};
    double residual_l2[1]{};
    double relative_residual_l2[1]{};
    DiagonalProductionOperator op{stiffness, mass, 2};

    fd::ProductionCpuDrivenResponseResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_production_cpu_driven_response(
            fd::ProductionCpuDrivenResponseProblem{
                2,
                frequencies_hz,
                1,
                drive_real,
                apply_diagonal_stiffness,
                apply_diagonal_mass,
                &op,
                1.0e-12,
                16,
                4,
                response_real,
                response_imag,
                2,
                residual_l2,
                relative_residual_l2,
                1,
                nullptr,
                nullptr,
            },
            &result);

    check(status == fd::FrequencyDomainStatus::ok, "production CPU matrix-free solve succeeds");
    check(result.completed_frequency_count == 1, "production CPU matrix-free solve completes one frequency");
    check(result.total_iteration_count > 0, "production CPU matrix-free solve reports iterations");
    check(result.total_iteration_count <= 4, "diagonal production solve converges inside one restart");
    check(result.operator_apply_count > 0, "production CPU result counts block-operator applications");
    check(
        result.stiffness_apply_count == op.stiffness_call_count,
        "production CPU result counts real stiffness callback applications");
    check(
        result.mass_apply_count == op.mass_call_count,
        "production CPU result counts real mass callback applications");
    check(
        result.stiffness_apply_count == 2 * result.operator_apply_count,
        "real matrix-free path applies stiffness twice per block-operator application");
    check(
        result.mass_apply_count == 2 * result.operator_apply_count,
        "real matrix-free path applies mass twice per block-operator application");
    check(
        result.complex_stiffness_apply_count == 0 &&
            result.complex_mass_apply_count == 0,
        "real matrix-free path reports no complex callback applications");
    check(
        result.gmres_restart_count == 1,
        "production CPU result counts the GMRES restart cycle");
    check(
        result.gmres_orthogonalization_count >= 2 * result.total_iteration_count,
        "production CPU result counts CPU orthogonalization work");
    check(
        result.right_preconditioner_apply_count == 0,
        "unpreconditioned production CPU solve reports no right preconditioner applications");
    check(
        result.progress_callback_count == 0,
        "production CPU solve without callback reports zero progress callbacks");
    check(relative_residual_l2[0] < 1.0e-12, "production CPU matrix-free residual is small");
    check(result.relative_residual_l2_norm < 1.0e-12, "production CPU result reports small residual");
    check(std::abs(response_real[0] - 0.4) < 1.0e-12, "production CPU response real[0]");
    check(std::abs(response_imag[0] - 0.2) < 1.0e-12, "production CPU response imag[0]");
    check(std::abs(response_real[1] - 0.4) < 1.0e-12, "production CPU response real[1]");
    check(std::abs(response_imag[1] - 0.2) < 1.0e-12, "production CPU response imag[1]");
}

void cpu_sparse_direct_engine_matches_dense_tiny_and_reports_true_residual()
{
    const double frequencies_hz[] = {0.25};
    const double stiffness[] = {
        3.0, 0.5,
        -0.25, 2.0,
    };
    const double mass[] = {
        1.0, 0.125,
        0.25, 0.75,
    };
    const double drive_real[] = {1.0, -2.0};
    const double drive_imag[] = {0.5, 1.25};

    double dense_real[2]{};
    double dense_imag[2]{};
    double dense_residual[1]{};
    double dense_relative_residual[1]{};
    fd::DenseDrivenResponseValidationResult dense_result{};
    check(
        fd::solve_dense_driven_response_validation_problem(
            fd::DenseDrivenResponseValidationProblem{
                2,
                frequencies_hz,
                1,
                stiffness,
                mass,
                nullptr,
                nullptr,
                drive_real,
                dense_real,
                dense_imag,
                2,
                dense_residual,
                dense_relative_residual,
                1,
                nullptr,
                nullptr,
                drive_imag,
            },
            &dense_result) == fd::FrequencyDomainStatus::ok,
        "dense tiny reference solves sparse-direct comparison problem");

    double sparse_real[2]{};
    double sparse_imag[2]{};
    fd::CpuSparseDirectSolveResult sparse_result{};
    const auto status = fd::solve_cpu_sparse_direct_real_split(
        fd::CpuSparseDirectRealSplitProblem{
            2,
            frequencies_hz[0],
            stiffness,
            4,
            mass,
            4,
            drive_real,
            2,
            drive_imag,
            2,
            sparse_real,
            sparse_imag,
            2,
        },
        &sparse_result);
    check(sparse_result.nnz > 0, "CPU sparse/direct engine reports assembled CSR nnz");
#if !FULLMAG_FEM_WITH_SLEPC
    check(status == fd::FrequencyDomainStatus::unavailable &&
              contains(sparse_result.error_message, "PETSc") &&
              std::strcmp(sparse_result.solver_package, "unavailable") == 0,
          "a build without PETSc must reject the sparse/direct request after assembly");
    return;
#endif
    check(status == fd::FrequencyDomainStatus::ok,
          "CPU sparse/direct real-split engine solves tiny problem");
    check(
        std::strcmp(sparse_result.solver_package, "petsc") == 0,
        "CPU sparse/direct engine uses PETSc when available in managed runtime");
    check(
        std::strcmp(sparse_result.linear_solver, "ksppreonly_pclu") == 0,
        "CPU sparse/direct engine reports PETSc KSPPREONLY/PCLU");
    check(
        sparse_result.relative_residual_l2_norm < 1.0e-12,
        "CPU sparse/direct engine reports true residual");
    for (std::uint64_t dof = 0; dof < 2; ++dof) {
        check(
            std::abs(sparse_real[dof] - dense_real[dof]) < 1.0e-10,
            "CPU sparse/direct real response matches dense tiny reference");
        check(
            std::abs(sparse_imag[dof] - dense_imag[dof]) < 1.0e-10,
            "CPU sparse/direct imag response matches dense tiny reference");
    }
}

void modal_response_diagonal_validation_matches_dense_direct()
{
    const double frequencies_hz[] = {0.25, 0.5};
    const double inv_sqrt2 = 1.0 / std::sqrt(2.0);
    const double mode_shapes_row_major[] = {
        inv_sqrt2, inv_sqrt2,
        inv_sqrt2, -inv_sqrt2,
    };
    const double modal_stiffness_diagonal[] = {2.0, 5.0};
    const double modal_mass_diagonal[] = {1.0, 1.0};
    double stiffness_matrix[4]{};
    double mass_matrix[4]{};
    const double drive_real[] = {3.0, -2.0};
    const double drive_imag[] = {0.5, 1.0};
    double dense_real[4]{};
    double dense_imag[4]{};
    double modal_real[4]{};
    double modal_imag[4]{};
    double sparse_real[2]{};
    double sparse_imag[2]{};
    fd::DenseDrivenResponseValidationResult dense_result{};
    fd::ModalResponseValidationResult modal_result{};
    fd::CpuSparseDirectSolveResult sparse_result{};

    for (std::uint64_t row = 0; row < 2; ++row) {
        for (std::uint64_t column = 0; column < 2; ++column) {
            for (std::uint64_t mode = 0; mode < 2; ++mode) {
                stiffness_matrix[row * 2 + column] +=
                    mode_shapes_row_major[row * 2 + mode] *
                    modal_stiffness_diagonal[mode] *
                    mode_shapes_row_major[column * 2 + mode];
                mass_matrix[row * 2 + column] +=
                    mode_shapes_row_major[row * 2 + mode] *
                    modal_mass_diagonal[mode] *
                    mode_shapes_row_major[column * 2 + mode];
            }
        }
    }

    fd::DenseDrivenResponseValidationProblem dense_problem{};
    dense_problem.tangent_dof_count = 2;
    dense_problem.frequencies_hz = frequencies_hz;
    dense_problem.frequency_count = 2;
    dense_problem.stiffness_matrix_row_major = stiffness_matrix;
    dense_problem.mass_matrix_row_major = mass_matrix;
    dense_problem.drive_real = drive_real;
    dense_problem.drive_imag = drive_imag;
    dense_problem.out_response_real = dense_real;
    dense_problem.out_response_imag = dense_imag;
    dense_problem.response_capacity = 4;

    check(
        fd::solve_dense_driven_response_validation_problem(dense_problem, &dense_result) ==
            fd::FrequencyDomainStatus::ok,
        "dense direct diagonal modal reference succeeds");

    fd::ModalResponseDiagonalValidationProblem problem{
        2,
        2,
        frequencies_hz,
        2,
        mode_shapes_row_major,
        4,
        modal_stiffness_diagonal,
        2,
        modal_mass_diagonal,
        2,
        drive_real,
        drive_imag,
        modal_real,
        modal_imag,
        4,
        frequencies_hz,
        2,
    };
#if !FULLMAG_FEM_WITH_SLEPC
    check(fd::solve_modal_response_diagonal_validation_problem(problem, &modal_result) ==
              fd::FrequencyDomainStatus::unavailable &&
              contains(modal_result.error_message, "PETSc") &&
              modal_result.sparse_direct_sample_count == 0,
          "an explicit sparse sample must fail without PETSc");
    // A separate modal-only request must still agree with the dense reference.
    problem.sparse_direct_sample_frequencies_hz = nullptr;
    problem.sparse_direct_sample_frequency_count = 0;
#endif
    const auto status = fd::solve_modal_response_diagonal_validation_problem(problem, &modal_result);
    check(status == fd::FrequencyDomainStatus::ok, "modal response validation succeeds");
    check(modal_result.completed_frequency_count == 2, "modal response completes sweep");
    check(
        modal_result.sparse_direct_sample_count == problem.sparse_direct_sample_frequency_count,
        "modal response validates every requested sparse/direct sample");
    check(modal_result.mode_count == 2, "modal response reports mode count");
    check(modal_result.max_sample_error_l2_norm < 1.0e-12, "modal response reports tiny sample error");
    check(
        modal_result.max_sparse_direct_sample_error_l2_norm < 1.0e-10,
        "modal response reports tiny sparse/direct sample error");
    check(
        modal_result.max_sparse_direct_relative_sample_error_l2_norm < 1.0e-10,
        "modal response reports tiny relative sparse/direct sample error");
    for (std::size_t index = 0; index < 4; ++index) {
        check(std::abs(modal_real[index] - dense_real[index]) < 1.0e-12, "modal response real matches dense direct");
        check(std::abs(modal_imag[index] - dense_imag[index]) < 1.0e-12, "modal response imag matches dense direct");
    }

#if !FULLMAG_FEM_WITH_SLEPC
    return;
#endif
    check(
        fd::solve_cpu_sparse_direct_real_split(
            fd::CpuSparseDirectRealSplitProblem{
                2,
                frequencies_hz[1],
                stiffness_matrix,
                4,
                mass_matrix,
                4,
                drive_real,
                2,
                drive_imag,
                2,
                sparse_real,
                sparse_imag,
                2,
            },
            &sparse_result) == fd::FrequencyDomainStatus::ok,
        "CPU sparse/direct modal response sample validation succeeds");
    check(
        sparse_result.relative_residual_l2_norm < 1.0e-12,
        "CPU sparse/direct modal response sample reports true residual");
    for (std::uint64_t dof = 0; dof < 2; ++dof) {
        const std::uint64_t modal_index = 2 + dof;
        check(
            std::abs(modal_real[modal_index] - sparse_real[dof]) < 1.0e-10,
            "modal response real matches sparse direct sample");
        check(
            std::abs(modal_imag[modal_index] - sparse_imag[dof]) < 1.0e-10,
            "modal response imag matches sparse direct sample");
    }
}

void modal_basis_policy_and_cache_key_cover_required_signatures()
{
    check(
        static_cast<std::uint32_t>(fd::ModalBasisPolicy::use_existing_required) == 1u,
        "modal basis policy supports requiring an existing modal_eigen artifact");
    check(
        static_cast<std::uint32_t>(fd::ModalBasisPolicy::use_existing_or_compute) == 2u,
        "modal basis policy supports compute fallback when policy allows");
    check(
        static_cast<std::uint32_t>(fd::ModalBasisPolicy::force_recompute) == 3u,
        "modal basis policy supports explicit recompute");

    fd::ModalBasisCacheKey key{};
    const fd::FrequencyDomainStatus status = fd::build_modal_basis_cache_key(
        fd::ModalBasisCacheKeyInput{
            "operator:exchange-demag:v1",
            "equilibrium:artifact:relax-42",
            "material:hash:abc",
            "boundary:pbc-x-open-y",
            "demag:periodic-airbox-schur",
            fd::FrequencyDomainPhaseConvention::exp_i_omega_t,
            1.0e9,
            2.0e9,
        },
        &key);

    check(status == fd::FrequencyDomainStatus::ok, "modal basis cache key builds");
    check(contains(key.value, "operator=operator:exchange-demag:v1"), "modal basis key includes operator signature");
    check(contains(key.value, "equilibrium=equilibrium:artifact:relax-42"), "modal basis key includes equilibrium signature");
    check(contains(key.value, "material=material:hash:abc"), "modal basis key includes material signature");
    check(contains(key.value, "boundary=boundary:pbc-x-open-y"), "modal basis key includes boundary signature");
    check(contains(key.value, "demag=demag:periodic-airbox-schur"), "modal basis key includes demag signature");
    check(contains(key.value, "phase=exp_plus_i_omega_t"), "modal basis key uses canonical plus phase token");
    check(contains(key.value, "frequency_window_hz=[1000000000,2000000000]"), "modal basis key includes frequency window");

    fd::ModalBasisCacheKey missing_demag_key{};
    check(
        fd::build_modal_basis_cache_key(
            fd::ModalBasisCacheKeyInput{
                "operator:exchange-demag:v1",
                "equilibrium:artifact:relax-42",
                "material:hash:abc",
                "boundary:pbc-x-open-y",
                "",
                fd::FrequencyDomainPhaseConvention::exp_i_omega_t,
                1.0e9,
                2.0e9,
            },
            &missing_demag_key) == fd::FrequencyDomainStatus::validation_error,
        "modal basis cache key rejects missing demag signature");
    check(
        contains(missing_demag_key.error_message, "demag"),
        "modal basis cache key missing-signature error names demag");
}

void modal_basis_completeness_certificate_gates_modal_response_use()
{
    fd::ModalBasisCompletenessCertificate certified{};
    certified.policy = fd::ModalBasisCompletenessPolicy::certified_count;
    certified.status = fd::ModalBasisCompletenessStatus::certified;
    certified.certification_method = fd::ModalBasisCompletenessMethod::contour_interval_count;
    certified.estimated_modes_in_window = 4;
    certified.certified_modes_in_window = 4;
    certified.returned_modes = 4;
    certified.accepted_modes_before_cap = 4;
    certified.result_truncated = false;
    certified.max_eigenmode_relative_residual = 1.0e-11;
    certified.max_allowed_eigenmode_relative_residual = 1.0e-8;

    fd::ModalBasisCompletenessDecision decision{};
    check(
        fd::modal_basis_completeness_allows_response(certified, &decision),
        "certified modal basis completeness allows modal response");
    check(!decision.additional_modes_may_exist, "certified modal basis says no additional modes may exist");
    check(contains(decision.reason, "certified"), "certified modal basis decision names certified status");

    fd::ModalBasisCompletenessCertificate best_effort = certified;
    best_effort.policy = fd::ModalBasisCompletenessPolicy::best_effort;
    best_effort.status = fd::ModalBasisCompletenessStatus::not_certified;
    best_effort.certification_method = fd::ModalBasisCompletenessMethod::none;
    check(
        !fd::modal_basis_completeness_allows_response(best_effort, &decision),
        "best-effort unverified modal basis does not allow production modal response");
    check(decision.additional_modes_may_exist, "best-effort modal basis reports possible missing modes");
    check(contains(decision.reason, "not_certified"), "best-effort modal basis rejection names status");

    fd::ModalBasisCompletenessCertificate truncated = certified;
    truncated.status = fd::ModalBasisCompletenessStatus::truncated_by_requested_count;
    truncated.result_truncated = true;
    truncated.returned_modes = 2;
    truncated.accepted_modes_before_cap = 4;
    check(
        !fd::modal_basis_completeness_allows_response(truncated, &decision),
        "truncated modal basis does not allow production modal response");
    check(decision.additional_modes_may_exist, "truncated modal basis reports possible missing modes");
    check(contains(decision.reason, "truncated"), "truncated modal basis rejection names truncation");
}

void accepted_equilibrium_builds_linearization_state_with_tangent_diagnostics()
{
    const double m0_x[] = {0.0, 1.0};
    const double m0_y[] = {0.0, 0.0};
    const double m0_z[] = {1.0, 0.0};
    const double h_eff_x[] = {0.0, 2.0};
    const double h_eff_y[] = {0.0, 0.0};
    const double h_eff_z[] = {2.0, 0.0};
    const double h_demag_x[] = {0.0, 0.25};
    const double h_demag_y[] = {0.0, 0.0};
    const double h_demag_z[] = {0.25, 0.0};
    const double phi0[] = {0.0, 0.0};
    const double tangent_lumped_mass[] = {2.0, 3.0};

    fd::EquilibriumArtifactDescriptor artifact{};
    artifact.equilibrium_id = "eq:accepted";
    artifact.mesh_snapshot_id = "mesh:v1";
    artifact.magnetic_mesh_id = "magmesh:v1";
    artifact.airbox_mesh_id = "airbox:v1";
    artifact.material_snapshot_id = "mat:v1";
    artifact.physics_snapshot_id = "physics:v1";
    artifact.boundary_snapshot_id = "bc:v1";
    artifact.producer_run_id = "run:equilibrium";
    artifact.content_sha256 = "sha256:equilibrium-v7";
    artifact.m0_unit = {m0_x, m0_y, m0_z, 2};
    artifact.h_eff0_a_per_m = {h_eff_x, h_eff_y, h_eff_z, 2};
    artifact.h_demag0_a_per_m = {h_demag_x, h_demag_y, h_demag_z, 2};
    artifact.phi0 = phi0;
    artifact.tangent_lumped_mass = tangent_lumped_mass;
    artifact.magnetic_node_count = 2;
    artifact.airbox_node_count = 2;
    artifact.tangent_lumped_mass_count = 2;
    artifact.accepted_for_linearization = true;
    artifact.acceptance = {
        "torque",
        "max_torque_apm",
        "A/m",
        0.25,
        0.5,
        "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"};
    artifact.demag_model = "poisson_airbox_dirichlet";

    fd::LinearizationBuildOptions options{};
    fd::LinearizationStateNative state{};
    fd::LinearizationDiagnostics diagnostics{};
    check(
        fd::build_linearization_state_from_equilibrium(
            artifact,
            options,
            state,
            diagnostics) == fd::FrequencyDomainStatus::ok,
        "accepted equilibrium artifact builds linearization state");
    check(state.node_count == 2, "linearization state preserves node count");
    check(state.tangent_frames.size() == 2, "linearization state builds per-node tangent frames");
    check(state.m0_xyz.size() == 6, "linearization state packs m0 xyz");
    check(state.h_eff0_xyz.size() == 6, "linearization state packs h_eff0 xyz");
    check(state.h_demag0_xyz.size() == 6, "linearization state packs h_demag0 xyz");
    check(state.phi0.size() == 2, "linearization state preserves airbox phi0");
    check(state.schema_version == "LinearizationState.v6", "linearization state preserves v6 schema");
    check(state.producer_run_id == "run:equilibrium", "linearization state preserves producer run id");
    check(state.equilibrium_id == "eq:accepted", "linearization state preserves equilibrium id");
    check(state.linearization_signature_hash.rfind("sha256:", 0) == 0 &&
              state.linearization_signature_hash.size() == 71,
          "linearization state emits a canonical SHA-256 identity");
    check(state.tangent_lumped_mass == std::vector<double>({2.0, 3.0}),
          "linearization state preserves FE lumped-mass weights");
    check(state.acceptance_criterion == "torque", "linearization state preserves acceptance criterion");
    check(state.acceptance_metric_kind == "max_torque_apm", "linearization state preserves acceptance metric");
    check(state.acceptance_unit == "A/m", "linearization state preserves acceptance unit");
    check(state.acceptance_metric_value == 0.25 && state.acceptance_threshold == 0.5,
          "linearization state preserves acceptance values");
    check(state.acceptance_certificate_sha256 == artifact.acceptance.certificate_sha256,
          "linearization state preserves acceptance certificate identity");
    check(diagnostics.static_demag_available, "linearization diagnostics report static demag availability");
    check(diagnostics.max_m0_norm_error <= options.m0_norm_tolerance, "linearization diagnostics bound m0 norm error");
    check(diagnostics.weighted_m0_cross_heff0_relative_l2 <= 1.0e-12,
          "linearization diagnostics publish the FE-weighted equilibrium torque norm");
    check(std::strlen(diagnostics.acceptance_certificate_sha256) > 0,
          "linearization diagnostics retain acceptance certificate identity");
    check(
        std::fabs(fd::dot3(state.tangent_frames[1].m, state.tangent_frames[1].e1)) < 1.0e-12,
        "linearization tangent frame e1 is orthogonal to m0");
    check(
        std::fabs(fd::dot3(state.tangent_frames[1].m, state.tangent_frames[1].e2)) < 1.0e-12,
        "linearization tangent frame e2 is orthogonal to m0");

    artifact.accepted_for_linearization = false;
    fd::LinearizationStateNative rejected_state{};
    fd::LinearizationDiagnostics rejected_diagnostics{};
    check(
        fd::build_linearization_state_from_equilibrium(
            artifact,
            options,
            rejected_state,
            rejected_diagnostics) == fd::FrequencyDomainStatus::validation_error,
        "unaccepted equilibrium artifact is rejected for linearization");
    check(
        contains(rejected_diagnostics.error_message, "accepted"),
        "unaccepted equilibrium rejection explains accepted artifact requirement");
}

void linearization_state_reports_v5_reject_reasons_and_signature_mismatches()
{
    const double m0_x[] = {0.0};
    const double m0_y[] = {0.0};
    const double m0_z[] = {1.0};
    const double h_parallel_x[] = {0.0};
    const double h_parallel_y[] = {0.0};
    const double h_parallel_z[] = {2.0};
    const double h_torque_x[] = {2.0};
    const double h_torque_y[] = {0.0};
    const double h_torque_z[] = {0.0};
    const double h_demag_x[] = {0.0};
    const double h_demag_y[] = {0.0};
    const double h_demag_z[] = {0.25};
    const double phi0[] = {0.0};
    const double tangent_lumped_mass[] = {2.0};

    fd::EquilibriumArtifactDescriptor artifact{};
    artifact.equilibrium_id = "eq:accepted";
    artifact.mesh_snapshot_id = "mesh:v1";
    artifact.magnetic_mesh_id = "magmesh:v1";
    artifact.airbox_mesh_id = "airbox:v1";
    artifact.material_snapshot_id = "mat:v1";
    artifact.physics_snapshot_id = "physics:v1";
    artifact.boundary_snapshot_id = "bc:v1";
    artifact.producer_run_id = "run:equilibrium";
    artifact.content_sha256 = "sha256:equilibrium-v7";
    artifact.m0_unit = {m0_x, m0_y, m0_z, 1};
    artifact.h_eff0_a_per_m = {h_parallel_x, h_parallel_y, h_parallel_z, 1};
    artifact.h_demag0_a_per_m = {h_demag_x, h_demag_y, h_demag_z, 1};
    artifact.phi0 = phi0;
    artifact.tangent_lumped_mass = tangent_lumped_mass;
    artifact.magnetic_node_count = 1;
    artifact.airbox_node_count = 1;
    artifact.tangent_lumped_mass_count = 1;
    artifact.accepted_for_linearization = true;
    artifact.acceptance = {
        "energy",
        "total_energy_plateau_range_j",
        "J",
        2.5e-19,
        1.0e-18,
        "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"};
    artifact.demag_model = "periodic_airbox_k0";

    fd::LinearizationBuildOptions options{};
    options.expected_mesh_snapshot_id = "mesh:v1";
    options.expected_material_snapshot_id = "mat:v1";
    options.expected_physics_snapshot_id = "physics:v1";
    options.expected_boundary_snapshot_id = "bc:v1";

    fd::LinearizationStateNative state{};
    fd::LinearizationDiagnostics diagnostics{};
    fd::EquilibriumArtifactDescriptor missing_lumped_mass = artifact;
    missing_lumped_mass.tangent_lumped_mass = nullptr;
    missing_lumped_mass.tangent_lumped_mass_count = 0;
    check(
        fd::build_linearization_state_from_equilibrium(
            missing_lumped_mass,
            options,
            state,
            diagnostics) == fd::FrequencyDomainStatus::validation_error,
        "linearization builder rejects a missing FE lumped mass");
    check(std::strcmp(
              diagnostics.reject_reason,
              "equilibrium_tangent_lumped_mass_missing") == 0,
          "missing FE lumped mass has a stable reject reason");

    const double invalid_tangent_lumped_mass[] = {0.0};
    fd::EquilibriumArtifactDescriptor invalid_lumped_mass = artifact;
    invalid_lumped_mass.tangent_lumped_mass = invalid_tangent_lumped_mass;
    check(
        fd::build_linearization_state_from_equilibrium(
            invalid_lumped_mass,
            options,
            state,
            diagnostics) == fd::FrequencyDomainStatus::validation_error,
        "linearization builder rejects a non-positive FE lumped mass");
    check(std::strcmp(
              diagnostics.reject_reason,
              "equilibrium_tangent_lumped_mass_invalid") == 0,
          "invalid FE lumped mass has a stable reject reason");

    const double nonunit_m0_z[] = {1.0 + 1.0e-6};
    fd::EquilibriumArtifactDescriptor nonunit_m0 = artifact;
    nonunit_m0.m0_unit = {m0_x, m0_y, nonunit_m0_z, 1};
    check(
        fd::build_linearization_state_from_equilibrium(
            nonunit_m0,
            options,
            state,
            diagnostics) == fd::FrequencyDomainStatus::validation_error,
        "linearization builder rejects non-unit m0 by default instead of silently renormalizing it");
    check(contains(diagnostics.error_message, "m0 norm"),
          "non-unit m0 rejection explains the representation-integrity failure");

    fd::EquilibriumArtifactDescriptor rejected_artifact = artifact;
    rejected_artifact.accepted_for_linearization = false;
    check(
        fd::build_linearization_state_from_equilibrium(
            rejected_artifact,
            options,
            state,
            diagnostics) == fd::FrequencyDomainStatus::validation_error,
        "linearization builder rejects unaccepted equilibrium artifact");
    check(
        std::strcmp(
            diagnostics.reject_reason,
            "equilibrium_artifact_not_accepted_for_linearization") == 0,
        "linearization builder reports exact unaccepted artifact reject reason");

    fd::EquilibriumArtifactDescriptor missing_certificate = artifact;
    missing_certificate.acceptance.certificate_sha256 = nullptr;
    check(
        fd::build_linearization_state_from_equilibrium(
            missing_certificate,
            options,
            state,
            diagnostics) == fd::FrequencyDomainStatus::validation_error,
        "linearization builder rejects a missing acceptance certificate");
    check(std::strcmp(
              diagnostics.reject_reason,
              "equilibrium_acceptance_certificate_missing") == 0,
          "missing certificate rejection has a stable reason");

    fd::EquilibriumArtifactDescriptor forged_certificate = artifact;
    forged_certificate.acceptance.certificate_sha256 = "sha256:forged";
    check(
        fd::build_linearization_state_from_equilibrium(
            forged_certificate,
            options,
            state,
            diagnostics) == fd::FrequencyDomainStatus::validation_error,
        "linearization builder rejects a forged acceptance certificate digest");
    check(std::strcmp(
              diagnostics.reject_reason,
              "equilibrium_acceptance_certificate_digest_invalid") == 0,
          "forged certificate rejection has a stable reason");

    fd::EquilibriumArtifactDescriptor nonfinite_certificate = artifact;
    nonfinite_certificate.acceptance.metric_value =
        std::numeric_limits<double>::infinity();
    check(
        fd::build_linearization_state_from_equilibrium(
            nonfinite_certificate,
            options,
            state,
            diagnostics) == fd::FrequencyDomainStatus::validation_error,
        "linearization builder rejects a non-finite acceptance metric");

    fd::EquilibriumArtifactDescriptor unsatisfied_certificate = artifact;
    unsatisfied_certificate.acceptance.metric_value = 2.0e-18;
    check(
        fd::build_linearization_state_from_equilibrium(
            unsatisfied_certificate,
            options,
            state,
            diagnostics) == fd::FrequencyDomainStatus::validation_error,
        "linearization builder rejects an unsatisfied acceptance threshold");
    check(std::strcmp(
              diagnostics.reject_reason,
              "equilibrium_acceptance_certificate_metric_invalid") == 0,
          "unsatisfied certificate rejection has a stable reason");

    fd::EquilibriumArtifactDescriptor negative_certificate = artifact;
    negative_certificate.acceptance.metric_value = -1.0e-19;
    check(
        fd::build_linearization_state_from_equilibrium(
            negative_certificate,
            options,
            state,
            diagnostics) == fd::FrequencyDomainStatus::validation_error,
        "linearization builder rejects a negative acceptance metric");
    check(std::strcmp(
              diagnostics.reject_reason,
              "equilibrium_acceptance_certificate_metric_invalid") == 0,
          "negative certificate rejection has a stable reason");

    fd::EquilibriumArtifactDescriptor incoherent_certificate = artifact;
    incoherent_certificate.acceptance.unit = "A/m";
    check(
        fd::build_linearization_state_from_equilibrium(
            incoherent_certificate,
            options,
            state,
            diagnostics) == fd::FrequencyDomainStatus::validation_error,
        "linearization builder rejects an incoherent criterion/metric/unit tuple");
    check(std::strcmp(
              diagnostics.reject_reason,
              "equilibrium_acceptance_certificate_incoherent") == 0,
          "incoherent certificate rejection has a stable reason");

    fd::LinearizationBuildOptions mesh_mismatch_options = options;
    mesh_mismatch_options.expected_mesh_snapshot_id = "mesh:v2";
    check(
        fd::build_linearization_state_from_equilibrium(
            artifact,
            mesh_mismatch_options,
            state,
            diagnostics) == fd::FrequencyDomainStatus::validation_error,
        "linearization builder rejects mesh signature mismatch");
    check(
        std::strcmp(diagnostics.reject_reason, "equilibrium_mesh_hash_mismatch") == 0,
        "linearization builder reports exact mesh mismatch reject reason");

    fd::LinearizationBuildOptions material_mismatch_options = options;
    material_mismatch_options.expected_material_snapshot_id = "mat:v2";
    check(
        fd::build_linearization_state_from_equilibrium(
            artifact,
            material_mismatch_options,
            state,
            diagnostics) == fd::FrequencyDomainStatus::validation_error,
        "linearization builder rejects material signature mismatch");
    check(
        std::strcmp(diagnostics.reject_reason, "equilibrium_material_hash_mismatch") == 0,
        "linearization builder reports exact material mismatch reject reason");

    fd::LinearizationBuildOptions physics_mismatch_options = options;
    physics_mismatch_options.expected_physics_snapshot_id = "physics:v2";
    check(
        fd::build_linearization_state_from_equilibrium(
            artifact,
            physics_mismatch_options,
            state,
            diagnostics) == fd::FrequencyDomainStatus::validation_error,
        "linearization builder rejects physics signature mismatch");
    check(
        std::strcmp(diagnostics.reject_reason, "equilibrium_physics_hash_mismatch") == 0,
        "linearization builder reports exact physics mismatch reject reason");

    fd::LinearizationBuildOptions boundary_mismatch_options = options;
    boundary_mismatch_options.expected_boundary_snapshot_id = "bc:v2";
    check(
        fd::build_linearization_state_from_equilibrium(
            artifact,
            boundary_mismatch_options,
            state,
            diagnostics) == fd::FrequencyDomainStatus::validation_error,
        "linearization builder rejects boundary signature mismatch");
    check(
        std::strcmp(diagnostics.reject_reason, "equilibrium_boundary_hash_mismatch") == 0,
        "linearization builder reports exact boundary mismatch reject reason");

    fd::LinearizationBuildOptions equilibrium_mismatch_options = options;
    equilibrium_mismatch_options.expected_equilibrium_id = "eq:other";
    check(
        fd::build_linearization_state_from_equilibrium(
            artifact,
            equilibrium_mismatch_options,
            state,
            diagnostics) == fd::FrequencyDomainStatus::validation_error,
        "linearization builder rejects equilibrium signature mismatch");
    check(
        std::strcmp(diagnostics.reject_reason, "equilibrium_id_mismatch") == 0,
        "linearization builder reports exact equilibrium mismatch reject reason");

    fd::EquilibriumArtifactDescriptor missing_static_demag_artifact = artifact;
    missing_static_demag_artifact.h_demag0_a_per_m = {};
    check(
        fd::build_linearization_state_from_equilibrium(
            missing_static_demag_artifact,
            options,
            state,
            diagnostics) == fd::FrequencyDomainStatus::validation_error,
        "linearization builder rejects missing static demag when demag is enabled");
    check(
        std::strcmp(
            diagnostics.reject_reason,
            "equilibrium_static_demag_required_but_missing") == 0,
        "linearization builder reports exact static demag reject reason");

    fd::EquilibriumArtifactDescriptor torque_artifact = artifact;
    torque_artifact.h_eff0_a_per_m = {h_torque_x, h_torque_y, h_torque_z, 1};
    check(
        fd::build_linearization_state_from_equilibrium(
            torque_artifact,
            options,
            state,
            diagnostics) == fd::FrequencyDomainStatus::ok,
        "relative torque diagnostic must not reject certified equilibrium");
    check(
        diagnostics.max_m0_cross_heff0_relative > 1.0e-6,
        "fixture must exercise the removed hidden gate");
    check(std::strlen(diagnostics.acceptance_certificate_sha256) > 0,
          "native diagnostics retain certificate identity");

    fd::EquilibriumArtifactDescriptor legacy_artifact = artifact;
    legacy_artifact.schema_version = "equilibrium_artifact.v5";
    check(
        fd::build_linearization_state_from_equilibrium(
            legacy_artifact,
            options,
            state,
            diagnostics) == fd::FrequencyDomainStatus::validation_error,
        "linearization builder rejects legacy equilibrium artifact without fabricating v7 state");
    check(
        std::strcmp(diagnostics.reject_reason, "equilibrium_artifact_schema_not_v7") == 0,
        "legacy equilibrium rejection names v7 contract");

    fd::EquilibriumArtifactDescriptor missing_provenance = artifact;
    missing_provenance.content_sha256 = nullptr;
    check(
        fd::build_linearization_state_from_equilibrium(
            missing_provenance,
            options,
            state,
            diagnostics) == fd::FrequencyDomainStatus::validation_error,
        "linearization builder rejects a v7 artifact without content provenance");
    check(
        std::strcmp(diagnostics.reject_reason, "equilibrium_artifact_provenance_missing") == 0,
        "missing equilibrium provenance names the v7 requirement");

    fd::EquilibriumArtifactDescriptor missing_phi = artifact;
    missing_phi.phi0 = nullptr;
    check(
        fd::build_linearization_state_from_equilibrium(
            missing_phi,
            options,
            state,
            diagnostics) == fd::FrequencyDomainStatus::validation_error,
        "linearization builder rejects airbox demag artifact without phi0");
    check(
        std::strcmp(diagnostics.reject_reason, "equilibrium_phi0_required_but_missing") == 0,
        "missing phi0 rejection names airbox requirement");
}

void symmetric_mesh_certificate_accepts_bijective_periodic_pairs_and_rejects_duplicates()
{
    const double magnetic_source_xyz[] = {0.0, 0.0, 0.0};
    const double magnetic_destination_xyz[] = {1.0e-6, 0.0, 0.0};
    const std::uint32_t magnetic_source_materials[] = {7};
    const std::uint32_t magnetic_destination_materials[] = {7};
    const std::uint32_t magnetic_source_regions[] = {3};
    const std::uint32_t magnetic_destination_regions[] = {3};
    const double airbox_source_xyz[] = {0.0, 0.5e-6, 0.0};
    const double airbox_destination_xyz[] = {1.0e-6, 0.5e-6, 0.0};

    fd::TangentFrameNode frames[2]{};
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 2, frames, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "mesh symmetry certificate test builds tangent frames");

    fd::PeriodicNodePair magnetic_pair{};
    magnetic_pair.source_node = 0;
    magnetic_pair.destination_node = 0;
    fd::PeriodicNodePair airbox_pair{};
    airbox_pair.source_node = 0;
    airbox_pair.destination_node = 0;

    fd::MeshSymmetryCertificateRequest request{};
    request.magnetic_source_xyz = magnetic_source_xyz;
    request.magnetic_destination_xyz = magnetic_destination_xyz;
    request.magnetic_source_material_ids = magnetic_source_materials;
    request.magnetic_destination_material_ids = magnetic_destination_materials;
    request.magnetic_source_region_ids = magnetic_source_regions;
    request.magnetic_destination_region_ids = magnetic_destination_regions;
    request.magnetic_source_frame_nodes = frames;
    request.magnetic_destination_frame_nodes = frames + 1;
    request.magnetic_source_node_count = 1;
    request.magnetic_destination_node_count = 1;
    request.magnetic_pairs = &magnetic_pair;
    request.magnetic_pair_count = 1;
    request.airbox_source_xyz = airbox_source_xyz;
    request.airbox_destination_xyz = airbox_destination_xyz;
    request.airbox_source_node_count = 1;
    request.airbox_destination_node_count = 1;
    request.airbox_pairs = &airbox_pair;
    request.airbox_pair_count = 1;
    request.translation_m[0] = 1.0e-6;
    request.translation_tolerance_m = 1.0e-12;
    request.frame_transport_tolerance = 1.0e-12;

    fd::MeshSymmetryCertificate certificate{};
    check(
        fd::build_mesh_symmetry_certificate(request, certificate) ==
            fd::FrequencyDomainStatus::ok,
        "matched periodic magnetic and airbox meshes build symmetry certificate");
    check(certificate.accepted, "matched periodic mesh certificate is accepted");
    check(certificate.pair_count == 1, "mesh symmetry certificate records magnetic pair count");
    check(certificate.airbox_pair_count == 1, "mesh symmetry certificate records airbox pair count");
    check(
        certificate.max_translation_residual_m <= request.translation_tolerance_m,
        "mesh symmetry certificate bounds translation residual");
    check(
        certificate.max_frame_transport_error <= request.frame_transport_tolerance,
        "mesh symmetry certificate bounds frame transport error");

    fd::PeriodicNodePair duplicate_pairs[] = {
        {0, 0},
        {1, 0},
    };
    double duplicate_source_xyz[] = {
        0.0, 0.0, 0.0,
        0.0, 0.25e-6, 0.0,
    };
    request.magnetic_source_xyz = duplicate_source_xyz;
    request.magnetic_source_node_count = 2;
    request.magnetic_pairs = duplicate_pairs;
    request.magnetic_pair_count = 2;
    fd::MeshSymmetryCertificate rejected{};
    check(
        fd::build_mesh_symmetry_certificate(request, rejected) ==
            fd::FrequencyDomainStatus::validation_error,
        "mesh symmetry certificate rejects duplicate destination nodes");
    check(!rejected.accepted, "duplicate periodic mesh certificate is not accepted");
    check(
        contains(rejected.rejection_reason, "duplicate"),
        "duplicate periodic mesh rejection names duplicate node");
}

void symmetric_mesh_certificate_records_nonidentity_tangent_frame_transfer()
{
    const double magnetic_source_xyz[] = {0.0, 0.0, 0.0};
    const double magnetic_destination_xyz[] = {1.0e-6, 0.0, 0.0};
    const std::uint32_t magnetic_source_materials[] = {7};
    const std::uint32_t magnetic_destination_materials[] = {7};
    const std::uint32_t magnetic_source_regions[] = {3};
    const std::uint32_t magnetic_destination_regions[] = {3};

    fd::TangentFrameNode source_frame{};
    source_frame.m[0] = 0.0;
    source_frame.m[1] = 0.0;
    source_frame.m[2] = 1.0;
    source_frame.e1[0] = 1.0;
    source_frame.e1[1] = 0.0;
    source_frame.e1[2] = 0.0;
    source_frame.e2[0] = 0.0;
    source_frame.e2[1] = 1.0;
    source_frame.e2[2] = 0.0;

    fd::TangentFrameNode destination_frame{};
    destination_frame.m[0] = 0.0;
    destination_frame.m[1] = 0.0;
    destination_frame.m[2] = 1.0;
    destination_frame.e1[0] = 0.0;
    destination_frame.e1[1] = 1.0;
    destination_frame.e1[2] = 0.0;
    destination_frame.e2[0] = -1.0;
    destination_frame.e2[1] = 0.0;
    destination_frame.e2[2] = 0.0;

    fd::PeriodicNodePair magnetic_pair{};
    magnetic_pair.source_node = 0;
    magnetic_pair.destination_node = 0;

    fd::MeshSymmetryCertificateRequest request{};
    request.magnetic_source_xyz = magnetic_source_xyz;
    request.magnetic_destination_xyz = magnetic_destination_xyz;
    request.magnetic_source_material_ids = magnetic_source_materials;
    request.magnetic_destination_material_ids = magnetic_destination_materials;
    request.magnetic_source_region_ids = magnetic_source_regions;
    request.magnetic_destination_region_ids = magnetic_destination_regions;
    request.magnetic_source_frame_nodes = &source_frame;
    request.magnetic_destination_frame_nodes = &destination_frame;
    request.magnetic_source_node_count = 1;
    request.magnetic_destination_node_count = 1;
    request.magnetic_pairs = &magnetic_pair;
    request.magnetic_pair_count = 1;
    request.translation_m[0] = 1.0e-6;
    request.translation_tolerance_m = 1.0e-12;
    request.frame_transport_tolerance = 1.0e-12;

    fd::MeshSymmetryCertificate certificate{};
    check(
        fd::build_mesh_symmetry_certificate(request, certificate) ==
            fd::FrequencyDomainStatus::ok,
        "mesh symmetry certificate accepts nonidentity tangent-frame transfer");
    check(certificate.accepted, "nonidentity tangent transfer certificate is accepted");
    check(
        certificate.tangent_frame_transfer_available,
        "nonidentity tangent transfer certificate records transfer availability");
    check(
        certificate.tangent_frame_transfer_blocks_row_major_2x2.size() == 4,
        "nonidentity tangent transfer certificate stores one 2x2 transfer block");
    check(
        std::abs(certificate.tangent_frame_transfer_blocks_row_major_2x2[0] - 0.0) < 1.0e-12,
        "tangent transfer block row0 col0");
    check(
        std::abs(certificate.tangent_frame_transfer_blocks_row_major_2x2[1] - 1.0) < 1.0e-12,
        "tangent transfer block row0 col1");
    check(
        std::abs(certificate.tangent_frame_transfer_blocks_row_major_2x2[2] + 1.0) < 1.0e-12,
        "tangent transfer block row1 col0");
    check(
        std::abs(certificate.tangent_frame_transfer_blocks_row_major_2x2[3] - 0.0) < 1.0e-12,
        "tangent transfer block row1 col1");
}

void symmetric_mesh_certificate_rejects_m0_seam_mismatch()
{
    const double magnetic_source_xyz[] = {0.0, 0.0, 0.0};
    const double magnetic_destination_xyz[] = {1.0e-6, 0.0, 0.0};
    const std::uint32_t magnetic_source_materials[] = {7};
    const std::uint32_t magnetic_destination_materials[] = {7};
    const std::uint32_t magnetic_source_regions[] = {3};
    const std::uint32_t magnetic_destination_regions[] = {3};

    fd::TangentFrameNode source_frame{};
    source_frame.m[0] = 0.0;
    source_frame.m[1] = 0.0;
    source_frame.m[2] = 1.0;
    source_frame.e1[0] = 1.0;
    source_frame.e1[1] = 0.0;
    source_frame.e1[2] = 0.0;
    source_frame.e2[0] = 0.0;
    source_frame.e2[1] = 1.0;
    source_frame.e2[2] = 0.0;

    fd::TangentFrameNode destination_frame{};
    destination_frame.m[0] = 0.0;
    destination_frame.m[1] = 1.0;
    destination_frame.m[2] = 0.0;
    destination_frame.e1[0] = 1.0;
    destination_frame.e1[1] = 0.0;
    destination_frame.e1[2] = 0.0;
    destination_frame.e2[0] = 0.0;
    destination_frame.e2[1] = 0.0;
    destination_frame.e2[2] = -1.0;

    fd::PeriodicNodePair magnetic_pair{};
    magnetic_pair.source_node = 0;
    magnetic_pair.destination_node = 0;

    fd::MeshSymmetryCertificateRequest request{};
    request.magnetic_source_xyz = magnetic_source_xyz;
    request.magnetic_destination_xyz = magnetic_destination_xyz;
    request.magnetic_source_material_ids = magnetic_source_materials;
    request.magnetic_destination_material_ids = magnetic_destination_materials;
    request.magnetic_source_region_ids = magnetic_source_regions;
    request.magnetic_destination_region_ids = magnetic_destination_regions;
    request.magnetic_source_frame_nodes = &source_frame;
    request.magnetic_destination_frame_nodes = &destination_frame;
    request.magnetic_source_node_count = 1;
    request.magnetic_destination_node_count = 1;
    request.magnetic_pairs = &magnetic_pair;
    request.magnetic_pair_count = 1;
    request.translation_m[0] = 1.0e-6;
    request.translation_tolerance_m = 1.0e-12;
    request.frame_transport_tolerance = 1.0e-12;

    fd::MeshSymmetryCertificate certificate{};
    check(
        fd::build_mesh_symmetry_certificate(request, certificate) ==
            fd::FrequencyDomainStatus::validation_error,
        "mesh symmetry certificate rejects m0 seam mismatch");
    check(!certificate.accepted, "m0 seam mismatch certificate is not accepted");
    check(
        certificate.max_m0_pair_mismatch > request.m0_pair_tolerance,
        "m0 seam mismatch certificate records mismatch magnitude");
    check(
        std::strcmp(certificate.rejection_reason, "periodic_m0_seam_mismatch") == 0,
        "m0 seam mismatch certificate reports exact rejection reason");
}

void symmetric_mesh_certificate_checks_static_demag_seam_and_gauge_policy()
{
    const double magnetic_source_xyz[] = {0.0, 0.0, 0.0};
    const double magnetic_destination_xyz[] = {1.0e-6, 0.0, 0.0};
    const std::uint32_t magnetic_source_materials[] = {7};
    const std::uint32_t magnetic_destination_materials[] = {7};
    const std::uint32_t magnetic_source_regions[] = {3};
    const std::uint32_t magnetic_destination_regions[] = {3};
    const double h_demag_source[] = {1.0, 2.0, 3.0};
    const double h_demag_destination[] = {1.0, 2.0, 3.0};

    fd::TangentFrameNode frames[2]{};
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 2, frames, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "static demag seam certificate test builds tangent frames");

    fd::PeriodicNodePair magnetic_pair{};
    magnetic_pair.source_node = 0;
    magnetic_pair.destination_node = 0;

    fd::MeshSymmetryCertificateRequest request{};
    request.magnetic_source_xyz = magnetic_source_xyz;
    request.magnetic_destination_xyz = magnetic_destination_xyz;
    request.magnetic_source_material_ids = magnetic_source_materials;
    request.magnetic_destination_material_ids = magnetic_destination_materials;
    request.magnetic_source_region_ids = magnetic_source_regions;
    request.magnetic_destination_region_ids = magnetic_destination_regions;
    request.magnetic_source_frame_nodes = frames;
    request.magnetic_destination_frame_nodes = frames + 1;
    request.magnetic_source_node_count = 1;
    request.magnetic_destination_node_count = 1;
    request.magnetic_pairs = &magnetic_pair;
    request.magnetic_pair_count = 1;
    request.translation_m[0] = 1.0e-6;
    request.translation_tolerance_m = 1.0e-12;
    request.frame_transport_tolerance = 1.0e-12;
    request.static_demag_source_a_per_m = h_demag_source;
    request.static_demag_destination_a_per_m = h_demag_destination;
    request.require_static_demag_pair_consistency = true;
    request.static_demag_pair_tolerance_a_per_m = 1.0e-9;
    request.require_poisson_gauge_policy = true;
    request.poisson_gauge_policy = fd::MeshSymmetryPoissonGaugePolicy::mean_zero;

    fd::MeshSymmetryCertificate accepted{};
    check(
        fd::build_mesh_symmetry_certificate(request, accepted) ==
            fd::FrequencyDomainStatus::ok,
        "mesh symmetry certificate accepts matching static demag seam and explicit gauge policy");
    check(accepted.accepted, "static demag seam certificate is accepted");
    check(
        accepted.static_demag_pair_consistency_available,
        "static demag seam certificate records static demag availability");
    check(
        accepted.max_h_demag0_pair_mismatch_a_per_m <=
            request.static_demag_pair_tolerance_a_per_m,
        "static demag seam certificate bounds H_demag0 mismatch");
    check(
        accepted.poisson_gauge_policy_explicit,
        "static demag seam certificate records explicit Poisson gauge policy");
    check(
        accepted.poisson_gauge_policy == fd::MeshSymmetryPoissonGaugePolicy::mean_zero,
        "static demag seam certificate records mean-zero Poisson gauge policy");

    const double mismatched_h_demag_destination[] = {1.0, 2.0, 3.01};
    fd::MeshSymmetryCertificate demag_rejected{};
    request.static_demag_destination_a_per_m = mismatched_h_demag_destination;
    check(
        fd::build_mesh_symmetry_certificate(request, demag_rejected) ==
            fd::FrequencyDomainStatus::validation_error,
        "mesh symmetry certificate rejects static demag seam mismatch");
    check(
        demag_rejected.max_h_demag0_pair_mismatch_a_per_m >
            request.static_demag_pair_tolerance_a_per_m,
        "static demag seam reject records mismatch magnitude");
    check(
        std::strcmp(
            demag_rejected.rejection_reason,
            "periodic_static_demag_seam_mismatch") == 0,
        "static demag seam reject reports exact reason");

    fd::MeshSymmetryCertificate gauge_rejected{};
    request.static_demag_destination_a_per_m = h_demag_destination;
    request.poisson_gauge_policy = fd::MeshSymmetryPoissonGaugePolicy::unspecified;
    check(
        fd::build_mesh_symmetry_certificate(request, gauge_rejected) ==
            fd::FrequencyDomainStatus::validation_error,
        "mesh symmetry certificate rejects missing required Poisson gauge policy");
    check(
        std::strcmp(
            gauge_rejected.rejection_reason,
            "periodic_poisson_gauge_policy_missing") == 0,
        "missing Poisson gauge policy reject reports exact reason");
}

void symmetric_mesh_certificate_records_stable_pair_map_fingerprints_and_schema()
{
    const double magnetic_source_xyz[] = {
        0.0, 0.0, 0.0,
        0.0, 0.0, 0.0,
    };
    const double magnetic_destination_xyz[] = {
        1.0e-6, 0.0, 0.0,
        1.0e-6, 0.0, 0.0,
    };
    const std::uint32_t magnetic_source_materials[] = {7, 7};
    const std::uint32_t magnetic_destination_materials[] = {7, 7};
    const std::uint32_t magnetic_source_regions[] = {3, 3};
    const std::uint32_t magnetic_destination_regions[] = {3, 3};

    fd::TangentFrameNode frames[4]{};
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 4, frames, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "pair fingerprint certificate test builds tangent frames");

    const double airbox_source_xyz[] = {0.0, 0.0, 0.0};
    const double airbox_destination_xyz[] = {1.0e-6, 0.0, 0.0};
    fd::PeriodicNodePair airbox_pair{};
    airbox_pair.source_node = 0;
    airbox_pair.destination_node = 0;

    fd::PeriodicNodePair canonical_pairs[] = {{0, 0}, {1, 1}};
    fd::MeshSymmetryCertificateRequest request{};
    request.magnetic_source_xyz = magnetic_source_xyz;
    request.magnetic_destination_xyz = magnetic_destination_xyz;
    request.magnetic_source_material_ids = magnetic_source_materials;
    request.magnetic_destination_material_ids = magnetic_destination_materials;
    request.magnetic_source_region_ids = magnetic_source_regions;
    request.magnetic_destination_region_ids = magnetic_destination_regions;
    request.magnetic_source_frame_nodes = frames;
    request.magnetic_destination_frame_nodes = frames + 2;
    request.magnetic_source_node_count = 2;
    request.magnetic_destination_node_count = 2;
    request.magnetic_pairs = canonical_pairs;
    request.magnetic_pair_count = 2;
    request.airbox_source_xyz = airbox_source_xyz;
    request.airbox_destination_xyz = airbox_destination_xyz;
    request.airbox_source_node_count = 1;
    request.airbox_destination_node_count = 1;
    request.airbox_pairs = &airbox_pair;
    request.airbox_pair_count = 1;
    request.translation_m[0] = 1.0e-6;
    request.translation_tolerance_m = 1.0e-12;
    request.frame_transport_tolerance = 1.0e-12;

    fd::MeshSymmetryCertificate first{};
    check(
        fd::build_mesh_symmetry_certificate(request, first) == fd::FrequencyDomainStatus::ok,
        "mesh symmetry certificate accepts fingerprint fixture");
    check(
        std::strcmp(first.schema_version, "periodic_mesh_certificate.v6") == 0,
        "mesh symmetry certificate records v6 schema version");
    check(
        std::strncmp(first.certificate_id, "periodic_mesh_certificate.v6:", 29) == 0,
        "mesh symmetry certificate materializes a v6 certificate id");
    check(
        std::strncmp(first.content_sha256, "sha256:", 7) == 0,
        "mesh symmetry certificate materializes a content hash");
    check(
        first.magnetic_pair_map_fingerprint_available,
        "mesh symmetry certificate records magnetic pair-map fingerprint availability");
    check(
        first.airbox_pair_map_fingerprint_available,
        "mesh symmetry certificate records airbox pair-map fingerprint availability");
    check(
        std::strncmp(first.magnetic_pair_map_fingerprint, "fnv1a64:", 8) == 0,
        "mesh symmetry magnetic pair-map fingerprint names its algorithm");
    check(
        std::strncmp(first.airbox_pair_map_fingerprint, "fnv1a64:", 8) == 0,
        "mesh symmetry airbox pair-map fingerprint names its algorithm");
    check(
        first.magnetic_pair_map_sha256_available,
        "mesh symmetry certificate records magnetic pair-map sha256 availability");
    check(
        first.airbox_pair_map_sha256_available,
        "mesh symmetry certificate records airbox pair-map sha256 availability");
    check(
        std::strncmp(first.magnetic_pair_map_sha256, "sha256:", 7) == 0,
        "mesh symmetry magnetic pair-map sha256 names its algorithm");
    check(
        std::strlen(first.magnetic_pair_map_sha256) == 71,
        "mesh symmetry magnetic pair-map sha256 has a full 64-hex digest");
    check(
        std::strncmp(first.airbox_pair_map_sha256, "sha256:", 7) == 0,
        "mesh symmetry airbox pair-map sha256 names its algorithm");

    fd::MeshSymmetryCertificate second{};
    check(
        fd::build_mesh_symmetry_certificate(request, second) == fd::FrequencyDomainStatus::ok,
        "mesh symmetry certificate rebuilds fingerprint fixture");
    check(
        std::strcmp(first.magnetic_pair_map_fingerprint, second.magnetic_pair_map_fingerprint) == 0,
        "mesh symmetry magnetic pair-map fingerprint is stable across identical builds");
    check(
        std::strcmp(first.magnetic_pair_map_sha256, second.magnetic_pair_map_sha256) == 0,
        "mesh symmetry magnetic pair-map sha256 is stable across identical builds");

    fd::PeriodicNodePair reordered_pairs[] = {{1, 1}, {0, 0}};
    request.magnetic_pairs = reordered_pairs;
    fd::MeshSymmetryCertificate reordered{};
    check(
        fd::build_mesh_symmetry_certificate(request, reordered) == fd::FrequencyDomainStatus::ok,
        "mesh symmetry certificate accepts reordered pair map fixture");
    check(
        std::strcmp(first.magnetic_pair_map_fingerprint, reordered.magnetic_pair_map_fingerprint) == 0,
        "mesh symmetry magnetic pair-map fingerprint is independent of input pair order");
    check(
        std::strcmp(first.magnetic_pair_map_sha256, reordered.magnetic_pair_map_sha256) == 0,
        "mesh symmetry magnetic pair-map sha256 is independent of input pair order");

    fd::PeriodicNodePair swapped_pairs[] = {{0, 1}, {1, 0}};
    request.magnetic_pairs = swapped_pairs;
    fd::MeshSymmetryCertificate swapped{};
    check(
        fd::build_mesh_symmetry_certificate(request, swapped) == fd::FrequencyDomainStatus::ok,
        "mesh symmetry certificate accepts distinct pair map fixture");
    check(
        std::strcmp(first.magnetic_pair_map_fingerprint, swapped.magnetic_pair_map_fingerprint) != 0,
        "mesh symmetry magnetic pair-map fingerprint changes when mapping changes");
    check(
        std::strcmp(first.magnetic_pair_map_sha256, swapped.magnetic_pair_map_sha256) != 0,
        "mesh symmetry magnetic pair-map sha256 changes when mapping changes");
    check(
        std::strcmp(first.certificate_id, swapped.certificate_id) != 0,
        "mesh symmetry certificate id changes when mesh mapping changes");

    request.schema_version = "periodic_mesh_certificate.v5";
    fd::MeshSymmetryCertificate legacy{};
    check(
        fd::build_mesh_symmetry_certificate(request, legacy) == fd::FrequencyDomainStatus::validation_error,
        "mesh symmetry builder rejects legacy certificates instead of fabricating v6 identity");
    check(
        std::strcmp(legacy.rejection_reason, "periodic_mesh_certificate_schema_not_v6") == 0,
        "legacy mesh certificate rejection names v6 contract");
}

void symmetric_mesh_certificate_verifies_canonical_map_binding_before_native_assembly()
{
    const fd::PeriodicNodePair mesh_magnetic_pairs[] = {{0, 0}, {1, 1}};
    const fd::PeriodicNodePair payload_magnetic_pairs[] = {{1, 1}, {0, 0}};
    const fd::PeriodicNodePair mesh_airbox_pairs[] = {{0, 0}};
    const fd::PeriodicNodePair payload_airbox_pairs[] = {{0, 0}};
    const std::uint32_t magnetic_source_regions[] = {7, 8};
    const std::uint32_t magnetic_destination_regions[] = {7, 8};
    const std::uint32_t airbox_source_regions[] = {100};
    const std::uint32_t airbox_destination_regions[] = {100};

    fd::MeshSymmetryCertificateMapBindingRequest request{};
    request.mesh_magnetic = {
        mesh_magnetic_pairs,
        2,
        2,
        2,
        magnetic_source_regions,
        magnetic_destination_regions,
    };
    request.payload_magnetic = {
        payload_magnetic_pairs,
        2,
        2,
        2,
        nullptr,
        nullptr,
    };
    request.mesh_airbox = {
        mesh_airbox_pairs,
        1,
        1,
        1,
        airbox_source_regions,
        airbox_destination_regions,
    };
    request.payload_airbox = {
        payload_airbox_pairs,
        1,
        1,
        1,
        nullptr,
        nullptr,
    };
    request.mesh_magnetic_part_identity = "magnetic:film:mesh-v1";
    request.payload_magnetic_part_identity = "magnetic:film:mesh-v1";
    request.mesh_airbox_part_identity = "airbox:poisson:mesh-v1";
    request.payload_airbox_part_identity = "airbox:poisson:mesh-v1";

    fd::MeshSymmetryCertificateMapBinding missing_digest{};
    check(
        fd::verify_mesh_symmetry_certificate_map_binding(request, missing_digest) ==
            fd::FrequencyDomainStatus::validation_error,
        "map binding rejects a payload without a supplied digest");
    check(
        !missing_digest.accepted,
        "map binding remains fail-closed when the digest is absent");
    check(
        std::strcmp(
            missing_digest.rejection_reason,
            "periodic_mesh_map_binding_digest_missing") == 0,
        "map binding reports the stable missing-digest reason");
    check(
        std::strncmp(missing_digest.canonical_preimage_sha256, "sha256:", 7) == 0,
        "map binding exposes the canonical preimage digest for diagnostics");

    fd::MeshSymmetryCertificateMapBinding missing_markers{};
    fd::MeshSymmetryCertificateMapBindingRequest markerless_request = request;
    markerless_request.mesh_magnetic.source_region_ids = nullptr;
    check(
        fd::verify_mesh_symmetry_certificate_map_binding(markerless_request, missing_markers) ==
            fd::FrequencyDomainStatus::validation_error,
        "map binding rejects authoritative mesh input without region markers");
    check(
        std::strcmp(
            missing_markers.rejection_reason,
            "periodic_mesh_map_binding_region_markers_missing") == 0,
        "map binding reports missing authoritative region markers");

    request.payload_map_binding_digest = missing_digest.canonical_preimage_sha256;
    fd::MeshSymmetryCertificateMapBinding accepted{};
    check(
        fd::verify_mesh_symmetry_certificate_map_binding(request, accepted) ==
            fd::FrequencyDomainStatus::ok,
        "map binding accepts an identical canonical mesh/payload map");
    check(accepted.accepted, "accepted map binding is explicitly marked accepted");
    check(accepted.magnetic_pair_count == 2, "map binding records magnetic map count");
    check(accepted.airbox_pair_count == 1, "map binding records airbox map count");
    check(
        std::strcmp(
            accepted.canonical_preimage_sha256,
            missing_digest.canonical_preimage_sha256) == 0,
        "map binding digest is stable across repeated verification");

    char stale_digest[96] = "sha256:0000000000000000000000000000000000000000000000000000000000000000";
    request.payload_map_binding_digest = stale_digest;
    fd::MeshSymmetryCertificateMapBinding digest_rejected{};
    check(
        fd::verify_mesh_symmetry_certificate_map_binding(request, digest_rejected) ==
            fd::FrequencyDomainStatus::validation_error,
        "map binding rejects a well-formed but stale digest");
    check(
        std::strcmp(
            digest_rejected.rejection_reason,
            "periodic_mesh_map_binding_digest_mismatch") == 0,
        "map binding reports the stable digest-mismatch reason");
    request.payload_map_binding_digest = missing_digest.canonical_preimage_sha256;

    const fd::PeriodicNodePair tampered_magnetic_pairs[] = {{1, 0}, {0, 1}};
    request.payload_magnetic.pairs = tampered_magnetic_pairs;
    fd::MeshSymmetryCertificateMapBinding map_rejected{};
    check(
        fd::verify_mesh_symmetry_certificate_map_binding(request, map_rejected) ==
            fd::FrequencyDomainStatus::validation_error,
        "map binding rejects a payload map that differs from the mesh map");
    check(
        std::strcmp(
            map_rejected.rejection_reason,
            "periodic_mesh_map_binding_map_mismatch") == 0,
        "map binding reports the stable map-mismatch reason");

    request.payload_magnetic.pairs = payload_magnetic_pairs;
    request.payload_airbox_part_identity = "airbox:poisson:stale-v0";
    fd::MeshSymmetryCertificateMapBinding identity_rejected{};
    check(
        fd::verify_mesh_symmetry_certificate_map_binding(request, identity_rejected) ==
            fd::FrequencyDomainStatus::validation_error,
        "map binding rejects stale airbox part identity");
    check(
        std::strcmp(
            identity_rejected.rejection_reason,
            "periodic_mesh_map_binding_airbox_part_identity_mismatch") == 0,
        "map binding reports the stable airbox identity reason");

    request.payload_airbox_part_identity = "airbox:poisson:mesh-v1";
    const fd::PeriodicNodePair duplicate_airbox_pairs[] = {{0, 0}, {0, 0}};
    request.payload_airbox.pairs = duplicate_airbox_pairs;
    request.payload_airbox.pair_count = 2;
    request.payload_airbox.source_node_count = 2;
    request.payload_airbox.destination_node_count = 2;
    fd::MeshSymmetryCertificateMapBinding duplicate_rejected{};
    check(
        fd::verify_mesh_symmetry_certificate_map_binding(request, duplicate_rejected) ==
            fd::FrequencyDomainStatus::validation_error,
        "map binding rejects duplicate payload nodes before digest comparison");
    check(
        std::strcmp(
            duplicate_rejected.rejection_reason,
            "periodic_mesh_map_binding_duplicate_node") == 0,
        "map binding reports the stable duplicate-node reason");

    request.payload_airbox.pairs = payload_airbox_pairs;
    request.payload_airbox.pair_count = 1;
    request.payload_airbox.source_node_count = 1;
    request.payload_airbox.destination_node_count = 1;
    const fd::PeriodicNodePair out_of_range_pairs[] = {{2, 0}, {0, 1}};
    request.payload_magnetic.pairs = out_of_range_pairs;
    fd::MeshSymmetryCertificateMapBinding range_rejected{};
    check(
        fd::verify_mesh_symmetry_certificate_map_binding(request, range_rejected) ==
            fd::FrequencyDomainStatus::validation_error,
        "map binding rejects out-of-range payload nodes before digest comparison");
    check(
        std::strcmp(
            range_rejected.rejection_reason,
            "periodic_mesh_map_binding_pair_out_of_range") == 0,
        "map binding reports the stable out-of-range reason");

    request.payload_magnetic.pairs = payload_magnetic_pairs;
    const std::uint32_t mismatched_destination_regions[] = {7, 9};
    request.mesh_magnetic.destination_region_ids = mismatched_destination_regions;
    fd::MeshSymmetryCertificateMapBinding region_rejected{};
    check(
        fd::verify_mesh_symmetry_certificate_map_binding(request, region_rejected) ==
            fd::FrequencyDomainStatus::validation_error,
        "map binding rejects a mesh region-marker seam mismatch");
    check(
        std::strcmp(
            region_rejected.rejection_reason,
            "periodic_mesh_map_binding_region_marker_mismatch") == 0,
        "map binding reports the stable region-marker reason");

    request.mesh_magnetic.destination_region_ids = magnetic_destination_regions;
    request.schema_version = "periodic_mesh_certificate.v5";
    fd::MeshSymmetryCertificateMapBinding schema_rejected{};
    check(
        fd::verify_mesh_symmetry_certificate_map_binding(request, schema_rejected) ==
            fd::FrequencyDomainStatus::validation_error,
        "map binding rejects a legacy certificate schema");
    check(
        std::strcmp(
            schema_rejected.rejection_reason,
            "periodic_mesh_map_binding_schema_not_v6") == 0,
        "map binding reports the stable schema reason");
}

void full_coupled_field_split_prototype_improves_residual_and_reuses_poisson_setup()
{
    const double a_qq[] = {
        4.0, 0.5,
        0.25, 3.0,
    };
    const double a_qphi[] = {
        0.5,
        -0.25,
    };
    const double a_phiq[] = {
        0.75, -0.5,
    };
    const double a_phiphi[] = {2.5};
    const double b_q[] = {1.0, -0.5};
    const double b_phi[] = {0.25};

    fd::FullCoupledBlockOperator op{
        2,
        1,
        a_qq,
        4,
        a_qphi,
        2,
        a_phiq,
        2,
        a_phiphi,
        1,
        b_q,
        2,
        b_phi,
        1,
    };

    fd::PoissonBlockSolverAdapter poisson_64{};
    fd::FieldSplitPreconditioner preconditioner_64{};
    check(
        fd::initialize_field_split_preconditioner(
            fd::FieldSplitPreconditionerSetup{&op, &poisson_64},
            &preconditioner_64) == fd::FrequencyDomainStatus::ok,
        "field-split preconditioner initializes Poisson block once");

    double q_64[2]{};
    double phi_64[1]{};
    fd::FullCoupledFieldSplitSolveResult result_64{};
    check(
        fd::solve_full_coupled_field_split(
            fd::FullCoupledFieldSplitProblem{
                &op,
                &preconditioner_64,
                64,
                0.1,
                q_64,
                phi_64,
                2,
                1,
            },
            &result_64) == fd::FrequencyDomainStatus::ok,
        "full-coupled field-split prototype runs a bounded 64-iteration solve");
    check(result_64.completed_iterations == 64, "64-iteration field-split solve reports its bound");
    check(result_64.final_relative_residual_l2_norm < result_64.initial_relative_residual_l2_norm,
          "64-iteration field-split solve improves residual trend");
    check(
        result_64.final_relative_residual_l2_norm <
            result_64.unpreconditioned_reference_final_relative_residual_l2_norm,
        "64-iteration field-split solve beats unpreconditioned residual baseline");
    check(
        result_64.final_phi_residual_l2_norm < result_64.initial_phi_residual_l2_norm,
        "64-iteration field-split solve reports improving Poisson block residual");
    check(
        result_64.final_relative_phi_residual_l2_norm < result_64.initial_relative_phi_residual_l2_norm,
        "64-iteration field-split solve reports improving relative Poisson block residual");
    check(result_64.poisson_setup_count == 1, "64-iteration field-split solve reuses Poisson setup");
    check(
        result_64.poisson_solve_count >= result_64.completed_iterations,
        "64-iteration field-split solve reports Poisson applications");

    fd::PoissonBlockSolverAdapter poisson_256{};
    fd::FieldSplitPreconditioner preconditioner_256{};
    check(
        fd::initialize_field_split_preconditioner(
            fd::FieldSplitPreconditionerSetup{&op, &poisson_256},
            &preconditioner_256) == fd::FrequencyDomainStatus::ok,
        "field-split preconditioner initializes Poisson block for the 256-iteration solve");

    double q_256[2]{};
    double phi_256[1]{};
    fd::FullCoupledFieldSplitSolveResult result_256{};
    check(
        fd::solve_full_coupled_field_split(
            fd::FullCoupledFieldSplitProblem{
                &op,
                &preconditioner_256,
                256,
                0.1,
                q_256,
                phi_256,
                2,
                1,
            },
            &result_256) == fd::FrequencyDomainStatus::ok,
        "full-coupled field-split prototype runs a bounded 256-iteration solve");
    check(
        result_256.final_relative_residual_l2_norm < result_64.final_relative_residual_l2_norm,
        "256-iteration field-split solve improves beyond the 64-iteration residual");
    check(
        result_256.final_relative_phi_residual_l2_norm <= result_64.final_relative_phi_residual_l2_norm,
        "256-iteration field-split solve does not regress relative Poisson block residual");
    check(result_256.poisson_setup_count == 1, "256-iteration field-split solve does not set up Poisson per iteration");
    check(
        result_256.poisson_solve_count >= result_256.completed_iterations,
        "256-iteration field-split solve reports Poisson reuse applications");
}

void production_cpu_preflights_the_active_gmres_bases()
{
    using Status = fd::FrequencyDomainStatus;
    constexpr auto restart = fd::kMaxFrequencyDomainKrylovRestartDimension;
    constexpr auto limit = std::min<std::uint64_t>(
        fd::kMaxFrequencyDomainWorkspaceBytes, std::numeric_limits<std::size_t>::max());
    // At this dimension each basis fits but the two together exceed the cap.
    constexpr auto n = 2 * (limit / (4 * sizeof(double) * (2 * restart + 1)) + 1);
    static_assert(n * 2 * sizeof(double) * (restart + 1) <= limit);
    static_assert(n * 2 * sizeof(double) * (2 * restart + 1) > limit);
    static_assert(n * 2 * sizeof(double) * (2 * restart - 1) <= limit);
    const double frequency = 1.;
    const std::vector<double> drive(n, 1.);
    fd::ProductionCpuDrivenResponseProblem problem{};
    problem.tangent_dof_count = n;
    problem.frequencies_hz = &frequency;
    problem.frequency_count = 1;
    problem.drive_real = drive.data();
    problem.apply_stiffness = apply_diagonal_stiffness;
    problem.apply_mass = apply_diagonal_mass;
    problem.max_iterations = problem.restart_iterations = restart;
    problem.apply_right_preconditioner =
        [](void *, double, const double *, double *, std::uint64_t, char *) { return Status::operator_error; };
    // Always stop before any Krylov allocation, including on a broken build.
    int projections = 0;
    problem.project_block_user_data = &projections;
    problem.project_block = [](void *user, const double *, double *, std::uint64_t, char *) {
        ++(*static_cast<int *>(user));
        return Status::interrupted;
    };
    fd::ProductionCpuDrivenResponseResult result{};
    const auto solve = [&]() { return fd::solve_production_cpu_driven_response(problem, &result); };
    check(solve() == Status::validation_error && contains(result.error_message, "GMRES basis") &&
              projections == 0 && result.completed_frequency_count == 0,
          "combined GMRES basis extent must reject before any callback");
    problem.max_iterations = restart - 1;
    check(solve() == Status::interrupted && projections == 1,
          "preflight respects the effective restart bounded by max iterations");
    problem.max_iterations = restart;
    problem.apply_right_preconditioner = nullptr;
    check(solve() == Status::interrupted && projections == 2,
          "plain GMRES does not reserve a second basis");
}

void production_cpu_converts_allocation_failures_to_status()
{
    using Status = fd::FrequencyDomainStatus;
    const double frequencies[] = {1., 2.}, diagonal[] = {1., 1.}, mass[] = {0., 0.};
    const double drive[] = {1., 0.}, moments[] = {1.e-22};
    double x[] = {42., 42., 42., 42.}, y[] = {42., 42., 42., 42.};
    DiagonalProductionOperator op{diagonal, mass, 2};
    fd::ProductionCpuMomentDiagnostics metrics{};
    metrics.control_moments_am2 = moments;
    metrics.node_count = 1;
    metrics.dynamic_demag_apply_count = &op.stiffness_call_count;
    fd::ProductionCpuDrivenResponseProblem problem{};
    problem.tangent_dof_count = 2;
    problem.frequencies_hz = frequencies;
    problem.frequency_count = 1;
    problem.drive_real = drive;
    problem.apply_stiffness = apply_diagonal_stiffness;
    problem.apply_mass = apply_diagonal_mass;
    problem.operator_user_data = &op;
    problem.max_iterations = problem.restart_iterations = 2;
    problem.out_response_real = x;
    problem.out_response_imag = y;
    problem.response_capacity = 4;
    problem.moment_diagnostics = &metrics;
    // Trigger a real pilot with a harmful probe, then inject allocation
    // failure beneath GMRES without replacing the process allocator.
    problem.auto_disable_harmful_right_preconditioner = true;
    problem.right_preconditioner_auto_pilot_iterations = 1;
    problem.right_preconditioner_user_data = &op;
    problem.apply_right_preconditioner =
        [](void *user, double, const double *in, double *out, std::uint64_t n, char *) {
            auto &state = *static_cast<DiagonalProductionOperator *>(user);
            if (++state.preconditioner_call_count == 2) {
                throw std::bad_alloc{};
            }
            for (std::uint64_t i = 0; i < 2 * n; ++i) out[i] = -in[i];
            return Status::ok;
        };
    fd::ProductionCpuDrivenResponseResult result{};
    static_assert(noexcept(fd::solve_production_cpu_driven_response(problem, &result)));
    const auto solve = [&]() { return fd::solve_production_cpu_driven_response(problem, &result); };
    check(solve() == Status::operator_error && contains(result.error_message, "memory allocation failed") &&
              op.preconditioner_call_count == 2 && result.completed_frequency_count == 0 &&
              !result.right_preconditioner_auto_disabled && !metrics.points.at(0).available &&
              x[0] == 42. && y[0] == 42.,
          "failed pilot allocation cannot terminate, fall back or publish a point");
    problem.apply_right_preconditioner = nullptr;
    problem.frequency_count = 2;
    problem.progress_callback = [](void *, const fd::ProductionCpuDrivenResponseProgress &progress) {
        if (progress.frequency_index == 1) {
            throw std::length_error("injected impossible extent");
        }
    };
    check(solve() == Status::validation_error && contains(result.error_message, "length") &&
              result.completed_frequency_count == 1 && metrics.points.at(0).accepted &&
              !metrics.points.at(1).available && x[0] == 1. && y[0] == 0. &&
              x[2] == 42. && y[2] == 42.,
          "vector length failure preserves the previous completed point only");
    problem.progress_callback = nullptr;
    check(solve() == Status::ok && result.completed_frequency_count == 2 &&
              result.error_message[0] == '\0' && metrics.points.at(1).accepted &&
              x[2] == 1. && y[2] == 0.,
          "a subsequent solve returns a fresh, accepted response");
}

void production_cpu_reports_per_point_moment_norm_without_changing_gmres()
{
    // One GMRES step for diag(1,1,2,2), M=0 gives x=0.6 b and
    // r=(0.4 b_0, -0.2 b_1) in node blocks. Each |b_i|^2 is 2.
    const double frequencies[] = {1., 2.};
    const double stiffness[] = {1., 1., 2., 2.};
    const double mass[] = {0., 0., 0., 0.};
    double real[] = {1., 0., 1., 0.};
    double imag[] = {0., 1., 0., -1.};
    double moments[] = {1.e-22, 9.e-22};
    DiagonalProductionOperator op{stiffness, mass, 4};
    op.stiffness_call_count = 11; // unrelated work before the sweep
    fd::ProductionCpuMomentDiagnostics metrics{};
    metrics.control_moments_am2 = moments;
    metrics.node_count = 2;
    metrics.dynamic_demag_apply_count = &op.stiffness_call_count;
    fd::ProductionCpuDrivenResponseProblem problem{};
    problem.tangent_dof_count = 4;
    problem.frequencies_hz = frequencies;
    problem.frequency_count = 2;
    problem.drive_real = real;
    problem.drive_imag = imag;
    problem.apply_stiffness = apply_diagonal_stiffness;
    problem.apply_mass = apply_diagonal_mass;
    problem.operator_user_data = &op;
    problem.max_iterations = problem.restart_iterations = 1;
    problem.relative_tolerance = .25;
    problem.moment_diagnostics = &metrics;
    fd::ProductionCpuDrivenResponseResult result{};
    const auto solve = [&]() { return fd::solve_production_cpu_driven_response(problem, &result); };
    check(solve() == fd::FrequencyDomainStatus::solve_error && !result.completed_frequency_count,
          "a small W residual must not accept a point rejected in L2");
    const auto first = metrics.points.at(0);
    check(first.available && !first.accepted && first.dynamic_demag_apply_count == 4 &&
          !metrics.points.at(1).available && op.stiffness_call_count == 15 &&
          std::abs(first.rhs_w_norm / std::sqrt(20.e-22) - 1.) < 1.e-14 &&
          std::abs(first.residual_w_norm / std::sqrt(1.04e-22) - 1.) < 1.e-14 &&
          std::abs(first.relative_residual_w_norm - std::sqrt(.052)) < 1.e-14,
          "the rejected point reports its recomputed complex moment norm without an extra apply");

    for (double &x : real) x *= -3.;
    for (double &x : imag) x *= -3.;
    check(solve() == fd::FrequencyDomainStatus::solve_error &&
          std::abs(metrics.points.at(0).residual_w_norm / first.residual_w_norm - 3.) < 1.e-14 &&
          std::abs(metrics.points.at(0).relative_residual_w_norm - first.relative_residual_w_norm) < 1.e-14,
          "rescaling the complex drive scales the absolute norm but not its relative error");
    const auto before = op.stiffness_call_count;
    const double volumes[] = {9.e-28, 1.e-28};
    metrics.control_moments_am2 = nullptr;
    metrics.node_volumes_m3 = volumes;
    metrics.uniform_ms = 1.e6;
    problem.relative_tolerance = .33;
    check(solve() == fd::FrequencyDomainStatus::ok && result.completed_frequency_count == 2,
          "a larger W residual must not reject a point accepted in L2");
    for (const auto &point : metrics.points) {
        check(point.available && point.accepted &&
              std::abs(point.rhs_w_norm / first.rhs_w_norm - 3.) < 1.e-14 &&
              std::abs(point.relative_residual_w_norm - std::sqrt(.148)) < 1.e-14,
              "uniform Ms times V weights both components of the scaled complex drive");
    }
    check(metrics.points.at(0).dynamic_demag_apply_count == 4 &&
          metrics.points.at(1).dynamic_demag_apply_count == 2 && op.stiffness_call_count == before + 6,
          "the second point verifies the warm start without charging earlier applications");
    metrics.uniform_ms = 0.;
    check(solve() == fd::FrequencyDomainStatus::ok && !metrics.points.at(0).available,
          "invalid moments cannot reuse a previous metric or fall back to Euclidean weights");
    problem.moment_diagnostics = nullptr;
    check(solve() == fd::FrequencyDomainStatus::ok && result.total_iteration_count == 1,
          "the original solver path is unchanged without a diagnostic request");
}

void production_cpu_matrix_free_solver_skips_zero_initial_residual_operator()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double stiffness[] = {2.0};
    const double mass[] = {1.0};
    const double drive_real[] = {1.0};
    double response_real[1]{};
    double response_imag[1]{};
    double residual_l2[1]{};
    double relative_residual_l2[1]{};
    DiagonalProductionOperator op{stiffness, mass, 1};

    fd::ProductionCpuDrivenResponseResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_production_cpu_driven_response(
            fd::ProductionCpuDrivenResponseProblem{
                1,
                frequencies_hz,
                1,
                drive_real,
                apply_diagonal_stiffness,
                apply_diagonal_mass,
                &op,
                1.0e-12,
                16,
                4,
                response_real,
                response_imag,
                1,
                residual_l2,
                relative_residual_l2,
                1,
                nullptr,
                nullptr,
            },
            &result);

    check(status == fd::FrequencyDomainStatus::ok, "production CPU zero-residual shortcut solve succeeds");
    check(op.stiffness_call_count == 6, "initial zero residual skips one real/imag stiffness block apply");
    check(op.mass_call_count == 6, "initial zero residual skips one real/imag mass block apply");
    check(result.completed_frequency_count == 1, "zero-residual shortcut solve completes one frequency");
}

void production_cpu_matrix_free_solver_solves_complex_drive()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double stiffness[] = {2.0, 4.0};
    const double mass[] = {1.0, 2.0};
    const double drive_real[] = {1.0, 2.0};
    const double drive_imag[] = {3.0, -1.0};
    double response_real[2]{};
    double response_imag[2]{};
    double residual_l2[1]{};
    double relative_residual_l2[1]{};
    DiagonalProductionOperator op{stiffness, mass, 2};

    fd::ProductionCpuDrivenResponseResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_production_cpu_driven_response(
            fd::ProductionCpuDrivenResponseProblem{
                2,
                frequencies_hz,
                1,
                drive_real,
                apply_diagonal_stiffness,
                apply_diagonal_mass,
                &op,
                1.0e-12,
                16,
                4,
                response_real,
                response_imag,
                2,
                residual_l2,
                relative_residual_l2,
                1,
                nullptr,
                nullptr,
                nullptr,
                nullptr,
                drive_imag,
            },
            &result);

    check(status == fd::FrequencyDomainStatus::ok, "production CPU complex-drive solve succeeds");
    check(result.completed_frequency_count == 1, "production CPU complex-drive solve completes one frequency");
    check(relative_residual_l2[0] < 1.0e-12, "production CPU complex-drive residual is small");
    check(std::abs(response_real[0] + 0.2) < 1.0e-12, "production CPU complex-drive response real[0]");
    check(std::abs(response_imag[0] - 1.4) < 1.0e-12, "production CPU complex-drive response imag[0]");
    check(std::abs(response_real[1] - 0.5) < 1.0e-12, "production CPU complex-drive response real[1]");
    check(std::abs(response_imag[1]) < 1.0e-12, "production CPU complex-drive response imag[1]");
}

void production_cpu_matrix_free_solver_counts_complex_operator_path()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double stiffness[] = {2.0, 4.0};
    const double mass[] = {1.0, 2.0};
    const double drive_real[] = {1.0, 2.0};
    double response_real[2]{};
    double response_imag[2]{};
    double residual_l2[1]{};
    double relative_residual_l2[1]{};
    DiagonalProductionOperator op{stiffness, mass, 2};

    fd::ProductionCpuDrivenResponseResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_production_cpu_driven_response(
            fd::ProductionCpuDrivenResponseProblem{
                2,
                frequencies_hz,
                1,
                drive_real,
                nullptr,
                nullptr,
                apply_complex_diagonal_stiffness,
                apply_complex_diagonal_mass,
                &op,
                1.0e-12,
                16,
                4,
                response_real,
                response_imag,
                2,
                residual_l2,
                relative_residual_l2,
                1,
            },
            &result);

    check(status == fd::FrequencyDomainStatus::ok, "production CPU complex-operator solve succeeds");
    check(result.operator_apply_count > 0, "complex operator path counts block-operator applications");
    check(result.stiffness_apply_count == 0, "complex operator path reports no real stiffness applications");
    check(result.mass_apply_count == 0, "complex operator path reports no real mass applications");
    check(
        result.complex_stiffness_apply_count == op.stiffness_call_count,
        "complex operator path counts complex stiffness callback applications");
    check(
        result.complex_mass_apply_count == op.mass_call_count,
        "complex operator path counts complex mass callback applications");
    check(
        result.complex_stiffness_apply_count == result.operator_apply_count,
        "complex operator path applies complex stiffness once per block-operator application");
    check(
        result.complex_mass_apply_count == result.operator_apply_count,
        "complex operator path applies complex mass once per block-operator application");
    check(relative_residual_l2[0] < 1.0e-12, "complex operator path residual is small");
}

void production_cpu_matrix_free_solver_preserves_nonconvergence_diagnostics()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double stiffness[] = {2.0, 4.0};
    const double mass[] = {1.0, 2.0};
    const double drive_real[] = {1.0, 2.0};
    double response_real[2]{};
    double response_imag[2]{};
    double residual_l2[1]{};
    double relative_residual_l2[1]{};
    DiagonalProductionOperator op{stiffness, mass, 2};

    fd::ProductionCpuDrivenResponseResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_production_cpu_driven_response(
            fd::ProductionCpuDrivenResponseProblem{
                2,
                frequencies_hz,
                1,
                drive_real,
                apply_diagonal_stiffness,
                apply_diagonal_mass,
                &op,
                1.0e-14,
                1,
                1,
                response_real,
                response_imag,
                2,
                residual_l2,
                relative_residual_l2,
                1,
                nullptr,
                nullptr,
            },
            &result);

    check(status == fd::FrequencyDomainStatus::solve_error, "production CPU limited GMRES reports solve_error");
    check(result.completed_frequency_count == 0, "production CPU limited GMRES completes no frequencies");
    check(result.total_iteration_count == 1, "production CPU limited GMRES preserves attempted iteration count");
    check(result.max_iterations_for_frequency == 1, "production CPU limited GMRES preserves max iterations for failed frequency");
    check(result.restart_iterations_for_frequency == 1, "production CPU limited GMRES preserves restart iterations for failed frequency");
    check(std::abs(result.solver_relative_tolerance - 1.0e-14) < 1.0e-20, "production CPU limited GMRES preserves requested tolerance");
    check(result.rhs_l2_norm > 0.0, "production CPU limited GMRES preserves RHS norm");
    check(result.initial_residual_l2_norm > 0.0, "production CPU limited GMRES preserves initial residual norm");
    check(
        result.initial_relative_residual_l2_norm > 0.0,
        "production CPU limited GMRES preserves initial relative residual");
    check(result.residual_l2_norm > 0.0, "production CPU limited GMRES preserves final residual norm");
    check(result.relative_residual_l2_norm > 0.0, "production CPU limited GMRES preserves final relative residual");
    check(
        result.minimum_tracked_relative_residual_l2_norm > 0.0,
        "production CPU limited GMRES preserves minimum relative residual");
    check(
        result.last_tracked_relative_residual_l2_norm > 0.0,
        "production CPU limited GMRES preserves last tracked residual");
    check(
        result.last_recomputed_relative_residual_l2_norm > 0.0,
        "production CPU limited GMRES preserves last recomputed residual");
    check(
        result.residual_growth_factor > 0.0,
        "production CPU limited GMRES preserves residual growth factor");
    check(
        result.gmres_relative_residual_history_count >= 2,
        "production CPU limited GMRES preserves residual history");
    check(
        result.gmres_relative_residual_history[0] > result.gmres_relative_residual_history[1],
        "production CPU limited GMRES history records residual decrease");
    check(result.rhs_real_l2_norm > 0.0, "production CPU limited GMRES records RHS real block norm");
    check(result.rhs_imag_l2_norm == 0.0, "production CPU limited GMRES records zero RHS imaginary block norm");
    check(result.residual_real_l2_norm > 0.0, "production CPU limited GMRES records residual real block norm");
    check(result.response_real_l2_norm > 0.0, "production CPU limited GMRES records response real block norm");
}

void production_cpu_matrix_free_solver_stops_stagnated_run_at_256_iterations()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double drive_real[] = {1.0, 0.0};
    double response_real[2]{};
    double response_imag[2]{};
    double residual_l2[1]{};
    double relative_residual_l2[1]{};
    TwoDofSkewProductionOperator op{};

    fd::ProductionCpuDrivenResponseProblem problem{};
    problem.tangent_dof_count = 2;
    problem.frequencies_hz = frequencies_hz;
    problem.frequency_count = 1;
    problem.drive_real = drive_real;
    problem.apply_stiffness = apply_two_dof_skew_stiffness;
    problem.apply_mass = apply_two_dof_zero_mass;
    problem.operator_user_data = &op;
    problem.relative_tolerance = 1.0e-12;
    problem.max_iterations = 8192;
    problem.restart_iterations = 1;
    problem.out_response_real = response_real;
    problem.out_response_imag = response_imag;
    problem.response_capacity = 2;
    problem.out_residual_l2_norm = residual_l2;
    problem.out_relative_residual_l2_norm = relative_residual_l2;
    problem.residual_capacity = 1;

    fd::ProductionCpuDrivenResponseResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_production_cpu_driven_response(problem, &result);

    check(status == fd::FrequencyDomainStatus::solve_error, "stagnated GMRES reports solve_error");
    check(result.completed_frequency_count == 0, "stagnated GMRES completes no frequencies");
    check(result.total_iteration_count == 256, "stagnated GMRES stops at the v5 256-iteration gate");
    check(result.stagnation_detected, "stagnated GMRES records stagnation detection");
    check(result.stagnation_iteration == 256, "stagnated GMRES records stagnation iteration");
    check(
        result.stagnation_relative_residual_ratio > 0.9,
        "stagnated GMRES records residual ratio above the v5 threshold");
    check(
        result.relative_residual_l2_norm > 1.0e-2,
        "stagnated GMRES records residual above the v5 absolute gate");
    check(
        contains(result.error_message, "stagnated"),
        "stagnated GMRES reports stagnated stop reason");
}

void production_cpu_matrix_free_solver_honors_absolute_tolerance()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double stiffness[] = {2.0, 4.0};
    const double mass[] = {1.0, 2.0};
    const double drive_real[] = {1.0, 2.0};
    double response_real[2]{};
    double response_imag[2]{};
    double residual_l2[1]{};
    double relative_residual_l2[1]{};
    DiagonalProductionOperator op{stiffness, mass, 2};

    fd::ProductionCpuDrivenResponseProblem problem{
        2,
        frequencies_hz,
        1,
        drive_real,
        apply_diagonal_stiffness,
        apply_diagonal_mass,
        &op,
        1.0e-14,
        16,
        4,
        response_real,
        response_imag,
        2,
        residual_l2,
        relative_residual_l2,
        1,
        nullptr,
        nullptr,
    };
    problem.absolute_tolerance = 10.0;

    fd::ProductionCpuDrivenResponseResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_production_cpu_driven_response(problem, &result);

    check(status == fd::FrequencyDomainStatus::ok, "production CPU GMRES accepts absolute tolerance");
    check(result.completed_frequency_count == 1, "absolute tolerance solve completes one frequency");
    check(result.total_iteration_count == 0, "absolute tolerance can stop before Krylov iterations");
    check(
        result.initial_relative_residual_l2_norm > problem.relative_tolerance,
        "absolute tolerance bypasses unmet relative tolerance");
    check(
        std::abs(result.solver_absolute_tolerance - 10.0) < 1.0e-12,
        "production CPU result reports requested absolute tolerance");
    check(
        relative_residual_l2[0] > problem.relative_tolerance,
        "absolute tolerance output preserves relative residual");
}

void production_cpu_matrix_free_solver_uses_right_preconditioner()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double stiffness[] = {1.0e-3, 1.0e3};
    const double mass[] = {1.0, 2.0};
    const double drive_real[] = {1.0, -2.0};
    const double drive_imag[] = {0.5, 3.0};
    double response_real[2]{};
    double response_imag[2]{};
    double residual_l2[1]{};
    double relative_residual_l2[1]{};
    DiagonalProductionOperator op{stiffness, mass, 2};

    fd::ProductionCpuDrivenResponseProblem problem{};
    problem.tangent_dof_count = 2;
    problem.frequencies_hz = frequencies_hz;
    problem.frequency_count = 1;
    problem.drive_real = drive_real;
    problem.apply_stiffness = apply_diagonal_stiffness;
    problem.apply_mass = apply_diagonal_mass;
    problem.operator_user_data = &op;
    problem.relative_tolerance = 1.0e-12;
    problem.max_iterations = 1;
    problem.restart_iterations = 1;
    problem.out_response_real = response_real;
    problem.out_response_imag = response_imag;
    problem.response_capacity = 2;
    problem.out_residual_l2_norm = residual_l2;
    problem.out_relative_residual_l2_norm = relative_residual_l2;
    problem.residual_capacity = 1;
    problem.drive_imag = drive_imag;
    problem.apply_right_preconditioner = apply_exact_diagonal_harmonic_response_preconditioner;
    problem.right_preconditioner_user_data = &op;
    problem.krylov_preconditioner_name = "exact_diagonal_harmonic_response";

    fd::ProductionCpuDrivenResponseResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_production_cpu_driven_response(problem, &result);

    check(status == fd::FrequencyDomainStatus::ok, "production CPU right-preconditioned solve succeeds");
    check(result.completed_frequency_count == 1, "right-preconditioned solve completes one frequency");
    check(result.total_iteration_count == 1, "right-preconditioned solve converges in one iteration");
    check(result.right_preconditioner_applied, "right-preconditioned solve reports preconditioner applied");
    check(
        result.right_preconditioner_apply_count == op.preconditioner_call_count,
        "right-preconditioned solve counts all right-preconditioner applications");
    check(
        result.right_preconditioner_apply_count > result.total_iteration_count,
        "right-preconditioned solve includes preconditioner probe cost");
    check(
        contains(result.krylov_preconditioner, "exact_diagonal_harmonic_response"),
        "right-preconditioned solve preserves preconditioner name");
    check(op.preconditioner_call_count > 0, "right-preconditioned solve invokes preconditioner");
    check(relative_residual_l2[0] < 1.0e-12, "right-preconditioned solve residual is small");
    check(result.relative_residual_l2_norm < 1.0e-12, "right-preconditioned result reports small residual");
    check(
        result.gmres_relative_residual_history_count >= 2,
        "right-preconditioned solve records residual history");
    check(result.rhs_real_l2_norm > 0.0, "right-preconditioned solve records RHS real block norm");
    check(result.rhs_imag_l2_norm > 0.0, "right-preconditioned solve records RHS imaginary block norm");
    check(result.residual_real_l2_norm < 1.0e-12, "right-preconditioned solve records small real residual norm");
    check(result.residual_imag_l2_norm < 1.0e-12, "right-preconditioned solve records small imaginary residual norm");
    check(result.response_real_l2_norm > 0.0, "right-preconditioned solve records response real block norm");
    check(result.response_imag_l2_norm > 0.0, "right-preconditioned solve records response imaginary block norm");
}

void production_cpu_matrix_free_solver_auto_disables_harmful_right_preconditioner()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double stiffness[] = {1.0, 2.0};
    const double mass[] = {0.0, 0.0};
    const double drive_real[] = {1.0, -2.0};
    double response_real[2]{};
    double response_imag[2]{};
    double residual_l2[1]{};
    double relative_residual_l2[1]{};
    DiagonalProductionOperator op{stiffness, mass, 2};

    fd::ProductionCpuDrivenResponseProblem problem{};
    problem.tangent_dof_count = 2;
    problem.frequencies_hz = frequencies_hz;
    problem.frequency_count = 1;
    problem.drive_real = drive_real;
    problem.apply_stiffness = apply_diagonal_stiffness;
    problem.apply_mass = apply_diagonal_mass;
    problem.operator_user_data = &op;
    problem.relative_tolerance = 1.0e-12;
    problem.max_iterations = 2;
    problem.restart_iterations = 2;
    problem.out_response_real = response_real;
    problem.out_response_imag = response_imag;
    problem.response_capacity = 2;
    problem.out_residual_l2_norm = residual_l2;
    problem.out_relative_residual_l2_norm = relative_residual_l2;
    problem.residual_capacity = 1;
    problem.apply_right_preconditioner = apply_harmful_diagonal_harmonic_response_preconditioner;
    problem.right_preconditioner_user_data = &op;
    problem.krylov_preconditioner_name = "harmful_right";
    problem.auto_disable_harmful_right_preconditioner = true;
    problem.right_preconditioner_probe_disable_relative_threshold = 1.0;

    fd::ProductionCpuDrivenResponseResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_production_cpu_driven_response(problem, &result);

    check(status == fd::FrequencyDomainStatus::ok, "auto-disabled harmful preconditioner solve succeeds");
    check(result.completed_frequency_count == 1, "auto-disabled harmful preconditioner completes one frequency");
    check(result.right_preconditioner_probe_available, "auto-disabled harmful preconditioner records probe");
    check(
        result.right_preconditioner_probe_relative_residual_l2_norm > 1.0,
        "auto-disabled harmful preconditioner records bad probe residual");
    check(
        result.right_preconditioner_auto_disabled,
        "auto-disabled harmful preconditioner records fallback");
    check(
        !result.right_preconditioner_applied,
        "auto-disabled harmful preconditioner records effective unpreconditioned solve");
    check(
        contains(result.krylov_preconditioner, "none"),
        "auto-disabled harmful preconditioner reports resolved preconditioner none");
    check(
        op.preconditioner_call_count == 1,
        "auto-disabled harmful preconditioner is probed once and not used by GMRES");
    check(relative_residual_l2[0] < 1.0e-12, "auto-disabled harmful preconditioner solve residual is small");
}

void production_cpu_matrix_free_solver_falls_back_after_harmful_right_preconditioner_probe()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double stiffness[] = {1.0, 2.0};
    const double mass[] = {0.0, 0.0};
    const double drive_real[] = {1.0, -2.0};
    double response_real[2]{};
    double response_imag[2]{};
    double residual_l2[1]{};
    double relative_residual_l2[1]{};
    DiagonalProductionOperator op{stiffness, mass, 2};
    DiagonalProductionOperator fallback_op{stiffness, mass, 2};

    fd::ProductionCpuDrivenResponseProblem problem{};
    problem.tangent_dof_count = 2;
    problem.frequencies_hz = frequencies_hz;
    problem.frequency_count = 1;
    problem.drive_real = drive_real;
    problem.apply_stiffness = apply_diagonal_stiffness;
    problem.apply_mass = apply_diagonal_mass;
    problem.operator_user_data = &op;
    problem.relative_tolerance = 1.0e-12;
    problem.max_iterations = 2;
    problem.restart_iterations = 2;
    problem.out_response_real = response_real;
    problem.out_response_imag = response_imag;
    problem.response_capacity = 2;
    problem.out_residual_l2_norm = residual_l2;
    problem.out_relative_residual_l2_norm = relative_residual_l2;
    problem.residual_capacity = 1;
    problem.apply_right_preconditioner = apply_harmful_diagonal_harmonic_response_preconditioner;
    problem.right_preconditioner_user_data = &op;
    problem.krylov_preconditioner_name = "harmful_right";
    problem.fallback_apply_right_preconditioner =
        apply_exact_diagonal_harmonic_response_preconditioner;
    problem.fallback_right_preconditioner_user_data = &fallback_op;
    problem.fallback_krylov_preconditioner_name = "exact_fallback_right";
    problem.auto_disable_harmful_right_preconditioner = true;
    problem.right_preconditioner_probe_disable_relative_threshold = 1.0;

    fd::ProductionCpuDrivenResponseResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_production_cpu_driven_response(problem, &result);

    check(status == fd::FrequencyDomainStatus::ok, "fallback preconditioner solve succeeds");
    check(result.completed_frequency_count == 1, "fallback preconditioner completes one frequency");
    check(result.right_preconditioner_probe_available, "fallback preconditioner records primary probe");
    check(
        result.right_preconditioner_probe_relative_residual_l2_norm > 1.0,
        "fallback preconditioner records bad primary probe residual");
    check(
        result.right_preconditioner_auto_disabled,
        "fallback preconditioner records primary auto-disable");
    check(
        result.right_preconditioner_applied,
        "fallback preconditioner remains right-preconditioned");
    check(
        contains(result.krylov_preconditioner, "exact_fallback_right"),
        "fallback preconditioner reports resolved fallback name");
    check(
        op.preconditioner_call_count == 1,
        "fallback preconditioner probes harmful primary once");
    check(
        fallback_op.preconditioner_call_count > 0,
        "fallback preconditioner is used by GMRES");
    check(relative_residual_l2[0] < 1.0e-12, "fallback preconditioner solve residual is small");
}

void production_cpu_matrix_free_solver_pilot_keeps_useful_right_preconditioner()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double stiffness[] = {1.0, 2.0};
    const double mass[] = {0.0, 0.0};
    const double drive_real[] = {1.0, -2.0};
    double response_real[2]{};
    double response_imag[2]{};
    double residual_l2[1]{};
    double relative_residual_l2[1]{};
    DiagonalProductionOperator op{stiffness, mass, 2};

    fd::ProductionCpuDrivenResponseProblem problem{};
    problem.tangent_dof_count = 2;
    problem.frequencies_hz = frequencies_hz;
    problem.frequency_count = 1;
    problem.drive_real = drive_real;
    problem.apply_stiffness = apply_diagonal_stiffness;
    problem.apply_mass = apply_diagonal_mass;
    problem.operator_user_data = &op;
    problem.relative_tolerance = 1.0e-12;
    problem.max_iterations = 2;
    problem.restart_iterations = 2;
    problem.out_response_real = response_real;
    problem.out_response_imag = response_imag;
    problem.response_capacity = 2;
    problem.out_residual_l2_norm = residual_l2;
    problem.out_relative_residual_l2_norm = relative_residual_l2;
    problem.residual_capacity = 1;
    problem.apply_right_preconditioner =
        apply_half_exact_diagonal_harmonic_response_preconditioner;
    problem.right_preconditioner_user_data = &op;
    problem.krylov_preconditioner_name = "half_exact_right";
    problem.auto_disable_harmful_right_preconditioner = true;
    problem.right_preconditioner_probe_disable_relative_threshold = 0.1;
    problem.right_preconditioner_auto_pilot_iterations = 1;

    fd::ProductionCpuDrivenResponseResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_production_cpu_driven_response(problem, &result);

    check(status == fd::FrequencyDomainStatus::ok, "pilot-kept useful preconditioner solve succeeds");
    check(result.completed_frequency_count == 1, "pilot-kept useful preconditioner completes one frequency");
    check(result.right_preconditioner_probe_available, "pilot-kept useful preconditioner records probe");
    check(
        result.right_preconditioner_probe_relative_residual_l2_norm > 0.1,
        "pilot-kept useful preconditioner has a probe above the disable threshold");
    check(result.right_preconditioner_pilot_available, "pilot-kept useful preconditioner records pilot data");
    check(result.right_preconditioner_pilot_iterations == 1, "pilot-kept useful preconditioner reports pilot iteration budget");
    check(
        result.right_preconditioner_primary_pilot_relative_residual_l2_norm <
            result.right_preconditioner_unpreconditioned_pilot_relative_residual_l2_norm,
        "pilot-kept useful preconditioner beats the unpreconditioned pilot");
    check(
        !result.right_preconditioner_auto_disabled,
        "pilot-kept useful preconditioner is not disabled by the one-shot probe");
    check(result.right_preconditioner_applied, "pilot-kept useful preconditioner remains applied");
    check(
        contains(result.krylov_preconditioner, "half_exact_right"),
        "pilot-kept useful preconditioner reports resolved primary name");
    check(
        contains(result.right_preconditioner_auto_disable_reason, "pilot_kept_primary_despite_probe"),
        "pilot-kept useful preconditioner records pilot selection reason");
    check(relative_residual_l2[0] < 1.0e-12, "pilot-kept useful preconditioner residual is small");
}

void production_cpu_matrix_free_solver_disables_harmful_fallback_preconditioner()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double stiffness[] = {1.0, 2.0};
    const double mass[] = {0.0, 0.0};
    const double drive_real[] = {1.0, -2.0};
    double response_real[2]{};
    double response_imag[2]{};
    double residual_l2[1]{};
    double relative_residual_l2[1]{};
    DiagonalProductionOperator op{stiffness, mass, 2};
    DiagonalProductionOperator fallback_op{stiffness, mass, 2};

    fd::ProductionCpuDrivenResponseProblem problem{};
    problem.tangent_dof_count = 2;
    problem.frequencies_hz = frequencies_hz;
    problem.frequency_count = 1;
    problem.drive_real = drive_real;
    problem.apply_stiffness = apply_diagonal_stiffness;
    problem.apply_mass = apply_diagonal_mass;
    problem.operator_user_data = &op;
    problem.relative_tolerance = 1.0e-12;
    problem.max_iterations = 2;
    problem.restart_iterations = 2;
    problem.out_response_real = response_real;
    problem.out_response_imag = response_imag;
    problem.response_capacity = 2;
    problem.out_residual_l2_norm = residual_l2;
    problem.out_relative_residual_l2_norm = relative_residual_l2;
    problem.residual_capacity = 1;
    problem.apply_right_preconditioner = apply_harmful_diagonal_harmonic_response_preconditioner;
    problem.right_preconditioner_user_data = &op;
    problem.krylov_preconditioner_name = "harmful_right";
    problem.fallback_apply_right_preconditioner =
        apply_harmful_diagonal_harmonic_response_preconditioner;
    problem.fallback_right_preconditioner_user_data = &fallback_op;
    problem.fallback_krylov_preconditioner_name = "harmful_fallback_right";
    problem.auto_disable_harmful_right_preconditioner = true;
    problem.right_preconditioner_probe_disable_relative_threshold = 1.0;

    fd::ProductionCpuDrivenResponseResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_production_cpu_driven_response(problem, &result);

    check(status == fd::FrequencyDomainStatus::ok, "harmful fallback preconditioner solve succeeds unpreconditioned");
    check(result.completed_frequency_count == 1, "harmful fallback preconditioner completes one frequency");
    check(result.right_preconditioner_probe_available, "harmful fallback preconditioner records primary probe");
    check(
        result.right_preconditioner_auto_disabled,
        "harmful fallback preconditioner records auto-disable");
    check(
        !result.right_preconditioner_applied,
        "harmful fallback preconditioner is not used by GMRES");
    check(
        contains(result.krylov_preconditioner, "none"),
        "harmful fallback preconditioner resolves to no preconditioner");
    check(
        op.preconditioner_call_count == 1,
        "harmful fallback preconditioner probes primary once");
    check(
        fallback_op.preconditioner_call_count == 1,
        "harmful fallback preconditioner probes fallback once");
    check(
        result.right_preconditioner_fallback_probe_available,
        "harmful fallback preconditioner records fallback probe");
    check(
        result.right_preconditioner_fallback_probe_relative_residual_l2_norm > 1.0,
        "harmful fallback preconditioner records bad fallback probe residual");
    check(relative_residual_l2[0] < 1.0e-12, "harmful fallback disabled solve residual is small");
}

void production_cpu_matrix_free_solver_requires_recomputed_residual_for_convergence()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double drive_real[] = {1.0};
    double response_real[1]{};
    double response_imag[1]{};
    double residual_l2[1]{};
    double relative_residual_l2[1]{};
    FirstKrylovApplyOnlyOperator op{1};
    ProductionProgressRecorder progress{};

    fd::ProductionCpuDrivenResponseResult result{};
    fd::ProductionCpuDrivenResponseProblem problem{
        1,
        frequencies_hz,
        1,
        drive_real,
        apply_first_krylov_stiffness_then_zero,
        apply_zero_mass,
        &op,
        1.0e-6,
        1,
        1,
        response_real,
        response_imag,
        1,
        residual_l2,
        relative_residual_l2,
        1,
        nullptr,
        nullptr,
    };
    problem.progress_callback = record_production_progress;
    problem.progress_user_data = &progress;
    const fd::FrequencyDomainStatus status =
        fd::solve_production_cpu_driven_response(problem, &result);

    check(
        status == fd::FrequencyDomainStatus::solve_error,
        "production CPU GMRES rejects false Arnoldi convergence when recomputed residual is large");
    check(result.completed_frequency_count == 0, "false Arnoldi convergence completes no frequencies");
    check(result.total_iteration_count == 1, "false Arnoldi convergence preserves attempted iteration count");
    check(
        result.minimum_tracked_relative_residual_l2_norm < 1.0e-12,
        "false Arnoldi convergence records small tracked Krylov residual");
    check(
        result.last_tracked_relative_residual_l2_norm < 1.0e-12,
        "false Arnoldi convergence records final tracked Krylov residual");
    check(
        result.last_recomputed_relative_residual_l2_norm > 0.5,
        "false Arnoldi convergence records final recomputed residual separately");
    check(
        result.residual_consistency_degraded,
        "false Arnoldi convergence records generic residual-consistency degradation");
    check(
        result.residual_consistency_ratio > 4.0,
        "false Arnoldi convergence records generic true/tracked residual ratio");
    check(
        result.relative_residual_l2_norm > 0.5,
        "false Arnoldi convergence reports large recomputed residual");
    check(
        relative_residual_l2[0] > 0.5,
        "false Arnoldi convergence stores large recomputed residual in output buffer");
    check(
        !progress.saw_converged,
        "false Arnoldi convergence must not publish converged progress before recomputed residual passes");
}

void production_cpu_matrix_free_solver_restarts_after_unpreconditioned_residual_gap()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double drive_real[] = {1.0};
    double response_real[1]{};
    double response_imag[1]{};
    double residual_l2[1]{};
    double relative_residual_l2[1]{};
    OneShotResidualGapOperator op{1};

    fd::ProductionCpuDrivenResponseProblem problem{};
    problem.tangent_dof_count = 1;
    problem.frequencies_hz = frequencies_hz;
    problem.frequency_count = 1;
    problem.drive_real = drive_real;
    problem.apply_stiffness = apply_one_shot_residual_gap_stiffness;
    problem.apply_mass = apply_one_shot_zero_mass;
    problem.operator_user_data = &op;
    problem.relative_tolerance = 1.0e-12;
    problem.max_iterations = 2;
    problem.restart_iterations = 1;
    problem.out_response_real = response_real;
    problem.out_response_imag = response_imag;
    problem.response_capacity = 1;
    problem.out_residual_l2_norm = residual_l2;
    problem.out_relative_residual_l2_norm = relative_residual_l2;
    problem.residual_capacity = 1;

    fd::ProductionCpuDrivenResponseResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_production_cpu_driven_response(problem, &result);

    check(
        status == fd::FrequencyDomainStatus::ok,
        "unpreconditioned GMRES restarts from recomputed residual after residual gap");
    check(result.completed_frequency_count == 1, "residual-gap restart completes one frequency");
    check(result.total_iteration_count == 2, "residual-gap restart performs the replacement iteration");
    check(
        result.residual_consistency_degraded,
        "residual-gap restart records residual-consistency degradation");
    check(
        result.residual_consistency_ratio > 4.0,
        "residual-gap restart records true/tracked residual ratio");
    check(
        result.last_recomputed_relative_residual_l2_norm < 1.0e-12,
        "residual-gap restart reports final recomputed residual");
    check(relative_residual_l2[0] < 1.0e-12, "residual-gap restart output residual is small");
    check(std::abs(response_real[0] - 0.5) < 1.0e-12, "residual-gap restart response is correct");
    check(std::abs(response_imag[0]) < 1.0e-12, "residual-gap restart imaginary response is zero");
}

void production_cpu_matrix_free_solver_flags_right_preconditioner_residual_inconsistency()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double drive_real[] = {1.0};
    double response_real[1]{};
    double response_imag[1]{};
    double residual_l2[1]{};
    double relative_residual_l2[1]{};
    FirstKrylovApplyOnlyOperator op{};
    op.tangent_dof_count = 1;
    op.good_stiffness_call_count = 4;

    fd::ProductionCpuDrivenResponseProblem problem{};
    problem.tangent_dof_count = 1;
    problem.frequencies_hz = frequencies_hz;
    problem.frequency_count = 1;
    problem.drive_real = drive_real;
    problem.apply_stiffness = apply_first_krylov_stiffness_then_zero;
    problem.apply_mass = apply_zero_mass;
    problem.operator_user_data = &op;
    problem.relative_tolerance = 1.0e-6;
    problem.max_iterations = 2;
    problem.restart_iterations = 1;
    problem.out_response_real = response_real;
    problem.out_response_imag = response_imag;
    problem.response_capacity = 1;
    problem.out_residual_l2_norm = residual_l2;
    problem.out_relative_residual_l2_norm = relative_residual_l2;
    problem.residual_capacity = 1;
    problem.apply_right_preconditioner = apply_identity_first_krylov_preconditioner;
    problem.right_preconditioner_user_data = &op;
    problem.krylov_preconditioner_name = "identity_first_krylov";
    problem.auto_disable_harmful_right_preconditioner = true;
    problem.right_preconditioner_probe_disable_relative_threshold = 1.0;

    fd::ProductionCpuDrivenResponseResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_production_cpu_driven_response(problem, &result);

    check(
        status == fd::FrequencyDomainStatus::solve_error,
        "right-preconditioned GMRES flags true/tracked residual inconsistency as solve_error");
    check(result.completed_frequency_count == 0, "inconsistent right-preconditioned solve completes no frequencies");
    check(result.right_preconditioner_applied, "inconsistent solve reports right preconditioner was active");
    check(
        result.right_preconditioner_probe_available,
        "inconsistent solve records the primary right-preconditioner probe");
    check(
        result.right_preconditioner_probe_relative_residual_l2_norm < 1.0e-12,
        "inconsistent solve probe passes before runtime residual-consistency degradation");
    check(
        result.right_preconditioner_residual_consistency_degraded,
        "inconsistent solve records degraded residual consistency");
    check(
        result.right_preconditioner_residual_consistency_ratio > 4.0,
        "inconsistent solve records true/tracked residual consistency ratio");
    check(
        result.last_tracked_relative_residual_l2_norm < 1.0e-12,
        "inconsistent solve records small tracked residual before retry trigger");
    check(
        result.last_recomputed_relative_residual_l2_norm > 0.5,
        "inconsistent solve records large recomputed residual before retry trigger");
    check(
        contains(result.error_message, "residual consistency"),
        "inconsistent solve explains residual-consistency failure");
}

void production_cpu_lane_writes_failure_artifacts_for_nonconverged_gmres()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    fd::TangentFrameNode nodes[2]{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 2, nodes, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "production CPU GMRES failure artifact frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 2;
    descriptor.full_dof_count = 6;
    descriptor.tangent_dof_count = 4;
    descriptor.zeeman_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 2;
    layout.full_dof_count = 6;
    layout.tangent_dof_count = 4;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;
    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    const double drive_real[] = {1.0, 2.0, 3.0, 4.0};

    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-production-cpu-gmres-failure-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&nodes)));

    ScopedEnvVar response_rtol("FULLMAG_FEM_FREQUENCY_RESPONSE_RTOL", "1e-14");
    ScopedEnvVar response_max_iterations(
        "FULLMAG_FEM_FREQUENCY_RESPONSE_MAX_ITERATIONS",
        "1");
    ScopedEnvVar response_restart_iterations(
        "FULLMAG_FEM_FREQUENCY_RESPONSE_RESTART_ITERATIONS",
        "1");

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 2;
    request.solve_request.operator_request.tangent_dof_count = 4;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.operator_request.include_zeeman = true;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.solve_request.write_response_fields = true;
    request.output_directory = output_directory;
    request.write_partial_artifacts = true;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = nodes;
    request.mfem_validation_problem.h_ext_a_per_m = h_ext_a_per_m;
    request.mfem_validation_problem.drive_real = drive_real;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(status == fd::FrequencyDomainStatus::solve_error, "limited production CPU GMRES reports solve_error");
    check(result.completed_frequency_count == 0, "limited production CPU GMRES completes no points");
    check(result.written_frequency_point_artifacts == 0, "limited production CPU GMRES writes no point artifacts");
    check(
        contains(result.artifact_manifest_path, "frequency_domain/manifest.v1.json"),
        "limited production CPU GMRES failure reports manifest path");
    check(
        contains(result.result_json, "\"partial_artifacts_available\":true"),
        "limited production CPU GMRES failure result reports partial artifacts");
    check(
        contains(result.diagnostics_json, "\"total_iteration_count\":1"),
        "limited production CPU GMRES failure diagnostics reports iteration count");
    check(
        contains(result.diagnostics_json, "\"stop_reason\":\"max_iterations\""),
        "limited production CPU GMRES failure diagnostics reports stop reason");
    check(
        contains(result.diagnostics_json, "\"stagnation_detected\":false"),
        "limited production CPU GMRES failure diagnostics reports no stagnation");
    check(
        contains(result.diagnostics_json, "\"stagnation_iteration\":0"),
        "limited production CPU GMRES failure diagnostics reports zero stagnation iteration");
    check(
        contains(result.diagnostics_json, "\"stagnation_relative_residual_ratio\":0"),
        "limited production CPU GMRES failure diagnostics reports zero stagnation ratio");
    check(
        contains(result.diagnostics_json, "\"restart_iterations_for_frequency\":1"),
        "limited production CPU GMRES failure diagnostics reports restart count");
    check(
        contains(result.diagnostics_json, "\"progress_interval_iterations\":128"),
        "limited production CPU GMRES failure diagnostics reports safe default progress interval");
    check(
        contains(result.diagnostics_json, "\"operator_apply_count\":"),
        "limited production CPU GMRES failure diagnostics reports operator applications");
    check(
        contains(result.diagnostics_json, "\"stiffness_apply_count\":"),
        "limited production CPU GMRES failure diagnostics reports stiffness applications");
    check(
        contains(result.diagnostics_json, "\"mass_apply_count\":"),
        "limited production CPU GMRES failure diagnostics reports mass applications");
    check(
        contains(result.diagnostics_json, "\"complex_stiffness_apply_count\":0"),
        "limited production CPU GMRES failure diagnostics reports no complex stiffness applications");
    check(
        contains(result.diagnostics_json, "\"complex_mass_apply_count\":0"),
        "limited production CPU GMRES failure diagnostics reports no complex mass applications");
    check(
        contains(result.diagnostics_json, "\"right_preconditioner_apply_count\":0"),
        "limited production CPU GMRES failure diagnostics reports no preconditioner applications");
    check(
        contains(result.diagnostics_json, "\"gmres_orthogonalization_count\":"),
        "limited production CPU GMRES failure diagnostics reports orthogonalization work");
    check(
        contains(result.diagnostics_json, "\"gmres_restart_count\":"),
        "limited production CPU GMRES failure diagnostics reports restart count telemetry");
    check(
        contains(result.diagnostics_json, "\"progress_callback_count\":0"),
        "limited production CPU GMRES failure diagnostics reports zero progress callbacks");
    check(
        contains(result.diagnostics_json, "\"solver_relative_tolerance\":1e-14"),
        "limited production CPU GMRES failure diagnostics reports requested tolerance");
    check(
        contains(result.diagnostics_json, "\"rhs_l2_norm\":"),
        "limited production CPU GMRES failure diagnostics reports RHS norm");
    check(
        contains(result.diagnostics_json, "\"initial_residual_l2_norm\":"),
        "limited production CPU GMRES failure diagnostics reports initial residual");
    check(
        contains(result.diagnostics_json, "\"initial_relative_residual_l2_norm\":"),
        "limited production CPU GMRES failure diagnostics reports initial relative residual");
    check(
        contains(result.diagnostics_json, "\"minimum_tracked_relative_residual_l2_norm\":"),
        "limited production CPU GMRES failure diagnostics reports minimum relative residual");
    check(
        contains(result.diagnostics_json, "\"minimum_tracked_relative_residual_iteration\":"),
        "limited production CPU GMRES failure diagnostics reports minimum residual iteration");
    check(
        contains(result.diagnostics_json, "\"last_tracked_relative_residual_l2_norm\":"),
        "limited production CPU GMRES failure diagnostics reports last tracked residual");
    check(
        contains(result.diagnostics_json, "\"last_recomputed_relative_residual_l2_norm\":"),
        "limited production CPU GMRES failure diagnostics reports last recomputed residual");
    check(
        contains(result.diagnostics_json, "\"residual_growth_factor\":"),
        "limited production CPU GMRES failure diagnostics reports residual growth");
    check(
        contains(result.diagnostics_json, "\"krylov_preconditioner_kind\":\"none\""),
        "limited production CPU GMRES failure diagnostics reports no preconditioner");
    check(
        contains(result.diagnostics_json, "\"krylov_preconditioner_applied\":false"),
        "limited production CPU GMRES failure diagnostics reports preconditioner not applied");
    check(
        contains(result.diagnostics_json, "\"krylov_preconditioner_setup_status\":\"not_configured\""),
        "limited production CPU GMRES failure diagnostics reports preconditioner setup status");

    const std::string manifest = read_text_file(result.artifact_manifest_path);
    check(contains(manifest.c_str(), "\"status\":\"solve_error\""), "GMRES failure manifest records solve_error");
    check(contains(manifest.c_str(), "\"complete\":false"), "GMRES failure manifest records incomplete state");
    check(
        contains(manifest.c_str(), "\"response_diagnostics_v1_path\":\"response/diagnostics/solver.v1.json\""),
        "GMRES failure manifest links response diagnostics");
    check(
        contains(manifest.c_str(), "\"response_progress_v1_path\":\"response/progress.v1.json\""),
        "GMRES failure manifest links response progress");
    check(
        contains(manifest.c_str(), "\"frequency_point_paths\":[]"),
        "GMRES failure manifest does not claim completed frequency points");

    char diagnostics_path[256]{};
    std::snprintf(
        diagnostics_path,
        sizeof(diagnostics_path),
        "%s/response/diagnostics/solver.v1.json",
        output_directory);
    const std::string diagnostics = read_text_file(diagnostics_path);
    check(contains(diagnostics.c_str(), "\"status\":\"solve_error\""), "GMRES failure diagnostics artifact records solve_error");
    check(
        contains(diagnostics.c_str(), "\"completed_frequency_point_count\":0"),
        "GMRES failure diagnostics artifact records zero completed points");
    check(
        contains(diagnostics.c_str(), "\"restart_iterations_for_frequency\":1"),
        "GMRES failure diagnostics artifact records restart iterations");
    check(
        contains(diagnostics.c_str(), "\"stop_reason\":\"max_iterations\""),
        "GMRES failure diagnostics artifact records stop reason");
    check(
        contains(diagnostics.c_str(), "\"stagnation_detected\":false"),
        "GMRES failure diagnostics artifact records no stagnation");
    check(
        contains(diagnostics.c_str(), "\"stagnation_iteration\":0"),
        "GMRES failure diagnostics artifact records zero stagnation iteration");
    check(
        contains(diagnostics.c_str(), "\"stagnation_relative_residual_ratio\":0"),
        "GMRES failure diagnostics artifact records zero stagnation ratio");
    check(
        contains(diagnostics.c_str(), "\"progress_interval_iterations\":128"),
        "GMRES failure diagnostics artifact records safe default progress interval");
    check(
        contains(diagnostics.c_str(), "\"operator_apply_count\":"),
        "GMRES failure diagnostics artifact records operator applications");
    check(
        contains(diagnostics.c_str(), "\"stiffness_apply_count\":"),
        "GMRES failure diagnostics artifact records stiffness applications");
    check(
        contains(diagnostics.c_str(), "\"mass_apply_count\":"),
        "GMRES failure diagnostics artifact records mass applications");
    check(
        contains(diagnostics.c_str(), "\"complex_stiffness_apply_count\":0"),
        "GMRES failure diagnostics artifact records no complex stiffness applications");
    check(
        contains(diagnostics.c_str(), "\"complex_mass_apply_count\":0"),
        "GMRES failure diagnostics artifact records no complex mass applications");
    check(
        contains(diagnostics.c_str(), "\"right_preconditioner_apply_count\":0"),
        "GMRES failure diagnostics artifact records no preconditioner applications");
    check(
        contains(diagnostics.c_str(), "\"gmres_orthogonalization_count\":"),
        "GMRES failure diagnostics artifact records orthogonalization work");
    check(
        contains(diagnostics.c_str(), "\"gmres_restart_count\":"),
        "GMRES failure diagnostics artifact records restart count telemetry");
    check(
        contains(diagnostics.c_str(), "\"progress_callback_count\":0"),
        "GMRES failure diagnostics artifact records zero progress callbacks");
    check(
        contains(diagnostics.c_str(), "\"solver_relative_tolerance\":1e-14"),
        "GMRES failure diagnostics artifact records requested tolerance");
    check(
        contains(diagnostics.c_str(), "\"rhs_l2_norm\":"),
        "GMRES failure diagnostics artifact records RHS norm");
    check(
        contains(diagnostics.c_str(), "\"initial_residual_l2_norm\":"),
        "GMRES failure diagnostics artifact records initial residual");
    check(
        contains(diagnostics.c_str(), "\"initial_relative_residual_l2_norm\":"),
        "GMRES failure diagnostics artifact records initial relative residual");
    check(
        contains(diagnostics.c_str(), "\"minimum_tracked_relative_residual_l2_norm\":"),
        "GMRES failure diagnostics artifact records minimum relative residual");
    check(
        contains(diagnostics.c_str(), "\"minimum_tracked_relative_residual_iteration\":"),
        "GMRES failure diagnostics artifact records minimum residual iteration");
    check(
        contains(diagnostics.c_str(), "\"last_tracked_relative_residual_l2_norm\":"),
        "GMRES failure diagnostics artifact records last tracked residual");
    check(
        contains(diagnostics.c_str(), "\"last_recomputed_relative_residual_l2_norm\":"),
        "GMRES failure diagnostics artifact records last recomputed residual");
    check(
        contains(diagnostics.c_str(), "\"residual_growth_factor\":"),
        "GMRES failure diagnostics artifact records residual growth");
    check(
        contains(diagnostics.c_str(), "\"krylov_preconditioner_kind\":\"none\""),
        "GMRES failure diagnostics artifact records no preconditioner");
    check(
        contains(diagnostics.c_str(), "\"krylov_preconditioner_applied\":false"),
        "GMRES failure diagnostics artifact records preconditioner not applied");
    check(
        contains(diagnostics.c_str(), "\"krylov_preconditioner_setup_status\":\"not_configured\""),
        "GMRES failure diagnostics artifact records preconditioner setup status");

    char progress_path[256]{};
    std::snprintf(
        progress_path,
        sizeof(progress_path),
        "%s/response/progress.v1.json",
        output_directory);
    const std::string progress = read_text_file(progress_path);
    check(contains(progress.c_str(), "\"status\":\"solve_error\""), "GMRES failure progress records solve_error");
    check(contains(progress.c_str(), "\"state\":\"solve_error\""), "GMRES failure progress state records solve_error");
    check(
        contains(progress.c_str(), "\"partial_artifacts_available\":true"),
        "GMRES failure progress exposes partial artifacts");

    char point_path[256]{};
    std::snprintf(
        point_path,
        sizeof(point_path),
        "%s/response/frequency_points/frequency_0000.json",
        output_directory);
    check(!file_exists(point_path), "GMRES failure does not write incomplete frequency point");

    fd::release_driven_frequency_response_result(&result);
}

void production_cpu_matrix_free_solver_respects_temporal_phase_convention_sign()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double stiffness[] = {2.0};
    const double mass[] = {1.0};
    const double drive_real[] = {1.0};
    double response_real[1]{};
    double response_imag[1]{};
    double residual_l2[1]{};
    double relative_residual_l2[1]{};
    DiagonalProductionOperator op{stiffness, mass, 1};

    fd::ProductionCpuDrivenResponseResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_production_cpu_driven_response(
            fd::ProductionCpuDrivenResponseProblem{
                1,
                frequencies_hz,
                1,
                drive_real,
                apply_diagonal_stiffness,
                apply_diagonal_mass,
                &op,
                1.0e-12,
                16,
                4,
                response_real,
                response_imag,
                1,
                residual_l2,
                relative_residual_l2,
                1,
                nullptr,
                nullptr,
                nullptr,
                nullptr,
                nullptr,
                -1.0,
            },
            &result);

    check(status == fd::FrequencyDomainStatus::ok, "production CPU phase-convention solve succeeds");
    check(result.completed_frequency_count == 1, "production CPU phase-convention solve completes one frequency");
    check(relative_residual_l2[0] < 1.0e-12, "production CPU phase-convention residual is small");
    check(std::abs(response_real[0] - 0.4) < 1.0e-12, "production CPU exp(-i omega t) response real");
    check(std::abs(response_imag[0] + 0.2) < 1.0e-12, "production CPU exp(-i omega t) response imag sign");
}

void production_cpu_matrix_free_solver_rejects_invalid_phase_convention_sign()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double stiffness[] = {2.0};
    const double mass[] = {1.0};
    const double drive_real[] = {1.0};
    double response_real[1]{};
    double response_imag[1]{};
    DiagonalProductionOperator op{stiffness, mass, 1};

    fd::ProductionCpuDrivenResponseResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_production_cpu_driven_response(
            fd::ProductionCpuDrivenResponseProblem{
                1,
                frequencies_hz,
                1,
                drive_real,
                apply_diagonal_stiffness,
                apply_diagonal_mass,
                &op,
                1.0e-12,
                16,
                4,
                response_real,
                response_imag,
                1,
                nullptr,
                nullptr,
                0,
                nullptr,
                nullptr,
                nullptr,
                nullptr,
                nullptr,
                0.0,
            },
            &result);

    check(status == fd::FrequencyDomainStatus::validation_error, "production CPU rejects invalid phase sign");
    check(contains(result.error_message, "phasor convention sign"), "production CPU invalid phase sign explains error");
}

void production_cpu_matrix_free_solver_reports_progress()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz, one_over_two_pi_hz * 2.0};
    const double stiffness[] = {2.0, 4.0};
    const double mass[] = {1.0, 2.0};
    const double drive_real[] = {1.0, 2.0};
    double response_real[4]{};
    double response_imag[4]{};
    double residual_l2[2]{};
    double relative_residual_l2[2]{};
    DiagonalProductionOperator op{stiffness, mass, 2};
    ProductionProgressRecorder recorder{};

    fd::ProductionCpuDrivenResponseResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_production_cpu_driven_response(
            fd::ProductionCpuDrivenResponseProblem{
                2,
                frequencies_hz,
                2,
                drive_real,
                apply_diagonal_stiffness,
                apply_diagonal_mass,
                &op,
                1.0e-12,
                16,
                4,
                response_real,
                response_imag,
                4,
                residual_l2,
                relative_residual_l2,
                2,
                nullptr,
                nullptr,
                record_production_progress,
                &recorder,
            },
            &result);

    check(status == fd::FrequencyDomainStatus::ok, "production CPU matrix-free progress solve succeeds");
    check(result.completed_frequency_count == 2, "production CPU progress solve completes two frequencies");
    check(recorder.event_count >= 2, "production CPU progress emits events");
    check(
        result.progress_callback_count == recorder.event_count,
        "production CPU progress telemetry counts callback publications");
    check(recorder.last_frequency_index == 1, "production CPU progress reports last frequency index");
    check(recorder.last_completed_frequency_count == 2, "production CPU progress reports completed count");
    check(recorder.last_total_frequency_count == 2, "production CPU progress reports total count");
    check(recorder.last_iteration_count > 0, "production CPU progress reports Krylov iteration");
    check(std::abs(recorder.last_frequency_hz - frequencies_hz[1]) < 1.0e-12, "production CPU progress reports frequency");
    check(recorder.last_relative_residual_l2_norm < 1.0e-12, "production CPU progress reports final residual");
    check(recorder.saw_converged, "production CPU progress reports convergence");
}

void production_cpu_matrix_free_solver_throttles_nonconverged_progress()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double stiffness[] = {2.0, 5.0};
    const double mass[] = {1.0, 3.0};
    const double drive_real[] = {1.0, 1.0};
    double response_real[2]{};
    double response_imag[2]{};
    double residual_l2[1]{};
    double relative_residual_l2[1]{};
    DiagonalProductionOperator op{stiffness, mass, 2};
    ProductionProgressRecorder recorder{};

    fd::ProductionCpuDrivenResponseResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_production_cpu_driven_response(
            fd::ProductionCpuDrivenResponseProblem{
                2,
                frequencies_hz,
                1,
                drive_real,
                apply_diagonal_stiffness,
                apply_diagonal_mass,
                &op,
                1.0e-300,
                3,
                1,
                response_real,
                response_imag,
                2,
                residual_l2,
                relative_residual_l2,
                1,
                nullptr,
                nullptr,
                record_production_progress,
                &recorder,
                nullptr,
                1.0,
                nullptr,
                nullptr,
                2,
            },
            &result);

    check(status == fd::FrequencyDomainStatus::solve_error, "throttled production CPU solve remains nonconverged");
    check(result.progress_interval_iterations == 2, "production CPU result records progress interval");
    check(
        result.progress_callback_count == recorder.event_count,
        "throttled production CPU progress telemetry counts callback publications");
    check(recorder.event_count >= 3, "throttled production CPU progress emits initial, interval, and final events");
    check(!recorder.saw_iteration_one, "production CPU progress interval suppresses iteration one callback");
    check(recorder.saw_iteration_two, "production CPU progress interval emits interval callback");
    check(recorder.last_iteration_count == 3, "production CPU progress interval still emits max-iteration callback");
}

void production_cpu_matrix_free_solver_keeps_residual_history_tail()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    constexpr std::uint64_t dof_count = 96;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    double stiffness[dof_count]{};
    double mass[dof_count]{};
    double drive_real[dof_count]{};
    double response_real[dof_count]{};
    double response_imag[dof_count]{};
    double residual_l2[1]{};
    double relative_residual_l2[1]{};
    for (std::uint64_t index = 0; index < dof_count; ++index) {
        stiffness[index] = 1.0 + static_cast<double>(index % 17);
        mass[index] = 0.25 + 0.01 * static_cast<double>(index % 11);
        drive_real[index] = 1.0 + 0.125 * static_cast<double>(index % 5);
    }
    DiagonalProductionOperator op{stiffness, mass, dof_count};

    fd::ProductionCpuDrivenResponseResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_production_cpu_driven_response(
            fd::ProductionCpuDrivenResponseProblem{
                dof_count,
                frequencies_hz,
                1,
                drive_real,
                apply_diagonal_stiffness,
                apply_diagonal_mass,
                &op,
                1.0e-300,
                80,
                1,
                response_real,
                response_imag,
                dof_count,
                residual_l2,
                relative_residual_l2,
                1,
            },
            &result);

    check(status == fd::FrequencyDomainStatus::solve_error, "long nonconverged GMRES remains nonconverged");
    check(
        result.gmres_relative_residual_history_count ==
            fd::kProductionCpuGmresResidualHistoryCapacity,
        "long nonconverged GMRES fills bounded residual history");
    check(
        std::abs(
            result.gmres_relative_residual_history
                [result.gmres_relative_residual_history_count - 1] -
            result.last_recomputed_relative_residual_l2_norm) < 1.0e-14,
        "long nonconverged GMRES residual history keeps final recomputed residual");
    check(
        std::abs(result.gmres_relative_residual_history[0] - 1.0) < 1.0e-14,
        "long nonconverged GMRES residual history preserves initial residual");
}

void production_cpu_matrix_free_solver_reuses_previous_frequency_solution_as_warm_start()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double single_frequency_hz[] = {one_over_two_pi_hz};
    const double repeated_frequencies_hz[] = {one_over_two_pi_hz, one_over_two_pi_hz};
    const double stiffness[] = {2.0, 4.0};
    const double mass[] = {1.0, 2.0};
    const double drive_real[] = {1.0, 2.0};
    double single_response_real[2]{};
    double single_response_imag[2]{};
    double single_residual_l2[1]{};
    double single_relative_residual_l2[1]{};
    DiagonalProductionOperator single_op{stiffness, mass, 2};

    fd::ProductionCpuDrivenResponseResult single_result{};
    const fd::FrequencyDomainStatus single_status =
        fd::solve_production_cpu_driven_response(
            fd::ProductionCpuDrivenResponseProblem{
                2,
                single_frequency_hz,
                1,
                drive_real,
                apply_diagonal_stiffness,
                apply_diagonal_mass,
                &single_op,
                1.0e-12,
                16,
                4,
                single_response_real,
                single_response_imag,
                2,
                single_residual_l2,
                single_relative_residual_l2,
                1,
            },
            &single_result);

    double repeated_response_real[4]{};
    double repeated_response_imag[4]{};
    double repeated_residual_l2[2]{};
    double repeated_relative_residual_l2[2]{};
    DiagonalProductionOperator repeated_op{stiffness, mass, 2};

    fd::ProductionCpuDrivenResponseResult repeated_result{};
    const fd::FrequencyDomainStatus repeated_status =
        fd::solve_production_cpu_driven_response(
            fd::ProductionCpuDrivenResponseProblem{
                2,
                repeated_frequencies_hz,
                2,
                drive_real,
                apply_diagonal_stiffness,
                apply_diagonal_mass,
                &repeated_op,
                1.0e-12,
                16,
                4,
                repeated_response_real,
                repeated_response_imag,
                4,
                repeated_residual_l2,
                repeated_relative_residual_l2,
                2,
            },
            &repeated_result);

    check(single_status == fd::FrequencyDomainStatus::ok, "single-frequency warm-start baseline succeeds");
    check(repeated_status == fd::FrequencyDomainStatus::ok, "repeated-frequency warm-start solve succeeds");
    check(single_result.total_iteration_count > 0, "single-frequency baseline performs Krylov work");
    check(
        repeated_result.total_iteration_count == single_result.total_iteration_count,
        "repeated identical frequency should reuse previous solution without extra Krylov iterations");
    check(repeated_relative_residual_l2[1] < 1.0e-12, "warm-started repeated frequency residual is small");
    check(
        std::abs(repeated_response_real[2] - repeated_response_real[0]) < 1.0e-12 &&
            std::abs(repeated_response_imag[2] - repeated_response_imag[0]) < 1.0e-12,
        "warm-started repeated frequency response matches first point");
}

void production_cpu_matrix_free_solver_honors_pre_start_cancel_without_operator_work()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double stiffness[] = {2.0, 4.0};
    const double mass[] = {1.0, 2.0};
    const double drive_real[] = {1.0, 2.0};
    double response_real[2]{};
    double response_imag[2]{};
    double residual_l2[1]{};
    double relative_residual_l2[1]{};
    DiagonalProductionOperator op{stiffness, mass, 2};

    fd::ProductionCpuDrivenResponseResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_production_cpu_driven_response(
            fd::ProductionCpuDrivenResponseProblem{
                2,
                frequencies_hz,
                1,
                drive_real,
                apply_diagonal_stiffness,
                apply_diagonal_mass,
                &op,
                1.0e-12,
                16,
                4,
                response_real,
                response_imag,
                2,
                residual_l2,
                relative_residual_l2,
                1,
                cancel_immediately,
                nullptr,
            },
            &result);

    check(status == fd::FrequencyDomainStatus::interrupted, "production CPU pre-start cancel reports interrupted");
    check(result.completed_frequency_count == 0, "production CPU pre-start cancel completes no frequencies");
    check(op.stiffness_call_count == 0, "production CPU pre-start cancel performs no stiffness work");
    check(op.mass_call_count == 0, "production CPU pre-start cancel performs no mass work");
    check(response_real[0] == 0.0 && response_real[1] == 0.0, "production CPU pre-start cancel leaves real response untouched");
    check(response_imag[0] == 0.0 && response_imag[1] == 0.0, "production CPU pre-start cancel leaves imaginary response untouched");
    check(result.error_message[0] != '\0', "production CPU pre-start cancel reports an interruption reason");
}

void production_cpu_matrix_free_solver_honors_mid_frequency_cancel_without_completion()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double stiffness[] = {2.0, 5.0};
    const double mass[] = {1.0, 3.0};
    const double drive_real[] = {1.0, 1.0};
    double response_real[2]{};
    double response_imag[2]{};
    double residual_l2[1]{};
    double relative_residual_l2[1]{};
    DiagonalProductionOperator op{stiffness, mass, 2};
    CancelAfterFirstPoll cancel_state{};

    fd::ProductionCpuDrivenResponseResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_production_cpu_driven_response(
            fd::ProductionCpuDrivenResponseProblem{
                2,
                frequencies_hz,
                1,
                drive_real,
                apply_diagonal_stiffness,
                apply_diagonal_mass,
                &op,
                1.0e-16,
                8,
                1,
                response_real,
                response_imag,
                2,
                residual_l2,
                relative_residual_l2,
                1,
                cancel_after_first_poll,
                &cancel_state,
            },
            &result);

    check(status == fd::FrequencyDomainStatus::interrupted, "production CPU mid-frequency cancel reports interrupted");
    check(result.completed_frequency_count == 0, "production CPU mid-frequency cancel completes no frequency");
    check(op.stiffness_call_count > 0, "production CPU mid-frequency cancel occurs after stiffness work starts");
    check(op.mass_call_count > 0, "production CPU mid-frequency cancel occurs after mass work starts");
    check(response_real[0] == 0.0 && response_real[1] == 0.0, "production CPU mid-frequency cancel leaves real response unpublished");
    check(response_imag[0] == 0.0 && response_imag[1] == 0.0, "production CPU mid-frequency cancel leaves imaginary response unpublished");
    check(result.error_message[0] != '\0', "production CPU mid-frequency cancel reports an interruption reason");
}

void production_cpu_matrix_free_solver_rejects_overflowing_problem_size()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz, one_over_two_pi_hz * 2.0};
    const double drive_real[] = {1.0};
    const double stiffness[] = {2.0};
    const double mass[] = {1.0};
    DiagonalProductionOperator op{stiffness, mass, 1};

    fd::ProductionCpuDrivenResponseResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_production_cpu_driven_response(
            fd::ProductionCpuDrivenResponseProblem{
                std::numeric_limits<std::uint64_t>::max(),
                frequencies_hz,
                2,
                drive_real,
                apply_diagonal_stiffness,
                apply_diagonal_mass,
                &op,
                1.0e-12,
                16,
                4,
            },
            &result);

    check(
        status == fd::FrequencyDomainStatus::validation_error,
        "production CPU rejects overflowing problem size");
    check(
        contains(result.error_message, "overflows"),
        "production CPU overflow rejection explains problem size overflow");
    check(result.completed_frequency_count == 0, "overflowing production CPU solve completes no frequencies");
    check(op.stiffness_call_count == 0, "overflowing production CPU solve performs no stiffness work");
    check(op.mass_call_count == 0, "overflowing production CPU solve performs no mass work");
}

void production_cpu_matrix_free_solver_rejects_nonfinite_operator_output()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double stiffness[] = {std::numeric_limits<double>::infinity(), 4.0};
    const double mass[] = {1.0, 2.0};
    const double drive_real[] = {1.0, 2.0};
    double response_real[2]{};
    double response_imag[2]{};
    double residual_l2[1]{};
    double relative_residual_l2[1]{};
    DiagonalProductionOperator op{stiffness, mass, 2};

    fd::ProductionCpuDrivenResponseResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_production_cpu_driven_response(
            fd::ProductionCpuDrivenResponseProblem{
                2,
                frequencies_hz,
                1,
                drive_real,
                apply_diagonal_stiffness,
                apply_diagonal_mass,
                &op,
                1.0e-12,
                16,
                4,
                response_real,
                response_imag,
                2,
                residual_l2,
                relative_residual_l2,
                1,
            },
            &result);

    check(
        status == fd::FrequencyDomainStatus::operator_error,
        "production CPU rejects non-finite matrix-free operator output");
    check(result.completed_frequency_count == 0, "non-finite operator output completes no frequencies");
    check(contains(result.error_message, "non-finite"), "non-finite operator output explains failure");
    check(response_real[0] == 0.0 && response_real[1] == 0.0, "non-finite operator output leaves real response unpublished");
    check(response_imag[0] == 0.0 && response_imag[1] == 0.0, "non-finite operator output leaves imaginary response unpublished");
}

void production_cpu_lane_does_not_fallback_to_tiny_validation_solver()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double stiffness_diagonal[] = {2.0, 4.0};
    const double mass_diagonal[] = {1.0, 2.0};
    const double drive_real[] = {1.0, 2.0};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 2.211e5;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
    request.tiny_validation_problem.enabled = true;
    request.tiny_validation_problem.tangent_dof_count = 2;
    request.tiny_validation_problem.stiffness_diagonal = stiffness_diagonal;
    request.tiny_validation_problem.mass_diagonal = mass_diagonal;
    request.tiny_validation_problem.drive_real = drive_real;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(
        status == fd::FrequencyDomainStatus::unavailable,
        "production CPU lane without MFEM operator payload reports unavailable");
    check(result.completed_frequency_count == 0, "production CPU lane does not solve validation frequencies");
    check(contains(result.error_message, "production CPU"), "production CPU lane names missing operator payload");
    check(
        contains(result.diagnostics_json, "\"requested_execution_lane\":\"production_cpu\""),
        "production CPU diagnostics report lane");
    check(
        contains(result.diagnostics_json, "\"completed_frequency_point_count\":0"),
        "production CPU unavailable diagnostics report completed frequency point count");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "production CPU lane rejects validation fallback");
    check(
        !contains(result.diagnostics_json, "\"tiny_validation_solver\":true"),
        "production CPU lane does not run tiny validation solver");
    fd::release_driven_frequency_response_result(&result);

    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_gpu;
    fd::DrivenFrequencyResponseSolveResult gpu_result{};
    const fd::FrequencyDomainStatus gpu_status =
        fd::solve_driven_frequency_response(request, &gpu_result);

    check(
        gpu_status == fd::FrequencyDomainStatus::unavailable,
        "production GPU lane reports unavailable until a GPU frequency-domain solver exists");
    check(gpu_result.completed_frequency_count == 0, "production GPU lane does not solve validation frequencies");
    check(contains(gpu_result.error_message, "production GPU"), "production GPU lane names missing solver");
    check(
        contains(gpu_result.diagnostics_json, "\"requested_execution_lane\":\"production_gpu\""),
        "production GPU diagnostics report lane");
    check(
        contains(gpu_result.diagnostics_json, "\"completed_frequency_point_count\":0"),
        "production GPU unavailable diagnostics report completed frequency point count");
    check(
        contains(gpu_result.diagnostics_json, "\"validation_fallback_used\":false"),
        "production GPU lane rejects validation fallback");
    check(
        !contains(gpu_result.diagnostics_json, "\"tiny_validation_solver\":true"),
        "production GPU lane does not run tiny validation solver");
    fd::release_driven_frequency_response_result(&gpu_result);
}

void production_cpu_periodic_airbox_dynamic_demag_is_explicitly_unavailable()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const std::uint64_t magnetostatic_periodic_node_pairs[] = {0, 1};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 2.211e5;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
    request.requires_periodic_airbox_dynamic_demag = true;
    request.magnetic_periodic_constraint_set_count = 1;
    request.magnetostatic_periodic_constraint_set_count = 1;
    request.periodic_airbox_delta_m_tangent_dof_count = 2;
    request.periodic_airbox_delta_phi_dof_count = 2;
    request.periodic_airbox_magnetostatic_periodic_node_pairs =
        magnetostatic_periodic_node_pairs;
    request.periodic_airbox_magnetostatic_periodic_node_pair_count = 1;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(
        status == fd::FrequencyDomainStatus::unavailable,
        "production CPU periodic-airbox dynamic demag reports unavailable until coupled block exists");
    check(
        contains(result.error_message, "periodic-airbox dynamic demag"),
        "periodic-airbox dynamic demag unavailable reason is explicit");
    check(
        contains(result.diagnostics_json, "\"requested_magnetostatic_bc\":\"periodic_airbox_k0\""),
        "diagnostics report requested magnetostatic BC");
    check(
        contains(result.diagnostics_json, "\"resolved_magnetostatic_bc\":\"periodic_airbox_k0\""),
        "diagnostics report resolved magnetostatic BC");
    check(
        contains(result.diagnostics_json, "\"magnetic_periodic_constraint_set_count\":1"),
        "diagnostics report magnetic periodic constraint count");
    check(
        contains(result.diagnostics_json, "\"magnetostatic_periodic_constraint_set_count\":1"),
        "diagnostics report magnetostatic periodic constraint count");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "periodic-airbox demag request does not fall back to validation");
    fd::release_driven_frequency_response_result(&result);
}

void production_cpu_periodic_airbox_dynamic_demag_writes_bc_artifacts()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const std::uint64_t magnetostatic_periodic_node_pairs[] = {0, 1};
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-periodic-airbox-unavailable-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&frequencies_hz)));

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 2.211e5;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
    request.requires_periodic_airbox_dynamic_demag = true;
    request.magnetic_periodic_constraint_set_count = 1;
    request.magnetostatic_periodic_constraint_set_count = 1;
    request.periodic_airbox_delta_m_tangent_dof_count = 2;
    request.periodic_airbox_delta_phi_dof_count = 2;
    request.periodic_airbox_magnetostatic_periodic_node_pairs =
        magnetostatic_periodic_node_pairs;
    request.periodic_airbox_magnetostatic_periodic_node_pair_count = 1;
    request.output_directory = output_directory;
    request.write_partial_artifacts = true;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(
        status == fd::FrequencyDomainStatus::unavailable,
        "periodic-airbox dynamic demag artifact run reports unavailable");
    check(
        contains(result.artifact_manifest_path, "frequency_domain/manifest.v1.json"),
        "periodic-airbox unavailable artifact run reports manifest path");
    check(
        contains(result.result_json, "frequency_domain/manifest.v1.json"),
        "periodic-airbox unavailable result JSON reports manifest path");

    const std::string manifest = read_text_file(result.artifact_manifest_path);
    check(
        contains(manifest.c_str(), "\"response_diagnostics_v1_path\":\"response/diagnostics/solver.v1.json\""),
        "periodic-airbox manifest links response diagnostics");
    check(
        contains(manifest.c_str(), "\"frequency_point_paths\":[\"response/frequency_points/frequency_0000.json\"]"),
        "periodic-airbox unavailable manifest links frequency point metadata");
    check(
        contains(manifest.c_str(), "\"periodic_pairs_v1_path\":\"mesh/periodic_pairs.v1.json\""),
        "periodic-airbox unavailable manifest links periodic pairs artifact");
    check(
        contains(manifest.c_str(), "\"requested_spin_wave_bc\":\"periodic\""),
        "periodic-airbox unavailable manifest records requested spin-wave BC");
    check(
        contains(manifest.c_str(), "\"resolved_spin_wave_bc\":\"periodic\""),
        "periodic-airbox unavailable manifest records resolved spin-wave BC");
    check(
        contains(manifest.c_str(), "\"delta_m_tangent_dof_count\":2"),
        "periodic-airbox unavailable manifest records delta_m tangent DOFs");
    check(
        contains(manifest.c_str(), "\"delta_phi_dof_count\":2"),
        "periodic-airbox unavailable manifest records delta_phi DOFs");
    check(
        contains(manifest.c_str(), "\"coupled_complex_dof_count\":4"),
        "periodic-airbox unavailable manifest records coupled complex DOFs");
    check(
        contains(manifest.c_str(), "\"requested_magnetic_bc\":\"periodic\""),
        "periodic-airbox manifest records requested magnetic periodic BC");
    check(
        contains(manifest.c_str(), "\"resolved_magnetic_bc\":\"periodic\""),
        "periodic-airbox manifest records resolved magnetic periodic BC");
    check(
        contains(manifest.c_str(), "\"requested_magnetostatic_bc\":\"periodic_airbox_k0\""),
        "periodic-airbox manifest records requested magnetostatic BC");
    check(
        contains(manifest.c_str(), "\"resolved_magnetostatic_bc\":\"periodic_airbox_k0\""),
        "periodic-airbox manifest records resolved magnetostatic BC");
    check(
        contains(manifest.c_str(), "\"periodic_airbox_coupled_block_solver\":false"),
        "periodic-airbox unavailable manifest records coupled-block solver is inactive");
    check(
        contains(manifest.c_str(), "\"mfem_coupled_block_assembly\":false"),
        "periodic-airbox unavailable manifest does not claim MFEM coupled-block assembly");
    check(
        contains(manifest.c_str(), "\"dynamic_demag_operator_source\":\"unassembled_mfem_periodic_airbox_coupled_block\""),
        "periodic-airbox unavailable manifest records missing MFEM coupled-block source");

    char diagnostics_path[256]{};
    std::snprintf(
        diagnostics_path,
        sizeof(diagnostics_path),
        "%s/response/diagnostics/solver.v1.json",
        output_directory);
    const std::string diagnostics = read_text_file(diagnostics_path);
    check(
        contains(diagnostics.c_str(), "\"requested_magnetic_bc\":\"periodic\""),
        "periodic-airbox diagnostics record requested magnetic periodic BC");
    check(
        contains(diagnostics.c_str(), "\"resolved_magnetic_bc\":\"periodic\""),
        "periodic-airbox diagnostics record resolved magnetic periodic BC");
    check(
        contains(diagnostics.c_str(), "\"requested_magnetostatic_bc\":\"periodic_airbox_k0\""),
        "periodic-airbox diagnostics record requested magnetostatic BC");
    check(
        contains(diagnostics.c_str(), "\"resolved_magnetostatic_bc\":\"periodic_airbox_k0\""),
        "periodic-airbox diagnostics record resolved magnetostatic BC");
    check(
        contains(diagnostics.c_str(), "\"magnetic_periodic_constraint_set_count\":1"),
        "periodic-airbox diagnostics record magnetic periodic constraint count");
    check(
        contains(diagnostics.c_str(), "\"magnetostatic_periodic_constraint_set_count\":1"),
        "periodic-airbox diagnostics record magnetostatic periodic constraint count");
    check(
        contains(diagnostics.c_str(), "\"validation_fallback_used\":false"),
        "periodic-airbox diagnostics record no validation fallback");
    check(
        contains(diagnostics.c_str(), "\"periodic_airbox_coupled_block_solver\":false"),
        "periodic-airbox unavailable diagnostics record coupled-block solver is inactive");
    check(
        contains(diagnostics.c_str(), "\"mfem_coupled_block_assembly\":false"),
        "periodic-airbox unavailable diagnostics do not claim MFEM coupled-block assembly");
    check(
        contains(diagnostics.c_str(), "\"dynamic_demag_operator_source\":\"unassembled_mfem_periodic_airbox_coupled_block\""),
        "periodic-airbox unavailable diagnostics record missing MFEM coupled-block source");

    char progress_path[256]{};
    std::snprintf(
        progress_path,
        sizeof(progress_path),
        "%s/response/progress.v1.json",
        output_directory);
    const std::string progress = read_text_file(progress_path);
    check(
        contains(progress.c_str(), "\"written_frequency_point_artifacts\":1"),
        "periodic-airbox unavailable progress reports written frequency point metadata");
    check(
        contains(progress.c_str(), "\"partial_artifacts_available\":true"),
        "periodic-airbox unavailable progress reports partial artifacts");

    char periodic_pairs_path[256]{};
    std::snprintf(
        periodic_pairs_path,
        sizeof(periodic_pairs_path),
        "%s/mesh/periodic_pairs.v1.json",
        output_directory);
    const std::string periodic_pairs = read_text_file(periodic_pairs_path);
    check(
        contains(periodic_pairs.c_str(), "\"pair_family\":\"magnetostatic_delta_phi\""),
        "periodic-airbox unavailable periodic-pair metadata records the delta_phi pair family");
    check(
        contains(periodic_pairs.c_str(), "\"unknown_family\":\"delta_phi\""),
        "periodic-airbox unavailable periodic-pair metadata records the delta_phi unknown family");
    check(
        contains(periodic_pairs.c_str(), "\"pair_id\":\"magnetostatic-delta-phi-0000\""),
        "periodic-airbox unavailable periodic-pair metadata records the magnetostatic pair id");
    check(
        contains(periodic_pairs.c_str(), "\"source_marker\":\"delta_phi_node:0\""),
        "periodic-airbox unavailable periodic-pair metadata records the delta_phi source marker");
    check(
        contains(periodic_pairs.c_str(), "\"destination_marker\":\"delta_phi_node:1\""),
        "periodic-airbox unavailable periodic-pair metadata records the delta_phi destination marker");

    char frequency_point_path[256]{};
    std::snprintf(
        frequency_point_path,
        sizeof(frequency_point_path),
        "%s/response/frequency_points/frequency_0000.json",
        output_directory);
    const std::string frequency_point = read_text_file(frequency_point_path);
    check(
        contains(frequency_point.c_str(), "\"status\":\"unavailable\""),
        "periodic-airbox frequency point metadata records unavailable status");
    check(
        contains(frequency_point.c_str(), "\"requested_magnetostatic_bc\":\"periodic_airbox_k0\""),
        "periodic-airbox frequency point metadata records requested magnetostatic BC");
    check(
        contains(frequency_point.c_str(), "\"delta_m_tangent_dof_count\":2"),
        "periodic-airbox frequency point metadata records delta_m tangent DOFs");
    check(
        contains(frequency_point.c_str(), "\"delta_phi_dof_count\":2"),
        "periodic-airbox frequency point metadata records delta_phi DOFs");
    check(
        contains(frequency_point.c_str(), "\"demag_contribution\":{\"status\":\"unavailable\""),
        "periodic-airbox frequency point metadata records unavailable demag contribution");
    check(
        contains(frequency_point.c_str(), "\"unsupported_reason\":\"periodic_airbox_missing_demag_provider_or_coupled_block\""),
        "periodic-airbox frequency point metadata records missing provider/coupled-block reason");
    check(
        contains(frequency_point.c_str(), "\"operator_source\":\"unassembled_mfem_periodic_airbox_coupled_block\""),
        "periodic-airbox unavailable frequency point records missing MFEM coupled-block source");
    check(
        contains(frequency_point.c_str(), "\"mfem_coupled_block_assembly\":false"),
        "periodic-airbox unavailable frequency point does not claim MFEM coupled-block assembly");

    fd::release_driven_frequency_response_result(&result);
}

void production_cpu_periodic_airbox_dynamic_demag_solves_explicit_coupled_block()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const std::uint64_t magnetostatic_periodic_node_pairs[] = {0, 1};
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-periodic-airbox-coupled-block-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&frequencies_hz)));
    const double stiffness_matrix[] = {
        2.0, 0.0, 0.25, 0.0,
        0.0, 3.0, -0.5, 0.0,
        0.25, -0.5, 4.0, 0.0,
        0.0, 0.0, 0.0, 5.0,
    };
    const double mass_matrix[] = {
        1.0, 0.0, 0.0, 0.0,
        0.0, 1.5, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0,
    };
    const double drive_real[] = {1.0, 0.5, 0.0, 0.0};
    const double drive_imag[] = {0.0, 0.0, 0.0, 0.0};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 2.211e5;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
    request.requires_periodic_airbox_dynamic_demag = true;
    request.magnetic_periodic_constraint_set_count = 1;
    request.magnetostatic_periodic_constraint_set_count = 1;
    request.periodic_airbox_delta_m_tangent_dof_count = 2;
    request.periodic_airbox_delta_phi_dof_count = 2;
    request.periodic_airbox_magnetostatic_periodic_node_pairs =
        magnetostatic_periodic_node_pairs;
    request.periodic_airbox_magnetostatic_periodic_node_pair_count = 1;
    request.periodic_airbox_coupled_block_problem.enabled = true;
    request.periodic_airbox_coupled_block_problem.delta_m_tangent_dof_count = 2;
    request.periodic_airbox_coupled_block_problem.delta_phi_dof_count = 2;
    request.periodic_airbox_coupled_block_problem.stiffness_matrix_row_major = stiffness_matrix;
    request.periodic_airbox_coupled_block_problem.mass_matrix_row_major = mass_matrix;
    request.periodic_airbox_coupled_block_problem.drive_real = drive_real;
    request.periodic_airbox_coupled_block_problem.drive_imag = drive_imag;
    request.output_directory = output_directory;
    request.write_partial_artifacts = true;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(
        status == fd::FrequencyDomainStatus::ok,
        "production CPU periodic-airbox dynamic demag solves an explicit coupled block");
    check(result.completed_frequency_count == 1, "explicit coupled block solves the requested frequency");
    check(
        contains(result.diagnostics_json, "\"periodic_airbox_coupled_block_solver\":true"),
        "explicit coupled block diagnostics report the coupled solver");
    check(
        contains(result.diagnostics_json, "\"dynamic_demag_operator_source\":\"explicit_coupled_block_payload\""),
        "explicit coupled block diagnostics identify the supplied operator source");
    check(
        contains(result.diagnostics_json, "\"mfem_coupled_block_assembly\":false"),
        "explicit coupled block diagnostics do not claim MFEM assembly");
    check(
        contains(result.diagnostics_json, "\"delta_m_tangent_dof_count\":2"),
        "explicit coupled block diagnostics record delta_m tangent DOFs");
    check(
        contains(result.diagnostics_json, "\"delta_phi_dof_count\":2"),
        "explicit coupled block diagnostics record delta_phi DOFs");
    check(
        contains(result.diagnostics_json, "\"phi_nullspace_detected\":false"),
        "explicit coupled block diagnostics do not report a phi nullspace when phi block is pinned");
    check(
        contains(result.diagnostics_json, "\"phi_gauge_policy\":\"not_required\""),
        "explicit coupled block diagnostics report gauge is not required for pinned phi block");
    check(
        contains(result.diagnostics_json, "\"phi_gauge_constraint_applied\":false"),
        "explicit coupled block diagnostics do not apply gauge for pinned phi block");
    check(
        contains(result.result_json, "\"status\":\"ok\""),
        "explicit coupled block result JSON reports ok");
    check(
        contains(result.result_json, "\"max_abs_response\""),
        "explicit coupled block result JSON reports response amplitude");
    check(
        contains(result.artifact_manifest_path, "frequency_domain/manifest.v1.json"),
        "explicit coupled block reports a manifest path");

    const std::string manifest = read_text_file(result.artifact_manifest_path);
    check(
        contains(manifest.c_str(), "\"status\":\"ready\""),
        "explicit coupled block manifest records ready artifact status");
    check(
        contains(manifest.c_str(), "\"periodic_airbox_coupled_block_solver\":true"),
        "explicit coupled block manifest records solver provenance");
    check(
        contains(manifest.c_str(), "\"response_sweep_v1_path\":\"response/magnetic_response_sweep.v1.json\""),
        "explicit coupled block manifest links response sweep v1");
    check(
        contains(manifest.c_str(), "\"response_sweep_v2_path\":\"response/magnetic_response_sweep.v2.json\""),
        "explicit coupled block manifest links response sweep v2");
    check(
        contains(manifest.c_str(), "\"response_sweep_resource_key\":\"/v2/sessions/current/analysis/frequency-domain/response/magnetic-sweep\""),
        "explicit coupled block manifest links response sweep resource");
    check(
        contains(manifest.c_str(), "\"dynamic_demag_operator_source\":\"explicit_coupled_block_payload\""),
        "explicit coupled block manifest identifies the supplied operator source");
    check(
        contains(manifest.c_str(), "\"dynamic_demag_k_available\":false"),
        "explicit coupled block manifest does not promote dynamic demag-k availability before MFEM assembly");
    check(
        contains(manifest.c_str(), "\"phi_gauge_policy\":\"not_required\""),
        "explicit coupled block manifest records that gauge is not required");
    check(
        contains(manifest.c_str(), "\"frequency_point_paths\":[\"response/frequency_points/frequency_0000.json\"]"),
        "explicit coupled block manifest links solved frequency point metadata");
    check(
        contains(manifest.c_str(), "\"periodic_pairs_v1_path\":\"mesh/periodic_pairs.v1.json\""),
        "explicit coupled block manifest links periodic-pair metadata");

    char periodic_pairs_path[256]{};
    std::snprintf(
        periodic_pairs_path,
        sizeof(periodic_pairs_path),
        "%s/mesh/periodic_pairs.v1.json",
        output_directory);
    const std::string periodic_pairs = read_text_file(periodic_pairs_path);
    check(
        contains(periodic_pairs.c_str(), "\"source\":\"native_fem_frequency_domain_coupled_block\""),
        "explicit coupled block writes periodic-pair metadata with native coupled-block source");
    check(
        contains(periodic_pairs.c_str(), "\"magnetostatic_periodic_node_pair_count\":1"),
        "explicit coupled block periodic-pair metadata records magnetostatic node pairs");
    check(
        contains(periodic_pairs.c_str(), "\"pair_family\":\"magnetostatic_delta_phi\""),
        "explicit coupled block periodic-pair metadata records the delta_phi pair family");
    check(
        contains(periodic_pairs.c_str(), "\"unknown_family\":\"delta_phi\""),
        "explicit coupled block periodic-pair metadata records the delta_phi unknown family");
    check(
        contains(periodic_pairs.c_str(), "\"pair_id\":\"magnetostatic-delta-phi-0000\""),
        "explicit coupled block periodic-pair metadata records the magnetostatic pair id");
    check(
        contains(periodic_pairs.c_str(), "\"source_marker\":\"delta_phi_node:0\""),
        "explicit coupled block periodic-pair metadata records the delta_phi source marker");
    check(
        contains(periodic_pairs.c_str(), "\"destination_marker\":\"delta_phi_node:1\""),
        "explicit coupled block periodic-pair metadata records the delta_phi destination marker");

    char sweep_v1_path[256]{};
    char sweep_v2_path[256]{};
    std::snprintf(
        sweep_v1_path,
        sizeof(sweep_v1_path),
        "%s/response/magnetic_response_sweep.v1.json",
        output_directory);
    std::snprintf(
        sweep_v2_path,
        sizeof(sweep_v2_path),
        "%s/response/magnetic_response_sweep.v2.json",
        output_directory);
    const std::string sweep_v1 = read_text_file(sweep_v1_path);
    const std::string sweep_v2 = read_text_file(sweep_v2_path);
    check(
        contains(sweep_v1.c_str(), "\"schema_version\":\"magnetic_response_sweep.v1\""),
        "explicit coupled block writes response sweep v1");
    check(
        contains(sweep_v1.c_str(), "\"point_count\":1"),
        "explicit coupled block response sweep v1 records point count");
    check(
        contains(sweep_v1.c_str(), "\"demag_contribution\":{\"status\":\"solved\""),
        "explicit coupled block response sweep includes solved demag contribution");
    check(
        contains(sweep_v2.c_str(), "\"schema_version\":\"magnetic_response_sweep.v2\""),
        "explicit coupled block writes response sweep v2");
    check(
        contains(sweep_v2.c_str(), "\"frequency_point_artifact_paths\":[\"response/frequency_points/frequency_0000.json\"]"),
        "explicit coupled block response sweep v2 links frequency point metadata");

    char frequency_point_path[256]{};
    std::snprintf(
        frequency_point_path,
        sizeof(frequency_point_path),
        "%s/response/frequency_points/frequency_0000.json",
        output_directory);
    const std::string frequency_point = read_text_file(frequency_point_path);
    check(
        contains(frequency_point.c_str(), "\"schema_version\":\"frequency_response_point.v1\""),
        "explicit coupled block frequency point uses response point schema");
    check(
        contains(frequency_point.c_str(), "\"status\":\"ok\""),
        "explicit coupled block frequency point records ok status");
    check(
        contains(frequency_point.c_str(), "\"demag_contribution\":{\"status\":\"solved\""),
        "explicit coupled block frequency point records solved demag contribution");
    check(
        contains(frequency_point.c_str(), "\"operator_source\":\"explicit_coupled_block_payload\""),
        "explicit coupled block frequency point identifies the supplied operator source");
    check(
        contains(frequency_point.c_str(), "\"mfem_coupled_block_assembly\":false"),
        "explicit coupled block frequency point does not claim MFEM assembly");
    check(
        contains(frequency_point.c_str(), "\"delta_phi_complex\""),
        "explicit coupled block frequency point records delta_phi complex response");
    check(
        contains(frequency_point.c_str(), "\"phi_gauge_policy\":\"not_required\""),
        "explicit coupled block frequency point records gauge is not required");

    fd::release_driven_frequency_response_result(&result);
}

void production_cpu_periodic_airbox_dynamic_demag_requires_constraint_sets_before_coupled_block()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-periodic-airbox-missing-constraints-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&frequencies_hz)));
    const double stiffness_matrix[] = {
        2.0, 0.0, 0.25, 0.0,
        0.0, 3.0, -0.5, 0.0,
        0.25, -0.5, 4.0, 0.0,
        0.0, 0.0, 0.0, 5.0,
    };
    const double mass_matrix[] = {
        1.0, 0.0, 0.0, 0.0,
        0.0, 1.5, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0,
    };
    const double drive_real[] = {1.0, 0.5, 0.0, 0.0};
    const double drive_imag[] = {0.0, 0.0, 0.0, 0.0};

    auto make_request = [&]() {
        fd::DrivenFrequencyResponseSolveRequest request{};
        request.solve_request.operator_request.node_count = 1;
        request.solve_request.operator_request.tangent_dof_count = 2;
        request.solve_request.operator_request.alpha = 0.01;
        request.solve_request.operator_request.gamma0 = 2.211e5;
        request.solve_request.frequencies_hz = frequencies_hz;
        request.solve_request.frequency_count = 1;
        request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
        request.requires_periodic_airbox_dynamic_demag = true;
        request.periodic_airbox_delta_m_tangent_dof_count = 2;
        request.periodic_airbox_delta_phi_dof_count = 1;
        request.periodic_airbox_coupled_block_problem.enabled = true;
        request.periodic_airbox_coupled_block_problem.delta_m_tangent_dof_count = 2;
        request.periodic_airbox_coupled_block_problem.delta_phi_dof_count = 1;
        request.periodic_airbox_coupled_block_problem.stiffness_matrix_row_major = stiffness_matrix;
        request.periodic_airbox_coupled_block_problem.mass_matrix_row_major = mass_matrix;
        request.periodic_airbox_coupled_block_problem.drive_real = drive_real;
        request.periodic_airbox_coupled_block_problem.drive_imag = drive_imag;
        return request;
    };

    {
        fd::DrivenFrequencyResponseSolveRequest request = make_request();
        request.magnetic_periodic_constraint_set_count = 0;
        request.magnetostatic_periodic_constraint_set_count = 1;

        fd::DrivenFrequencyResponseSolveResult result{};
        const fd::FrequencyDomainStatus status =
            fd::solve_driven_frequency_response(request, &result);

        check(
            status == fd::FrequencyDomainStatus::validation_error,
            "periodic-airbox coupled block rejects missing magnetic periodic constraint set");
        check(
            contains(result.diagnostics_json, "\"validation_error\":\"periodic_airbox_missing_periodic_constraint_sets\""),
            "missing magnetic constraint-set rejection is machine-readable");
        check(
            !contains(result.diagnostics_json, "\"periodic_airbox_coupled_block_solver\":true"),
            "missing magnetic constraint-set rejection does not enter coupled block solver");
        fd::release_driven_frequency_response_result(&result);
    }

    {
        fd::DrivenFrequencyResponseSolveRequest request = make_request();
        request.magnetic_periodic_constraint_set_count = 1;
        request.magnetostatic_periodic_constraint_set_count = 0;
        request.output_directory = output_directory;
        request.write_partial_artifacts = true;

        fd::DrivenFrequencyResponseSolveResult result{};
        const fd::FrequencyDomainStatus status =
            fd::solve_driven_frequency_response(request, &result);

        check(
            status == fd::FrequencyDomainStatus::validation_error,
            "periodic-airbox coupled block rejects missing magnetostatic periodic constraint set");
        check(
            contains(result.diagnostics_json, "\"validation_error\":\"periodic_airbox_missing_periodic_constraint_sets\""),
            "missing magnetostatic constraint-set rejection is machine-readable");
        check(
            !contains(result.diagnostics_json, "\"periodic_airbox_coupled_block_solver\":true"),
            "missing magnetostatic constraint-set rejection does not enter coupled block solver");
        check(
            contains(result.artifact_manifest_path, "frequency_domain/manifest.v1.json"),
            "missing magnetostatic constraint-set rejection reports a manifest path");

        const std::string manifest = read_text_file(result.artifact_manifest_path);
        check(
            contains(manifest.c_str(), "\"status\":\"validation_error\""),
            "missing magnetostatic constraint-set manifest records validation error");
        check(
            contains(manifest.c_str(), "\"validation_error\":\"periodic_airbox_missing_periodic_constraint_sets\""),
            "missing magnetostatic constraint-set manifest records machine-readable validation error");
        check(
            contains(manifest.c_str(), "\"requested_magnetostatic_bc\":\"periodic_airbox_k0\""),
            "missing magnetostatic constraint-set manifest records requested magnetostatic BC");

        char diagnostics_path[256]{};
        std::snprintf(
            diagnostics_path,
            sizeof(diagnostics_path),
            "%s/response/diagnostics/solver.v1.json",
            output_directory);
        const std::string diagnostics = read_text_file(diagnostics_path);
        check(
            contains(diagnostics.c_str(), "\"status\":\"validation_error\""),
            "missing magnetostatic constraint-set solver diagnostics records validation error");
        check(
            contains(diagnostics.c_str(), "\"validation_error\":\"periodic_airbox_missing_periodic_constraint_sets\""),
            "missing magnetostatic constraint-set solver diagnostics records machine-readable validation error");
        fd::release_driven_frequency_response_result(&result);
    }
}

void production_cpu_periodic_airbox_dynamic_demag_requires_delta_phi_dofs()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-periodic-airbox-missing-phi-dofs-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&frequencies_hz)));
    const double stiffness_matrix[] = {
        2.0, 0.0,
        0.0, 3.0,
    };
    const double mass_matrix[] = {
        1.0, 0.0,
        0.0, 1.5,
    };
    const double drive_real[] = {1.0, 0.5};
    const double drive_imag[] = {0.0, 0.0};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 2.211e5;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
    request.requires_periodic_airbox_dynamic_demag = true;
    request.magnetic_periodic_constraint_set_count = 1;
    request.magnetostatic_periodic_constraint_set_count = 1;
    request.periodic_airbox_delta_m_tangent_dof_count = 2;
    request.periodic_airbox_delta_phi_dof_count = 0;
    request.periodic_airbox_coupled_block_problem.enabled = true;
    request.periodic_airbox_coupled_block_problem.delta_m_tangent_dof_count = 2;
    request.periodic_airbox_coupled_block_problem.delta_phi_dof_count = 0;
    request.periodic_airbox_coupled_block_problem.stiffness_matrix_row_major = stiffness_matrix;
    request.periodic_airbox_coupled_block_problem.mass_matrix_row_major = mass_matrix;
    request.periodic_airbox_coupled_block_problem.drive_real = drive_real;
    request.periodic_airbox_coupled_block_problem.drive_imag = drive_imag;
    request.output_directory = output_directory;
    request.write_partial_artifacts = true;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(
        status == fd::FrequencyDomainStatus::validation_error,
        "periodic-airbox dynamic demag rejects missing delta_phi DOFs");
    check(
        contains(result.diagnostics_json, "\"validation_error\":\"periodic_airbox_missing_delta_phi_dofs\""),
        "missing delta_phi DOF rejection is machine-readable");
    check(
        !contains(result.diagnostics_json, "\"periodic_airbox_coupled_block_solver\":true"),
        "missing delta_phi DOF rejection does not enter coupled block solver");
    check(
        contains(result.artifact_manifest_path, "frequency_domain/manifest.v1.json"),
        "missing delta_phi DOF rejection reports a manifest path");

    const std::string manifest = read_text_file(result.artifact_manifest_path);
    check(
        contains(manifest.c_str(), "\"validation_error\":\"periodic_airbox_missing_delta_phi_dofs\""),
        "missing delta_phi DOF manifest records machine-readable validation error");
    check(
        contains(manifest.c_str(), "\"delta_phi_dof_count\":0"),
        "missing delta_phi DOF manifest records zero phi DOFs");
    fd::release_driven_frequency_response_result(&result);
}

void production_cpu_periodic_airbox_dynamic_demag_rejects_coupled_block_layout_mismatch()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const std::uint64_t magnetostatic_periodic_node_pairs[] = {0, 1};
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-periodic-airbox-layout-mismatch-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&frequencies_hz)));
    const double stiffness_matrix[] = {
        2.0, 0.0, 0.0, 0.0,
        0.0, 3.0, 0.0, 0.0,
        0.0, 0.0, 4.0, 0.0,
        0.0, 0.0, 0.0, 5.0,
    };
    const double mass_matrix[] = {
        1.0, 0.0, 0.0, 0.0,
        0.0, 1.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0,
    };
    const double drive_real[] = {1.0, 0.5, 0.0, 0.0};
    const double drive_imag[] = {0.0, 0.0, 0.0, 0.0};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 2.211e5;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
    request.requires_periodic_airbox_dynamic_demag = true;
    request.magnetic_periodic_constraint_set_count = 1;
    request.magnetostatic_periodic_constraint_set_count = 1;
    request.periodic_airbox_delta_m_tangent_dof_count = 2;
    request.periodic_airbox_delta_phi_dof_count = 2;
    request.periodic_airbox_magnetostatic_periodic_node_pairs =
        magnetostatic_periodic_node_pairs;
    request.periodic_airbox_magnetostatic_periodic_node_pair_count = 1;
    request.periodic_airbox_coupled_block_problem.enabled = true;
    request.periodic_airbox_coupled_block_problem.delta_m_tangent_dof_count = 2;
    request.periodic_airbox_coupled_block_problem.delta_phi_dof_count = 1;
    request.periodic_airbox_coupled_block_problem.stiffness_matrix_row_major = stiffness_matrix;
    request.periodic_airbox_coupled_block_problem.mass_matrix_row_major = mass_matrix;
    request.periodic_airbox_coupled_block_problem.drive_real = drive_real;
    request.periodic_airbox_coupled_block_problem.drive_imag = drive_imag;
    request.output_directory = output_directory;
    request.write_partial_artifacts = true;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(
        status == fd::FrequencyDomainStatus::validation_error,
        "periodic-airbox dynamic demag rejects mismatched coupled-block layout");
    check(
        contains(result.diagnostics_json, "\"validation_error\":\"periodic_airbox_coupled_block_layout_mismatch\""),
        "coupled-block layout mismatch rejection is machine-readable");
    check(
        !contains(result.diagnostics_json, "\"periodic_airbox_coupled_block_solver\":true"),
        "coupled-block layout mismatch rejection does not enter coupled block solver");
    check(
        contains(result.artifact_manifest_path, "frequency_domain/manifest.v1.json"),
        "coupled-block layout mismatch rejection reports a manifest path");

    const std::string manifest = read_text_file(result.artifact_manifest_path);
    check(
        contains(manifest.c_str(), "\"validation_error\":\"periodic_airbox_coupled_block_layout_mismatch\""),
        "coupled-block layout mismatch manifest records machine-readable validation error");
    check(
        contains(manifest.c_str(), "\"delta_phi_dof_count\":2"),
        "coupled-block layout mismatch manifest records requested phi DOFs");
    fd::release_driven_frequency_response_result(&result);
}

void production_cpu_periodic_airbox_dynamic_demag_rejects_delta_m_tangent_dof_mismatch()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const std::uint64_t magnetostatic_periodic_node_pairs[] = {0, 1};
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-periodic-airbox-delta-m-dof-mismatch-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&frequencies_hz)));
    const double stiffness_matrix[] = {
        2.0, 0.0, 0.25, 0.0,
        0.0, 3.0, -0.5, 0.0,
        0.25, -0.5, 4.0, 0.0,
        0.0, 0.0, 0.0, 5.0,
    };
    const double mass_matrix[] = {
        1.0, 0.0, 0.0, 0.0,
        0.0, 1.5, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0,
    };
    const double drive_real[] = {1.0, 0.5, 0.0, 0.0};
    const double drive_imag[] = {0.0, 0.0, 0.0, 0.0};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 2;
    request.solve_request.operator_request.tangent_dof_count = 4;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 2.211e5;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
    request.requires_periodic_airbox_dynamic_demag = true;
    request.magnetic_periodic_constraint_set_count = 1;
    request.magnetostatic_periodic_constraint_set_count = 1;
    request.periodic_airbox_delta_m_tangent_dof_count = 2;
    request.periodic_airbox_delta_phi_dof_count = 2;
    request.periodic_airbox_magnetostatic_periodic_node_pairs =
        magnetostatic_periodic_node_pairs;
    request.periodic_airbox_magnetostatic_periodic_node_pair_count = 1;
    request.periodic_airbox_coupled_block_problem.enabled = true;
    request.periodic_airbox_coupled_block_problem.delta_m_tangent_dof_count = 2;
    request.periodic_airbox_coupled_block_problem.delta_phi_dof_count = 2;
    request.periodic_airbox_coupled_block_problem.stiffness_matrix_row_major = stiffness_matrix;
    request.periodic_airbox_coupled_block_problem.mass_matrix_row_major = mass_matrix;
    request.periodic_airbox_coupled_block_problem.drive_real = drive_real;
    request.periodic_airbox_coupled_block_problem.drive_imag = drive_imag;
    request.output_directory = output_directory;
    request.write_partial_artifacts = true;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(
        status == fd::FrequencyDomainStatus::validation_error,
        "periodic-airbox dynamic demag rejects delta_m tangent DOF mismatch");
    check(
        contains(result.diagnostics_json, "\"validation_error\":\"periodic_airbox_delta_m_tangent_dof_mismatch\""),
        "delta_m tangent DOF mismatch rejection is machine-readable");
    check(
        !contains(result.diagnostics_json, "\"periodic_airbox_coupled_block_solver\":true"),
        "delta_m tangent DOF mismatch rejection does not enter coupled block solver");
    check(
        contains(result.artifact_manifest_path, "frequency_domain/manifest.v1.json"),
        "delta_m tangent DOF mismatch rejection reports a manifest path");

    const std::string manifest = read_text_file(result.artifact_manifest_path);
    check(
        contains(manifest.c_str(), "\"validation_error\":\"periodic_airbox_delta_m_tangent_dof_mismatch\""),
        "delta_m tangent DOF mismatch manifest records machine-readable validation error");
    check(
        contains(manifest.c_str(), "\"delta_m_tangent_dof_count\":2"),
        "delta_m tangent DOF mismatch manifest records requested delta_m DOFs");
    fd::release_driven_frequency_response_result(&result);
}

void production_cpu_periodic_airbox_dynamic_demag_solves_matrix_free_coupled_block_provider()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const std::uint64_t magnetostatic_periodic_node_pairs[] = {0, 1};
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-periodic-airbox-matrix-free-coupled-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&frequencies_hz)));
    const double stiffness_diagonal[] = {2.0, 3.0, 4.0, 5.0};
    const double mass_diagonal[] = {1.0, 1.5, 0.0, 0.0};
    const double drive_real[] = {1.0, 0.5, 0.0, 0.0};
    const double drive_imag[] = {0.0, 0.0, 0.0, 0.0};
    DiagonalProductionOperator coupled_operator{
        stiffness_diagonal,
        mass_diagonal,
        4,
        0,
        0,
    };

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 2.211e5;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
    request.requires_periodic_airbox_dynamic_demag = true;
    request.magnetic_periodic_constraint_set_count = 1;
    request.magnetostatic_periodic_constraint_set_count = 1;
    request.periodic_airbox_delta_m_tangent_dof_count = 2;
    request.periodic_airbox_delta_phi_dof_count = 2;
    request.periodic_airbox_magnetostatic_periodic_node_pairs =
        magnetostatic_periodic_node_pairs;
    request.periodic_airbox_magnetostatic_periodic_node_pair_count = 1;
    request.periodic_airbox_coupled_block_problem.enabled = true;
    request.periodic_airbox_coupled_block_problem.delta_m_tangent_dof_count = 2;
    request.periodic_airbox_coupled_block_problem.delta_phi_dof_count = 2;
    request.periodic_airbox_coupled_block_problem.apply_stiffness = apply_diagonal_stiffness;
    request.periodic_airbox_coupled_block_problem.apply_mass = apply_diagonal_mass;
    request.periodic_airbox_coupled_block_problem.operator_user_data = &coupled_operator;
    request.periodic_airbox_coupled_block_problem.drive_real = drive_real;
    request.periodic_airbox_coupled_block_problem.drive_imag = drive_imag;
    request.output_directory = output_directory;
    request.write_partial_artifacts = true;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(
        status == fd::FrequencyDomainStatus::ok,
        "production CPU periodic-airbox matrix-free coupled block provider solves");
    check(result.completed_frequency_count == 1, "matrix-free coupled block completes frequency");
    check(coupled_operator.stiffness_call_count > 0, "matrix-free coupled block calls stiffness provider");
    check(coupled_operator.mass_call_count > 0, "matrix-free coupled block calls mass provider");
    check(
        contains(result.diagnostics_json, "\"periodic_airbox_coupled_block_solver\":true"),
        "matrix-free coupled block diagnostics reports coupled solver");
    check(
        contains(result.diagnostics_json, "\"dynamic_demag_operator_source\":\"matrix_free_coupled_block_provider\""),
        "matrix-free coupled block diagnostics reports provider operator source");
    check(
        contains(result.diagnostics_json, "\"phi_gauge_policy\":\"matrix_free_provider_responsibility\""),
        "matrix-free coupled block diagnostics delegates phi gauge policy to the provider");
    check(
        contains(result.diagnostics_json, "\"phi_gauge_constraint_applied\":false"),
        "matrix-free coupled block diagnostics does not apply an implicit gauge row");
    check(
        contains(result.diagnostics_json, "\"coupled_residual_partition_status\":\"coupled_block\""),
        "matrix-free coupled block diagnostics records coupled residual partition status");
    check(
        contains(result.diagnostics_json, "\"coupled_block_norms\":{\"rhs_delta_m_l2_norm\":"),
        "matrix-free coupled block diagnostics records split coupled block norms");
    check(
        contains(result.diagnostics_json, "\"rhs_delta_phi_l2_norm\":"),
        "matrix-free coupled block diagnostics records delta_phi RHS norm");
    check(
        contains(result.diagnostics_json, "\"relative_residual_delta_phi_l2_norm\":"),
        "matrix-free coupled block diagnostics records delta_phi relative residual norm");

    const std::string manifest = read_text_file(result.artifact_manifest_path);
    check(
        contains(manifest.c_str(), "\"dynamic_demag_operator_source\":\"matrix_free_coupled_block_provider\""),
        "matrix-free coupled block manifest records provider operator source");
    check(
        contains(manifest.c_str(), "\"phi_gauge_policy\":\"matrix_free_provider_responsibility\""),
        "matrix-free coupled block manifest delegates phi gauge policy to the provider");
    check(
        contains(manifest.c_str(), "\"dynamic_demag_k_available\":false"),
        "matrix-free coupled block manifest does not promote dynamic demag-k availability before MFEM assembly");
    check(
        contains(manifest.c_str(), "\"coupled_residual_partition_status\":\"coupled_block\""),
        "matrix-free coupled block manifest records coupled residual partition status");
    check(
        contains(manifest.c_str(), "\"coupled_block_norms\":{\"rhs_delta_m_l2_norm\":"),
        "matrix-free coupled block manifest records split coupled block norms");

    char frequency_point_path[256]{};
    std::snprintf(
        frequency_point_path,
        sizeof(frequency_point_path),
        "%s/response/frequency_points/frequency_0000.json",
        output_directory);
    const std::string frequency_point = read_text_file(frequency_point_path);
    check(
        contains(frequency_point.c_str(), "\"operator_source\":\"matrix_free_coupled_block_provider\""),
        "matrix-free coupled block frequency point records provider operator source");
    check(
        contains(frequency_point.c_str(), "\"phi_gauge_policy\":\"matrix_free_provider_responsibility\""),
        "matrix-free coupled block frequency point delegates phi gauge policy to the provider");
    check(
        contains(frequency_point.c_str(), "\"mfem_coupled_block_assembly\":false"),
        "matrix-free coupled block frequency point does not claim MFEM assembly");
    check(
        contains(frequency_point.c_str(), "\"delta_phi_complex\""),
        "matrix-free coupled block frequency point records delta_phi response");
    fd::release_driven_frequency_response_result(&result);
}

void production_cpu_periodic_airbox_dynamic_demag_solves_mfem_demag_tangent_provider()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "production CPU periodic-airbox demag tangent provider frame succeeds");

    const fd::TangentFrameNode nodes[] = {node, node};

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 2;
    descriptor.full_dof_count = 6;
    descriptor.tangent_dof_count = 4;
    descriptor.demag_kind = fd::FrequencyDomainDemagKind::static_k0;
    descriptor.demag_enabled = true;
    descriptor.exchange_enabled = true;
    descriptor.mfem_mesh_available = true;

    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 2;
    layout.full_dof_count = 6;
    layout.tangent_dof_count = 4;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;

    const double demag_tangent_matrix[] = {
        0.5, 0.0, 0.1, 0.0,
        0.0, 0.25, 0.0, 0.1,
        0.1, 0.0, 0.5, 0.0,
        0.0, 0.1, 0.0, 0.25,
    };
    DemagTangentCallbackOperator demag_operator{
        demag_tangent_matrix,
        4,
        2,
        0,
    };
    const fd::TangentOperatorEdgeBlock exchange_edge{
        fd::FrequencyDomainOperatorTermKind::exchange,
        0,
        1,
        0.25,
    };
    const double drive_real[] = {1.0, 0.0, 1.0, 0.0};
    const std::uint64_t magnetostatic_periodic_node_pairs[] = {0, 1};
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-periodic-airbox-demag-tangent-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&frequencies_hz)));

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 2;
    request.solve_request.operator_request.tangent_dof_count = 4;
    request.solve_request.operator_request.alpha = 0.0;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.operator_request.demag_kind = fd::FrequencyDomainDemagKind::static_k0;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
    request.requires_periodic_airbox_dynamic_demag = true;
    request.magnetic_periodic_constraint_set_count = 1;
    request.magnetostatic_periodic_constraint_set_count = 1;
    request.periodic_airbox_delta_m_tangent_dof_count = 4;
    request.periodic_airbox_delta_phi_dof_count = 2;
    request.periodic_airbox_magnetostatic_periodic_node_pairs =
        magnetostatic_periodic_node_pairs;
    request.periodic_airbox_magnetostatic_periodic_node_pair_count = 1;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = nodes;
    request.mfem_validation_problem.exchange_edges = &exchange_edge;
    request.mfem_validation_problem.exchange_edge_count = 1;
    request.mfem_validation_problem.static_periodic_node_pairs =
        magnetostatic_periodic_node_pairs;
    request.mfem_validation_problem.static_periodic_node_pair_count = 1;
    request.mfem_validation_problem.apply_demag_tangent_with_potential =
        apply_demag_tangent_with_potential_callback;
    request.mfem_validation_problem.demag_tangent_user_data = &demag_operator;
    request.mfem_validation_problem.drive_real = drive_real;
    request.output_directory = output_directory;
    request.operator_diagnostics_json =
        "{\"schema_version\":\"frequency_domain_operator_diagnostics.v1\","
        "\"domain_mesh_mode\":\"generated_frozen_magnetic_submesh\"}";

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(
        status == fd::FrequencyDomainStatus::ok,
        "production CPU periodic-airbox demag tangent provider solve succeeds");
    check(
        result.completed_frequency_count == 1,
        "production CPU periodic-airbox demag tangent provider completes frequency");
    check(
        demag_operator.call_count > 0,
        "production CPU periodic-airbox demag tangent provider is invoked");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "periodic-airbox demag tangent provider rejects validation fallback");
    check(
        contains(result.diagnostics_json, "\"requested_magnetostatic_bc\":\"periodic_airbox_k0\""),
        "periodic-airbox demag tangent provider diagnostics report requested magnetostatic BC");
    check(
        contains(result.diagnostics_json, "\"periodic_airbox_coupled_block_solver\":true"),
        "periodic-airbox demag tangent-with-potential provider enters a coupled-block solve");
    check(
        contains(result.diagnostics_json, "\"dynamic_demag_operator_source\":\"matrix_free_mfem_demag_phi_consistency_schur_provider\""),
        "periodic-airbox demag tangent-with-potential provider diagnostics reports phi-consistency Schur provider source");
    check(
        contains(result.diagnostics_json, "\"krylov_preconditioner_variant\":\"graph_demag_coarse\""),
        "periodic-airbox demag tangent-with-potential provider diagnostics reports graph-aware preconditioner variant");
    check(
        contains(result.diagnostics_json, "\"coupled_residual_partition_status\":\"magnetic_schur_phi_consistency_provider\""),
        "periodic-airbox demag tangent-with-potential provider diagnostics reports Schur residual partition");
    check(
        contains(result.diagnostics_json, "\"static_periodic_reduced_magnetic_solve\":true"),
        "periodic-airbox demag tangent-with-potential provider solves in reduced static-periodic magnetic space");
    check(
        contains(result.diagnostics_json, "\"magnetic_krylov_dof_count\":2"),
        "periodic-airbox demag tangent-with-potential provider reports reduced magnetic Krylov DOFs");
    check(
        contains(result.diagnostics_json, "\"coupled_block_norms\":{\"rhs_delta_m_l2_norm\":"),
        "periodic-airbox demag tangent-with-potential provider diagnostics records coupled split norms");
    check(
        contains(result.diagnostics_json, "\"rhs_delta_phi_l2_norm\":0"),
        "periodic-airbox demag tangent-with-potential provider diagnostics reports zero phi-consistency RHS");
    check(
        extract_json_double(
            result.diagnostics_json,
            "\"response_delta_phi_l2_norm\"") > 0.0,
        "periodic-airbox demag tangent-with-potential provider solves a nonzero delta_phi unknown");
    check(
        !contains(result.diagnostics_json, "periodic_airbox_missing_demag_provider_or_coupled_block"),
        "periodic-airbox demag tangent provider does not report coupled-block unavailable");
    check(
        contains(result.artifact_manifest_path, "frequency_domain/manifest.v1.json"),
        "periodic-airbox demag tangent provider reports manifest path");
    const std::string manifest = read_text_file(result.artifact_manifest_path);
    check(
        contains(manifest.c_str(), "\"spin_wave_bc\":{\"kind\":\"periodic\"}"),
        "periodic-airbox demag tangent provider manifest records public periodic spin-wave BC");
    check(
        !contains(manifest.c_str(), "\"spin_wave_bc\":{\"kind\":\"static_periodic\"}"),
        "periodic-airbox demag tangent provider manifest does not expose internal static-periodic reduction as spin-wave BC");
    check(
        contains(manifest.c_str(), "\"requested_magnetostatic_bc\":\"periodic_airbox_k0\""),
        "periodic-airbox demag tangent provider manifest records requested magnetostatic BC");
    check(
        contains(manifest.c_str(), "\"dynamic_demag_operator_source\":\"matrix_free_mfem_demag_phi_consistency_schur_provider\""),
        "periodic-airbox demag tangent-with-potential provider manifest records phi-consistency Schur source");
    check(
        contains(manifest.c_str(), "\"coupled_residual_partition_status\":\"magnetic_schur_phi_consistency_provider\""),
        "periodic-airbox demag tangent-with-potential provider manifest records Schur residual partition");
    check(
        contains(manifest.c_str(), "\"coupled_block_norms\":{\"rhs_delta_m_l2_norm\":"),
        "periodic-airbox demag tangent provider manifest records magnetic split norms");
    check(
        contains(manifest.c_str(), "\"domain_mesh_mode\":\"generated_frozen_magnetic_submesh\""),
        "periodic-airbox demag tangent provider manifest records frozen magnetic submesh workflow");
    char solver_diagnostics_path[256]{};
    std::snprintf(
        solver_diagnostics_path,
        sizeof(solver_diagnostics_path),
        "%s/response/diagnostics/solver.v1.json",
        output_directory);
    const std::string solver_diagnostics = read_text_file(solver_diagnostics_path);
    check(
        !contains(solver_diagnostics.c_str(), ",,"),
        "periodic-airbox demag tangent provider solver diagnostics avoid duplicate JSON separators");
    check(
        contains(solver_diagnostics.c_str(), "\"coupled_residual_partition_status\":\"magnetic_schur_phi_consistency_provider\""),
        "periodic-airbox demag tangent-with-potential provider solver diagnostics records Schur residual partition");
    check(
        contains(solver_diagnostics.c_str(), "\"static_periodic_reduced_magnetic_solve\":true"),
        "periodic-airbox demag tangent-with-potential provider solver diagnostics records reduced static-periodic solve");
    check(
        contains(solver_diagnostics.c_str(), "\"magnetic_krylov_dof_count\":2"),
        "periodic-airbox demag tangent-with-potential provider solver diagnostics records reduced magnetic Krylov DOFs");
    check(
        contains(solver_diagnostics.c_str(), "\"krylov_preconditioner_variant\":\"graph_demag_coarse\""),
        "periodic-airbox demag tangent-with-potential provider solver diagnostics records graph-aware preconditioner variant");
    check(
        contains(solver_diagnostics.c_str(), "\"right_preconditioner_auto_disabled\":false"),
        "periodic-airbox demag tangent-with-potential provider does not auto-disable graph preconditioner by default");
    check(
        contains(solver_diagnostics.c_str(), "\"right_preconditioner_probe_disable_relative_threshold\":1"),
        "periodic-airbox demag tangent-with-potential provider records default auto-disable threshold");
    check(
        contains(solver_diagnostics.c_str(), "\"schur_preconditioner_quality_status\":"),
        "periodic-airbox demag tangent-with-potential provider classifies Schur preconditioner quality");
    check(
        contains(solver_diagnostics.c_str(), "\"coupled_block_norms\":{\"rhs_delta_m_l2_norm\":"),
        "periodic-airbox demag tangent provider solver diagnostics records magnetic split norms");
    check(
        contains(
            solver_diagnostics.c_str(),
            "\"domain_mesh_mode\":\"generated_frozen_magnetic_submesh\""),
        "periodic-airbox demag tangent provider solver diagnostics records frozen magnetic submesh workflow");

    char point_path[256]{};
    std::snprintf(
        point_path,
        sizeof(point_path),
        "%s/response/frequency_points/frequency_0000.json",
        output_directory);
    const std::string point = read_text_file(point_path);
    check(
        contains(point.c_str(), "\"requested_magnetostatic_bc\":\"periodic_airbox_k0\""),
        "periodic-airbox demag tangent provider point records requested magnetostatic BC");
    check(
        contains(point.c_str(), "\"demag_contribution\":{\"status\":\"solved\""),
        "periodic-airbox demag tangent provider point records solved demag contribution");
    check(
        contains(point.c_str(), "\"operator_source\":\"matrix_free_mfem_demag_phi_consistency_schur_provider\""),
        "periodic-airbox demag tangent-with-potential provider point records phi-consistency Schur source");
    check(
        contains(point.c_str(), "\"delta_phi_complex\":[["),
        "periodic-airbox demag tangent-with-potential provider point records solved delta_phi unknown");
    check(
        !contains(point.c_str(), "\"provider_delta_phi_is_coupled_unknown\":false"),
        "periodic-airbox demag tangent-with-potential provider point no longer labels delta_phi as provider-only output");
    check(
        contains(point.c_str(), "\"h_demag_complex\":[["),
        "periodic-airbox phi-consistency coupled provider emits dynamic h_demag artifact");
    check(
        contains(point.c_str(), "\"h_demag_seam_validation_status\":\"ok\""),
        "periodic-airbox phi-consistency coupled provider validates dynamic h_demag seam");
    fd::release_driven_frequency_response_result(&result);
}

void production_cpu_periodic_airbox_dynamic_demag_can_force_demag_coarse_preconditioner()
{
    ScopedEnvVar forced_variant("FULLMAG_FMR_RESPONSE_PRECONDITIONER_VARIANT", "demag_coarse");
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "forced preconditioner periodic-airbox frame succeeds");

    const fd::TangentFrameNode nodes[] = {node, node};

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 2;
    descriptor.full_dof_count = 6;
    descriptor.tangent_dof_count = 4;
    descriptor.demag_kind = fd::FrequencyDomainDemagKind::static_k0;
    descriptor.demag_enabled = true;
    descriptor.exchange_enabled = true;
    descriptor.mfem_mesh_available = true;

    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 2;
    layout.full_dof_count = 6;
    layout.tangent_dof_count = 4;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;

    const double demag_tangent_matrix[] = {
        0.5, 0.0, 0.1, 0.0,
        0.0, 0.25, 0.0, 0.1,
        0.1, 0.0, 0.5, 0.0,
        0.0, 0.1, 0.0, 0.25,
    };
    DemagTangentCallbackOperator demag_operator{
        demag_tangent_matrix,
        4,
        2,
        0,
    };
    const fd::TangentOperatorEdgeBlock exchange_edge{
        fd::FrequencyDomainOperatorTermKind::exchange,
        0,
        1,
        0.25,
    };
    const double drive_real[] = {1.0, 0.0, 0.5, 0.0};
    const std::uint64_t magnetostatic_periodic_node_pairs[] = {0, 1};
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-periodic-airbox-forced-preconditioner-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&frequencies_hz)));

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 2;
    request.solve_request.operator_request.tangent_dof_count = 4;
    request.solve_request.operator_request.alpha = 0.0;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.operator_request.demag_kind = fd::FrequencyDomainDemagKind::static_k0;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
    request.requires_periodic_airbox_dynamic_demag = true;
    request.magnetic_periodic_constraint_set_count = 1;
    request.magnetostatic_periodic_constraint_set_count = 1;
    request.periodic_airbox_delta_m_tangent_dof_count = 4;
    request.periodic_airbox_delta_phi_dof_count = 2;
    request.periodic_airbox_magnetostatic_periodic_node_pairs =
        magnetostatic_periodic_node_pairs;
    request.periodic_airbox_magnetostatic_periodic_node_pair_count = 1;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = nodes;
    request.mfem_validation_problem.exchange_edges = &exchange_edge;
    request.mfem_validation_problem.exchange_edge_count = 1;
    request.mfem_validation_problem.apply_demag_tangent_with_potential =
        apply_demag_tangent_with_potential_callback;
    request.mfem_validation_problem.demag_tangent_user_data = &demag_operator;
    request.mfem_validation_problem.drive_real = drive_real;
    request.output_directory = output_directory;
    request.operator_diagnostics_json =
        "{\"schema_version\":\"frequency_domain_operator_diagnostics.v1\","
        "\"domain_mesh_mode\":\"generated_frozen_magnetic_submesh\"}";

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(
        status == fd::FrequencyDomainStatus::ok,
        "forced demag-coarse periodic-airbox solve succeeds");
    check(
        contains(result.diagnostics_json, "\"krylov_preconditioner_variant\":\"demag_coarse\""),
        "forced demag-coarse diagnostics report selected preconditioner variant");
    check(
        !contains(result.diagnostics_json, "\"krylov_preconditioner_variant\":\"graph_demag_coarse\""),
        "forced demag-coarse diagnostics do not report graph-aware variant");

    char solver_diagnostics_path[256]{};
    std::snprintf(
        solver_diagnostics_path,
        sizeof(solver_diagnostics_path),
        "%s/response/diagnostics/solver.v1.json",
        output_directory);
    const std::string solver_diagnostics = read_text_file(solver_diagnostics_path);
    check(
        contains(solver_diagnostics.c_str(), "\"krylov_preconditioner_variant\":\"demag_coarse\""),
        "forced demag-coarse solver diagnostics records selected variant");

    fd::release_driven_frequency_response_result(&result);
}

void production_cpu_periodic_airbox_dynamic_demag_writes_phi_consistency_artifacts_without_exchange_graph()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    fd::TangentFrameNode nodes[2]{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 2, nodes, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "production CPU periodic-airbox solve-error frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 2;
    descriptor.full_dof_count = 6;
    descriptor.tangent_dof_count = 4;
    descriptor.demag_kind = fd::FrequencyDomainDemagKind::static_k0;
    descriptor.demag_enabled = true;
    descriptor.mfem_mesh_available = true;

    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 2;
    layout.full_dof_count = 6;
    layout.tangent_dof_count = 4;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;

    const double demag_tangent_matrix[] = {
        0.5, 0.1, 0.0, 0.0,
        0.1, 0.25, 0.0, 0.0,
        0.0, 0.0, 0.75, 0.2,
        0.0, 0.0, 0.2, 0.4,
    };
    DemagTangentCallbackOperator demag_operator{
        demag_tangent_matrix,
        4,
        2,
        0,
    };
    const double drive_real[] = {1.0, 2.0, 3.0, 4.0};
    const std::uint64_t magnetostatic_periodic_node_pairs[] = {0, 1};
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-periodic-airbox-demag-tangent-no-exchange-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&frequencies_hz)));

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 2;
    request.solve_request.operator_request.tangent_dof_count = 4;
    request.solve_request.operator_request.alpha = 0.0;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.operator_request.demag_kind = fd::FrequencyDomainDemagKind::static_k0;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
    request.requires_periodic_airbox_dynamic_demag = true;
    request.magnetic_periodic_constraint_set_count = 1;
    request.magnetostatic_periodic_constraint_set_count = 1;
    request.periodic_airbox_delta_m_tangent_dof_count = 4;
    request.periodic_airbox_delta_phi_dof_count = 2;
    request.periodic_airbox_magnetostatic_periodic_node_pairs =
        magnetostatic_periodic_node_pairs;
    request.periodic_airbox_magnetostatic_periodic_node_pair_count = 1;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = nodes;
    request.mfem_validation_problem.apply_demag_tangent_with_potential =
        apply_demag_tangent_with_potential_callback;
    request.mfem_validation_problem.demag_tangent_user_data = &demag_operator;
    request.mfem_validation_problem.drive_real = drive_real;
    request.output_directory = output_directory;
    request.solve_request.write_response_fields = true;
    request.write_partial_artifacts = true;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(
        status == fd::FrequencyDomainStatus::ok,
        "production CPU periodic-airbox phi-consistency provider without exchange graph solves");
    check(result.completed_frequency_count == 1, "no-exchange phi-consistency run completes one frequency");
    check(
        contains(result.artifact_manifest_path, "frequency_domain/manifest.v1.json"),
        "no-exchange phi-consistency run reports manifest path");
    check(
        contains(result.result_json, "frequency_domain/manifest.v1.json"),
        "no-exchange phi-consistency result JSON reports manifest path");

    const std::string manifest = read_text_file(result.artifact_manifest_path);
    check(contains(manifest.c_str(), "\"status\":\"ready\""), "no-exchange phi-consistency manifest records ready artifact status");
    check(contains(manifest.c_str(), "\"complete\":true"), "no-exchange phi-consistency manifest records complete state");
    check(
        contains(manifest.c_str(), "\"dynamic_demag_operator_source\":\"matrix_free_mfem_demag_phi_consistency_schur_provider\""),
        "no-exchange phi-consistency manifest records Schur provider source");
    check(
        contains(manifest.c_str(), "\"periodic_airbox_coupled_block_solver\":true"),
        "no-exchange phi-consistency manifest records coupled-block solver");
    check(
        contains(manifest.c_str(), "\"coupled_residual_partition_status\":\"magnetic_schur_phi_consistency_provider\""),
        "no-exchange phi-consistency manifest records Schur residual partition");
    check(
        contains(manifest.c_str(), "\"phi_gauge_policy\":\"mean_zero\""),
        "no-exchange phi-consistency manifest records explicit mean-zero phi gauge");
    check(
        contains(manifest.c_str(), "\"phi_gauge_constraint_applied\":true"),
        "no-exchange phi-consistency manifest records applied phi gauge constraint");

    char diagnostics_path[256]{};
    char progress_path[256]{};
    char periodic_pairs_path[256]{};
    std::snprintf(
        diagnostics_path,
        sizeof(diagnostics_path),
        "%s/response/diagnostics/solver.v1.json",
        output_directory);
    std::snprintf(
        progress_path,
        sizeof(progress_path),
        "%s/response/progress.v1.json",
        output_directory);
    std::snprintf(
        periodic_pairs_path,
        sizeof(periodic_pairs_path),
        "%s/mesh/periodic_pairs.v1.json",
        output_directory);
    const std::string diagnostics = read_text_file(diagnostics_path);
    const std::string progress = read_text_file(progress_path);
    check(
        contains(diagnostics.c_str(), "\"status\":\"ready\""),
        "no-exchange phi-consistency diagnostics records ready artifact status");
    check(
        contains(diagnostics.c_str(), "\"dynamic_demag_operator_source\":\"matrix_free_mfem_demag_phi_consistency_schur_provider\""),
        "no-exchange phi-consistency diagnostics records Schur provider source");
    check(
        contains(diagnostics.c_str(), "\"krylov_preconditioner_variant\":\"demag_coarse\""),
        "no-exchange phi-consistency diagnostics records demag-coarse preconditioner variant");
    check(
        contains(diagnostics.c_str(), "\"coupled_block_norms\":{\"rhs_delta_m_l2_norm\":"),
        "no-exchange phi-consistency diagnostics records coupled split norms");
    check(
        extract_json_double(diagnostics.c_str(), "\"response_delta_phi_l2_norm\"") > 0.0,
        "no-exchange phi-consistency diagnostics records nonzero delta_phi response norm");
    check(
        contains(diagnostics.c_str(), "\"phi_gauge_policy\":\"mean_zero\""),
        "no-exchange phi-consistency diagnostics records explicit mean-zero phi gauge");
    check(
        contains(diagnostics.c_str(), "\"phi_gauge_constraint_applied\":true"),
        "no-exchange phi-consistency diagnostics records applied phi gauge constraint");
    check(
        contains(progress.c_str(), "\"status\":\"ready\""),
        "no-exchange phi-consistency progress records ready artifact status");
    check(
        contains(progress.c_str(), "\"completed_frequency_points\":1"),
        "no-exchange phi-consistency progress records one completed point");
    check(
        file_exists(periodic_pairs_path),
        "no-exchange phi-consistency run writes periodic-pair metadata");

    char point_path[256]{};
    std::snprintf(
        point_path,
        sizeof(point_path),
        "%s/response/frequency_points/frequency_0000.json",
        output_directory);
    const std::string point = read_text_file(point_path);
    check(
        contains(point.c_str(), "\"operator_source\":\"matrix_free_mfem_demag_phi_consistency_schur_provider\""),
        "no-exchange phi-consistency point records Schur provider source");
    check(
        contains(point.c_str(), "\"delta_phi_complex\":[["),
        "no-exchange phi-consistency point records solved delta_phi unknown");
    check(
        contains(point.c_str(), "\"phi_gauge_policy\":\"mean_zero\""),
        "no-exchange phi-consistency point records explicit mean-zero phi gauge");
    check(
        contains(point.c_str(), "\"phi_gauge_constraint_applied\":true"),
        "no-exchange phi-consistency point records applied phi gauge constraint");

    fd::release_driven_frequency_response_result(&result);
}

void production_cpu_periodic_airbox_dynamic_demag_reports_k0_delta_phi_seam_mismatch_residual()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    fd::TangentFrameNode nodes[3]{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 3, nodes, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "production CPU periodic-airbox seam-mismatch frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 3;
    descriptor.full_dof_count = 9;
    descriptor.tangent_dof_count = 6;
    descriptor.demag_kind = fd::FrequencyDomainDemagKind::static_k0;
    descriptor.demag_enabled = true;
    descriptor.mfem_mesh_available = true;

    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 3;
    layout.full_dof_count = 9;
    layout.tangent_dof_count = 6;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;

    const double demag_tangent_matrix[] = {
        0.5, 0.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 0.5, 0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.5, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.5, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0, 0.5, 0.0,
        0.0, 0.0, 0.0, 0.0, 0.0, 0.5,
    };
    DemagTangentCallbackOperator demag_operator{
        demag_tangent_matrix,
        6,
        3,
        0,
    };
    const double drive_real[] = {1.0, 2.0, 3.0, 4.0, 5.0, 6.0};
    const std::uint64_t magnetostatic_periodic_node_pairs[] = {0, 1, 0, 2};
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-periodic-airbox-k0-delta-phi-seam-mismatch-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&frequencies_hz)));

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 3;
    request.solve_request.operator_request.tangent_dof_count = 6;
    request.solve_request.operator_request.alpha = 0.0;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.operator_request.demag_kind = fd::FrequencyDomainDemagKind::static_k0;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
    request.requires_periodic_airbox_dynamic_demag = true;
    request.magnetic_periodic_constraint_set_count = 1;
    request.magnetostatic_periodic_constraint_set_count = 1;
    request.periodic_airbox_delta_m_tangent_dof_count = 6;
    request.periodic_airbox_delta_phi_dof_count = 3;
    request.periodic_airbox_magnetostatic_periodic_node_pairs =
        magnetostatic_periodic_node_pairs;
    request.periodic_airbox_magnetostatic_periodic_node_pair_count = 2;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = nodes;
    request.mfem_validation_problem.apply_demag_tangent_with_potential =
        apply_demag_tangent_with_potential_callback;
    request.mfem_validation_problem.demag_tangent_user_data = &demag_operator;
    request.mfem_validation_problem.drive_real = drive_real;
    request.output_directory = output_directory;
    request.solve_request.write_response_fields = true;
    request.write_partial_artifacts = true;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(
        status == fd::FrequencyDomainStatus::validation_error,
        "production CPU periodic-airbox rejects k0 delta_phi seam mismatch");
    check(
        contains(result.diagnostics_json, "\"validation_error\":\"periodic_airbox_delta_phi_response_validation_error\""),
        "k0 delta_phi seam mismatch diagnostics name postsolve validation error");
    check(
        contains(result.diagnostics_json, "\"delta_phi_seam_validation_status\":\"mismatch\""),
        "k0 delta_phi seam mismatch diagnostics record seam status");
    check(
        extract_json_double(result.diagnostics_json, "\"delta_phi_seam_max_after_offset\"") > 0.0,
        "k0 delta_phi seam mismatch diagnostics preserve seam residual");
    check(
        extract_json_double(result.diagnostics_json, "\"delta_phi_seam_best_constant_offset_real\"") != 0.0,
        "k0 delta_phi seam mismatch diagnostics preserve best real offset");

    fd::release_driven_frequency_response_result(&result);
}

void production_gpu_periodic_airbox_dynamic_demag_solves_mfem_demag_tangent_provider()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    fd::TangentFrameNode nodes[2]{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 2, nodes, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "production GPU periodic-airbox provider frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 2;
    descriptor.full_dof_count = 6;
    descriptor.tangent_dof_count = 4;
    descriptor.demag_kind = fd::FrequencyDomainDemagKind::static_k0;
    descriptor.demag_enabled = true;
    descriptor.mfem_mesh_available = true;

    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 2;
    layout.full_dof_count = 6;
    layout.tangent_dof_count = 4;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;

    const double demag_tangent_matrix[] = {
        0.5, 0.1, 0.0, 0.0,
        0.1, 0.25, 0.0, 0.0,
        0.0, 0.0, 0.75, 0.2,
        0.0, 0.0, 0.2, 0.4,
    };
    DemagTangentCallbackOperator demag_operator{
        demag_tangent_matrix,
        4,
        2,
        0,
    };
    const double drive_real[] = {1.0, 2.0, 3.0, 4.0};
    const std::uint64_t magnetostatic_periodic_node_pairs[] = {0, 1};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 2;
    request.solve_request.operator_request.tangent_dof_count = 4;
    request.solve_request.operator_request.alpha = 0.0;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.operator_request.demag_kind = fd::FrequencyDomainDemagKind::static_k0;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_gpu;
    request.requires_periodic_airbox_dynamic_demag = true;
    request.magnetic_periodic_constraint_set_count = 1;
    request.magnetostatic_periodic_constraint_set_count = 1;
    request.periodic_airbox_delta_m_tangent_dof_count = 4;
    request.periodic_airbox_delta_phi_dof_count = 2;
    request.periodic_airbox_magnetostatic_periodic_node_pairs =
        magnetostatic_periodic_node_pairs;
    request.periodic_airbox_magnetostatic_periodic_node_pair_count = 1;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = nodes;
    request.mfem_validation_problem.apply_demag_tangent_with_potential =
        apply_demag_tangent_with_potential_callback;
    request.mfem_validation_problem.demag_tangent_user_data = &demag_operator;
    request.mfem_validation_problem.drive_real = drive_real;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

#if FULLMAG_HAS_CUDA_RUNTIME
    check(
        status == fd::FrequencyDomainStatus::ok,
        "production GPU periodic-airbox demag tangent provider solve succeeds");
    check(
        result.completed_frequency_count == 1,
        "production GPU periodic-airbox demag tangent provider completes frequency");
    check(
        demag_operator.call_count > 0,
        "production GPU periodic-airbox demag tangent provider is invoked");
    check(
        contains(result.diagnostics_json, "\"requested_execution_lane\":\"production_gpu\""),
        "production GPU periodic-airbox provider diagnostics preserve the requested GPU lane");
    check(
        contains(result.diagnostics_json, "\"resolved_execution_lane\":\"production_gpu\""),
        "production GPU periodic-airbox provider diagnostics preserve the resolved GPU lane");
    check(
        contains(result.diagnostics_json, "\"dynamic_demag_operator_source\":\"matrix_free_mfem_demag_phi_consistency_schur_provider\""),
        "production GPU periodic-airbox diagnostics report phi-consistency Schur provider source");
    check(
        !contains(result.diagnostics_json, "periodic_airbox_dynamic_demag_gpu_unsupported"),
        "production GPU periodic-airbox provider does not report unsupported dynamic demag");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "production GPU periodic-airbox provider does not use validation fallback");
#else
    check(
        status == fd::FrequencyDomainStatus::unavailable,
        "production GPU periodic-airbox demag remains unavailable without CUDA runtime");
#endif
    fd::release_driven_frequency_response_result(&result);
}

void production_cpu_periodic_airbox_phi_consistency_solve_error_writes_bounded_artifacts()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    fd::TangentFrameNode nodes[2]{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 2, nodes, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "periodic-airbox phi-consistency solve-error frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 2;
    descriptor.full_dof_count = 6;
    descriptor.tangent_dof_count = 4;
    descriptor.demag_kind = fd::FrequencyDomainDemagKind::static_k0;
    descriptor.demag_enabled = true;
    descriptor.mfem_mesh_available = true;

    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 2;
    layout.full_dof_count = 6;
    layout.tangent_dof_count = 4;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;

    const double demag_tangent_matrix[] = {
        0.5, 0.1, 0.0, 0.0,
        0.1, 0.25, 0.0, 0.0,
        0.0, 0.0, 0.75, 0.2,
        0.0, 0.0, 0.2, 0.4,
    };
    DemagTangentCallbackOperator demag_operator{
        demag_tangent_matrix,
        4,
        2,
        0,
    };
    const double drive_real[] = {1.0, 2.0, 3.0, 4.0};
    const std::uint64_t magnetostatic_periodic_node_pairs[] = {0, 1};
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-periodic-airbox-phi-solve-error-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&frequencies_hz)));

    ScopedEnvVar response_rtol("FULLMAG_FEM_FREQUENCY_RESPONSE_RTOL", "1e-14");
    ScopedEnvVar response_max_iterations(
        "FULLMAG_FEM_FREQUENCY_RESPONSE_MAX_ITERATIONS",
        "1");
    ScopedEnvVar response_restart_iterations(
        "FULLMAG_FEM_FREQUENCY_RESPONSE_RESTART_ITERATIONS",
        "1");
    ScopedEnvVar forced_canonical_preconditioner_variant(
        "FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_VARIANT",
        "none");
    ScopedEnvVar forced_legacy_preconditioner_variant(
        "FULLMAG_FMR_RESPONSE_PRECONDITIONER_VARIANT",
        "none");

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 2;
    request.solve_request.operator_request.tangent_dof_count = 4;
    request.solve_request.operator_request.alpha = 0.0;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.operator_request.demag_kind = fd::FrequencyDomainDemagKind::static_k0;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
    request.requires_periodic_airbox_dynamic_demag = true;
    request.magnetic_periodic_constraint_set_count = 1;
    request.magnetostatic_periodic_constraint_set_count = 1;
    request.periodic_airbox_delta_m_tangent_dof_count = 4;
    request.periodic_airbox_delta_phi_dof_count = 2;
    request.periodic_airbox_magnetostatic_periodic_node_pairs =
        magnetostatic_periodic_node_pairs;
    request.periodic_airbox_magnetostatic_periodic_node_pair_count = 1;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = nodes;
    request.mfem_validation_problem.apply_demag_tangent_with_potential =
        apply_demag_tangent_with_potential_callback;
    request.mfem_validation_problem.demag_tangent_user_data = &demag_operator;
    request.mfem_validation_problem.drive_real = drive_real;
    request.output_directory = output_directory;
    request.solve_request.write_response_fields = true;
    request.write_partial_artifacts = true;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(
        status == fd::FrequencyDomainStatus::solve_error,
        "periodic-airbox phi-consistency GMRES failure reports solve_error");
    check(
        contains(result.artifact_manifest_path, "frequency_domain/manifest.v1.json"),
        "periodic-airbox phi-consistency solve_error reports manifest path");
    check(
        contains(result.result_json, "\"status\":\"solve_error\""),
        "periodic-airbox phi-consistency solve_error result JSON records status");
    check(
        contains(result.result_json, "frequency_domain/manifest.v1.json"),
        "periodic-airbox phi-consistency solve_error result JSON records manifest path");
    check(
        contains(result.diagnostics_json, "\"coupled_residual_partition_status\":\"magnetic_schur_phi_consistency_provider\""),
        "periodic-airbox phi-consistency solve_error direct diagnostics records Schur residual partition");
    check(
        contains(result.diagnostics_json, "\"coupled_block_norms\":{\"rhs_delta_m_l2_norm\":"),
        "periodic-airbox phi-consistency solve_error direct diagnostics records coupled split norms");
    check(
        contains(result.diagnostics_json, "\"relative_residual_delta_m_l2_norm\":"),
        "periodic-airbox phi-consistency solve_error direct diagnostics records magnetic residual share");
    check(
        contains(result.diagnostics_json, "\"relative_residual_delta_phi_l2_norm\":"),
        "periodic-airbox phi-consistency solve_error direct diagnostics records phi residual share");

    const std::string manifest = read_text_file(result.artifact_manifest_path);
    check(contains(manifest.c_str(), "\"status\":\"solve_error\""), "phi-consistency solve_error manifest records solve_error");
    check(contains(manifest.c_str(), "\"complete\":false"), "phi-consistency solve_error manifest records incomplete state");
    check(
        contains(manifest.c_str(), "\"periodic_airbox_coupled_block_solver\":true"),
        "phi-consistency solve_error manifest records coupled-block solver boundary");
    check(
        contains(manifest.c_str(), "\"dynamic_demag_operator_source\":\"matrix_free_mfem_demag_phi_consistency_schur_provider\""),
        "phi-consistency solve_error manifest records Schur provider source");
    check(
        contains(manifest.c_str(), "\"resolved_execution_lane\":\"production_cpu\""),
        "phi-consistency solve_error manifest records resolved execution lane");
    check(
        contains(manifest.c_str(), "\"diagnostics\":{\"requested_execution_lane\":\"production_cpu\",\"resolved_execution_lane\":\"production_cpu\""),
        "phi-consistency solve_error manifest diagnostics records CPU execution lanes");
    check(
        contains(manifest.c_str(), "\"frequency_point_paths\":[]"),
        "phi-consistency solve_error manifest publishes no solved frequency points");
    check(
        contains(manifest.c_str(), "\"requested_execution\":{\"solve_equation\":\"(i omega B - L) q = f\""),
        "phi-consistency solve_error manifest records requested execution contract");
    check(
        contains(manifest.c_str(), "\"frequency_count\":1"),
        "phi-consistency solve_error manifest records requested frequency count");
    check(
        contains(manifest.c_str(), "\"write_response_fields\":true"),
        "phi-consistency solve_error manifest records response field request");
    check(
        contains(manifest.c_str(), "\"frequency_units\":\"Hz\""),
        "phi-consistency solve_error manifest records frequency units");
    check(
        contains(manifest.c_str(), "\"field_units\":\"A_per_m\""),
        "phi-consistency solve_error manifest records field units");
    check(
        contains(manifest.c_str(), "\"normalization\":\"linear_response_tangent\""),
        "phi-consistency solve_error manifest records response normalization");
    check(
        contains(manifest.c_str(), "\"llg_gamma0_si\":1"),
        "phi-consistency solve_error manifest records LLG gamma");
    check(
        contains(manifest.c_str(), "\"llg_alpha\":0"),
        "phi-consistency solve_error manifest records damping");
    check(
        contains(manifest.c_str(), "\"periodic_or_floquet\":true"),
        "phi-consistency solve_error manifest records periodic boundary family");

    char diagnostics_path[256]{};
    char progress_path[256]{};
    char periodic_pairs_path[256]{};
    std::snprintf(
        diagnostics_path,
        sizeof(diagnostics_path),
        "%s/response/diagnostics/solver.v1.json",
        output_directory);
    std::snprintf(
        progress_path,
        sizeof(progress_path),
        "%s/response/progress.v1.json",
        output_directory);
    std::snprintf(
        periodic_pairs_path,
        sizeof(periodic_pairs_path),
        "%s/mesh/periodic_pairs.v1.json",
        output_directory);
    const std::string diagnostics = read_text_file(diagnostics_path);
    const std::string progress = read_text_file(progress_path);
    const std::string periodic_pairs = read_text_file(periodic_pairs_path);
    check(
        contains(diagnostics.c_str(), "\"status\":\"solve_error\""),
        "phi-consistency solve_error diagnostics records solve_error");
    check(
        contains(diagnostics.c_str(), "\"resolved_execution_lane\":\"production_cpu\""),
        "phi-consistency solve_error diagnostics records resolved execution lane");
    check(
        contains(diagnostics.c_str(), "\"total_iteration_count\":1"),
        "phi-consistency solve_error diagnostics records attempted iteration count");
    check(
        contains(diagnostics.c_str(), "\"stop_reason\":\"max_iterations\""),
        "phi-consistency solve_error diagnostics records GMRES stop reason");
    check(
        contains(diagnostics.c_str(), "\"stagnation_detected\":false"),
        "phi-consistency solve_error diagnostics records no stagnation");
    check(
        contains(diagnostics.c_str(), "\"stagnation_iteration\":0"),
        "phi-consistency solve_error diagnostics records zero stagnation iteration");
    check(
        contains(diagnostics.c_str(), "\"stagnation_relative_residual_ratio\":0"),
        "phi-consistency solve_error diagnostics records zero stagnation ratio");
    check(
        contains(diagnostics.c_str(), "\"gmres_relative_residual_history\":["),
        "phi-consistency solve_error diagnostics records GMRES history");
    check(
        contains(diagnostics.c_str(), "\"krylov_preconditioner_requested_variant\":\"none\""),
        "phi-consistency solve_error diagnostics records forced no-preconditioner request");
    check(
        contains(diagnostics.c_str(), "\"krylov_preconditioner_variant\":\"none\""),
        "phi-consistency solve_error diagnostics records effective no-preconditioner variant");
    check(
        contains(diagnostics.c_str(), "\"krylov_preconditioner_kind\":\"none\""),
        "phi-consistency solve_error diagnostics disables the Schur right preconditioner when forced none");
    check(
        contains(diagnostics.c_str(), "\"right_preconditioner_probe_available\":false"),
        "phi-consistency solve_error diagnostics does not probe a disabled right preconditioner");
    check(
        contains(diagnostics.c_str(), "\"coupled_block_norms\":{\"rhs_delta_m_l2_norm\":"),
        "phi-consistency solve_error diagnostics records coupled split norms");
    check(
        contains(diagnostics.c_str(), "\"h_demag_seam_validation_status\":\"ok\""),
        "phi-consistency solve_error diagnostics validates diagnostic h_demag seam");
    check(
        contains(diagnostics.c_str(), "\"h_demag_seam_validation_reason\":\"evaluated_tangent_periodic_pairs\""),
        "phi-consistency solve_error diagnostics records diagnostic h_demag seam reason");
    check(
        contains(progress.c_str(), "\"status\":\"solve_error\""),
        "phi-consistency solve_error progress records solve_error");
    check(
        contains(progress.c_str(), "\"partial_artifacts_available\":true"),
        "phi-consistency solve_error progress reports bounded artifacts");
    check(
        !contains(progress.c_str(), "\"current_frequency_hz\":null"),
        "phi-consistency solve_error progress keeps failed frequency");
    check(
        contains(periodic_pairs.c_str(), "\"pair_count\":1"),
        "phi-consistency solve_error writes periodic-pair metadata");

    fd::release_driven_frequency_response_result(&result);
}

void production_gpu_periodic_airbox_dynamic_demag_rejects_explicit_coupled_block()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-periodic-airbox-gpu-unsupported-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&frequencies_hz)));
    const double stiffness_matrix[] = {
        2.0, 0.0, 0.25,
        0.0, 3.0, -0.5,
        0.25, -0.5, 4.0,
    };
    const double mass_matrix[] = {
        1.0, 0.0, 0.0,
        0.0, 1.5, 0.0,
        0.0, 0.0, 0.0,
    };
    const double drive_real[] = {1.0, 0.5, 0.0};
    const double drive_imag[] = {0.0, 0.0, 0.0};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 2.211e5;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_gpu;
    request.requires_periodic_airbox_dynamic_demag = true;
    request.magnetic_periodic_constraint_set_count = 1;
    request.magnetostatic_periodic_constraint_set_count = 1;
    request.periodic_airbox_delta_m_tangent_dof_count = 2;
    request.periodic_airbox_delta_phi_dof_count = 2;
    request.periodic_airbox_coupled_block_problem.enabled = true;
    request.periodic_airbox_coupled_block_problem.delta_m_tangent_dof_count = 2;
    request.periodic_airbox_coupled_block_problem.delta_phi_dof_count = 1;
    request.periodic_airbox_coupled_block_problem.stiffness_matrix_row_major = stiffness_matrix;
    request.periodic_airbox_coupled_block_problem.mass_matrix_row_major = mass_matrix;
    request.periodic_airbox_coupled_block_problem.drive_real = drive_real;
    request.periodic_airbox_coupled_block_problem.drive_imag = drive_imag;
    request.output_directory = output_directory;
    request.write_partial_artifacts = true;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(
        status == fd::FrequencyDomainStatus::unavailable,
        "production GPU periodic-airbox dynamic demag rejects explicit CPU coupled block payload");
    check(result.completed_frequency_count == 0, "GPU periodic-airbox rejection solves no frequencies");
    check(
        contains(result.error_message, "production GPU"),
        "GPU periodic-airbox rejection names the GPU lane");
    check(
        contains(result.diagnostics_json, "\"requested_execution_lane\":\"production_gpu\""),
        "GPU periodic-airbox diagnostics preserve requested GPU lane");
    check(
        contains(result.diagnostics_json, "\"unsupported_reason\":\"periodic_airbox_explicit_cpu_coupled_block_gpu_unsupported\""),
        "GPU periodic-airbox diagnostics reject explicit CPU coupled-block payloads");
    check(
        !contains(result.diagnostics_json, "\"periodic_airbox_coupled_block_solver\":true"),
        "GPU periodic-airbox rejection does not run the CPU explicit coupled block solver");

    char manifest_path[256]{};
    char diagnostics_path[256]{};
    std::snprintf(
        manifest_path,
        sizeof(manifest_path),
        "%s/frequency_domain/manifest.v1.json",
        output_directory);
    std::snprintf(
        diagnostics_path,
        sizeof(diagnostics_path),
        "%s/response/diagnostics/solver.v1.json",
        output_directory);
    const std::string manifest = read_text_file(manifest_path);
    const std::string diagnostics = read_text_file(diagnostics_path);
    check(
        contains(manifest.c_str(), "\"requested_execution_lane\":\"production_gpu\""),
        "GPU periodic-airbox manifest preserves requested GPU lane");
    check(
        contains(manifest.c_str(), "\"resolved_execution_lane\":\"unavailable\""),
        "GPU periodic-airbox manifest records unavailable resolved lane");
    check(
        contains(diagnostics.c_str(), "\"resolved_execution_lane\":\"unavailable\""),
        "GPU periodic-airbox artifact diagnostics record unavailable resolved lane");
    check(
        contains(diagnostics.c_str(), "\"validation_fallback_used\":false"),
        "GPU periodic-airbox artifact diagnostics record no validation fallback");

    char frequency_point_path[256]{};
    std::snprintf(
        frequency_point_path,
        sizeof(frequency_point_path),
        "%s/response/frequency_points/frequency_0000.json",
        output_directory);
    const std::string frequency_point = read_text_file(frequency_point_path);
    check(
        contains(frequency_point.c_str(), "\"unsupported_reason\":\"periodic_airbox_explicit_cpu_coupled_block_gpu_unsupported\""),
        "GPU periodic-airbox frequency point records explicit coupled-block rejection reason");
    fd::release_driven_frequency_response_result(&result);
}

void driven_response_solver_runs_assembled_mfem_validation_problem()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "boundary assembled MFEM validation frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.zeeman_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 1;
    layout.full_dof_count = 3;
    layout.tangent_dof_count = 2;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;
    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    const double drive_real[] = {1.0, 0.0};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.0;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.operator_request.include_zeeman = true;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = &node;
    request.mfem_validation_problem.h_ext_a_per_m = h_ext_a_per_m;
    request.mfem_validation_problem.drive_real = drive_real;
    request.mfem_validation_problem.observable_uniform_ms = 2.0;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(status == fd::FrequencyDomainStatus::ok, "boundary assembled MFEM validation solve succeeds");
    check(result.completed_frequency_count == 1, "boundary assembled MFEM validation completes frequency");
    check(
        contains(result.result_json, "\"max_abs_response\":0.666666666666666"),
        "boundary assembled MFEM validation result JSON reports operator response");
    check(
        contains(result.diagnostics_json, "\"assembled_mfem_operator_solver\":true"),
        "boundary assembled MFEM validation diagnostics reports assembled operator solver");
    fd::release_driven_frequency_response_result(&result);
}

void driven_response_solver_allows_zero_physical_drive_in_assembled_mfem_validation()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "zero-drive assembled MFEM validation frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.zeeman_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 1;
    layout.full_dof_count = 3;
    layout.tangent_dof_count = 2;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;
    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    const double drive_real[] = {0.0, 0.0};
    const double drive_imag[] = {0.0, 0.0};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.0;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.operator_request.include_zeeman = true;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.drive_kind = fd::FrequencyDriveKind::dynamic_field_phasor_a_per_m;
    request.require_nonzero_rhs = false;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = &node;
    request.mfem_validation_problem.h_ext_a_per_m = h_ext_a_per_m;
    request.mfem_validation_problem.drive_real = drive_real;
    request.mfem_validation_problem.drive_imag = drive_imag;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(status == fd::FrequencyDomainStatus::ok, "zero physical drive assembled MFEM validation returns ok");
    check(result.status == fd::FrequencyDomainStatus::ok, "zero physical drive assembled MFEM validation stores ok");
    check(result.completed_frequency_count == 1, "zero physical drive assembled MFEM validation completes frequency");
    check(
        contains(result.result_json, "\"max_abs_response\":0"),
        "zero physical drive assembled MFEM validation reports zero response");
    check(
        contains(result.diagnostics_json, "\"zero_drive_warning\":true"),
        "zero physical drive assembled MFEM validation emits warning diagnostic");
    check(
        contains(result.diagnostics_json, "\"zero_drive_policy\":\"zero_response_allowed\""),
        "zero physical drive assembled MFEM validation reports allowed zero-response policy");
    fd::release_driven_frequency_response_result(&result);
}

void driven_response_solver_runs_assembled_mfem_dmi_validation_problem()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    constexpr double volume = 1.0 / 6.0;
    constexpr double lumped_mass = volume * 0.25;
    constexpr double ms = 800000.0;
    constexpr double d = 2.0e-3;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    fd::TangentFrameNode nodes[4]{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 4, nodes, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "assembled MFEM DMI validation frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 4;
    descriptor.element_count = 1;
    descriptor.element_node_count = 4;
    descriptor.full_dof_count = 12;
    descriptor.tangent_dof_count = 8;
    descriptor.dmi_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 4;
    layout.full_dof_count = 12;
    layout.tangent_dof_count = 8;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;
    fd::MfemDmiElementTangentData dmi_element{};
    fill_bulk_dmi_tetra_element(dmi_element, d, volume);
    const double lumped_mass_per_node[] = {lumped_mass, lumped_mass, lumped_mass, lumped_mass};
    const double drive_real[] = {1.0, 0.0, 0.5, 0.0, -0.25, 0.0, 0.125, 0.0};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 4;
    request.solve_request.operator_request.tangent_dof_count = 8;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = nodes;
    request.mfem_validation_problem.dmi_elements = &dmi_element;
    request.mfem_validation_problem.dmi_element_count = 1;
    request.mfem_validation_problem.dmi_lumped_mass = lumped_mass_per_node;
    request.mfem_validation_problem.dmi_uniform_ms = ms;
    request.mfem_validation_problem.drive_real = drive_real;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(status == fd::FrequencyDomainStatus::ok, "assembled MFEM DMI validation solve succeeds");
    check(result.completed_frequency_count == 1, "assembled MFEM DMI validation completes frequency");
    check(
        contains(result.diagnostics_json, "\"assembled_mfem_operator_solver\":true"),
        "assembled MFEM DMI validation diagnostics reports assembled solver");
    check(
        contains(result.result_json, "\"max_abs_response\""),
        "assembled MFEM DMI validation result reports response");
    fd::release_driven_frequency_response_result(&result);
}

void production_cpu_periodic_airbox_dynamic_demag_applies_mean_zero_gauge_for_phi_nullspace()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const std::uint64_t magnetostatic_periodic_node_pairs[] = {0, 1};
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-periodic-airbox-gauge-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&frequencies_hz)));
    const double stiffness_matrix[] = {
        2.0, 0.0, 0.1, -0.1,
        0.0, 3.0, 0.2, -0.2,
        0.1, 0.2, 1.0, -1.0,
        -0.1, -0.2, -1.0, 1.0,
    };
    const double mass_matrix[] = {
        1.0, 0.0, 0.0, 0.0,
        0.0, 1.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0,
    };
    const double drive_real[] = {1.0, 0.0, 0.0, 0.0};
    const double drive_imag[] = {0.0, 0.0, 0.0, 0.0};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 2.211e5;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
    request.requires_periodic_airbox_dynamic_demag = true;
    request.magnetic_periodic_constraint_set_count = 1;
    request.magnetostatic_periodic_constraint_set_count = 1;
    request.periodic_airbox_delta_m_tangent_dof_count = 2;
    request.periodic_airbox_delta_phi_dof_count = 2;
    request.periodic_airbox_magnetostatic_periodic_node_pairs =
        magnetostatic_periodic_node_pairs;
    request.periodic_airbox_magnetostatic_periodic_node_pair_count = 1;
    request.periodic_airbox_coupled_block_problem.enabled = true;
    request.periodic_airbox_coupled_block_problem.delta_m_tangent_dof_count = 2;
    request.periodic_airbox_coupled_block_problem.delta_phi_dof_count = 2;
    request.periodic_airbox_coupled_block_problem.stiffness_matrix_row_major = stiffness_matrix;
    request.periodic_airbox_coupled_block_problem.mass_matrix_row_major = mass_matrix;
    request.periodic_airbox_coupled_block_problem.drive_real = drive_real;
    request.periodic_airbox_coupled_block_problem.drive_imag = drive_imag;
    request.output_directory = output_directory;
    request.write_partial_artifacts = true;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(
        status == fd::FrequencyDomainStatus::ok,
        "production CPU periodic-airbox explicit coupled block applies mean-zero gauge for phi nullspace");
    check(
        contains(result.diagnostics_json, "\"phi_nullspace_detected\":true"),
        "periodic-airbox gauge diagnostics report detected phi nullspace");
    check(
        contains(result.diagnostics_json, "\"phi_gauge_policy\":\"mean_zero\""),
        "periodic-airbox gauge diagnostics report mean-zero policy");
    check(
        contains(result.diagnostics_json, "\"phi_gauge_constraint_applied\":true"),
        "periodic-airbox gauge diagnostics report applied mean-zero constraint");

    const std::string manifest = read_text_file(result.artifact_manifest_path);
    check(
        contains(manifest.c_str(), "\"phi_gauge_policy\":\"mean_zero\""),
        "periodic-airbox gauge manifest records mean-zero policy");

    char frequency_point_path[256]{};
    std::snprintf(
        frequency_point_path,
        sizeof(frequency_point_path),
        "%s/response/frequency_points/frequency_0000.json",
        output_directory);
    const std::string frequency_point = read_text_file(frequency_point_path);
    check(
        contains(frequency_point.c_str(), "\"phi_gauge_policy\":\"mean_zero\""),
        "periodic-airbox gauge frequency point records mean-zero policy");
    check(
        contains(frequency_point.c_str(), "\"delta_phi_complex\""),
        "periodic-airbox gauge frequency point records solved delta_phi response");

    fd::release_driven_frequency_response_result(&result);
}

void production_cpu_lane_runs_mfem_matrix_free_response_problem()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "production CPU MFEM frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.zeeman_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 1;
    layout.full_dof_count = 3;
    layout.tangent_dof_count = 2;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;
    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    const double drive_real[] = {1.0, 0.0};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.0;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.operator_request.include_zeeman = true;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = &node;
    request.mfem_validation_problem.h_ext_a_per_m = h_ext_a_per_m;
    request.mfem_validation_problem.drive_real = drive_real;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(status == fd::FrequencyDomainStatus::ok, "production CPU MFEM matrix-free solve succeeds");
    check(result.completed_frequency_count == 1, "production CPU MFEM matrix-free solve completes frequency");
    check(
        contains(result.result_json, "\"requested_execution_lane\":\"production_cpu\""),
        "production CPU MFEM result reports lane");
    check(
        contains(result.result_json, "\"max_abs_response\":0.666666666666666"),
        "production CPU MFEM result reports operator response");
    check(
        contains(result.diagnostics_json, "\"matrix_free_solver\":true"),
        "production CPU MFEM diagnostics report matrix-free solver");
    check(
        contains(result.diagnostics_json, "\"krylov_solver\":\"gmres\""),
        "production CPU MFEM diagnostics report GMRES");
    check(
        contains(result.diagnostics_json, "\"completed_frequency_point_count\":1"),
        "production CPU MFEM diagnostics report completed frequency point count");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "production CPU MFEM diagnostics reject validation fallback");
    check(
        contains(result.diagnostics_json, "\"assembled_mfem_operator_solver\":false"),
        "production CPU MFEM diagnostics reject dense assembly path");
    fd::release_driven_frequency_response_result(&result);
}

void production_gpu_lane_runs_mfem_no_demag_response_problem()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "production GPU MFEM frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.zeeman_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 1;
    layout.full_dof_count = 3;
    layout.tangent_dof_count = 2;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;
    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    const double drive_real[] = {1.0, 0.0};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.0;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.operator_request.include_zeeman = true;
    request.solve_request.operator_request.strict_gpu = true;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_gpu;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = &node;
    request.mfem_validation_problem.h_ext_a_per_m = h_ext_a_per_m;
    request.mfem_validation_problem.drive_real = drive_real;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

#if FULLMAG_HAS_CUDA_RUNTIME
    check(status == fd::FrequencyDomainStatus::ok, "production GPU MFEM no-demag solve succeeds");
    check(result.completed_frequency_count == 1, "production GPU MFEM no-demag solve completes frequency");
    check(
        contains(result.result_json, "\"requested_execution_lane\":\"production_gpu\""),
        "production GPU MFEM result reports requested lane");
    check(
        contains(result.result_json, "\"resolved_execution_lane\":\"production_gpu\""),
        "production GPU MFEM result reports resolved lane");
    check(
        contains(result.result_json, "\"max_abs_response\":0.666666666666666"),
        "production GPU MFEM result reports operator response");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "production GPU MFEM diagnostics reject validation fallback");
    check(
        contains(result.diagnostics_json, "\"dense_block_real_solver\":false"),
        "production GPU MFEM diagnostics reject dense validation solver");
    check(
        contains(result.diagnostics_json, "\"resolved_execution_lane\":\"production_gpu\""),
        "production GPU MFEM diagnostics report resolved GPU lane");
    check(
        contains(result.diagnostics_json, "\"operator_terms_included\":[\"zeeman\"]"),
        "production GPU MFEM diagnostics report included operator terms");
    check(
        contains(result.diagnostics_json, "\"demag_tangent_operator_source\":\"none\""),
        "production GPU MFEM no-demag diagnostics report demag source");
    check(
        contains(result.result_json, "\"demag_tangent_operator_source\":\"none\""),
        "production GPU MFEM no-demag result reports demag source");
#else
    check(status == fd::FrequencyDomainStatus::unavailable, "non-CUDA production GPU solve is unavailable");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "non-CUDA production GPU diagnostics reject validation fallback");
#endif
    fd::release_driven_frequency_response_result(&result);
}

void production_gpu_lane_runs_mfem_explicit_demag_response_problem()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "production GPU explicit demag MFEM frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.zeeman_enabled = true;
    descriptor.demag_kind = fd::FrequencyDomainDemagKind::static_k0;
    descriptor.demag_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 1;
    layout.full_dof_count = 3;
    layout.tangent_dof_count = 2;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;
    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    const double demag_tangent_matrix[] = {
        0.5, 0.0,
        0.0, 0.25,
    };
    const double drive_real[] = {1.0, 0.0};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.0;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.operator_request.include_zeeman = true;
    request.solve_request.operator_request.demag_kind = fd::FrequencyDomainDemagKind::static_k0;
    request.solve_request.operator_request.strict_gpu = true;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_gpu;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = &node;
    request.mfem_validation_problem.h_ext_a_per_m = h_ext_a_per_m;
    request.mfem_validation_problem.demag_tangent_matrix_row_major = demag_tangent_matrix;
    request.mfem_validation_problem.drive_real = drive_real;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

#if FULLMAG_HAS_CUDA_RUNTIME
    check(status == fd::FrequencyDomainStatus::ok, "production GPU MFEM explicit demag solve succeeds");
    check(result.completed_frequency_count == 1, "production GPU MFEM explicit demag solve completes frequency");
    check(
        contains(result.result_json, "\"requested_execution_lane\":\"production_gpu\""),
        "production GPU explicit demag result reports requested lane");
    check(
        contains(result.result_json, "\"resolved_execution_lane\":\"production_gpu\""),
        "production GPU explicit demag result reports resolved lane");
    check(
        contains(result.diagnostics_json, "\"operator_terms_included\":[\"zeeman\",\"demag\"]"),
        "production GPU explicit demag diagnostics report included operator terms");
    check(
        contains(result.diagnostics_json, "\"demag_tangent_operator_source\":\"explicit_demag_tangent_matrix\""),
        "production GPU explicit demag diagnostics report demag source");
    check(
        contains(result.result_json, "\"demag_tangent_operator_source\":\"explicit_demag_tangent_matrix\""),
        "production GPU explicit demag result reports demag source");
    check(
        contains(result.diagnostics_json, "\"gpu_operator_solver\":true"),
        "production GPU explicit demag diagnostics report GPU operator solver");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "production GPU explicit demag diagnostics reject validation fallback");
    check(
        nearly_equal(
            extract_json_double(result.result_json, "\"max_abs_response\""),
            12.0 / 13.0,
            1.0e-12),
        "production GPU explicit demag response uses demag tangent");
#else
    check(status == fd::FrequencyDomainStatus::unavailable, "non-CUDA production GPU explicit demag solve is unavailable");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "non-CUDA production GPU explicit demag diagnostics reject validation fallback");
#endif
    fd::release_driven_frequency_response_result(&result);
}

void production_gpu_lane_rejects_potential_only_demag_provider()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "production GPU potential-only demag provider frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.zeeman_enabled = true;
    descriptor.demag_kind = fd::FrequencyDomainDemagKind::static_k0;
    descriptor.demag_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 1;
    layout.full_dof_count = 3;
    layout.tangent_dof_count = 2;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;
    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    const double demag_tangent_matrix[] = {
        0.5, 0.0,
        0.0, 0.25,
    };
    const double drive_real[] = {1.0, 0.0};
    DemagTangentCallbackOperator demag_operator{};
    demag_operator.matrix = demag_tangent_matrix;
    demag_operator.tangent_dof_count = 2;
    demag_operator.phi_dof_count = 1;

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.0;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.operator_request.include_zeeman = true;
    request.solve_request.operator_request.demag_kind = fd::FrequencyDomainDemagKind::static_k0;
    request.solve_request.operator_request.strict_gpu = true;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_gpu;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = &node;
    request.mfem_validation_problem.h_ext_a_per_m = h_ext_a_per_m;
    request.mfem_validation_problem.apply_demag_tangent_with_potential =
        apply_demag_tangent_with_potential_callback;
    request.mfem_validation_problem.demag_tangent_user_data = &demag_operator;
    request.mfem_validation_problem.drive_real = drive_real;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(
        status == fd::FrequencyDomainStatus::unavailable,
        "production GPU potential-only demag provider is unavailable");
    check(
        contains(result.diagnostics_json, "\"unsupported_reason\":\"dynamic_demag_gpu_missing_tangent_provider\""),
        "production GPU potential-only demag diagnostics report missing tangent provider");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "production GPU potential-only demag diagnostics reject validation fallback");
    fd::release_driven_frequency_response_result(&result);
}

void production_cpu_lane_runs_mfem_matrix_free_explicit_demag_response_problem()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "production CPU explicit demag MFEM frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.demag_kind = fd::FrequencyDomainDemagKind::static_k0;
    descriptor.demag_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 1;
    layout.full_dof_count = 3;
    layout.tangent_dof_count = 2;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;
    const double demag_tangent_matrix[] = {
        0.5, 0.0,
        0.0, 0.25,
    };
    const double drive_real[] = {1.0, 0.0};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.0;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.operator_request.demag_kind = fd::FrequencyDomainDemagKind::static_k0;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = &node;
    request.mfem_validation_problem.demag_tangent_matrix_row_major = demag_tangent_matrix;
    request.mfem_validation_problem.drive_real = drive_real;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(status == fd::FrequencyDomainStatus::ok, "production CPU MFEM explicit demag matrix-free solve succeeds");
    check(result.completed_frequency_count == 1, "production CPU MFEM explicit demag solve completes frequency");
    check(
        contains(result.diagnostics_json, "\"matrix_free_solver\":true"),
        "production CPU MFEM explicit demag diagnostics report matrix-free solver");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "production CPU MFEM explicit demag diagnostics reject validation fallback");
    check(
        contains(result.result_json, "\"status\":\"ok\""),
        "production CPU MFEM explicit demag result reports ok");
    fd::release_driven_frequency_response_result(&result);
}

void production_cpu_lane_runs_mfem_matrix_free_demag_callback_response_problem()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "production CPU demag callback MFEM frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.demag_kind = fd::FrequencyDomainDemagKind::static_k0;
    descriptor.demag_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 1;
    layout.full_dof_count = 3;
    layout.tangent_dof_count = 2;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;
    const double demag_tangent_matrix[] = {
        0.5, 0.0,
        0.0, 0.25,
    };
    DemagTangentCallbackOperator demag_operator{
        demag_tangent_matrix,
        2,
        0,
    };
    const double drive_real[] = {1.0, 0.0};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.0;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.operator_request.demag_kind = fd::FrequencyDomainDemagKind::static_k0;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = &node;
    request.mfem_validation_problem.apply_demag_tangent = apply_demag_tangent_callback;
    request.mfem_validation_problem.demag_tangent_user_data = &demag_operator;
    request.mfem_validation_problem.drive_real = drive_real;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(status == fd::FrequencyDomainStatus::ok, "production CPU MFEM demag callback solve succeeds");
    check(result.completed_frequency_count == 1, "production CPU MFEM demag callback completes frequency");
    const std::uint64_t iteration_count = extract_json_u64(
        result.diagnostics_json,
        "\"total_iteration_count\"");
    check(iteration_count > 0, "production CPU MFEM demag callback reports Krylov iterations");
    check(
        demag_operator.call_count == 6 + 2 * (iteration_count + 1),
        "production CPU MFEM demag callback is invoked for the extended linearity self-check and stiffness applications");
    check(
        contains(result.diagnostics_json, "\"matrix_free_solver\":true"),
        "production CPU MFEM demag callback diagnostics report matrix-free solver");
    check(
        contains(result.diagnostics_json, "\"demag_tangent_repeat_relative_error\""),
        "production CPU MFEM demag callback diagnostics report repeat determinism");
    check(
        contains(result.diagnostics_json, "\"demag_tangent_zero_after_nonzero_l2_norm\""),
        "production CPU MFEM demag callback diagnostics report zero-after-nonzero contamination check");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "production CPU MFEM demag callback diagnostics reject validation fallback");
    check(
        contains(result.result_json, "\"status\":\"ok\""),
        "production CPU MFEM demag callback result reports ok");
    fd::release_driven_frequency_response_result(&result);
}

void production_cpu_lane_rejects_nonfinite_zeeman_field_before_matrix_free_solve()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "production CPU non-finite Zeeman field frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.zeeman_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 1;
    layout.full_dof_count = 3;
    layout.tangent_dof_count = 2;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;
    const double h_ext_a_per_m[] = {0.0, 0.0, std::numeric_limits<double>::infinity()};
    const double drive_real[] = {1.0, 0.0};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.0;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.operator_request.include_zeeman = true;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = &node;
    request.mfem_validation_problem.h_ext_a_per_m = h_ext_a_per_m;
    request.mfem_validation_problem.drive_real = drive_real;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(status == fd::FrequencyDomainStatus::validation_error, "production CPU MFEM non-finite Zeeman field reports validation_error");
    check(result.completed_frequency_count == 0, "production CPU MFEM non-finite Zeeman field completes no frequencies");
    check(contains(result.error_message, "finite"), "production CPU MFEM non-finite Zeeman field explains finite field requirement");
    check(
        contains(result.result_json, "\"status\":\"validation_error\""),
        "production CPU MFEM non-finite Zeeman field result JSON reports status");
    check(
        contains(result.result_json, "\"requested_execution_lane\":\"production_cpu\""),
        "production CPU MFEM non-finite Zeeman field result JSON reports lane");
    check(
        contains(result.diagnostics_json, "\"status\":\"validation_error\""),
        "production CPU MFEM non-finite Zeeman field diagnostics reports status");
    check(
        contains(result.diagnostics_json, "\"production_solver_available\":true"),
        "production CPU MFEM non-finite Zeeman field diagnostics keeps solver availability");
    check(
        contains(result.diagnostics_json, "\"matrix_free_solver\":true"),
        "production CPU MFEM non-finite Zeeman field diagnostics keeps matrix-free solver provenance");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "production CPU MFEM non-finite Zeeman field diagnostics rejects validation fallback");
    check(
        contains(result.diagnostics_json, "\"completed_frequency_point_count\":0"),
        "production CPU MFEM non-finite Zeeman field diagnostics reports completed count");
    fd::release_driven_frequency_response_result(&result);
}

void production_cpu_lane_runs_mfem_matrix_free_dmi_response_problem()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    constexpr double volume = 1.0 / 6.0;
    constexpr double lumped_mass = volume * 0.25;
    constexpr double ms = 800000.0;
    constexpr double d = 2.0e-3;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    fd::TangentFrameNode nodes[4]{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 4, nodes, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "production CPU MFEM DMI frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 4;
    descriptor.element_count = 1;
    descriptor.element_node_count = 4;
    descriptor.full_dof_count = 12;
    descriptor.tangent_dof_count = 8;
    descriptor.dmi_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 4;
    layout.full_dof_count = 12;
    layout.tangent_dof_count = 8;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;
    fd::MfemDmiElementTangentData dmi_element{};
    fill_bulk_dmi_tetra_element(dmi_element, d, volume);
    const double lumped_mass_per_node[] = {lumped_mass, lumped_mass, lumped_mass, lumped_mass};
    const double drive_real[] = {1.0, 0.0, 0.5, 0.0, -0.25, 0.0, 0.125, 0.0};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 4;
    request.solve_request.operator_request.tangent_dof_count = 8;
    request.solve_request.operator_request.alpha = 0.01;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = nodes;
    request.mfem_validation_problem.dmi_elements = &dmi_element;
    request.mfem_validation_problem.dmi_element_count = 1;
    request.mfem_validation_problem.dmi_lumped_mass = lumped_mass_per_node;
    request.mfem_validation_problem.dmi_uniform_ms = ms;
    request.mfem_validation_problem.drive_real = drive_real;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(status == fd::FrequencyDomainStatus::ok, "production CPU MFEM DMI matrix-free solve succeeds");
    check(result.completed_frequency_count == 1, "production CPU MFEM DMI matrix-free solve completes frequency");
    check(
        contains(result.diagnostics_json, "\"matrix_free_solver\":true"),
        "production CPU MFEM DMI diagnostics report matrix-free solver");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "production CPU MFEM DMI diagnostics reject validation fallback");
    check(
        contains(result.result_json, "\"requested_execution_lane\":\"production_cpu\""),
        "production CPU MFEM DMI result reports lane");
    fd::release_driven_frequency_response_result(&result);
}

void production_cpu_lane_accepts_more_than_sixteen_frequency_points()
{
    double frequencies_hz[17]{};
    for (std::uint64_t index = 0; index < 17; ++index) {
        frequencies_hz[index] = 0.1 + static_cast<double>(index) * 0.01;
    }
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "production CPU multi-frequency frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.zeeman_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 1;
    layout.full_dof_count = 3;
    layout.tangent_dof_count = 2;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;
    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    const double drive_real[] = {1.0, 0.0};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.0;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.operator_request.include_zeeman = true;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 17;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = &node;
    request.mfem_validation_problem.h_ext_a_per_m = h_ext_a_per_m;
    request.mfem_validation_problem.drive_real = drive_real;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(status == fd::FrequencyDomainStatus::ok, "production CPU multi-frequency solve succeeds");
    check(result.completed_frequency_count == 17, "production CPU completes more than sixteen frequencies");
    check(
        contains(result.result_json, "\"completed_frequency_count\":17"),
        "production CPU multi-frequency result reports all points");
    fd::release_driven_frequency_response_result(&result);
}

void production_cpu_lane_writes_matrix_free_response_artifacts()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "production CPU artifact frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.zeeman_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 1;
    layout.full_dof_count = 3;
    layout.tangent_dof_count = 2;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;
    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    const double drive_real[] = {1.0, 0.0};

    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-production-cpu-artifact-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&node)));

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.0;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.operator_request.include_zeeman = true;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.solve_request.write_response_fields = true;
    request.output_directory = output_directory;
    request.write_partial_artifacts = true;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = &node;
    request.mfem_validation_problem.h_ext_a_per_m = h_ext_a_per_m;
    request.mfem_validation_problem.drive_real = drive_real;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(status == fd::FrequencyDomainStatus::ok, "production CPU artifact solve succeeds");
    check(result.written_frequency_point_artifacts == 1, "production CPU artifact solve records durable point");
    check(contains(result.artifact_manifest_path, "frequency_domain/manifest.v1.json"), "production CPU reports manifest path");
    check(contains(result.result_json, "\"artifact_manifest_path\":\"/tmp/"), "production CPU result reports manifest path");

    const std::string manifest = read_text_file(result.artifact_manifest_path);
    check(
        contains(manifest.c_str(), "\"revision\":\"production-cpu-matrix-free-v1\""),
        "production CPU manifest reports production revision");
    check(
        contains(manifest.c_str(), "\"reference_or_production\":\"production\""),
        "production CPU manifest reports production classification");
    check(
        contains(manifest.c_str(), "\"solver_model\":\"matrix_free_gmres\""),
        "production CPU manifest reports GMRES model");
    check(
        contains(manifest.c_str(), "\"production_native_solver_available\":true"),
        "production CPU manifest reports native production availability");
    check(
        contains(manifest.c_str(), "\"validation_artifact\":false"),
        "production CPU manifest is not marked validation artifact");

    char sweep_v2_path[256]{};
    char sweep_v1_path[256]{};
    char payload_path[256]{};
    std::snprintf(
        sweep_v1_path,
        sizeof(sweep_v1_path),
        "%s/response/magnetic_response_sweep.v1.json",
        output_directory);
    std::snprintf(
        sweep_v2_path,
        sizeof(sweep_v2_path),
        "%s/response/magnetic_response_sweep.v2.json",
        output_directory);
    std::snprintf(
        payload_path,
        sizeof(payload_path),
        "%s/response/field_payloads.zarr/frequency_0000/vector_xyz_complex/0.0.0",
        output_directory);
    const std::string sweep_v1 = read_text_file(sweep_v1_path);
    check(
        contains(sweep_v1.c_str(), "\"solver_model\":\"matrix_free_gmres\""),
        "production CPU v1 response sweep reports GMRES solver model");
    check(
        contains(sweep_v1.c_str(), "\"lane_classification\":\"fem_cpu_production\""),
        "production CPU v1 response sweep reports production lane");
    check(
        contains(sweep_v1.c_str(), "\"matrix_layout\":\"matrix_free_block_real\""),
        "production CPU v1 response sweep reports matrix-free layout");
    check(
        contains(sweep_v1.c_str(), "\"residual_source\":\"matrix_free_gmres\""),
        "production CPU v1 response sweep reports matrix-free residual source");
    check(
        contains(sweep_v1.c_str(), "\"excitation_provenance\":{\"kind\":\"field\",\"phase_rad\":0"),
        "production CPU v1 response sweep reports field excitation phase provenance");
    check(
        contains(sweep_v1.c_str(), "\"sweep_reuse\":{\"operator_template_reused\":true"),
        "production CPU v1 response sweep reports sweep reuse provenance");
    const std::string sweep_v2 = read_text_file(sweep_v2_path);
    check(
        contains(sweep_v2.c_str(), "\"response_field_payload_path\":\"response/field_payloads.zarr/frequency_0000/vector_xyz_complex/0.0.0\""),
        "production CPU sweep links Zarr spatial field payload");
    check(
        contains(sweep_v2.c_str(), "\"response_tangent_field_payload_path\":\"response/field_payloads.zarr/frequency_0000/vector_tangent_complex/0.0.0\""),
        "production CPU sweep keeps Zarr tangent field payload link");
    check(file_exists(payload_path), "production CPU writes field payload");

    char point_path[256]{};
    std::snprintf(
        point_path,
        sizeof(point_path),
        "%s/response/frequency_points/frequency_0000.json",
        output_directory);
    const std::string point = read_text_file(point_path);
    check(
        contains(point.c_str(), "\"field_payload_path\":\"response/field_payloads.zarr/frequency_0000/vector_xyz_complex/0.0.0\""),
        "production CPU point metadata links Zarr spatial payload");
    check(
        contains(point.c_str(), "\"tangent_field_payload_path\":\"response/field_payloads.zarr/frequency_0000/vector_tangent_complex/0.0.0\""),
        "production CPU point metadata links Zarr tangent payload");
    check(
        contains(point.c_str(), "\"storage_format\":\"zarr\""),
        "production CPU point metadata records Zarr storage format");
    check(
        contains(point.c_str(), "\"compatibility_binary_payload_path\":\"response/field_payloads/frequency_0000/vector_xyz.bin\""),
        "production CPU point metadata keeps compatibility binary payload link");
    check(
        contains(point.c_str(), "\"value_kind\":\"complex_spatial_vector\""),
        "production CPU point metadata records spatial value kind");
    check(
        contains(point.c_str(), "\"component_basis\":\"global_xyz\""),
        "production CPU point metadata records spatial basis");
    check(
        contains(point.c_str(), "\"component_count\":3"),
        "production CPU point metadata records xyz component count");
    check(
        contains(point.c_str(), "\"binary_layout\":\"complex_f64_pairs_little_endian\""),
        "production CPU point metadata records complex binary layout");
    check(
        contains(point.c_str(), "\"available_views\":[\"complex\",\"real\",\"imag\",\"abs\",\"amplitude\",\"phase\",\"phase_rotated_real\"]"),
        "production CPU point metadata records all complex field views");
    check(
        contains(point.c_str(), "\"default_view\":\"phase_rotated_real\""),
        "production CPU point metadata records animated phase view as default");
    check(
        contains(point.c_str(), "\"default_phase_rad\":0.0"),
        "production CPU point metadata records default phase angle");
    check(
        contains(point.c_str(), "\"excitation_provenance\":{\"kind\":\"field\",\"phase_rad\":0"),
        "production CPU point metadata records drive phasor provenance");
    check(
        contains(point.c_str(), "\"sweep_reuse\":{\"operator_template_reused\":true"),
        "production CPU point metadata records sweep reuse provenance");

    char diagnostics_path[256]{};
    std::snprintf(
        diagnostics_path,
        sizeof(diagnostics_path),
        "%s/response/diagnostics/solver.v1.json",
        output_directory);
    const std::string diagnostics = read_text_file(diagnostics_path);
    check(
        contains(diagnostics.c_str(), "\"matrix_form\":\"iomega_B_minus_L\""),
        "production CPU diagnostics records driven-response matrix form");
    check(
        contains(diagnostics.c_str(), "\"phasor_convention\":\"exp_i_omega_t\""),
        "production CPU diagnostics records temporal phasor convention");

    fd::release_driven_frequency_response_result(&result);

#if defined(__linux__)
    // Exercise the real writer down to the deepest Zarr member. Keep every
    // component below NAME_MAX and vary only the complete path length.
    const std::string deepest =
        "/response/field_payloads.zarr/frequency_0000/vector_tangent_complex/.zarray";
    const std::string sandbox = std::string(output_directory) + "/long-rf-" +
        std::to_string(std::chrono::steady_clock::now().time_since_epoch().count());
    check(std::filesystem::create_directory(sandbox), "create private RF path test root");
    std::string root = sandbox;
    while (root.size() + deepest.size() + 200 < 4095) {
        root += "/" + std::string(160, 'p');
    }
    std::filesystem::create_directories(root);
    root += "/" + std::string(4095 - deepest.size() - root.size() - 1, 'n');
    check(root.size() + deepest.size() == 4095, "long RF fixture spans 4095 bytes");

    request.output_directory = root.c_str();
    check(fd::solve_driven_frequency_response(request, &result) == fd::FrequencyDomainStatus::ok,
          "production CPU writes RF fields at the path limit");
    const auto full_manifest = root + "/frequency_domain/manifest.v1.json";
    check(result.artifact_manifest_path && full_manifest == result.artifact_manifest_path &&
          result.result_json && contains(result.result_json, full_manifest.c_str()) &&
          file_exists(full_manifest.c_str()), "RF manifest and JSON keep the complete path");
    const auto group = root + "/response/field_payloads.zarr/frequency_0000";
    check(file_exists((root + deepest).c_str()) &&
          file_exists((group + "/vector_tangent_complex/.zattrs").c_str()) &&
          file_exists((root + "/response/frequency_points/frequency_0000.json").c_str()) &&
          file_size_bytes((group + "/vector_tangent_complex/0.0.0").c_str()) == 4 * sizeof(double) &&
          file_size_bytes((group + "/vector_xyz_complex/0.0.0").c_str()) == 6 * sizeof(double),
          "RF point, Zarr metadata and both complex payloads are complete");
    fd::release_driven_frequency_response_result(&result);

    root += "x";
    request.output_directory = root.c_str();
    check(fd::solve_driven_frequency_response(request, &result) == fd::FrequencyDomainStatus::artifact_error &&
          result.error_message && contains(result.error_message, "4095") &&
          !std::filesystem::exists(root),
          "reject a 4096-byte Zarr member before writing any partial RF artifacts");
    fd::release_driven_frequency_response_result(&result);
    std::filesystem::remove_all(sandbox);
#endif
}

void production_cpu_lane_writes_large_matrix_free_field_payload()
{
    constexpr std::uint64_t node_count = 9;
    constexpr std::uint64_t tangent_dof_count = node_count * 2;
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    double equilibrium[node_count * 3]{};
    for (std::uint64_t node_index = 0; node_index < node_count; ++node_index) {
        equilibrium[node_index * 3 + 2] = 1.0;
    }
    fd::TangentFrameNode nodes[node_count]{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, node_count, nodes, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "large production CPU artifact frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = node_count;
    descriptor.full_dof_count = node_count * 3;
    descriptor.tangent_dof_count = tangent_dof_count;
    descriptor.zeeman_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = node_count;
    layout.full_dof_count = node_count * 3;
    layout.tangent_dof_count = tangent_dof_count;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;
    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    double drive_real[tangent_dof_count]{};
    for (std::uint64_t dof = 0; dof < tangent_dof_count; ++dof) {
        drive_real[dof] = dof % 2 == 0 ? 1.0 : 0.25;
    }

    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-production-cpu-large-artifact-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&nodes)));

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = node_count;
    request.solve_request.operator_request.tangent_dof_count = tangent_dof_count;
    request.solve_request.operator_request.alpha = 0.0;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.operator_request.include_zeeman = true;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.solve_request.write_response_fields = true;
    request.output_directory = output_directory;
    request.write_partial_artifacts = true;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = nodes;
    request.mfem_validation_problem.h_ext_a_per_m = h_ext_a_per_m;
    request.mfem_validation_problem.drive_real = drive_real;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    if (status != fd::FrequencyDomainStatus::ok) {
        std::fprintf(
            stderr,
            "large production CPU artifact solve status=%s error=%s diagnostics=%s\n",
            fd::status_to_string(status),
            result.error_message != nullptr ? result.error_message : "",
            result.diagnostics_json != nullptr ? result.diagnostics_json : "");
    }
    check(status == fd::FrequencyDomainStatus::ok, "large production CPU artifact solve succeeds");
    check(result.written_frequency_point_artifacts == 1, "large production CPU artifact solve records durable point");

    char payload_path[256]{};
    std::snprintf(
        payload_path,
        sizeof(payload_path),
        "%s/response/field_payloads.zarr/frequency_0000/vector_xyz_complex/0.0.0",
        output_directory);
    check(file_exists(payload_path), "large production CPU writes spatial field payload");
    check(
        file_size_bytes(payload_path) == static_cast<long>(node_count * 3 * 2 * sizeof(double)),
        "large production CPU field payload keeps all complex xyz components");

    char tangent_payload_path[256]{};
    std::snprintf(
        tangent_payload_path,
        sizeof(tangent_payload_path),
        "%s/response/field_payloads.zarr/frequency_0000/vector_tangent_complex/0.0.0",
        output_directory);
    check(file_exists(tangent_payload_path), "large production CPU keeps tangent field payload");
    check(
        file_size_bytes(tangent_payload_path) == static_cast<long>(tangent_dof_count * 2 * sizeof(double)),
        "large production CPU tangent payload keeps all complex tangent components");

    fd::release_driven_frequency_response_result(&result);
}

void production_cpu_lane_writes_multi_point_matrix_free_response_artifacts()
{
    constexpr std::uint64_t frequency_count = 24;
    double frequencies_hz[frequency_count]{};
    for (std::uint64_t index = 0; index < frequency_count; ++index) {
        frequencies_hz[index] = 0.1 + static_cast<double>(index) * 0.01;
    }
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "multi-point production CPU artifact frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.zeeman_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 1;
    layout.full_dof_count = 3;
    layout.tangent_dof_count = 2;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;
    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    const double drive_real[] = {1.0, 0.0};

    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-production-cpu-multipoint-artifact-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&node)));

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.0;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.operator_request.include_zeeman = true;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = frequency_count;
    request.solve_request.write_response_fields = false;
    request.output_directory = output_directory;
    request.write_partial_artifacts = true;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = &node;
    request.mfem_validation_problem.h_ext_a_per_m = h_ext_a_per_m;
    request.mfem_validation_problem.drive_real = drive_real;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    if (status != fd::FrequencyDomainStatus::ok) {
        std::fprintf(
            stderr,
            "multi-point production CPU artifact solve status=%s error=%s diagnostics=%s\n",
            fd::status_to_string(status),
            result.error_message != nullptr ? result.error_message : "",
            result.diagnostics_json != nullptr ? result.diagnostics_json : "");
    }
    check(status == fd::FrequencyDomainStatus::ok, "multi-point production CPU artifact solve succeeds");
    check(result.written_frequency_point_artifacts == frequency_count, "multi-point production CPU writes all point artifacts");

    char sweep_v2_path[256]{};
    std::snprintf(
        sweep_v2_path,
        sizeof(sweep_v2_path),
        "%s/response/magnetic_response_sweep.v2.json",
        output_directory);
    const std::string sweep_v2 = read_text_file(sweep_v2_path);
    check(
        contains(sweep_v2.c_str(), "\"completed_frequency_point_count\":24"),
        "multi-point production CPU sweep v2 records completed point count");
    check(
        contains(sweep_v2.c_str(), "response/frequency_points/frequency_0023.json"),
        "multi-point production CPU sweep v2 links final point artifact");

    fd::release_driven_frequency_response_result(&result);
}

void driven_response_solver_writes_minimal_assembled_validation_artifacts()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    constexpr double half_over_two_pi_hz = 0.07957747154594767;
    const double frequencies_hz[] = {one_over_two_pi_hz, half_over_two_pi_hz};
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "artifact assembled MFEM validation frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.zeeman_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 1;
    layout.full_dof_count = 3;
    layout.tangent_dof_count = 2;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;
    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    const double drive_real[] = {1.0, 0.0};

    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-artifact-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&node)));

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.0;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.operator_request.include_zeeman = true;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 2;
    request.solve_request.write_response_fields = true;
    request.output_directory = output_directory;
    request.write_partial_artifacts = true;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = &node;
    request.mfem_validation_problem.h_ext_a_per_m = h_ext_a_per_m;
    request.mfem_validation_problem.drive_real = drive_real;
    request.mfem_validation_problem.observable_uniform_ms = 2.0;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(status == fd::FrequencyDomainStatus::ok, "assembled validation artifact solve succeeds");
    check(result.written_frequency_point_artifacts == 2, "assembled validation artifact solve records durable points");
    check(contains(result.artifact_manifest_path, "frequency_domain/manifest.v1.json"), "assembled validation reports manifest path");

    const std::string manifest = read_text_file(result.artifact_manifest_path);
    check(contains(manifest.c_str(), "\"schema_version\":\"frequency_domain_manifest.v1\""), "manifest schema is written");
    check(contains(manifest.c_str(), "\"stage_kind\":\"frequency_response\""), "manifest records response stage");
    check(contains(manifest.c_str(), "response/magnetic_response_sweep.v1.json"), "manifest links response sweep");
    check(contains(manifest.c_str(), "\"point_count\":2"), "manifest records response point count");
    check(contains(manifest.c_str(), "\"completed_frequency_point_count\":2"), "manifest records completed frequency point count");
    check(
        contains(manifest.c_str(), "\"response_sweep_resource_key\":\"/v2/sessions/current/analysis/frequency-domain/response/magnetic-sweep\""),
        "manifest records response sweep resource key");
    check(contains(manifest.c_str(), "\"resolved_execution\""), "manifest records resolved execution block");
    check(contains(manifest.c_str(), "\"solver_kind\":\"assembled_validation_dense_block_real\""), "manifest records validation solver kind");
    check(contains(manifest.c_str(), "\"validation_solver_available\":true"), "manifest records validation solver capability");
    check(contains(manifest.c_str(), "\"production_solver_available\":false"), "manifest records production solver unavailable");
    check(contains(manifest.c_str(), "\"requested_execution\""), "manifest records requested execution");
    check(contains(manifest.c_str(), "\"solve_equation\":\"(i omega B - L) q = f\""), "manifest records solve equation");
    check(contains(manifest.c_str(), "\"response_sweep_v2_path\":\"response/magnetic_response_sweep.v2.json\""), "manifest links response sweep v2");
    check(
        contains(manifest.c_str(), "\"response_diagnostics_v1_path\":\"response/diagnostics/solver.v1.json\""),
        "manifest links response diagnostics v1");
    check(
        contains(manifest.c_str(), "\"solver_diagnostics_path\":\"response/diagnostics/solver.v1.json\""),
        "manifest links solver diagnostics");
    check(contains(manifest.c_str(), "\"frequency_point_paths\""), "manifest links frequency-point metadata");
    check(contains(manifest.c_str(), "response/frequency_points/frequency_0001.json"), "manifest links second frequency-point metadata");
    check(contains(manifest.c_str(), "\"response_field_resources\""), "manifest links response field payload resources");
    check(
        contains(manifest.c_str(), "\"field_resource_id\":\"analysis:frequency-response:frequency-0001\""),
        "manifest response field resources include data-plane field id");
    check(
        contains(manifest.c_str(), "\"payload_path\":\"response/field_payloads.zarr/frequency_0001/vector_xyz_complex/0.0.0\""),
        "manifest response field resources include payload path");
    check(contains(manifest.c_str(), "response/field_payloads.zarr/frequency_0001/vector_xyz_complex/0.0.0"), "manifest links second Zarr spatial field payload resource");

    char sweep_path[256]{};
    std::snprintf(
        sweep_path,
        sizeof(sweep_path),
        "%s/response/magnetic_response_sweep.v1.json",
        output_directory);
    const std::string sweep = read_text_file(sweep_path);
    check(contains(sweep.c_str(), "\"schema_version\":\"magnetic_response_sweep.v1\""), "response sweep schema is written");
    check(contains(sweep.c_str(), "\"point_count\":2"), "response sweep records point count");
    check(contains(sweep.c_str(), "\"frequency_hz\":0.15915494309189535"), "response sweep records first frequency point");
    check(contains(sweep.c_str(), "\"frequency_hz\":0.079577471545947"), "response sweep records second frequency point");
    check(contains(sweep.c_str(), "\"response_amplitude\":0.666666666666666"), "response sweep records amplitude");
    check(contains(sweep.c_str(), "\"response_phase\":0,"), "response sweep records phase of max component");
    check(contains(sweep.c_str(), "\"phase_rad\":0,"), "response sweep records scalar chart phase");
    check(contains(sweep.c_str(), "\"m_complex\":[[0,0.333333333333333"), "response sweep records first complex tangent component");
    check(contains(sweep.c_str(), "[0.666666666666666"), "response sweep records second complex tangent component");
    check(contains(sweep.c_str(), "\"component_response_amplitude\":[0.333333333333333"), "response sweep records component amplitudes");
    check(contains(sweep.c_str(), "\"component_response_phase\":[1.570796326794896"), "response sweep records first component phase");
    check(contains(sweep.c_str(), "\"residual_source\":\"dense_block_real\""), "response sweep records residual source");
    check(
        contains(sweep.c_str(), "\"excitation_provenance\":{\"kind\":\"field\",\"phase_rad\":0"),
        "response sweep records field excitation phase provenance");
    check(
        contains(sweep.c_str(), "\"sweep_reuse\":{\"operator_template_reused\":true"),
        "response sweep records sweep reuse provenance");
    check(
        contains(sweep.c_str(), "\"kind\":\"previous_frequency_response\""),
        "response sweep records previous-frequency warm-start provenance");
    check(!contains(sweep.c_str(), "\"residual_l2_norm\":0.0"), "response sweep does not hardcode zero residual");
    check(
        contains(sweep.c_str(), "\"susceptibility_tensor\":[["),
        "response sweep records non-empty drive-projected susceptibility");
    check(
        !contains(sweep.c_str(), "\"susceptibility_tensor\":[]"),
        "response sweep does not emit an empty susceptibility placeholder");
    check(
        contains(sweep.c_str(), "\"susceptibility_tensor_provenance\":{\"kind\":\"drive_projected_si_susceptibility\""),
        "response sweep records susceptibility provenance");
    check(
        contains(sweep.c_str(), "\"response_quantity\":\"delta_M_over_h_drive\""),
        "response sweep labels SI delta_M over drive response");
    check(
        contains(sweep.c_str(), "\"response_units\":\"dimensionless\""),
        "response sweep labels SI susceptibility units");
    check(
        contains(sweep.c_str(), "\"dimensionless_si_susceptibility\":true"),
        "response sweep labels Ms-correct response as dimensionless SI susceptibility");
    check(
        contains(sweep.c_str(), "\"ms_factor_applied\":true"),
        "response sweep records applied Ms factor for SI susceptibility");
    check(
        contains(sweep.c_str(), "\"absorbed_power_density_provenance\":{\"kind\":\"drive_projected_absorption_proxy\""),
        "response sweep records drive-projected absorption proxy provenance");
    check(
        contains(sweep.c_str(), "\"physical_power_density\":false"),
        "response sweep does not label drive-projected absorption as physical density");
    check(
        contains(sweep.c_str(), "\"units\":\"drive_projected_proxy_not_W_per_m3\""),
        "response sweep labels absorbed-power proxy units");
    check(
        contains(sweep.c_str(), "\"mu0_ms_factor_applied\":true"),
        "response sweep records applied mu0 Ms factor for the absorption proxy");
    check(
        contains(sweep.c_str(), "\"absolute_value_applied\":false"),
        "response sweep preserves absorption proxy sign instead of applying abs");
    check(
        contains(sweep.c_str(), "\"full_power_density\":false"),
        "response sweep does not label projected absorption as full power density");
    check(
        contains(sweep.c_str(), "\"tangent_leakage\":{\"status\":\"evaluated\""),
        "response sweep records evaluated tangent leakage");
    check(
        !contains(sweep.c_str(), "\"tangent_leakage\":{\"status\":\"not_evaluated\""),
        "response sweep does not emit unevaluated tangent leakage placeholder");

    char sweep_v2_path[256]{};
    std::snprintf(
        sweep_v2_path,
        sizeof(sweep_v2_path),
        "%s/response/magnetic_response_sweep.v2.json",
        output_directory);
    const std::string sweep_v2 = read_text_file(sweep_v2_path);
    check(contains(sweep_v2.c_str(), "\"schema_version\":\"magnetic_response_sweep.v2\""), "response sweep v2 schema is written");
    check(contains(sweep_v2.c_str(), "\"solve_kind\":\"direct_harmonic_response\""), "response sweep v2 records solve kind");
    check(contains(sweep_v2.c_str(), "\"complete\":true"), "response sweep v2 records completion");
    check(
        contains(sweep_v2.c_str(), "\"completed_frequency_point_count\":2"),
        "response sweep v2 records completed point count");
    check(contains(sweep_v2.c_str(), "\"frequency_index\":1"), "response sweep v2 records per-point frequency index");
    check(
        contains(sweep_v2.c_str(), "\"frequency_point_artifact_path\":\"response/frequency_points/frequency_0001.json\""),
        "response sweep v2 records per-point metadata path");
    check(
        contains(sweep_v2.c_str(), "\"response_field_payload_path\":\"response/field_payloads.zarr/frequency_0001/vector_xyz_complex/0.0.0\""),
        "response sweep v2 records per-point Zarr spatial field payload path");
    check(contains(sweep_v2.c_str(), "response/frequency_points/frequency_0001.json"), "response sweep v2 links second point");
    check(contains(sweep_v2.c_str(), "response/field_payloads.zarr/frequency_0001/vector_xyz_complex/0.0.0"), "response sweep v2 links second Zarr spatial payload");

    char diagnostics_path[256]{};
    std::snprintf(
        diagnostics_path,
        sizeof(diagnostics_path),
        "%s/response/diagnostics/solver.v1.json",
        output_directory);
    const std::string diagnostics = read_text_file(diagnostics_path);
    check(
        contains(diagnostics.c_str(), "\"schema_version\":\"frequency_domain_response_diagnostics.v1\""),
        "response diagnostics records schema");
    check(contains(diagnostics.c_str(), "\"status\":\"ready\""), "response diagnostics records ready status");
    check(contains(diagnostics.c_str(), "\"complete\":true"), "response diagnostics records completion");
    check(
        contains(diagnostics.c_str(), "\"assembled_mfem_operator_solver\":true"),
        "response diagnostics records assembled validation solver");
    check(
        contains(diagnostics.c_str(), "\"dense_block_real_solver\":true"),
        "response diagnostics records dense validation solver");
    check(
        contains(diagnostics.c_str(), "\"matrix_free_solver\":false"),
        "response diagnostics records matrix-free solver disabled for validation lane");
    check(
        contains(diagnostics.c_str(), "\"krylov_solver\":\"none\""),
        "response diagnostics records no Krylov solver for validation lane");
    check(
        contains(diagnostics.c_str(), "\"completed_frequency_point_count\":2"),
        "response diagnostics records completed point count");
    check(
        contains(diagnostics.c_str(), "\"relative_residual_l2_norm\""),
        "response diagnostics records relative residual");

    char progress_path[256]{};
    std::snprintf(
        progress_path,
        sizeof(progress_path),
        "%s/response/progress.v1.json",
        output_directory);
    const std::string progress = read_text_file(progress_path);
    check(
        contains(progress.c_str(), "\"schema_version\":\"frequency_domain_sweep_progress.v1\""),
        "response progress records schema");
    check(contains(progress.c_str(), "\"status\":\"ready\""), "response progress records ready status");
    check(contains(progress.c_str(), "\"complete\":true"), "response progress records completion");
    check(contains(progress.c_str(), "\"state\":\"completed\""), "response progress records completed state");
    check(
        contains(progress.c_str(), "\"total_frequency_points\":2"),
        "response progress records total points");
    check(
        contains(progress.c_str(), "\"completed_frequency_points\":2"),
        "response progress records completed points");
    check(
        contains(progress.c_str(), "\"written_frequency_point_artifacts\":2"),
        "response progress records written points");
    check(
        contains(progress.c_str(), "\"partial_artifacts_available\":true"),
        "response progress records available completed artifacts");
    check(
        contains(progress.c_str(), "\"latest_artifact_manifest_path\":\"frequency_domain/manifest.v1.json\""),
        "response progress records latest manifest path");

    char point_path[256]{};
    std::snprintf(
        point_path,
        sizeof(point_path),
        "%s/response/frequency_points/frequency_0000.json",
        output_directory);
    const std::string point = read_text_file(point_path);
    check(
        contains(point.c_str(), "\"schema_version\":\"frequency_response_point.v1\""),
        "frequency point metadata schema is written");
    check(contains(point.c_str(), "\"frequency_index\":0"), "frequency point metadata records index");
    check(
        contains(point.c_str(), "\"field_payload_path\":\"response/field_payloads.zarr/frequency_0000/vector_xyz_complex/0.0.0\""),
        "frequency point metadata links Zarr spatial field payload");
    check(
        contains(point.c_str(), "\"angular_frequency_rad_per_s\":1"),
        "frequency point metadata records angular frequency");
    check(
        contains(point.c_str(), "\"m_complex\":[[0,0.333333333333333"),
        "frequency point metadata records complex tangent response");
    check(
        contains(point.c_str(), "\"response_amplitude\":0.666666666666666"),
        "frequency point metadata records scalar response amplitude");
    check(
        contains(point.c_str(), "\"response_phase\":0,"),
        "frequency point metadata records scalar response phase");
    check(
        contains(point.c_str(), "\"component_response_amplitude\":[0.333333333333333"),
        "frequency point metadata records component response amplitudes");
    check(
        contains(point.c_str(), "\"component_response_phase\":[1.570796326794896"),
        "frequency point metadata records component response phases");
    check(
        contains(point.c_str(), "\"tangent_field_payload_path\":\"response/field_payloads.zarr/frequency_0000/vector_tangent_complex/0.0.0\""),
        "frequency point metadata links Zarr tangent field payload");
    check(
        contains(point.c_str(), "\"binary_layout\":\"complex_f64_pairs_little_endian\""),
        "frequency point metadata records binary layout");
    check(
        contains(point.c_str(), "\"value_kind\":\"complex_spatial_vector\""),
        "frequency point metadata records spatial value kind");
    check(
        contains(point.c_str(), "\"component_basis\":\"global_xyz\""),
        "frequency point metadata records global xyz basis");
    check(
        contains(point.c_str(), "\"component_count\":3"),
        "frequency point metadata records xyz component count");
    check(
        contains(point.c_str(), "\"components\":[\"x\",\"y\",\"z\"]"),
        "frequency point metadata records xyz component labels");
    check(
        contains(point.c_str(), "\"complex_pair_count\":3"),
        "frequency point metadata records complex pair count");
    check(
        contains(point.c_str(), "\"payload_value_count\":6"),
        "frequency point metadata records payload scalar count");
    check(
        contains(point.c_str(), "\"default_view\":\"phase_rotated_real\""),
        "frequency point metadata records default vector view");
    check(
        contains(point.c_str(), "\"available_views\":[\"complex\",\"real\",\"imag\",\"abs\",\"amplitude\",\"phase\",\"phase_rotated_real\"]"),
        "frequency point metadata records all supported complex field views");
    check(
        contains(point.c_str(), "\"default_phase_rad\":0.0"),
        "frequency point metadata records default phase angle for animated overlays");
    check(
        contains(point.c_str(), "\"susceptibility_tensor\":[["),
        "frequency point metadata records non-empty susceptibility summary");
    check(
        contains(point.c_str(), "\"susceptibility_tensor_provenance\":{\"kind\":\"drive_projected_si_susceptibility\""),
        "frequency point metadata records susceptibility provenance");
    check(
        contains(point.c_str(), "\"response_quantity\":\"delta_M_over_h_drive\""),
        "frequency point metadata labels SI delta_M over drive response");
    check(
        contains(point.c_str(), "\"response_units\":\"dimensionless\""),
        "frequency point metadata labels SI susceptibility units");
    check(
        contains(point.c_str(), "\"dimensionless_si_susceptibility\":true"),
        "frequency point metadata labels Ms-correct response as dimensionless SI susceptibility");
    check(
        contains(point.c_str(), "\"ms_factor_applied\":true"),
        "frequency point metadata records applied Ms factor for SI susceptibility");
    check(
        contains(point.c_str(), "\"absorbed_power_density_provenance\":{\"kind\":\"drive_projected_absorption_proxy\""),
        "frequency point metadata records drive-projected absorption proxy provenance");
    check(
        contains(point.c_str(), "\"physical_power_density\":false"),
        "frequency point metadata does not label projected absorption as physical density");
    check(
        contains(point.c_str(), "\"units\":\"drive_projected_proxy_not_W_per_m3\""),
        "frequency point metadata labels absorbed-power proxy units");
    check(
        contains(point.c_str(), "\"mu0_ms_factor_applied\":true"),
        "frequency point metadata records applied mu0 Ms factor for absorption proxy");
    check(
        contains(point.c_str(), "\"residual_l2_norm\":"),
        "frequency point metadata records residual norm");
    check(
        contains(point.c_str(), "\"relative_residual_l2_norm\":"),
        "frequency point metadata records relative residual norm");
    check(
        contains(point.c_str(), "\"residual_source\":\"dense_block_real\""),
        "frequency point metadata records residual source");
    check(
        contains(point.c_str(), "\"tangent_leakage\":{\"status\":\"evaluated\""),
        "frequency point metadata records evaluated tangent leakage");
    check(
        contains(point.c_str(), "\"excitation_provenance\":{\"kind\":\"field\",\"phase_rad\":0"),
        "frequency point metadata records drive phasor provenance");
    check(
        contains(point.c_str(), "\"sweep_reuse\":{\"operator_template_reused\":true"),
        "frequency point metadata records sweep reuse provenance");

    char payload_path[256]{};
    std::snprintf(
        payload_path,
        sizeof(payload_path),
        "%s/response/field_payloads.zarr/frequency_0000/vector_xyz_complex/0.0.0",
        output_directory);
    std::ifstream payload(payload_path, std::ios::binary | std::ios::ate);
    check(payload.good(), "response spatial field payload is readable");
    check(payload.tellg() > 0, "response spatial field payload is non-empty");

    char point_1_path[256]{};
    std::snprintf(
        point_1_path,
        sizeof(point_1_path),
        "%s/response/frequency_points/frequency_0001.json",
        output_directory);
    const std::string point_1 = read_text_file(point_1_path);
    check(contains(point_1.c_str(), "\"frequency_index\":1"), "second frequency point metadata records index");
    check(
        contains(point_1.c_str(), "\"field_payload_path\":\"response/field_payloads.zarr/frequency_0001/vector_xyz_complex/0.0.0\""),
        "second frequency point metadata links Zarr spatial field payload");
    check(
        contains(point_1.c_str(), "\"available_views\":[\"complex\",\"real\",\"imag\",\"abs\",\"amplitude\",\"phase\",\"phase_rotated_real\"]"),
        "second frequency point metadata records all supported complex field views");
    check(
        contains(point_1.c_str(), "\"default_view\":\"phase_rotated_real\""),
        "second frequency point metadata records animated phase view as default");

    char payload_1_path[256]{};
    std::snprintf(
        payload_1_path,
        sizeof(payload_1_path),
        "%s/response/field_payloads.zarr/frequency_0001/vector_xyz_complex/0.0.0",
        output_directory);
    std::ifstream payload_1(payload_1_path, std::ios::binary | std::ios::ate);
    check(payload_1.good(), "second response spatial field payload is readable");
    check(payload_1.tellg() == payload.tellg(), "second response spatial field payload has consistent binary size");

    fd::release_driven_frequency_response_result(&result);
}

void driven_response_solver_respects_disabled_response_field_payloads()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "no-field artifact assembled MFEM validation frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.zeeman_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 1;
    layout.full_dof_count = 3;
    layout.tangent_dof_count = 2;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;
    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    const double drive_real[] = {1.0, 0.0};

    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-no-fields-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&node)));

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.0;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.operator_request.include_zeeman = true;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 1;
    request.solve_request.write_response_fields = false;
    request.output_directory = output_directory;
    request.write_partial_artifacts = true;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = &node;
    request.mfem_validation_problem.h_ext_a_per_m = h_ext_a_per_m;
    request.mfem_validation_problem.drive_real = drive_real;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(status == fd::FrequencyDomainStatus::ok, "disabled response field solve succeeds");
    check(result.written_frequency_point_artifacts == 1, "disabled response field solve still writes point metadata");

    const std::string manifest = read_text_file(result.artifact_manifest_path);
    check(
        contains(manifest.c_str(), "\"response_field_resources\":[]"),
        "disabled response field manifest has empty field resource list");
    check(
        !contains(manifest.c_str(), "response/field_payloads/frequency_0000/vector.bin"),
        "disabled response field manifest does not link field payload");

    char sweep_v2_path[256]{};
    std::snprintf(
        sweep_v2_path,
        sizeof(sweep_v2_path),
        "%s/response/magnetic_response_sweep.v2.json",
        output_directory);
    const std::string sweep_v2 = read_text_file(sweep_v2_path);
    check(
        contains(sweep_v2.c_str(), "\"response_field_payload_path\":null"),
        "disabled response field sweep v2 records null per-point payload path");
    check(
        !contains(sweep_v2.c_str(), "response/field_payloads/frequency_0000/vector.bin"),
        "disabled response field sweep v2 does not link field payload");

    char point_path[256]{};
    std::snprintf(
        point_path,
        sizeof(point_path),
        "%s/response/frequency_points/frequency_0000.json",
        output_directory);
    const std::string point = read_text_file(point_path);
    check(contains(point.c_str(), "\"field_payload_path\":null"), "disabled response field point records null payload");
    check(
        !contains(point.c_str(), "response/field_payloads/frequency_0000/vector.bin"),
        "disabled response field point does not link field payload");

    char payload_path[256]{};
    std::snprintf(
        payload_path,
        sizeof(payload_path),
        "%s/response/field_payloads/frequency_0000/vector.bin",
        output_directory);
    check(!file_exists(payload_path), "disabled response field solve does not write field payload");

    fd::release_driven_frequency_response_result(&result);
}

void production_cpu_lane_interruption_preserves_partial_artifacts()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz, one_over_two_pi_hz};
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "production CPU interrupted artifact frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.zeeman_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 1;
    layout.full_dof_count = 3;
    layout.tangent_dof_count = 2;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;
    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    const double drive_real[] = {1.0, 0.0};

    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-production-cpu-interrupted-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&node)));
    CancelAfterCompletedProductionPoint cancel_state{};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.0;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.operator_request.include_zeeman = true;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 2;
    request.solve_request.write_response_fields = true;
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
    request.output_directory = output_directory;
    request.write_partial_artifacts = true;
    request.cancel_requested = cancel_after_completed_production_point;
    request.cancel_user_data = &cancel_state;
    request.progress_callback = request_cancel_after_completed_production_point;
    request.progress_user_data = &cancel_state;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = &node;
    request.mfem_validation_problem.h_ext_a_per_m = h_ext_a_per_m;
    request.mfem_validation_problem.drive_real = drive_real;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(status == fd::FrequencyDomainStatus::interrupted, "cancelled production CPU sweep reports interrupted");
    check(result.completed_frequency_count == 1, "cancelled production CPU sweep preserves one completed point");
    check(result.written_frequency_point_artifacts == 1, "cancelled production CPU sweep records one durable point");
    check(contains(result.result_json, "\"status\":\"interrupted\""), "cancelled production CPU result JSON reports interrupted");
    check(contains(result.result_json, "frequency_domain/manifest.v1.json"), "cancelled production CPU result JSON reports manifest");
    check(
        contains(result.diagnostics_json, "\"requested_execution_lane\":\"production_cpu\""),
        "cancelled production CPU diagnostics report lane");
    check(
        contains(result.diagnostics_json, "\"matrix_free_solver\":true"),
        "cancelled production CPU diagnostics report matrix-free solver");
    check(
        contains(result.diagnostics_json, "\"completed_frequency_point_count\":1"),
        "cancelled production CPU diagnostics report completed frequency point count");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "cancelled production CPU diagnostics reject validation fallback");

    const std::string manifest = read_text_file(result.artifact_manifest_path);
    check(contains(manifest.c_str(), "\"status\":\"interrupted\""), "production CPU interrupted manifest records interrupted status");
    check(contains(manifest.c_str(), "\"complete\":false"), "production CPU interrupted manifest marks partial result incomplete");
    check(contains(manifest.c_str(), "\"completed_frequency_point_count\":1"), "production CPU interrupted manifest records completed point count");
    check(contains(manifest.c_str(), "\"written_frequency_point_artifacts\":1"), "production CPU interrupted manifest records written count");
    check(contains(manifest.c_str(), "response/frequency_points/frequency_0000.json"), "production CPU interrupted manifest links completed point");
    check(!contains(manifest.c_str(), "response/frequency_points/frequency_0001.json"), "production CPU interrupted manifest does not link incomplete point");
    check(contains(manifest.c_str(), "response/field_payloads.zarr/frequency_0000/vector_xyz_complex/0.0.0"), "production CPU interrupted manifest links completed Zarr spatial payload");
    check(!contains(manifest.c_str(), "response/field_payloads.zarr/frequency_0001/vector_xyz_complex/0.0.0"), "production CPU interrupted manifest does not link incomplete Zarr spatial payload");
    check(
        contains(manifest.c_str(), "\"response_cancel_requested_v1_path\":\"response/cancel_requested.v1.json\""),
        "production CPU interrupted manifest links cancel-request artifact");
    check(
        contains(manifest.c_str(), "\"response_cancel_requested_resource_key\":\"/v2/sessions/current/analysis/frequency-domain/response/cancel-requested.v1\""),
        "production CPU interrupted manifest links cancel-request resource");

    char progress_path[256]{};
    std::snprintf(progress_path, sizeof(progress_path), "%s/response/progress.v1.json", output_directory);
    const std::string progress = read_text_file(progress_path);
    check(
        contains(progress.c_str(), "\"schema_version\":\"frequency_domain_sweep_progress.v1\""),
        "production CPU interrupted progress artifact records schema");
    check(contains(progress.c_str(), "\"status\":\"interrupted\""), "production CPU interrupted progress records interrupted status");
    check(contains(progress.c_str(), "\"state\":\"interrupted\""), "production CPU interrupted progress artifact reports interrupted state");
    check(contains(progress.c_str(), "\"partial_artifacts_available\":true"), "production CPU interrupted progress exposes partial artifacts");
    check(contains(progress.c_str(), "\"complete\":false"), "production CPU interrupted progress records incomplete state");
    check(
        contains(progress.c_str(), "\"total_frequency_points\":2"),
        "production CPU interrupted progress records total points");
    check(
        contains(progress.c_str(), "\"completed_frequency_points\":1"),
        "production CPU interrupted progress records completed point count");
    check(
        contains(progress.c_str(), "\"written_frequency_point_artifacts\":1"),
        "production CPU interrupted progress records durable point count");
    check(
        contains(progress.c_str(), "\"latest_artifact_manifest_path\":\"frequency_domain/manifest.v1.json\""),
        "production CPU interrupted progress records latest manifest path");
    check(
        contains(progress.c_str(), "\"progress_json\":\"{\\\"schema_version\\\":\\\"frequency_domain_sweep_progress.v1\\\""),
        "production CPU interrupted progress carries nested checkpoint JSON");
    check(
        contains(progress.c_str(), "\\\"status\\\":\\\"interrupted\\\""),
        "production CPU interrupted nested checkpoint mirrors status");
    char cancel_requested_path[256]{};
    std::snprintf(
        cancel_requested_path,
        sizeof(cancel_requested_path),
        "%s/response/cancel_requested.v1.json",
        output_directory);
    const std::string cancel_requested = read_text_file(cancel_requested_path);
    check(
        contains(cancel_requested.c_str(), "\"status\":\"cancel_requested\""),
        "production CPU cancel-request artifact records cancel status");
    check(
        contains(cancel_requested.c_str(), "\"state\":\"cancel_requested\""),
        "production CPU cancel-request artifact records cancel state");
    check(
        contains(cancel_requested.c_str(), "\"progress_json\":\"{\\\"schema_version\\\":\\\"frequency_domain_sweep_progress.v1\\\""),
        "production CPU cancel-request artifact carries nested checkpoint JSON");
    check(
        contains(cancel_requested.c_str(), "\\\"status\\\":\\\"cancel_requested\\\""),
        "production CPU cancel-request nested checkpoint mirrors status");

    fd::release_driven_frequency_response_result(&result);
}

void driven_response_solver_interruption_preserves_partial_validation_artifacts()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    constexpr double half_over_two_pi_hz = 0.07957747154594767;
    const double frequencies_hz[] = {one_over_two_pi_hz, half_over_two_pi_hz};
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "interrupted assembled MFEM validation frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.zeeman_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 1;
    layout.full_dof_count = 3;
    layout.tangent_dof_count = 2;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;
    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    const double drive_real[] = {1.0, 0.0};

    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-interrupted-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&node)));
    CancelAfterFirstPoll cancel_state{};

    fd::DrivenFrequencyResponseSolveRequest request{};
    request.solve_request.operator_request.node_count = 1;
    request.solve_request.operator_request.tangent_dof_count = 2;
    request.solve_request.operator_request.alpha = 0.0;
    request.solve_request.operator_request.gamma0 = 1.0;
    request.solve_request.operator_request.include_zeeman = true;
    request.solve_request.frequencies_hz = frequencies_hz;
    request.solve_request.frequency_count = 2;
    request.solve_request.write_response_fields = true;
    request.output_directory = output_directory;
    request.write_partial_artifacts = true;
    request.cancel_requested = cancel_after_first_poll;
    request.cancel_user_data = &cancel_state;
    request.mfem_validation_problem.enabled = true;
    request.mfem_validation_problem.descriptor = descriptor;
    request.mfem_validation_problem.layout = layout;
    request.mfem_validation_problem.nodes = &node;
    request.mfem_validation_problem.h_ext_a_per_m = h_ext_a_per_m;
    request.mfem_validation_problem.drive_real = drive_real;

    fd::DrivenFrequencyResponseSolveResult result{};
    const fd::FrequencyDomainStatus status =
        fd::solve_driven_frequency_response(request, &result);

    check(status == fd::FrequencyDomainStatus::interrupted, "cancelled validation sweep reports interrupted");
    check(result.completed_frequency_count == 1, "cancelled validation sweep preserves one completed point");
    check(result.written_frequency_point_artifacts == 1, "cancelled validation sweep records one durable point");
    check(contains(result.result_json, "\"status\":\"interrupted\""), "cancelled validation result JSON reports interrupted");
    check(contains(result.result_json, "frequency_domain/manifest.v1.json"), "cancelled validation result JSON reports manifest");

    const std::string manifest = read_text_file(result.artifact_manifest_path);
    check(contains(manifest.c_str(), "\"status\":\"interrupted\""), "interrupted manifest records interrupted status");
    check(contains(manifest.c_str(), "\"complete\":false"), "interrupted manifest marks partial result incomplete");
    check(contains(manifest.c_str(), "\"completed_frequency_point_count\":1"), "interrupted manifest records completed point count");
    check(contains(manifest.c_str(), "\"written_frequency_point_artifacts\":1"), "interrupted manifest records written count");
    check(contains(manifest.c_str(), "response/frequency_points/frequency_0000.json"), "interrupted manifest links completed point");
    check(!contains(manifest.c_str(), "response/frequency_points/frequency_0001.json"), "interrupted manifest does not link incomplete point");
    check(contains(manifest.c_str(), "response/field_payloads.zarr/frequency_0000/vector_xyz_complex/0.0.0"), "interrupted manifest links completed Zarr spatial payload");
    check(!contains(manifest.c_str(), "response/field_payloads.zarr/frequency_0001/vector_xyz_complex/0.0.0"), "interrupted manifest does not link incomplete Zarr spatial payload");
    check(
        contains(manifest.c_str(), "\"response_cancel_requested_v1_path\":\"response/cancel_requested.v1.json\""),
        "interrupted manifest links cancel-request artifact");
    check(
        contains(manifest.c_str(), "\"response_cancel_requested_resource_key\":\"/v2/sessions/current/analysis/frequency-domain/response/cancel-requested.v1\""),
        "interrupted manifest links cancel-request resource");
    check(
        contains(manifest.c_str(), "\"response_progress_v1_path\":\"response/progress.v1.json\""),
        "interrupted manifest links progress artifact");

    char progress_path[256]{};
    std::snprintf(progress_path, sizeof(progress_path), "%s/response/progress.v1.json", output_directory);
    const std::string progress = read_text_file(progress_path);
    check(
        contains(progress.c_str(), "\"schema_version\":\"frequency_domain_sweep_progress.v1\""),
        "interrupted progress artifact records schema");
    check(contains(progress.c_str(), "\"status\":\"interrupted\""), "interrupted progress records interrupted status");
    check(contains(progress.c_str(), "\"state\":\"interrupted\""), "interrupted progress artifact reports interrupted state");
    check(contains(progress.c_str(), "\"partial_artifacts_available\":true"), "interrupted progress exposes partial artifacts");
    check(contains(progress.c_str(), "\"complete\":false"), "interrupted progress records incomplete state");
    check(
        contains(progress.c_str(), "\"total_frequency_points\":2"),
        "interrupted progress records total points");
    check(
        contains(progress.c_str(), "\"completed_frequency_points\":1"),
        "interrupted progress records completed point count");
    check(
        contains(progress.c_str(), "\"written_frequency_point_artifacts\":1"),
        "interrupted progress records durable point count");
    check(
        contains(progress.c_str(), "\"progress_json\":\"{\\\"schema_version\\\":\\\"frequency_domain_sweep_progress.v1\\\""),
        "interrupted progress carries nested checkpoint JSON");
    check(
        contains(progress.c_str(), "\\\"status\\\":\\\"interrupted\\\""),
        "interrupted nested checkpoint mirrors status");
    char cancel_requested_path[256]{};
    std::snprintf(
        cancel_requested_path,
        sizeof(cancel_requested_path),
        "%s/response/cancel_requested.v1.json",
        output_directory);
    const std::string cancel_requested = read_text_file(cancel_requested_path);
    check(
        contains(cancel_requested.c_str(), "\"status\":\"cancel_requested\""),
        "cancel-request artifact records cancel status");
    check(
        contains(cancel_requested.c_str(), "\"state\":\"cancel_requested\""),
        "cancel-request artifact records cancel state");
    check(
        contains(cancel_requested.c_str(), "\"progress_json\":\"{\\\"schema_version\\\":\\\"frequency_domain_sweep_progress.v1\\\""),
        "cancel-request artifact carries nested checkpoint JSON");
    check(
        contains(cancel_requested.c_str(), "\\\"status\\\":\\\"cancel_requested\\\""),
        "cancel-request nested checkpoint mirrors status");

    char completed_point_path[256]{};
    std::snprintf(
        completed_point_path,
        sizeof(completed_point_path),
        "%s/response/frequency_points/frequency_0000.json",
        output_directory);
    const std::string completed_point = read_text_file(completed_point_path);
    check(contains(completed_point.c_str(), "\"frequency_index\":0"), "interrupted completed point metadata is written");

    char incomplete_point_path[256]{};
    std::snprintf(
        incomplete_point_path,
        sizeof(incomplete_point_path),
        "%s/response/frequency_points/frequency_0001.json",
        output_directory);
    FILE *incomplete_point = std::fopen(incomplete_point_path, "r");
    check(incomplete_point == nullptr, "interrupted run does not write incomplete point metadata");
    if (incomplete_point != nullptr) {
        std::fclose(incomplete_point);
    }

    fd::release_driven_frequency_response_result(&result);
}

void c_abi_driven_response_solve_reports_structured_unavailable_result()
{
    const double frequencies_hz[] = {3.0e9};
    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 2;
    request.tangent_dof_count = 4;
    request.alpha = 0.02;
    request.gamma0 = 2.211e5;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.write_partial_artifacts = 1;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI driven solve boundary call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_UNAVAILABLE,
        "C ABI driven solve result reports unavailable");
    check(result.total_frequency_count == 1, "C ABI driven solve keeps frequency count");
    check(result.completed_frequency_count == 0, "C ABI driven solve completes no frequencies");
    check(result.error_message != nullptr, "C ABI driven solve returns error message");
    check(contains(result.error_message, "driven"), "C ABI driven solve reason names solver");
    check(
        contains(result.diagnostics_json, "frequency_domain_response_diagnostics.v1"),
        "C ABI driven solve diagnostics JSON reports schema");
    check(
        contains(result.diagnostics_json, "\"complete\":false"),
        "C ABI driven solve diagnostics JSON reports incomplete status");
    check(contains(result.result_json, "unavailable"), "C ABI driven solve result JSON reports status");
    check(std::strcmp(result.artifact_manifest_path, "") == 0, "C ABI driven solve reports no manifest");

    fullmag_fem_frequency_domain_solve_result_release(&result);
    check(result.error_message == nullptr, "C ABI driven solve cleanup clears error message");
    check(result.diagnostics_json == nullptr, "C ABI driven solve cleanup clears diagnostics JSON");
    check(result.result_json == nullptr, "C ABI driven solve cleanup clears result JSON");
    check(result.artifact_manifest_path == nullptr, "C ABI driven solve cleanup clears manifest path");
    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_driven_response_solve_rejects_floquet_metadata()
{
    const double frequencies_hz[] = {3.0e9};
    fullmag_fem_frequency_domain_floquet_periodic_pair floquet_pair{};
    floquet_pair.pair_id = "x_faces";
    floquet_pair.node_a = 0;
    floquet_pair.node_b = 1;
    floquet_pair.has_translation = 1;
    floquet_pair.translation_m[0] = 1.0e-6;
    floquet_pair.has_phase = 1;
    floquet_pair.phase_rad = -1.0;

    const auto unique_tick = std::chrono::steady_clock::now()
                                 .time_since_epoch()
                                 .count();
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-floquet-nonzero-k-%llu-%llu",
        static_cast<unsigned long long>(
            reinterpret_cast<std::uintptr_t>(&floquet_pair)),
        static_cast<unsigned long long>(unique_tick));

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 2;
    request.tangent_dof_count = 4;
    request.alpha = 0.02;
    request.gamma0 = 2.211e5;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.output_directory = output_directory;
    request.write_partial_artifacts = 1;
    request.has_floquet_k_vector = 1;
    request.floquet_k_vector_rad_per_m[0] = 1.0e6;
    request.phase_convention = FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T;
    request.mfem_floquet_periodic_pairs = &floquet_pair;
    request.mfem_floquet_periodic_pair_count = 1;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI Floquet solve boundary call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_UNAVAILABLE,
        "C ABI Floquet solve result reports unavailable");
    check(result.completed_frequency_count == 0, "C ABI Floquet solve completes no frequencies");
    check(result.error_message != nullptr, "C ABI Floquet solve returns error message");
    check(contains(result.error_message, "Floquet/Bloch"), "C ABI Floquet solve reason names Floquet/Bloch");
    check(contains(result.error_message, "nonzero-k"), "C ABI Floquet solve reason names nonzero-k");
    check(
        contains(result.diagnostics_json, "\"unsupported_reason\":\"floquet_bloch_nonzero_k\""),
        "C ABI Floquet solve diagnostics records structured nonzero-k reason");
    check(
        contains(result.result_json, "\"unsupported_reason\":\"floquet_bloch_nonzero_k\""),
        "C ABI Floquet solve result records structured nonzero-k reason");
    check(
        contains(result.artifact_manifest_path, "frequency_domain/manifest.v1.json"),
        "C ABI Floquet unsupported solve reports manifest path");
    check(
        contains(result.result_json, "frequency_domain/manifest.v1.json"),
        "C ABI Floquet unsupported solve result JSON reports manifest");

    const std::string manifest = read_text_file(result.artifact_manifest_path);
    check(
        contains(manifest.c_str(), "\"schema_version\":\"frequency_domain_manifest.v1\""),
        "C ABI Floquet unsupported manifest records schema");
    check(
        contains(manifest.c_str(), "\"status\":\"unavailable\""),
        "C ABI Floquet unsupported manifest records unavailable status");
    check(
        contains(manifest.c_str(), "\"unsupported_reason\":\"floquet_bloch_nonzero_k\""),
        "C ABI Floquet unsupported manifest records structured reason");
    check(
        contains(manifest.c_str(), "\"response_progress_v1_path\":\"response/progress.v1.json\""),
        "C ABI Floquet unsupported manifest links progress");
    check(
        contains(manifest.c_str(), "\"response_diagnostics_v1_path\":\"response/diagnostics/solver.v1.json\""),
        "C ABI Floquet unsupported manifest links diagnostics");
    check(
        !contains(manifest.c_str(), "response/magnetic_response_sweep.v1.json"),
        "C ABI Floquet unsupported manifest does not claim sweep artifact");

    char diagnostics_path[256]{};
    std::snprintf(
        diagnostics_path,
        sizeof(diagnostics_path),
        "%s/response/diagnostics/solver.v1.json",
        output_directory);
    const std::string diagnostics = read_text_file(diagnostics_path);
    check(
        contains(diagnostics.c_str(), "\"unsupported_reason\":\"floquet_bloch_nonzero_k\""),
        "C ABI Floquet unsupported diagnostics record structured reason");
    check(
        contains(diagnostics.c_str(), "\"validation_fallback_used\":false"),
        "C ABI Floquet unsupported diagnostics reject validation fallback");

    char progress_path[256]{};
    std::snprintf(progress_path, sizeof(progress_path), "%s/response/progress.v1.json", output_directory);
    const std::string progress = read_text_file(progress_path);
    check(
        contains(progress.c_str(), "\"schema_version\":\"frequency_domain_sweep_progress.v1\""),
        "C ABI Floquet unsupported progress records schema");
    check(
        contains(progress.c_str(), "\"status\":\"unavailable\""),
        "C ABI Floquet unsupported progress records unavailable status");
    check(
        contains(progress.c_str(), "\"total_frequency_points\":1"),
        "C ABI Floquet unsupported progress records total point count");
    check(
        contains(progress.c_str(), "\"completed_frequency_points\":0"),
        "C ABI Floquet unsupported progress records zero completed points");

    char sweep_path[256]{};
    std::snprintf(
        sweep_path,
        sizeof(sweep_path),
        "%s/response/magnetic_response_sweep.v1.json",
        output_directory);
    check(
        !file_exists(sweep_path),
        "C ABI Floquet unsupported path does not write a response sweep");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_driven_response_solve_reports_floquet_airbox_unsupported_with_artifacts()
{
    const double frequencies_hz[] = {1.0e9};
    fullmag_fem_frequency_domain_floquet_periodic_pair floquet_pair{};
    floquet_pair.pair_id = "x_faces";
    floquet_pair.node_a = 0;
    floquet_pair.node_b = 1;
    floquet_pair.has_translation = 1;
    floquet_pair.translation_m[0] = 1.0e-6;
    floquet_pair.translation_m[1] = 0.0;
    floquet_pair.translation_m[2] = 0.0;
    floquet_pair.has_phase = 1;
    floquet_pair.phase_rad = -1.0;
    const fullmag_fem_frequency_domain_periodic_node_pair magnetostatic_pair{0, 1};

    const auto unique_tick = std::chrono::steady_clock::now()
                                 .time_since_epoch()
                                 .count();
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-floquet-airbox-%llu-%llu",
        static_cast<unsigned long long>(
            reinterpret_cast<std::uintptr_t>(&floquet_pair)),
        static_cast<unsigned long long>(unique_tick));

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 2;
    request.tangent_dof_count = 4;
    request.alpha = 0.02;
    request.gamma0 = 2.211e5;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.output_directory = output_directory;
    request.write_partial_artifacts = 1;
    request.has_floquet_k_vector = 1;
    request.floquet_k_vector_rad_per_m[0] = 1.0e6;
    request.phase_convention = FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T;
    request.mfem_floquet_periodic_pairs = &floquet_pair;
    request.mfem_floquet_periodic_pair_count = 1;
    request.requires_floquet_airbox_dynamic_demag = 1;
    request.magnetic_periodic_constraint_set_count = 1;
    request.magnetostatic_periodic_constraint_set_count = 1;
    request.periodic_airbox_delta_phi_dof_count = 2;
    request.periodic_airbox_magnetostatic_periodic_node_pairs = &magnetostatic_pair;
    request.periodic_airbox_magnetostatic_periodic_node_pair_count = 1;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI Floquet-airbox solve boundary call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_UNAVAILABLE,
        "C ABI Floquet-airbox solve result reports unavailable");
    check(result.completed_frequency_count == 0, "C ABI Floquet-airbox solve completes no frequencies");
    check(
        contains(result.diagnostics_json, "\"unsupported_reason\":\"floquet_airbox_dynamic_demag_k_unimplemented\""),
        "C ABI Floquet-airbox diagnostics records demag-k unsupported reason");
    check(
        contains(result.diagnostics_json, "\"requested_magnetostatic_bc\":\"floquet_airbox\""),
        "C ABI Floquet-airbox diagnostics preserve requested magnetostatic BC");
    check(
        contains(result.diagnostics_json, "\"resolved_magnetostatic_bc\":\"floquet_airbox\""),
        "C ABI Floquet-airbox diagnostics preserve resolved magnetostatic BC");
    check(
        contains(result.diagnostics_json, "\"dynamic_demag_k_available\":false"),
        "C ABI Floquet-airbox diagnostics record missing demag-k operator");
    check(
        contains(result.diagnostics_json, "\"magnetostatic_periodic_constraint_set_count\":1"),
        "C ABI Floquet-airbox diagnostics preserve delta_phi constraint-set count");
    check(
        contains(result.diagnostics_json, "\"delta_m_tangent_dof_count\":4"),
        "C ABI Floquet-airbox diagnostics preserve delta_m tangent DOF count");
    check(
        contains(result.diagnostics_json, "\"delta_phi_dof_count\":2"),
        "C ABI Floquet-airbox diagnostics preserve delta_phi DOF count");
    check(
        contains(result.diagnostics_json, "\"magnetostatic_periodic_node_pair_count\":1"),
        "C ABI Floquet-airbox diagnostics preserve delta_phi periodic node-pair count");
    check(
        contains(result.diagnostics_json, "\"delta_phi_flux_validation_status\":\"not_evaluated\""),
        "C ABI Floquet-airbox diagnostics are explicit about skipped delta_phi flux validation");
    check(
        contains(result.diagnostics_json, "\"floquet_k_vector_rad_per_m\":[1000000"),
        "C ABI Floquet-airbox diagnostics preserve k-vector");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "C ABI Floquet-airbox diagnostics reject validation fallback");
    check(
        contains(result.diagnostics_json, "\"resolved_execution_lane\":\"unavailable\""),
        "C ABI Floquet-airbox diagnostics record unavailable resolved lane");
    check(
        contains(result.diagnostics_json, "\"periodic_airbox_coupled_block_solver\":false"),
        "C ABI Floquet-airbox diagnostics record inactive coupled-block solver");
    check(
        contains(result.diagnostics_json, "\"mfem_coupled_block_assembly\":false"),
        "C ABI Floquet-airbox diagnostics record missing MFEM coupled-block assembly");
    check(
        contains(result.artifact_manifest_path, "frequency_domain/manifest.v1.json"),
        "C ABI Floquet-airbox unsupported solve reports manifest path");

    const std::string manifest = read_text_file(result.artifact_manifest_path);
    check(
        contains(manifest.c_str(), "\"unsupported_reason\":\"floquet_airbox_dynamic_demag_k_unimplemented\""),
        "C ABI Floquet-airbox manifest records structured reason");
    check(
        contains(manifest.c_str(), "\"requested_magnetostatic_bc\":\"floquet_airbox\""),
        "C ABI Floquet-airbox manifest records requested magnetostatic BC");
    check(
        contains(manifest.c_str(), "\"resolved_magnetostatic_bc\":\"floquet_airbox\""),
        "C ABI Floquet-airbox manifest records resolved magnetostatic BC");
    check(
        contains(manifest.c_str(), "\"magnetostatic_periodic_constraint_set_count\":1"),
        "C ABI Floquet-airbox manifest records delta_phi constraint-set count");
    check(
        contains(manifest.c_str(), "\"delta_m_tangent_dof_count\":4"),
        "C ABI Floquet-airbox manifest records delta_m tangent DOF count");
    check(
        contains(manifest.c_str(), "\"delta_phi_dof_count\":2"),
        "C ABI Floquet-airbox manifest records delta_phi DOF count");
    check(
        contains(manifest.c_str(), "\"magnetostatic_periodic_node_pair_count\":1"),
        "C ABI Floquet-airbox manifest records delta_phi periodic node-pair count");
    check(
        contains(manifest.c_str(), "\"periodic_pairs_v1_path\":\"mesh/periodic_pairs.v1.json\""),
        "C ABI Floquet-airbox manifest links delta_phi periodic pair artifact");
    check(
        contains(manifest.c_str(), "\"delta_phi_flux_validation_status\":\"not_evaluated\""),
        "C ABI Floquet-airbox manifest records unevaluated flux validation");
    check(
        contains(manifest.c_str(), "\"floquet_k_vector_rad_per_m\":[1000000"),
        "C ABI Floquet-airbox manifest records k-vector");
    check(
        contains(manifest.c_str(), "\"spin_wave_bc\":{\"kind\":\"floquet\"}"),
        "C ABI Floquet-airbox manifest records Floquet spin-wave BC object");
    check(
        contains(manifest.c_str(), "\"periodic_or_floquet\":true"),
        "C ABI Floquet-airbox manifest records periodic/Floquet physics");
    check(
        contains(manifest.c_str(), "\"periodic_airbox_coupled_block_solver\":false"),
        "C ABI Floquet-airbox manifest diagnostics record inactive coupled-block solver");
    check(
        contains(manifest.c_str(), "\"mfem_coupled_block_assembly\":false"),
        "C ABI Floquet-airbox manifest diagnostics record missing MFEM coupled-block assembly");
    check(
        contains(manifest.c_str(), "\"diagnostics\":{\"requested_frequency_count\":1,\"requested_execution_lane\":\"validation\",\"resolved_execution_lane\":\"unavailable\""),
        "C ABI Floquet-airbox manifest diagnostics record execution provenance");
    check(
        contains(manifest.c_str(), "\"floquet_k_vector_rad_per_m\":[1000000"),
        "C ABI Floquet-airbox manifest diagnostics record k-vector");

    char diagnostics_path[256]{};
    char progress_path[256]{};
    char periodic_pairs_path[256]{};
    std::snprintf(
        diagnostics_path,
        sizeof(diagnostics_path),
        "%s/response/diagnostics/solver.v1.json",
        output_directory);
    std::snprintf(progress_path, sizeof(progress_path), "%s/response/progress.v1.json", output_directory);
    std::snprintf(
        periodic_pairs_path,
        sizeof(periodic_pairs_path),
        "%s/mesh/periodic_pairs.v1.json",
        output_directory);
    const std::string diagnostics = read_text_file(diagnostics_path);
    const std::string progress = read_text_file(progress_path);
    const std::string periodic_pairs = read_text_file(periodic_pairs_path);
    check(
        contains(diagnostics.c_str(), "\"unsupported_reason\":\"floquet_airbox_dynamic_demag_k_unimplemented\""),
        "C ABI Floquet-airbox artifact diagnostics record structured reason");
    check(
        contains(diagnostics.c_str(), "\"delta_phi_flux_validation_status\":\"not_evaluated\""),
        "C ABI Floquet-airbox artifact diagnostics record unevaluated flux validation");
    check(
        contains(diagnostics.c_str(), "\"resolved_execution_lane\":\"unavailable\""),
        "C ABI Floquet-airbox artifact diagnostics record unavailable resolved lane");
    check(
        contains(diagnostics.c_str(), "\"periodic_airbox_coupled_block_solver\":false"),
        "C ABI Floquet-airbox artifact diagnostics record inactive coupled-block solver");
    check(
        contains(diagnostics.c_str(), "\"mfem_coupled_block_assembly\":false"),
        "C ABI Floquet-airbox artifact diagnostics record missing MFEM coupled-block assembly");
    check(
        contains(progress.c_str(), "\"status\":\"unavailable\""),
        "C ABI Floquet-airbox progress records unavailable status");
    check(
        contains(periodic_pairs.c_str(), "\"source\":\"native_fem_frequency_domain_floquet_airbox_unavailable\""),
        "C ABI Floquet-airbox periodic-pair artifact records Floquet-airbox source");
    check(
        contains(periodic_pairs.c_str(), "\"pair_family\":\"magnetostatic_delta_phi\""),
        "C ABI Floquet-airbox periodic-pair artifact records delta_phi pair family");
    check(
        contains(periodic_pairs.c_str(), "\"unknown_family\":\"delta_phi\""),
        "C ABI Floquet-airbox periodic-pair artifact records delta_phi unknown family");
    check(
        contains(periodic_pairs.c_str(), "\"phase_convention\":\"exp_minus_i_k_dot_delta_r\""),
        "C ABI Floquet-airbox periodic-pair artifact records Bloch phase convention");
    check(
        contains(periodic_pairs.c_str(), "\"floquet_k_vector_rad_per_m\":[1000000"),
        "C ABI Floquet-airbox periodic-pair artifact records k-vector");
    check(
        contains(periodic_pairs.c_str(), "\"phase_metadata_status\":\"available\""),
        "C ABI Floquet-airbox periodic-pair artifact records available phase metadata");
    check(
        contains(periodic_pairs.c_str(), "\"phase_rad\":-1"),
        "C ABI Floquet-airbox periodic-pair artifact records delta_phi phase");
    check(
        contains(periodic_pairs.c_str(), "\"expected_phase_rad\":-1"),
        "C ABI Floquet-airbox periodic-pair artifact records expected delta_phi phase");
    check(
        contains(periodic_pairs.c_str(), "\"phase_residual_rad\":0"),
        "C ABI Floquet-airbox periodic-pair artifact records delta_phi phase residual");
    check(
        contains(periodic_pairs.c_str(), "\"translation_m\":["),
        "C ABI Floquet-airbox periodic-pair artifact records delta_phi translation");
    check(
        contains(periodic_pairs.c_str(), "\"delta_phi_flux_validation_status\":\"not_evaluated\""),
        "C ABI Floquet-airbox periodic-pair artifact records unevaluated flux validation");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_driven_response_solve_rejects_floquet_airbox_missing_delta_phi_pairs()
{
    const double frequencies_hz[] = {1.0e9};
    fullmag_fem_frequency_domain_floquet_periodic_pair floquet_pair{};
    floquet_pair.pair_id = "x_faces";
    floquet_pair.node_a = 0;
    floquet_pair.node_b = 1;
    floquet_pair.has_translation = 1;
    floquet_pair.translation_m[0] = 1.0e-6;
    floquet_pair.translation_m[1] = 0.0;
    floquet_pair.translation_m[2] = 0.0;
    floquet_pair.phase_rad = -1.0;

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 2;
    request.tangent_dof_count = 4;
    request.alpha = 0.02;
    request.gamma0 = 2.211e5;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.has_floquet_k_vector = 1;
    request.floquet_k_vector_rad_per_m[0] = 1.0e6;
    request.phase_convention = FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T;
    request.mfem_floquet_periodic_pairs = &floquet_pair;
    request.mfem_floquet_periodic_pair_count = 1;
    request.requires_floquet_airbox_dynamic_demag = 1;
    request.magnetic_periodic_constraint_set_count = 1;
    request.magnetostatic_periodic_constraint_set_count = 1;
    request.periodic_airbox_delta_phi_dof_count = 2;
    request.periodic_airbox_magnetostatic_periodic_node_pairs = nullptr;
    request.periodic_airbox_magnetostatic_periodic_node_pair_count = 1;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI Floquet-airbox missing delta_phi pair call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR,
        "C ABI Floquet-airbox missing delta_phi pairs is validation error");
    check(
        contains(result.diagnostics_json, "\"validation_error\":\"floquet_airbox_missing_delta_phi_periodic_node_pairs\""),
        "C ABI Floquet-airbox missing delta_phi pair diagnostics name validation error");
    check(
        contains(result.error_message, "Floquet-airbox delta_phi periodic node pairs"),
        "C ABI Floquet-airbox missing delta_phi pair error names delta_phi pairs");
    check(
        !contains(result.diagnostics_json, "\"unsupported_reason\":\"floquet_airbox_dynamic_demag_k_unimplemented\""),
        "C ABI Floquet-airbox missing delta_phi pairs rejects before unsupported operator path");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_driven_response_solve_rejects_invalid_floquet_airbox_delta_phi_pairs()
{
    const double frequencies_hz[] = {1.0e9};
    fullmag_fem_frequency_domain_floquet_periodic_pair floquet_pair{};
    floquet_pair.pair_id = "x_faces";
    floquet_pair.node_a = 0;
    floquet_pair.node_b = 1;
    floquet_pair.has_translation = 1;
    floquet_pair.translation_m[0] = 1.0e-6;
    floquet_pair.translation_m[1] = 0.0;
    floquet_pair.translation_m[2] = 0.0;
    floquet_pair.phase_rad = -1.0;
    const fullmag_fem_frequency_domain_periodic_node_pair out_of_range_pair{0, 2};
    const fullmag_fem_frequency_domain_periodic_node_pair self_pair{1, 1};

    auto base_request = [&]() {
        fullmag_fem_frequency_domain_driven_response_request request{};
        request.node_count = 2;
        request.tangent_dof_count = 4;
        request.alpha = 0.02;
        request.gamma0 = 2.211e5;
        request.frequencies_hz = frequencies_hz;
        request.frequency_count = 1;
        request.has_floquet_k_vector = 1;
        request.floquet_k_vector_rad_per_m[0] = 1.0e6;
        request.phase_convention = FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T;
        request.mfem_floquet_periodic_pairs = &floquet_pair;
        request.mfem_floquet_periodic_pair_count = 1;
        request.requires_floquet_airbox_dynamic_demag = 1;
        request.magnetic_periodic_constraint_set_count = 1;
        request.magnetostatic_periodic_constraint_set_count = 1;
        request.periodic_airbox_delta_phi_dof_count = 2;
        request.periodic_airbox_magnetostatic_periodic_node_pair_count = 1;
        return request;
    };

    {
        fullmag_fem_frequency_domain_driven_response_request request = base_request();
        request.periodic_airbox_magnetostatic_periodic_node_pairs = &out_of_range_pair;

        fullmag_fem_frequency_domain_solve_result result{};
        const int status =
            fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

        check(status == FULLMAG_FEM_OK, "C ABI Floquet-airbox out-of-range delta_phi pair call succeeds");
        check(
            result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR,
            "C ABI Floquet-airbox out-of-range delta_phi pair is validation error");
        check(
            contains(result.diagnostics_json, "\"validation_error\":\"floquet_airbox_delta_phi_periodic_node_pair_out_of_range\""),
            "C ABI Floquet-airbox out-of-range delta_phi pair diagnostics name validation error");
        check(
            contains(result.error_message, "delta_phi periodic node pair is outside delta_phi DOFs"),
            "C ABI Floquet-airbox out-of-range delta_phi pair error names delta_phi DOFs");
        fullmag_fem_frequency_domain_solve_result_release(&result);
    }

    {
        fullmag_fem_frequency_domain_driven_response_request request = base_request();
        request.periodic_airbox_magnetostatic_periodic_node_pairs = &self_pair;

        fullmag_fem_frequency_domain_solve_result result{};
        const int status =
            fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

        check(status == FULLMAG_FEM_OK, "C ABI Floquet-airbox self delta_phi pair call succeeds");
        check(
            result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR,
            "C ABI Floquet-airbox self delta_phi pair is validation error");
        check(
            contains(result.diagnostics_json, "\"validation_error\":\"floquet_airbox_degenerate_delta_phi_periodic_node_pair\""),
            "C ABI Floquet-airbox self delta_phi pair diagnostics name validation error");
        check(
            contains(result.error_message, "distinct Floquet-airbox delta_phi nodes"),
            "C ABI Floquet-airbox self delta_phi pair error names distinct delta_phi nodes");
        fullmag_fem_frequency_domain_solve_result_release(&result);
    }
}

void c_abi_driven_response_solve_rejects_floquet_airbox_delta_phi_pair_without_phase_metadata()
{
    const double frequencies_hz[] = {1.0e9};
    fullmag_fem_frequency_domain_floquet_periodic_pair floquet_pair{};
    floquet_pair.pair_id = "x_faces";
    floquet_pair.node_a = 0;
    floquet_pair.node_b = 1;
    floquet_pair.has_translation = 1;
    floquet_pair.translation_m[0] = 1.0e-6;
    floquet_pair.translation_m[1] = 0.0;
    floquet_pair.translation_m[2] = 0.0;
    floquet_pair.has_phase = 0;
    floquet_pair.phase_rad = -1.0;
    const fullmag_fem_frequency_domain_periodic_node_pair magnetostatic_pair{0, 1};

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 2;
    request.tangent_dof_count = 4;
    request.alpha = 0.02;
    request.gamma0 = 2.211e5;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.has_floquet_k_vector = 1;
    request.floquet_k_vector_rad_per_m[0] = 1.0e6;
    request.phase_convention = FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T;
    request.mfem_floquet_periodic_pairs = &floquet_pair;
    request.mfem_floquet_periodic_pair_count = 1;
    request.requires_floquet_airbox_dynamic_demag = 1;
    request.magnetic_periodic_constraint_set_count = 1;
    request.magnetostatic_periodic_constraint_set_count = 1;
    request.periodic_airbox_delta_phi_dof_count = 2;
    request.periodic_airbox_magnetostatic_periodic_node_pairs = &magnetostatic_pair;
    request.periodic_airbox_magnetostatic_periodic_node_pair_count = 1;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI Floquet-airbox delta_phi missing phase metadata call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR,
        "C ABI Floquet-airbox delta_phi missing phase metadata is validation error");
    check(
        contains(result.diagnostics_json, "\"validation_error\":\"floquet_airbox_delta_phi_pair_missing_phase_metadata\""),
        "C ABI Floquet-airbox delta_phi missing phase metadata diagnostics name validation error");
    check(
        contains(result.error_message, "Floquet-airbox delta_phi pair requires matching Floquet phase metadata"),
        "C ABI Floquet-airbox delta_phi missing phase metadata error names phase metadata");
    check(
        !contains(result.diagnostics_json, "\"unsupported_reason\":\"floquet_airbox_dynamic_demag_k_unimplemented\""),
        "C ABI Floquet-airbox delta_phi missing phase metadata rejects before unsupported operator path");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_driven_response_solve_rejects_inconsistent_floquet_phase_metadata()
{
    const double frequencies_hz[] = {3.0e9};
    fullmag_fem_frequency_domain_floquet_periodic_pair floquet_pair{};
    floquet_pair.pair_id = "x_faces";
    floquet_pair.node_a = 0;
    floquet_pair.node_b = 1;
    floquet_pair.has_translation = 1;
    floquet_pair.translation_m[0] = 1.0e-6;
    floquet_pair.has_phase = 1;
    floquet_pair.phase_rad = 0.25;

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 2;
    request.tangent_dof_count = 4;
    request.alpha = 0.02;
    request.gamma0 = 2.211e5;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.has_floquet_k_vector = 1;
    request.floquet_k_vector_rad_per_m[0] = 1.0e6;
    request.phase_convention = FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T;
    request.mfem_floquet_periodic_pairs = &floquet_pair;
    request.mfem_floquet_periodic_pair_count = 1;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI inconsistent Floquet phase call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR,
        "C ABI inconsistent Floquet phase reports validation error");
    check(result.completed_frequency_count == 0, "C ABI inconsistent Floquet phase completes no frequencies");
    check(result.error_message != nullptr, "C ABI inconsistent Floquet phase returns error message");
    check(
        contains(result.error_message, "Floquet phase"),
        "C ABI inconsistent Floquet phase reason names phase");
    check(
        contains(result.error_message, "k dot translation"),
        "C ABI inconsistent Floquet phase reason names k dot translation");
    check(
        !contains(result.diagnostics_json, "\"unsupported_reason\":\"floquet_bloch_nonzero_k\""),
        "C ABI inconsistent Floquet phase fails before unsupported solve path");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_driven_response_solve_rejects_inconsistent_floquet_phase_loop()
{
    const double frequencies_hz[] = {3.0e9};
    const double equilibrium_m[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    const double drive_real[] = {
        0.0, 0.0,
        0.0, 0.0,
        0.0, 0.0,
    };
    fullmag_fem_frequency_domain_floquet_periodic_pair floquet_pairs[3]{};
    floquet_pairs[0].pair_id = "x_a";
    floquet_pairs[0].node_a = 0;
    floquet_pairs[0].node_b = 1;
    floquet_pairs[0].has_translation = 1;
    floquet_pairs[0].translation_m[0] = 1.0e-6;
    floquet_pairs[0].has_phase = 1;
    floquet_pairs[0].phase_rad = -1.0;

    floquet_pairs[1].pair_id = "x_b";
    floquet_pairs[1].node_a = 1;
    floquet_pairs[1].node_b = 2;
    floquet_pairs[1].has_translation = 1;
    floquet_pairs[1].translation_m[0] = 2.0e-6;
    floquet_pairs[1].has_phase = 1;
    floquet_pairs[1].phase_rad = -2.0;

    floquet_pairs[2].pair_id = "x_direct";
    floquet_pairs[2].node_a = 0;
    floquet_pairs[2].node_b = 2;
    floquet_pairs[2].has_translation = 1;
    floquet_pairs[2].translation_m[0] = 4.0e-6;
    floquet_pairs[2].has_phase = 1;
    floquet_pairs[2].phase_rad = -4.0;

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 3;
    request.tangent_dof_count = 6;
    request.alpha = 0.02;
    request.gamma0 = 2.211e5;
    request.requested_execution_lane =
        FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.has_floquet_k_vector = 1;
    request.floquet_k_vector_rad_per_m[0] = 1.0e6;
    request.phase_convention = FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T;
    request.mfem_floquet_periodic_pairs = floquet_pairs;
    request.mfem_floquet_periodic_pair_count = 3;
    request.mfem_operator_enabled = 1;
    request.mfem_equilibrium_m = equilibrium_m;
    request.mfem_drive_real = drive_real;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI Floquet phase-loop mismatch call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR,
        "C ABI Floquet phase-loop mismatch is validation error");
    check(result.completed_frequency_count == 0, "C ABI Floquet phase-loop mismatch completes no frequencies");
    check(result.error_message != nullptr, "C ABI Floquet phase-loop mismatch returns error message");
    check(
        contains(result.error_message, "Floquet phase loop"),
        "C ABI Floquet phase-loop mismatch reports phase-loop error");
    check(
        contains(result.diagnostics_json, "\"validation_error\":\"floquet_phase_loop_mismatch\""),
        "C ABI Floquet phase-loop mismatch diagnostics record structured reason");
    check(
        !contains(result.diagnostics_json, "\"unsupported_reason\":\"floquet_bloch_nonzero_k\""),
        "C ABI Floquet phase-loop mismatch fails before unsupported solve path");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_driven_response_solve_rejects_nonperiodic_floquet_drive_before_unsupported_path()
{
    const double frequencies_hz[] = {3.0e9};
    const double equilibrium_m[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    const double drive_real[] = {
        1.0, 0.25,
        0.0, 0.0,
    };
    const double drive_imag[] = {
        0.5, -0.25,
        0.0, 0.0,
    };
    fullmag_fem_frequency_domain_floquet_periodic_pair floquet_pair{};
    floquet_pair.pair_id = "x_faces";
    floquet_pair.node_a = 0;
    floquet_pair.node_b = 1;
    floquet_pair.has_translation = 1;
    floquet_pair.translation_m[0] = 1.0e-6;
    floquet_pair.has_phase = 1;
    floquet_pair.phase_rad = -1.0;

    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-floquet-drive-validation-%llu",
        static_cast<unsigned long long>(
            reinterpret_cast<std::uintptr_t>(&floquet_pair)));

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 2;
    request.tangent_dof_count = 4;
    request.alpha = 0.02;
    request.gamma0 = 2.211e5;
    request.requested_execution_lane =
        FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.output_directory = output_directory;
    request.write_partial_artifacts = 1;
    request.has_floquet_k_vector = 1;
    request.floquet_k_vector_rad_per_m[0] = 1.0e6;
    request.phase_convention = FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T;
    request.mfem_floquet_periodic_pairs = &floquet_pair;
    request.mfem_floquet_periodic_pair_count = 1;
    request.mfem_operator_enabled = 1;
    request.mfem_equilibrium_m = equilibrium_m;
    request.mfem_drive_real = drive_real;
    request.mfem_drive_imag = drive_imag;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI nonperiodic Floquet drive call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR,
        "C ABI nonperiodic Floquet drive is validation error");
    check(result.completed_frequency_count == 0, "C ABI nonperiodic Floquet drive completes no frequencies");
    check(result.error_message != nullptr, "C ABI nonperiodic Floquet drive returns error message");
    check(
        contains(result.error_message, "Floquet-periodic tangent drive"),
        "C ABI nonperiodic Floquet drive reports drive phase error");
    check(
        contains(result.diagnostics_json, "\"validation_error\":\"floquet_drive_phase_mismatch\""),
        "C ABI nonperiodic Floquet drive diagnostics record structured phase mismatch");
    check(
        !contains(result.diagnostics_json, "\"unsupported_reason\":\"floquet_bloch_nonzero_k\""),
        "C ABI nonperiodic Floquet drive fails before unsupported solve path");
    check(
        contains(result.artifact_manifest_path, "frequency_domain/manifest.v1.json"),
        "C ABI nonperiodic Floquet drive validation reports manifest path");
    check(
        contains(result.result_json, "frequency_domain/manifest.v1.json"),
        "C ABI nonperiodic Floquet drive validation result JSON reports manifest");

    const std::string manifest = read_text_file(result.artifact_manifest_path);
    check(
        contains(manifest.c_str(), "\"schema_version\":\"frequency_domain_manifest.v1\""),
        "C ABI nonperiodic Floquet drive validation manifest records schema");
    check(
        contains(manifest.c_str(), "\"status\":\"validation_error\""),
        "C ABI nonperiodic Floquet drive validation manifest records validation error");
    check(
        contains(manifest.c_str(), "\"validation_error\":\"floquet_drive_phase_mismatch\""),
        "C ABI nonperiodic Floquet drive validation manifest records structured reason");
    check(
        contains(manifest.c_str(), "\"response_progress_v1_path\":\"response/progress.v1.json\""),
        "C ABI nonperiodic Floquet drive validation manifest links progress");
    check(
        contains(manifest.c_str(), "\"response_diagnostics_v1_path\":\"response/diagnostics/solver.v1.json\""),
        "C ABI nonperiodic Floquet drive validation manifest links diagnostics");
    check(
        !contains(manifest.c_str(), "response/magnetic_response_sweep.v1.json"),
        "C ABI nonperiodic Floquet drive validation manifest does not claim sweep artifact");

    char diagnostics_path[256]{};
    std::snprintf(
        diagnostics_path,
        sizeof(diagnostics_path),
        "%s/response/diagnostics/solver.v1.json",
        output_directory);
    const std::string diagnostics = read_text_file(diagnostics_path);
    check(
        contains(diagnostics.c_str(), "\"validation_error\":\"floquet_drive_phase_mismatch\""),
        "C ABI nonperiodic Floquet drive validation diagnostics records structured reason");
    check(
        !contains(diagnostics.c_str(), "\"unsupported_reason\":\"floquet_bloch_nonzero_k\""),
        "C ABI nonperiodic Floquet drive validation diagnostics does not claim unsupported nonzero-k solve");

    char progress_path[256]{};
    std::snprintf(progress_path, sizeof(progress_path), "%s/response/progress.v1.json", output_directory);
    const std::string progress = read_text_file(progress_path);
    check(
        contains(progress.c_str(), "\"schema_version\":\"frequency_domain_sweep_progress.v1\""),
        "C ABI nonperiodic Floquet drive validation progress records schema");
    check(
        contains(progress.c_str(), "\"status\":\"validation_error\""),
        "C ABI nonperiodic Floquet drive validation progress records validation error");
    check(
        contains(progress.c_str(), "\"total_frequency_points\":1"),
        "C ABI nonperiodic Floquet drive validation progress records total point count");
    check(
        contains(progress.c_str(), "\"completed_frequency_points\":0"),
        "C ABI nonperiodic Floquet drive validation progress records zero completed points");

    char sweep_path[256]{};
    std::snprintf(
        sweep_path,
        sizeof(sweep_path),
        "%s/response/magnetic_response_sweep.v1.json",
        output_directory);
    check(
        !file_exists(sweep_path),
        "C ABI nonperiodic Floquet drive validation does not write a response sweep");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_driven_response_solve_rejects_floquet_tangent_frame_mismatch_before_unsupported_path()
{
    const double frequencies_hz[] = {3.0e9};
    const double equilibrium_m[] = {
        0.0, 0.0, 1.0,
        1.0, 0.0, 0.0,
    };
    const double phase_rad = -1.0;
    const double c = std::cos(phase_rad);
    const double s = std::sin(phase_rad);
    const double drive_real[] = {
        1.0, 0.25,
        c * 1.0, c * 0.25,
    };
    const double drive_imag[] = {
        0.0, 0.0,
        s * 1.0, s * 0.25,
    };
    fullmag_fem_frequency_domain_floquet_periodic_pair floquet_pair{};
    floquet_pair.pair_id = "x_faces";
    floquet_pair.node_a = 0;
    floquet_pair.node_b = 1;
    floquet_pair.has_translation = 1;
    floquet_pair.translation_m[0] = 1.0e-6;
    floquet_pair.has_phase = 1;
    floquet_pair.phase_rad = phase_rad;

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 2;
    request.tangent_dof_count = 4;
    request.alpha = 0.02;
    request.gamma0 = 2.211e5;
    request.requested_execution_lane =
        FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.has_floquet_k_vector = 1;
    request.floquet_k_vector_rad_per_m[0] = 1.0e6;
    request.phase_convention = FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T;
    request.mfem_floquet_periodic_pairs = &floquet_pair;
    request.mfem_floquet_periodic_pair_count = 1;
    request.mfem_operator_enabled = 1;
    request.mfem_equilibrium_m = equilibrium_m;
    request.mfem_drive_real = drive_real;
    request.mfem_drive_imag = drive_imag;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI Floquet frame mismatch call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR,
        "C ABI Floquet frame mismatch is validation error");
    check(result.completed_frequency_count == 0, "C ABI Floquet frame mismatch completes no frequencies");
    check(result.error_message != nullptr, "C ABI Floquet frame mismatch returns error message");
    check(
        contains(result.error_message, "Floquet tangent frames"),
        "C ABI Floquet frame mismatch reports tangent-frame error");
    check(
        contains(result.diagnostics_json, "\"validation_error\":\"floquet_tangent_frame_mismatch\""),
        "C ABI Floquet frame mismatch diagnostics record structured frame mismatch");
    check(
        contains(result.diagnostics_json, "\"basis_transport_policy\":\"rejected\""),
        "C ABI Floquet frame mismatch diagnostics record rejected transport policy");
    check(
        !contains(result.diagnostics_json, "\"unsupported_reason\":\"floquet_bloch_nonzero_k\""),
        "C ABI Floquet frame mismatch fails before unsupported solve path");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_driven_response_solve_treats_gamma_floquet_metadata_as_zero_phase_periodic()
{
    const double frequencies_hz[] = {3.0e9};
    fullmag_fem_frequency_domain_floquet_periodic_pair floquet_pair{};
    floquet_pair.pair_id = "x_faces";
    floquet_pair.node_a = 0;
    floquet_pair.node_b = 1;
    floquet_pair.has_translation = 1;
    floquet_pair.translation_m[0] = 1.0e-6;
    floquet_pair.has_phase = 1;
    floquet_pair.phase_rad = 0.0;

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 2;
    request.tangent_dof_count = 4;
    request.alpha = 0.02;
    request.gamma0 = 2.211e5;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.has_floquet_k_vector = 1;
    request.floquet_k_vector_rad_per_m[0] = 0.0;
    request.floquet_k_vector_rad_per_m[1] = 0.0;
    request.floquet_k_vector_rad_per_m[2] = 0.0;
    request.phase_convention = FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T;
    request.mfem_floquet_periodic_pairs = &floquet_pair;
    request.mfem_floquet_periodic_pair_count = 1;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI gamma-Floquet solve boundary call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_UNAVAILABLE,
        "C ABI gamma-Floquet result falls through to ordinary unavailable response");
    check(result.completed_frequency_count == 0, "C ABI gamma-Floquet completes no frequencies");
    check(result.error_message != nullptr, "C ABI gamma-Floquet returns error message");
    check(contains(result.error_message, "driven"), "C ABI gamma-Floquet ordinary unavailable reason names driven solver");
    check(
        !contains(result.error_message, "nonzero-k"),
        "C ABI gamma-Floquet ordinary unavailable reason does not claim nonzero-k");
    check(
        contains(result.diagnostics_json, "frequency_domain_response_diagnostics.v1"),
        "C ABI gamma-Floquet diagnostics JSON reports schema");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_driven_response_solve_rejects_unknown_execution_lane()
{
    const double frequencies_hz[] = {3.0e9};
    const double stiffness_diagonal[] = {2.0, 4.0};
    const double mass_diagonal[] = {1.0, 2.0};
    const double drive_real[] = {1.0, 2.0};

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 1;
    request.tangent_dof_count = 2;
    request.alpha = 0.01;
    request.gamma0 = 2.211e5;
    request.requested_execution_lane =
        static_cast<fullmag_fem_frequency_domain_execution_lane>(99);
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.tiny_validation_enabled = 1;
    request.tiny_validation_tangent_dof_count = 2;
    request.tiny_validation_stiffness_diagonal = stiffness_diagonal;
    request.tiny_validation_mass_diagonal = mass_diagonal;
    request.tiny_validation_drive_real = drive_real;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI unknown execution lane returns owned result");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR,
        "C ABI unknown execution lane reports validation error");
    check(result.total_frequency_count == 1, "C ABI unknown execution lane keeps total count");
    check(result.completed_frequency_count == 0, "C ABI unknown execution lane solves no frequencies");
    check(
        contains(result.error_message, "execution lane"),
        "C ABI unknown execution lane error names execution lane");
    check(
        contains(result.diagnostics_json, "\"status\":\"validation_error\""),
        "C ABI unknown execution lane diagnostics report validation status");
    check(
        contains(result.diagnostics_json, "\"schema_version\":\"frequency_domain_response_diagnostics.v1\""),
        "C ABI unknown execution lane diagnostics report schema version");
    check(
        contains(result.result_json, "\"schema_version\":\"frequency_domain_driven_response_result.v1\""),
        "C ABI unknown execution lane result reports schema version");
    check(
        !contains(result.diagnostics_json, "\"tiny_validation_solver\":true"),
        "C ABI unknown execution lane does not fall back to tiny validation");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_driven_response_solve_rejects_unknown_phase_convention()
{
    const double frequencies_hz[] = {3.0e9};
    const double stiffness_diagonal[] = {2.0, 4.0};
    const double mass_diagonal[] = {1.0, 2.0};
    const double drive_real[] = {1.0, 2.0};

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 1;
    request.tangent_dof_count = 2;
    request.alpha = 0.01;
    request.gamma0 = 2.211e5;
    request.requested_execution_lane = FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_VALIDATION;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.phase_convention =
        static_cast<fullmag_fem_frequency_domain_phase_convention>(99);
    request.tiny_validation_enabled = 1;
    request.tiny_validation_tangent_dof_count = 2;
    request.tiny_validation_stiffness_diagonal = stiffness_diagonal;
    request.tiny_validation_mass_diagonal = mass_diagonal;
    request.tiny_validation_drive_real = drive_real;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI unknown phase convention returns owned result");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR,
        "C ABI unknown phase convention reports validation error");
    check(result.total_frequency_count == 1, "C ABI unknown phase convention keeps total count");
    check(result.completed_frequency_count == 0, "C ABI unknown phase convention solves no frequencies");
    check(
        contains(result.error_message, "phase convention"),
        "C ABI unknown phase convention error names phase convention");
    check(
        contains(result.diagnostics_json, "\"status\":\"validation_error\""),
        "C ABI unknown phase convention diagnostics report validation status");
    check(
        contains(result.diagnostics_json, "\"schema_version\":\"frequency_domain_response_diagnostics.v1\""),
        "C ABI unknown phase convention diagnostics report schema version");
    check(
        contains(result.result_json, "\"schema_version\":\"frequency_domain_driven_response_result.v1\""),
        "C ABI unknown phase convention result reports schema version");
    check(
        !contains(result.diagnostics_json, "\"tiny_validation_solver\":true"),
        "C ABI unknown phase convention does not fall back to tiny validation");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_driven_response_solve_runs_tiny_validation_problem()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double stiffness_diagonal[] = {2.0, 4.0};
    const double mass_diagonal[] = {1.0, 2.0};
    const double drive_real[] = {1.0, 2.0};

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 1;
    request.tangent_dof_count = 2;
    request.alpha = 0.01;
    request.gamma0 = 2.211e5;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.tiny_validation_enabled = 1;
    request.tiny_validation_tangent_dof_count = 2;
    request.tiny_validation_stiffness_diagonal = stiffness_diagonal;
    request.tiny_validation_mass_diagonal = mass_diagonal;
    request.tiny_validation_drive_real = drive_real;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI tiny validation solve boundary call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK,
        "C ABI tiny validation solve reports ok");
    check(result.total_frequency_count == 1, "C ABI tiny validation keeps frequency count");
    check(result.completed_frequency_count == 1, "C ABI tiny validation completes frequency");
    check(
        contains(result.diagnostics_json, "\"tiny_validation_solver\":true"),
        "C ABI tiny validation diagnostics reports validation solver");
    check(contains(result.result_json, "\"status\":\"ok\""), "C ABI tiny validation result reports ok");
    check(
        contains(result.result_json, "\"max_abs_response\""),
        "C ABI tiny validation result reports response magnitude");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_driven_response_solve_runs_complex_tiny_validation_problem()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double stiffness_diagonal[] = {2.0, 4.0};
    const double mass_diagonal[] = {1.0, 2.0};
    const double drive_real[] = {1.0, 0.0};
    const double drive_imag[] = {3.0, 0.0};

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 1;
    request.tangent_dof_count = 2;
    request.alpha = 0.01;
    request.gamma0 = 2.211e5;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.tiny_validation_enabled = 1;
    request.tiny_validation_tangent_dof_count = 2;
    request.tiny_validation_stiffness_diagonal = stiffness_diagonal;
    request.tiny_validation_mass_diagonal = mass_diagonal;
    request.tiny_validation_drive_real = drive_real;
    request.tiny_validation_drive_imag = drive_imag;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI complex tiny validation boundary call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK,
        "C ABI complex tiny validation reports ok");
    check(result.completed_frequency_count == 1, "C ABI complex tiny validation completes frequency");
    check(
        contains(result.result_json, "\"max_abs_response\":1.41421356237309"),
        "C ABI complex tiny validation result uses imaginary drive");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_driven_response_manifest_preserves_temporal_phase_convention()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium_m[] = {0.0, 0.0, 1.0};
    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    const double drive_real[] = {1.0, 0.0};

    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-cabi-phase-convention-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&frequencies_hz)));

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 1;
    request.tangent_dof_count = 2;
    request.alpha = 0.01;
    request.gamma0 = 2.211e5;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.output_directory = output_directory;
    request.write_partial_artifacts = 1;
    request.phase_convention = FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_MINUS_I_OMEGA_T;
    request.mfem_operator_enabled = 1;
    request.mfem_include_zeeman = 1;
    request.mfem_equilibrium_m = equilibrium_m;
    request.mfem_h_ext_a_per_m = h_ext_a_per_m;
    request.mfem_drive_real = drive_real;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI phase convention artifact solve boundary call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK,
        "C ABI phase convention artifact solve reports ok");
    check(
        contains(result.artifact_manifest_path, "frequency_domain/manifest.v1.json"),
        "C ABI phase convention artifact solve reports manifest path");
    const std::string manifest = read_text_file(result.artifact_manifest_path);
    check(
        contains(manifest.c_str(), "\"phase_convention\":\"exp_minus_i_omega_t\""),
        "C ABI manifest preserves requested temporal phase convention");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_production_cpu_lane_runs_mfem_matrix_free_response_problem()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium_m[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    const double drive_real[] = {1.0, 0.0, 1.0, 0.0};
    const fullmag_fem_frequency_domain_exchange_edge exchange_edge{
        0,
        1,
        2.0,
    };
    const fullmag_fem_frequency_domain_periodic_node_pair periodic_pair{
        0,
        1,
    };
    CAbiProgressRecorder progress_recorder{};
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-cabi-static-periodic-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&periodic_pair)));

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 2;
    request.tangent_dof_count = 4;
    request.alpha = 0.0;
    request.gamma0 = 1.0;
    request.requested_execution_lane = FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.mfem_operator_enabled = 1;
    request.mfem_include_zeeman = 1;
    request.mfem_equilibrium_m = equilibrium_m;
    request.mfem_h_ext_a_per_m = h_ext_a_per_m;
    const double anisotropy_axis[] = {1.0, 0.0, 0.0};
    request.mfem_uniaxial_anisotropy_axis = anisotropy_axis;
    request.mfem_uniaxial_anisotropy_field_a_per_m = 1.0;
    request.mfem_drive_real = drive_real;
    request.mfem_exchange_edges = &exchange_edge;
    request.mfem_exchange_edge_count = 1;
    request.mfem_static_periodic_node_pairs = &periodic_pair;
    request.mfem_static_periodic_node_pair_count = 1;
    request.progress_callback = c_abi_record_progress;
    request.progress_user_data = &progress_recorder;
    request.output_directory = output_directory;
    request.write_partial_artifacts = 1;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI production CPU MFEM solve boundary call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK,
        "C ABI production CPU MFEM solve reports ok");
    check(result.completed_frequency_count == 1, "C ABI production CPU MFEM solve completes frequency");
    check(
        contains(result.diagnostics_json, "\"requested_execution_lane\":\"production_cpu\""),
        "C ABI production CPU MFEM diagnostics report lane");
    check(
        contains(result.diagnostics_json, "\"matrix_free_solver\":true"),
        "C ABI production CPU MFEM diagnostics report matrix-free solver");
    check(
        contains(result.diagnostics_json, "\"completed_frequency_point_count\":1"),
        "C ABI production CPU MFEM diagnostics report completed frequency point count");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "C ABI production CPU MFEM diagnostics reject validation fallback");
    check(
        contains(result.diagnostics_json, "\"static_periodic_projection\":true"),
        "C ABI production CPU MFEM diagnostics report static-periodic projection");
    check(
        contains(result.diagnostics_json, "\"static_periodic_node_pair_count\":1"),
        "C ABI production CPU MFEM diagnostics report static-periodic pair count");
    check(
        contains(result.diagnostics_json, "\"static_periodic_frame_max_mismatch\":0"),
        "C ABI production CPU MFEM diagnostics report static-periodic frame mismatch");
    check(
        contains(result.diagnostics_json, "\"static_periodic_drive_max_mismatch\":0"),
        "C ABI production CPU MFEM diagnostics report static-periodic drive mismatch");
    check(progress_recorder.event_count > 0, "C ABI production CPU progress emits events");
    check(progress_recorder.last_frequency_index == 0, "C ABI production CPU progress reports frequency index");
    check(progress_recorder.last_completed_frequency_count == 1, "C ABI production CPU progress reports completed count");
    check(progress_recorder.last_total_frequency_count == 1, "C ABI production CPU progress reports total count");
    check(progress_recorder.last_iteration_count > 0, "C ABI production CPU progress reports iterations");
    check(
        std::abs(progress_recorder.last_frequency_hz - one_over_two_pi_hz) < 1.0e-12,
        "C ABI production CPU progress reports frequency");
    check(
        progress_recorder.last_relative_residual_l2_norm < 1.0e-10,
        "C ABI production CPU progress reports final residual");
    check(progress_recorder.saw_converged, "C ABI production CPU progress reports convergence");
    check(
        !contains(result.diagnostics_json, "\"tiny_validation_solver\":true"),
        "C ABI production CPU MFEM solve does not run tiny validation solver");
    check(contains(result.result_json, "\"status\":\"ok\""), "C ABI production CPU MFEM result reports ok");
    check(
        contains(result.result_json, "\"max_abs_response\""),
        "C ABI production CPU MFEM result reports response magnitude");
    char periodic_pairs_path[256]{};
    std::snprintf(
        periodic_pairs_path,
        sizeof(periodic_pairs_path),
        "%s/mesh/periodic_pairs.v1.json",
        output_directory);
    const std::string periodic_pairs = read_text_file(periodic_pairs_path);
    check(
        contains(periodic_pairs.c_str(), "\"schema_version\":\"periodic_pairs.v1\""),
        "C ABI static-periodic artifact records periodic_pairs schema");
    check(
        contains(periodic_pairs.c_str(), "\"validation_status\":\"ok\""),
        "C ABI static-periodic artifact records validation status");
    check(
        contains(periodic_pairs.c_str(), "\"paired_node_count\":2"),
        "C ABI static-periodic artifact records paired node count");
    check(
        contains(periodic_pairs.c_str(), "\"unpaired_source_count\":0"),
        "C ABI static-periodic artifact records no unpaired source nodes");
    check(
        contains(periodic_pairs.c_str(), "\"unpaired_destination_count\":0"),
        "C ABI static-periodic artifact records no unpaired destination nodes");
    check(
        contains(periodic_pairs.c_str(), "\"source_marker\":\"node:0\""),
        "C ABI static-periodic artifact records source marker");
    check(
        contains(periodic_pairs.c_str(), "\"destination_marker\":\"node:1\""),
        "C ABI static-periodic artifact records destination marker");
    check(
        contains(periodic_pairs.c_str(), "\"residual_diagnostics\""),
        "C ABI static-periodic artifact records residual diagnostics");
    check(
        contains(periodic_pairs.c_str(), "\"pair_map_sha256\":\"sha256:"),
        "C ABI static-periodic artifact records canonical pair-map sha256");
    check(
        contains(
            periodic_pairs.c_str(),
            "\"pair_map_hash_canonicalization\":\"periodic_pairs.v1_without_hash_sorted_pairs\""),
        "C ABI static-periodic artifact records pair-map hash canonicalization");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_gamma_floquet_production_cpu_matches_static_periodic_response()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium_m[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    const double drive_real[] = {1.0, 0.0, 1.0, 0.0};
    const fullmag_fem_frequency_domain_exchange_edge exchange_edge{
        0,
        1,
        2.0,
    };
    const fullmag_fem_frequency_domain_periodic_node_pair periodic_pair{
        0,
        1,
    };
    fullmag_fem_frequency_domain_floquet_periodic_pair floquet_pair{};
    floquet_pair.pair_id = "x_faces";
    floquet_pair.node_a = 0;
    floquet_pair.node_b = 1;
    floquet_pair.has_translation = 1;
    floquet_pair.translation_m[0] = 1.0e-6;
    floquet_pair.has_phase = 1;
    floquet_pair.phase_rad = 0.0;

    const auto unique_tick = std::chrono::steady_clock::now()
                                 .time_since_epoch()
                                 .count();
    char static_output_directory[192]{};
    char floquet_output_directory[192]{};
    std::snprintf(
        static_output_directory,
        sizeof(static_output_directory),
        "/tmp/fullmag-frequency-domain-cabi-gamma-static-%llu",
        static_cast<unsigned long long>(unique_tick));
    std::snprintf(
        floquet_output_directory,
        sizeof(floquet_output_directory),
        "/tmp/fullmag-frequency-domain-cabi-gamma-floquet-%llu",
        static_cast<unsigned long long>(unique_tick));

    fullmag_fem_frequency_domain_driven_response_request static_request{};
    static_request.node_count = 2;
    static_request.tangent_dof_count = 4;
    static_request.alpha = 0.0;
    static_request.gamma0 = 1.0;
    static_request.requested_execution_lane =
        FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU;
    static_request.frequencies_hz = frequencies_hz;
    static_request.frequency_count = 1;
    static_request.mfem_operator_enabled = 1;
    static_request.mfem_include_zeeman = 1;
    static_request.mfem_equilibrium_m = equilibrium_m;
    static_request.mfem_h_ext_a_per_m = h_ext_a_per_m;
    static_request.mfem_drive_real = drive_real;
    static_request.mfem_exchange_edges = &exchange_edge;
    static_request.mfem_exchange_edge_count = 1;
    static_request.mfem_static_periodic_node_pairs = &periodic_pair;
    static_request.mfem_static_periodic_node_pair_count = 1;
    static_request.output_directory = static_output_directory;
    static_request.write_partial_artifacts = 1;

    fullmag_fem_frequency_domain_driven_response_request floquet_request = static_request;
    floquet_request.mfem_static_periodic_node_pairs = nullptr;
    floquet_request.mfem_static_periodic_node_pair_count = 0;
    floquet_request.has_floquet_k_vector = 1;
    floquet_request.floquet_k_vector_rad_per_m[0] = 0.0;
    floquet_request.floquet_k_vector_rad_per_m[1] = 0.0;
    floquet_request.floquet_k_vector_rad_per_m[2] = 0.0;
    floquet_request.mfem_floquet_periodic_pairs = &floquet_pair;
    floquet_request.mfem_floquet_periodic_pair_count = 1;
    floquet_request.output_directory = floquet_output_directory;

    fullmag_fem_frequency_domain_solve_result static_result{};
    fullmag_fem_frequency_domain_solve_result floquet_result{};
    const int static_status =
        fullmag_fem_frequency_domain_solve_driven_response(&static_request, &static_result);
    const int floquet_status =
        fullmag_fem_frequency_domain_solve_driven_response(&floquet_request, &floquet_result);

    check(static_status == FULLMAG_FEM_OK, "C ABI static-periodic gamma comparison call succeeds");
    check(floquet_status == FULLMAG_FEM_OK, "C ABI gamma-Floquet comparison call succeeds");
    check(
        static_result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK,
        "C ABI static-periodic gamma comparison solve reports ok");
    check(
        floquet_result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK,
        "C ABI gamma-Floquet comparison solve reports ok");
    check(
        contains(static_result.diagnostics_json, "\"static_periodic_projection\":true"),
        "C ABI static-periodic comparison diagnostics report static-periodic projection");
    check(
        contains(floquet_result.diagnostics_json, "\"static_periodic_projection\":true"),
        "C ABI gamma-Floquet comparison diagnostics canonicalize to static-periodic projection");
    check(
        contains(floquet_result.diagnostics_json, "\"floquet_phase_projection\":false"),
        "C ABI gamma-Floquet comparison diagnostics do not use nonzero-k Floquet projection");

    char static_point_path[256]{};
    char floquet_point_path[256]{};
    std::snprintf(
        static_point_path,
        sizeof(static_point_path),
        "%s/response/frequency_points/frequency_0000.json",
        static_output_directory);
    std::snprintf(
        floquet_point_path,
        sizeof(floquet_point_path),
        "%s/response/frequency_points/frequency_0000.json",
        floquet_output_directory);
    const std::string static_point = read_text_file(static_point_path);
    const std::string floquet_point = read_text_file(floquet_point_path);
    double static_m_complex[8]{};
    double floquet_m_complex[8]{};
    check(
        extract_m_complex_values(static_point, static_m_complex, 8),
        "C ABI static-periodic comparison extracts m_complex");
    check(
        extract_m_complex_values(floquet_point, floquet_m_complex, 8),
        "C ABI gamma-Floquet comparison extracts m_complex");
    for (std::size_t index = 0; index < 8; ++index) {
        check(
            nearly_equal(static_m_complex[index], floquet_m_complex[index], 1.0e-12),
            "C ABI gamma-Floquet response matches static-periodic response");
    }

    fullmag_fem_frequency_domain_solve_result_release(&static_result);
    fullmag_fem_frequency_domain_solve_result_release(&floquet_result);
}

void c_abi_production_cpu_lane_runs_mfem_matrix_free_explicit_demag_response_problem()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium_m[] = {0.0, 0.0, 1.0};
    const double drive_real[] = {1.0, 0.0};
    const double demag_tangent_matrix[] = {
        0.5, 0.0,
        0.0, 0.25,
    };

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 1;
    request.tangent_dof_count = 2;
    request.alpha = 0.0;
    request.gamma0 = 1.0;
    request.requested_execution_lane = FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.mfem_operator_enabled = 1;
    request.mfem_equilibrium_m = equilibrium_m;
    request.mfem_drive_real = drive_real;
    request.mfem_demag_tangent_matrix_row_major = demag_tangent_matrix;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI production CPU MFEM explicit demag solve boundary call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK,
        "C ABI production CPU MFEM explicit demag solve reports ok");
    check(
        contains(result.diagnostics_json, "\"matrix_free_solver\":true"),
        "C ABI production CPU MFEM explicit demag diagnostics report matrix-free solver");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "C ABI production CPU MFEM explicit demag diagnostics reject validation fallback");
    check(
        contains(result.result_json, "\"status\":\"ok\""),
        "C ABI production CPU MFEM explicit demag result reports ok");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_production_cpu_lane_runs_mfem_matrix_free_demag_provider_response_problem()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium_m[] = {0.0, 0.0, 1.0};
    const double drive_real[] = {1.0, 0.0};
    const double demag_tangent_matrix[] = {
        0.5, 0.0,
        0.0, 0.25,
    };
    DemagTangentCallbackOperator demag_operator{
        demag_tangent_matrix,
        2,
        0,
    };

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 1;
    request.tangent_dof_count = 2;
    request.alpha = 0.0;
    request.gamma0 = 1.0;
    request.requested_execution_lane = FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.mfem_operator_enabled = 1;
    request.mfem_equilibrium_m = equilibrium_m;
    request.mfem_drive_real = drive_real;
    request.mfem_apply_demag_tangent = c_abi_apply_demag_tangent;
    request.mfem_demag_tangent_user_data = &demag_operator;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI production CPU MFEM demag provider solve boundary call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK,
        "C ABI production CPU MFEM demag provider solve reports ok");
    check(demag_operator.call_count > 0, "C ABI production CPU MFEM demag provider is invoked");
    check(
        contains(result.diagnostics_json, "\"matrix_free_solver\":true"),
        "C ABI production CPU MFEM demag provider diagnostics report matrix-free solver");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "C ABI production CPU MFEM demag provider diagnostics reject validation fallback");
    check(
        contains(result.diagnostics_json, "\"demag_tangent_operator_source\":\"matrix_free_demag_tangent_provider\""),
        "C ABI production CPU MFEM demag provider diagnostics record provider provenance");
    check(
        contains(result.result_json, "\"demag_tangent_operator_source\":\"matrix_free_demag_tangent_provider\""),
        "C ABI production CPU MFEM demag provider result records provider provenance");
    check(
        contains(result.result_json, "\"status\":\"ok\""),
        "C ABI production CPU MFEM demag provider result reports ok");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_production_cpu_lane_rejects_invalid_static_periodic_requests()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium_z[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    const double mismatched_equilibrium[] = {
        0.0, 0.0, 1.0,
        1.0, 0.0, 0.0,
    };
    const double periodic_drive[] = {1.0, 0.0, 1.0, 0.0};
    const double nonperiodic_drive[] = {1.0, 0.0, 0.0, 0.0};
    const fullmag_fem_frequency_domain_periodic_node_pair periodic_pair{
        0,
        1,
    };
    const fullmag_fem_frequency_domain_periodic_node_pair self_pair{
        0,
        0,
    };
    const fullmag_fem_frequency_domain_periodic_node_pair out_of_range_pair{
        0,
        3,
    };

    auto base_request = [&]() {
        fullmag_fem_frequency_domain_driven_response_request request{};
        request.node_count = 2;
        request.tangent_dof_count = 4;
        request.alpha = 0.0;
        request.gamma0 = 1.0;
        request.requested_execution_lane =
            FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU;
        request.frequencies_hz = frequencies_hz;
        request.frequency_count = 1;
        request.mfem_operator_enabled = 1;
        request.mfem_equilibrium_m = equilibrium_z;
        request.mfem_drive_real = periodic_drive;
        request.mfem_static_periodic_node_pair_count = 1;
        return request;
    };

    {
        fullmag_fem_frequency_domain_driven_response_request request = base_request();
        request.mfem_static_periodic_node_pairs = nullptr;
        fullmag_fem_frequency_domain_solve_result result{};
        const int status =
            fullmag_fem_frequency_domain_solve_driven_response(&request, &result);
        check(status == FULLMAG_FEM_OK, "C ABI null static-periodic pair request returns owned result");
        check(
            result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR,
            "C ABI null static-periodic pair request is validation error");
        check(
            contains(result.error_message, "node pair buffer"),
            "C ABI null static-periodic pair request reports pair buffer error");
        fullmag_fem_frequency_domain_solve_result_release(&result);
    }

    {
        fullmag_fem_frequency_domain_driven_response_request request = base_request();
        request.mfem_static_periodic_node_pairs = &self_pair;
        fullmag_fem_frequency_domain_solve_result result{};
        const int status =
            fullmag_fem_frequency_domain_solve_driven_response(&request, &result);
        check(status == FULLMAG_FEM_OK, "C ABI static-periodic self-pair request returns owned result");
        check(
            result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR,
            "C ABI static-periodic self-pair request is validation error");
        check(
            contains(result.error_message, "invalid node pair"),
            "C ABI static-periodic self-pair request reports invalid pair error");
        fullmag_fem_frequency_domain_solve_result_release(&result);
    }

    {
        fullmag_fem_frequency_domain_driven_response_request request = base_request();
        request.mfem_static_periodic_node_pairs = &out_of_range_pair;
        fullmag_fem_frequency_domain_solve_result result{};
        const int status =
            fullmag_fem_frequency_domain_solve_driven_response(&request, &result);
        check(status == FULLMAG_FEM_OK, "C ABI static-periodic out-of-range pair request returns owned result");
        check(
            result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR,
            "C ABI static-periodic out-of-range pair request is validation error");
        check(
            contains(result.error_message, "invalid node pair"),
            "C ABI static-periodic out-of-range pair request reports invalid pair error");
        fullmag_fem_frequency_domain_solve_result_release(&result);
    }

    {
        fullmag_fem_frequency_domain_driven_response_request request = base_request();
        request.mfem_static_periodic_node_pairs = &periodic_pair;
        request.mfem_equilibrium_m = mismatched_equilibrium;
        fullmag_fem_frequency_domain_solve_result result{};
        const int status =
            fullmag_fem_frequency_domain_solve_driven_response(&request, &result);
        check(status == FULLMAG_FEM_OK, "C ABI mismatched static-periodic frame request returns owned result");
        check(
            result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR,
            "C ABI mismatched static-periodic frame request is validation error");
        check(
            contains(result.error_message, "tangent frames"),
            "C ABI mismatched static-periodic frame request reports tangent-frame error");
        fullmag_fem_frequency_domain_solve_result_release(&result);
    }

    {
        fullmag_fem_frequency_domain_driven_response_request request = base_request();
        request.mfem_static_periodic_node_pairs = &periodic_pair;
        request.mfem_drive_real = nonperiodic_drive;
        fullmag_fem_frequency_domain_solve_result result{};
        const int status =
            fullmag_fem_frequency_domain_solve_driven_response(&request, &result);
        check(status == FULLMAG_FEM_OK, "C ABI nonperiodic drive request returns owned result");
        check(
            result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR,
            "C ABI nonperiodic static-periodic drive request is validation error");
        check(
            contains(result.error_message, "periodic tangent drive"),
            "C ABI nonperiodic static-periodic drive request reports drive error");
        fullmag_fem_frequency_domain_solve_result_release(&result);
    }
}

void c_abi_production_cpu_lane_rejects_invalid_equilibrium_before_solve()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double nonunit_equilibrium_m[] = {0.0, 0.0, 2.0};
    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    const double drive_real[] = {1.0, 0.0};

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 1;
    request.tangent_dof_count = 2;
    request.alpha = 0.0;
    request.gamma0 = 1.0;
    request.requested_execution_lane =
        FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.mfem_operator_enabled = 1;
    request.mfem_include_zeeman = 1;
    request.mfem_equilibrium_m = nonunit_equilibrium_m;
    request.mfem_h_ext_a_per_m = h_ext_a_per_m;
    request.mfem_drive_real = drive_real;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI invalid equilibrium request returns owned result");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR,
        "C ABI invalid equilibrium request is validation error");
    check(
        contains(result.error_message, "equilibrium magnetization"),
        "C ABI invalid equilibrium request names equilibrium magnetization");
    check(
        contains(result.error_message, "unit vectors"),
        "C ABI invalid equilibrium request preserves tangent-frame reason");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_production_cpu_lane_interruption_preserves_partial_artifacts()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz, one_over_two_pi_hz};
    const double equilibrium_m[] = {
        0.0, 0.0, 1.0,
    };
    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    const double drive_real[] = {1.0, 0.0};

    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-cabi-production-cpu-interrupted-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&frequencies_hz)));
    CAbiCancelAfterCompletedPoint cancel_state{};

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 1;
    request.tangent_dof_count = 2;
    request.alpha = 0.0;
    request.gamma0 = 1.0;
    request.requested_execution_lane = FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 2;
    request.output_directory = output_directory;
    request.write_response_fields = 1;
    request.write_partial_artifacts = 1;
    request.cancel_requested = c_abi_cancel_after_completed_point;
    request.cancel_user_data = &cancel_state;
    request.progress_callback = c_abi_request_cancel_after_completed_point;
    request.progress_user_data = &cancel_state;
    request.mfem_operator_enabled = 1;
    request.mfem_include_zeeman = 1;
    request.mfem_equilibrium_m = equilibrium_m;
    request.mfem_h_ext_a_per_m = h_ext_a_per_m;
    request.mfem_drive_real = drive_real;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI production CPU interrupted boundary call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_INTERRUPTED,
        "C ABI production CPU interrupted solve reports interrupted");
    check(result.completed_frequency_count == 1, "C ABI production CPU interrupted solve preserves one completed point");
    check(result.written_frequency_point_artifacts == 1, "C ABI production CPU interrupted solve records one durable point");
    check(
        contains(result.diagnostics_json, "\"requested_execution_lane\":\"production_cpu\""),
        "C ABI production CPU interrupted diagnostics report lane");
    check(
        contains(result.diagnostics_json, "\"matrix_free_solver\":true"),
        "C ABI production CPU interrupted diagnostics report matrix-free solver");
    check(
        contains(result.diagnostics_json, "\"completed_frequency_point_count\":1"),
        "C ABI production CPU interrupted diagnostics report completed frequency point count");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "C ABI production CPU interrupted diagnostics reject validation fallback");
    check(
        contains(result.result_json, "\"status\":\"interrupted\""),
        "C ABI production CPU interrupted result reports status");
    check(
        contains(result.result_json, "\"partial_artifacts_available\":true"),
        "C ABI production CPU interrupted result reports partial artifacts");

    const std::string manifest = read_text_file(result.artifact_manifest_path);
    check(contains(manifest.c_str(), "\"status\":\"interrupted\""), "C ABI production CPU interrupted manifest records status");
    check(contains(manifest.c_str(), "\"complete\":false"), "C ABI production CPU interrupted manifest records incomplete state");
    check(contains(manifest.c_str(), "\"completed_frequency_point_count\":1"), "C ABI production CPU interrupted manifest records completed point count");
    check(contains(manifest.c_str(), "response/frequency_points/frequency_0000.json"), "C ABI production CPU interrupted manifest links completed point");
    check(!contains(manifest.c_str(), "response/frequency_points/frequency_0001.json"), "C ABI production CPU interrupted manifest omits incomplete point");
    check(
        contains(manifest.c_str(), "\"response_cancel_requested_v1_path\":\"response/cancel_requested.v1.json\""),
        "C ABI production CPU interrupted manifest links cancel-request artifact");
    check(
        contains(manifest.c_str(), "\"response_cancel_requested_resource_key\":\"/v2/sessions/current/analysis/frequency-domain/response/cancel-requested.v1\""),
        "C ABI production CPU interrupted manifest links cancel-request resource");

    char progress_path[256]{};
    std::snprintf(progress_path, sizeof(progress_path), "%s/response/progress.v1.json", output_directory);
    const std::string progress = read_text_file(progress_path);
    check(contains(progress.c_str(), "\"state\":\"interrupted\""), "C ABI production CPU interrupted progress records state");
    check(contains(progress.c_str(), "\"partial_artifacts_available\":true"), "C ABI production CPU interrupted progress records partial artifacts");

    char sweep_v2_path[256]{};
    std::snprintf(
        sweep_v2_path,
        sizeof(sweep_v2_path),
        "%s/response/magnetic_response_sweep.v2.json",
        output_directory);
    const std::string sweep_v2 = read_text_file(sweep_v2_path);
    check(contains(sweep_v2.c_str(), "\"completed_frequency_point_count\":1"), "C ABI production CPU interrupted v2 sweep records one completed point");
    check(contains(sweep_v2.c_str(), "response/frequency_points/frequency_0000.json"), "C ABI production CPU interrupted v2 sweep links completed point");
    check(!contains(sweep_v2.c_str(), "response/frequency_points/frequency_0001.json"), "C ABI production CPU interrupted v2 sweep omits incomplete point");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_production_cpu_lane_does_not_fallback_to_tiny_validation_solver()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double stiffness_diagonal[] = {2.0, 4.0};
    const double mass_diagonal[] = {1.0, 2.0};
    const double drive_real[] = {1.0, 2.0};

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 1;
    request.tangent_dof_count = 2;
    request.alpha = 0.01;
    request.gamma0 = 2.211e5;
    request.requested_execution_lane = FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.tiny_validation_enabled = 1;
    request.tiny_validation_tangent_dof_count = 2;
    request.tiny_validation_stiffness_diagonal = stiffness_diagonal;
    request.tiny_validation_mass_diagonal = mass_diagonal;
    request.tiny_validation_drive_real = drive_real;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI production CPU solve boundary call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_UNAVAILABLE,
        "C ABI production CPU lane without MFEM operator payload reports unavailable");
    check(result.completed_frequency_count == 0, "C ABI production CPU lane does not solve validation frequency");
    check(
        contains(result.error_message, "production CPU"),
        "C ABI production CPU lane names missing operator payload");
    check(
        contains(result.diagnostics_json, "\"requested_execution_lane\":\"production_cpu\""),
        "C ABI production CPU diagnostics report lane");
    check(
        contains(result.diagnostics_json, "\"completed_frequency_point_count\":0"),
        "C ABI production CPU unavailable diagnostics report completed frequency point count");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "C ABI production CPU lane rejects validation fallback");
    check(
        !contains(result.diagnostics_json, "\"tiny_validation_solver\":true"),
        "C ABI production CPU lane does not run tiny validation solver");

    fullmag_fem_frequency_domain_solve_result_release(&result);

    request.requested_execution_lane = FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_GPU;
    fullmag_fem_frequency_domain_solve_result gpu_result{};
    const int gpu_status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &gpu_result);

    check(gpu_status == FULLMAG_FEM_OK, "C ABI production GPU solve boundary call succeeds");
    check(
        gpu_result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_UNAVAILABLE,
        "C ABI production GPU lane reports unavailable");
    check(gpu_result.completed_frequency_count == 0, "C ABI production GPU lane does not solve validation frequency");
    check(
        contains(gpu_result.error_message, "production GPU"),
        "C ABI production GPU lane names missing solver");
    check(
        contains(gpu_result.diagnostics_json, "\"requested_execution_lane\":\"production_gpu\""),
        "C ABI production GPU diagnostics report lane");
    check(
        contains(gpu_result.diagnostics_json, "\"completed_frequency_point_count\":0"),
        "C ABI production GPU unavailable diagnostics report completed frequency point count");
    check(
        contains(gpu_result.diagnostics_json, "\"validation_fallback_used\":false"),
        "C ABI production GPU lane rejects validation fallback");
    check(
        !contains(gpu_result.diagnostics_json, "\"tiny_validation_solver\":true"),
        "C ABI production GPU lane does not run tiny validation solver");

    fullmag_fem_frequency_domain_solve_result_release(&gpu_result);
}

void c_abi_periodic_airbox_dynamic_demag_request_is_explicitly_unavailable()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const fullmag_fem_frequency_domain_periodic_node_pair magnetostatic_pair{
        0,
        1,
    };

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 1;
    request.tangent_dof_count = 2;
    request.alpha = 0.01;
    request.gamma0 = 2.211e5;
    request.requested_execution_lane = FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.requires_periodic_airbox_dynamic_demag = 1;
    request.magnetic_periodic_constraint_set_count = 1;
    request.magnetostatic_periodic_constraint_set_count = 1;
    request.periodic_airbox_delta_m_tangent_dof_count = 2;
    request.periodic_airbox_delta_phi_dof_count = 2;
    request.periodic_airbox_magnetostatic_periodic_node_pairs = &magnetostatic_pair;
    request.periodic_airbox_magnetostatic_periodic_node_pair_count = 1;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI periodic-airbox demag boundary call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_UNAVAILABLE,
        "C ABI periodic-airbox demag reports unavailable until coupled block exists");
    check(
        contains(result.error_message, "periodic-airbox dynamic demag"),
        "C ABI periodic-airbox demag unavailable reason is explicit");
    check(
        contains(result.diagnostics_json, "\"requested_magnetostatic_bc\":\"periodic_airbox_k0\""),
        "C ABI diagnostics report requested magnetostatic BC");
    check(
        contains(result.diagnostics_json, "\"resolved_magnetostatic_bc\":\"periodic_airbox_k0\""),
        "C ABI diagnostics report resolved magnetostatic BC");
    check(
        contains(result.diagnostics_json, "\"magnetic_periodic_constraint_set_count\":1"),
        "C ABI diagnostics report magnetic periodic constraint count");
    check(
        contains(result.diagnostics_json, "\"magnetostatic_periodic_constraint_set_count\":1"),
        "C ABI diagnostics report magnetostatic periodic constraint count");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "C ABI periodic-airbox demag request does not fall back to validation");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_periodic_airbox_dynamic_demag_requires_magnetostatic_periodic_node_pairs()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double stiffness_matrix[] = {
        2.0, 0.0, 0.25,
        0.0, 3.0, -0.5,
        0.25, -0.5, 4.0,
    };
    const double mass_matrix[] = {
        1.0, 0.0, 0.0,
        0.0, 1.5, 0.0,
        0.0, 0.0, 0.0,
    };
    const double drive_real[] = {1.0, 0.5, 0.0};

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 1;
    request.tangent_dof_count = 2;
    request.alpha = 0.01;
    request.gamma0 = 2.211e5;
    request.requested_execution_lane = FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.requires_periodic_airbox_dynamic_demag = 1;
    request.magnetic_periodic_constraint_set_count = 1;
    request.magnetostatic_periodic_constraint_set_count = 1;
    request.periodic_airbox_delta_m_tangent_dof_count = 2;
    request.periodic_airbox_delta_phi_dof_count = 2;
    request.periodic_airbox_magnetostatic_periodic_node_pairs = nullptr;
    request.periodic_airbox_magnetostatic_periodic_node_pair_count = 1;
    request.periodic_airbox_coupled_block_enabled = 1;
    request.periodic_airbox_coupled_block_delta_m_tangent_dof_count = 2;
    request.periodic_airbox_coupled_block_delta_phi_dof_count = 1;
    request.periodic_airbox_coupled_block_stiffness_matrix_row_major = stiffness_matrix;
    request.periodic_airbox_coupled_block_mass_matrix_row_major = mass_matrix;
    request.periodic_airbox_coupled_block_drive_real = drive_real;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI periodic-airbox missing magnetostatic pairs call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR,
        "C ABI periodic-airbox missing magnetostatic node pairs is a validation error");
    check(
        contains(result.diagnostics_json, "\"validation_error\":\"periodic_airbox_missing_magnetostatic_periodic_node_pairs\""),
        "C ABI diagnostics name missing magnetostatic periodic node pairs");
    check(
        contains(result.error_message, "magnetostatic delta_phi periodic node pairs"),
        "C ABI missing magnetostatic pairs error is explicit");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_periodic_airbox_dynamic_demag_rejects_degenerate_magnetostatic_periodic_pair()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const fullmag_fem_frequency_domain_periodic_node_pair magnetostatic_pair{
        0,
        0,
    };
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-c-abi-periodic-airbox-degenerate-pair-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&frequencies_hz)));
    const double stiffness_matrix[] = {
        2.0, 0.0, 0.25,
        0.0, 3.0, -0.5,
        0.25, -0.5, 4.0,
    };
    const double mass_matrix[] = {
        1.0, 0.0, 0.0,
        0.0, 1.5, 0.0,
        0.0, 0.0, 0.0,
    };
    const double drive_real[] = {1.0, 0.5, 0.0};

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 1;
    request.tangent_dof_count = 2;
    request.alpha = 0.01;
    request.gamma0 = 2.211e5;
    request.requested_execution_lane = FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.requires_periodic_airbox_dynamic_demag = 1;
    request.magnetic_periodic_constraint_set_count = 1;
    request.magnetostatic_periodic_constraint_set_count = 1;
    request.periodic_airbox_delta_m_tangent_dof_count = 2;
    request.periodic_airbox_delta_phi_dof_count = 1;
    request.periodic_airbox_magnetostatic_periodic_node_pairs = &magnetostatic_pair;
    request.periodic_airbox_magnetostatic_periodic_node_pair_count = 1;
    request.periodic_airbox_coupled_block_enabled = 1;
    request.periodic_airbox_coupled_block_delta_m_tangent_dof_count = 2;
    request.periodic_airbox_coupled_block_delta_phi_dof_count = 1;
    request.periodic_airbox_coupled_block_stiffness_matrix_row_major = stiffness_matrix;
    request.periodic_airbox_coupled_block_mass_matrix_row_major = mass_matrix;
    request.periodic_airbox_coupled_block_drive_real = drive_real;
    request.output_directory = output_directory;
    request.write_partial_artifacts = 1;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI periodic-airbox degenerate pair call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR,
        "C ABI periodic-airbox rejects degenerate magnetostatic periodic pair");
    check(
        contains(result.diagnostics_json, "\"validation_error\":\"periodic_airbox_degenerate_magnetostatic_periodic_node_pair\""),
        "C ABI diagnostics name degenerate magnetostatic periodic pair");
    check(
        contains(result.error_message, "distinct magnetostatic delta_phi nodes"),
        "C ABI degenerate magnetostatic pair error is explicit");
    check(
        !contains(result.diagnostics_json, "\"periodic_airbox_coupled_block_solver\":true"),
        "C ABI degenerate magnetostatic pair rejection does not enter coupled block solver");
    check(
        contains(result.artifact_manifest_path, "frequency_domain/manifest.v1.json"),
        "C ABI degenerate magnetostatic pair rejection reports a manifest path");

    const std::string manifest = read_text_file(result.artifact_manifest_path);
    check(
        contains(manifest.c_str(), "\"validation_error\":\"periodic_airbox_degenerate_magnetostatic_periodic_node_pair\""),
        "C ABI degenerate magnetostatic pair manifest records machine-readable validation error");
    check(
        contains(manifest.c_str(), "\"magnetostatic_periodic_node_pair_count\":1"),
        "C ABI degenerate magnetostatic pair manifest preserves pair count");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_periodic_airbox_dynamic_demag_rejects_out_of_range_magnetostatic_periodic_pair()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const fullmag_fem_frequency_domain_periodic_node_pair magnetostatic_pair{
        0,
        2,
    };
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-c-abi-periodic-airbox-out-of-range-pair-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&frequencies_hz)));
    const double stiffness_matrix[] = {
        2.0, 0.0, 0.25, 0.0,
        0.0, 3.0, -0.5, 0.0,
        0.25, -0.5, 4.0, 0.0,
        0.0, 0.0, 0.0, 1.0,
    };
    const double mass_matrix[] = {
        1.0, 0.0, 0.0, 0.0,
        0.0, 1.5, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0,
    };
    const double drive_real[] = {1.0, 0.5, 0.0, 0.0};

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 1;
    request.tangent_dof_count = 2;
    request.alpha = 0.01;
    request.gamma0 = 2.211e5;
    request.requested_execution_lane = FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.requires_periodic_airbox_dynamic_demag = 1;
    request.magnetic_periodic_constraint_set_count = 1;
    request.magnetostatic_periodic_constraint_set_count = 1;
    request.periodic_airbox_delta_m_tangent_dof_count = 2;
    request.periodic_airbox_delta_phi_dof_count = 2;
    request.periodic_airbox_magnetostatic_periodic_node_pairs = &magnetostatic_pair;
    request.periodic_airbox_magnetostatic_periodic_node_pair_count = 1;
    request.periodic_airbox_coupled_block_enabled = 1;
    request.periodic_airbox_coupled_block_delta_m_tangent_dof_count = 2;
    request.periodic_airbox_coupled_block_delta_phi_dof_count = 2;
    request.periodic_airbox_coupled_block_stiffness_matrix_row_major = stiffness_matrix;
    request.periodic_airbox_coupled_block_mass_matrix_row_major = mass_matrix;
    request.periodic_airbox_coupled_block_drive_real = drive_real;
    request.output_directory = output_directory;
    request.write_partial_artifacts = 1;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI periodic-airbox out-of-range pair call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR,
        "C ABI periodic-airbox rejects out-of-range magnetostatic periodic pair");
    check(
        contains(result.diagnostics_json, "\"validation_error\":\"periodic_airbox_magnetostatic_periodic_node_pair_out_of_range\""),
        "C ABI diagnostics name out-of-range magnetostatic periodic pair");
    check(
        contains(result.error_message, "inside delta_phi DOFs"),
        "C ABI out-of-range magnetostatic pair error is explicit");
    check(
        !contains(result.diagnostics_json, "\"periodic_airbox_coupled_block_solver\":true"),
        "C ABI out-of-range magnetostatic pair rejection does not enter coupled block solver");
    check(
        contains(result.artifact_manifest_path, "frequency_domain/manifest.v1.json"),
        "C ABI out-of-range magnetostatic pair rejection reports a manifest path");

    const std::string manifest = read_text_file(result.artifact_manifest_path);
    check(
        contains(manifest.c_str(), "\"validation_error\":\"periodic_airbox_magnetostatic_periodic_node_pair_out_of_range\""),
        "C ABI out-of-range magnetostatic pair manifest records machine-readable validation error");
    check(
        contains(manifest.c_str(), "\"magnetostatic_periodic_node_pair_count\":1"),
        "C ABI out-of-range magnetostatic pair manifest preserves pair count");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_periodic_airbox_dynamic_demag_rejects_ambiguous_coupled_block_operator_provider()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const fullmag_fem_frequency_domain_periodic_node_pair magnetostatic_pair{
        0,
        1,
    };
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-c-abi-periodic-airbox-ambiguous-provider-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&frequencies_hz)));
    const double stiffness_matrix[] = {
        2.0, 0.0, 0.25, 0.0,
        0.0, 3.0, -0.5, 0.0,
        0.25, -0.5, 4.0, 0.0,
        0.0, 0.0, 0.0, 5.0,
    };
    const double mass_matrix[] = {
        1.0, 0.0, 0.0, 0.0,
        0.0, 1.5, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0,
    };
    const double stiffness_diagonal[] = {2.0, 3.0, 4.0, 5.0};
    const double mass_diagonal[] = {1.0, 1.5, 0.0, 0.0};
    const double drive_real[] = {1.0, 0.5, 0.0, 0.0};
    DiagonalProductionOperator coupled_operator{
        stiffness_diagonal,
        mass_diagonal,
        4,
        0,
        0,
    };

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 1;
    request.tangent_dof_count = 2;
    request.alpha = 0.01;
    request.gamma0 = 2.211e5;
    request.requested_execution_lane = FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.requires_periodic_airbox_dynamic_demag = 1;
    request.magnetic_periodic_constraint_set_count = 1;
    request.magnetostatic_periodic_constraint_set_count = 1;
    request.periodic_airbox_delta_m_tangent_dof_count = 2;
    request.periodic_airbox_delta_phi_dof_count = 2;
    request.periodic_airbox_magnetostatic_periodic_node_pairs = &magnetostatic_pair;
    request.periodic_airbox_magnetostatic_periodic_node_pair_count = 1;
    request.periodic_airbox_coupled_block_enabled = 1;
    request.periodic_airbox_coupled_block_delta_m_tangent_dof_count = 2;
    request.periodic_airbox_coupled_block_delta_phi_dof_count = 2;
    request.periodic_airbox_coupled_block_stiffness_matrix_row_major = stiffness_matrix;
    request.periodic_airbox_coupled_block_mass_matrix_row_major = mass_matrix;
    request.periodic_airbox_coupled_block_apply_stiffness = c_abi_apply_diagonal_stiffness;
    request.periodic_airbox_coupled_block_apply_mass = c_abi_apply_diagonal_mass;
    request.periodic_airbox_coupled_block_operator_user_data = &coupled_operator;
    request.periodic_airbox_coupled_block_drive_real = drive_real;
    request.output_directory = output_directory;
    request.write_partial_artifacts = 1;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI ambiguous coupled-block provider call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR,
        "C ABI rejects ambiguous coupled-block operator provider");
    check(
        contains(result.diagnostics_json, "\"validation_error\":\"periodic_airbox_ambiguous_coupled_block_operator_provider\""),
        "C ABI diagnostics name ambiguous coupled-block operator provider");
    check(
        contains(result.error_message, "exactly one periodic-airbox coupled-block operator provider"),
        "C ABI ambiguous provider error is explicit");
    check(
        !contains(result.diagnostics_json, "\"periodic_airbox_coupled_block_solver\":true"),
        "C ABI ambiguous provider rejection does not enter coupled block solver");
    check(
        coupled_operator.stiffness_call_count == 0 && coupled_operator.mass_call_count == 0,
        "C ABI ambiguous provider rejection does not invoke matrix-free callbacks");
    check(
        contains(result.artifact_manifest_path, "frequency_domain/manifest.v1.json"),
        "C ABI ambiguous provider rejection reports a manifest path");

    const std::string manifest = read_text_file(result.artifact_manifest_path);
    check(
        contains(manifest.c_str(), "\"validation_error\":\"periodic_airbox_ambiguous_coupled_block_operator_provider\""),
        "C ABI ambiguous provider manifest records machine-readable validation error");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_periodic_airbox_dynamic_demag_solves_explicit_coupled_block()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const fullmag_fem_frequency_domain_periodic_node_pair magnetostatic_pair{
        0,
        1,
    };
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-c-abi-periodic-airbox-coupled-block-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&frequencies_hz)));
    const double stiffness_matrix[] = {
        2.0, 0.0, 0.25,
        0.0, 3.0, -0.5,
        0.25, -0.5, 4.0,
    };
    const double mass_matrix[] = {
        1.0, 0.0, 0.0,
        0.0, 1.5, 0.0,
        0.0, 0.0, 0.0,
    };
    const double drive_real[] = {1.0, 0.5, 0.0};
    const double drive_imag[] = {0.0, 0.0, 0.0};

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 1;
    request.tangent_dof_count = 2;
    request.alpha = 0.01;
    request.gamma0 = 2.211e5;
    request.requested_execution_lane = FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.requires_periodic_airbox_dynamic_demag = 1;
    request.magnetic_periodic_constraint_set_count = 1;
    request.magnetostatic_periodic_constraint_set_count = 1;
    request.periodic_airbox_delta_m_tangent_dof_count = 2;
    request.periodic_airbox_delta_phi_dof_count = 2;
    request.periodic_airbox_magnetostatic_periodic_node_pairs = &magnetostatic_pair;
    request.periodic_airbox_magnetostatic_periodic_node_pair_count = 1;
    request.periodic_airbox_coupled_block_enabled = 1;
    request.periodic_airbox_coupled_block_delta_m_tangent_dof_count = 2;
    request.periodic_airbox_coupled_block_delta_phi_dof_count = 2;
    request.periodic_airbox_coupled_block_stiffness_matrix_row_major = stiffness_matrix;
    request.periodic_airbox_coupled_block_mass_matrix_row_major = mass_matrix;
    request.periodic_airbox_coupled_block_drive_real = drive_real;
    request.periodic_airbox_coupled_block_drive_imag = drive_imag;
    request.output_directory = output_directory;
    request.write_partial_artifacts = 1;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI explicit coupled block boundary call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK,
        "C ABI periodic-airbox explicit coupled block reports ok");
    check(result.completed_frequency_count == 1, "C ABI explicit coupled block solves one point");
    check(
        contains(result.diagnostics_json, "\"periodic_airbox_coupled_block_solver\":true"),
        "C ABI explicit coupled block diagnostics record solver provenance");
    check(
        contains(result.artifact_manifest_path, "frequency_domain/manifest.v1.json"),
        "C ABI explicit coupled block reports manifest path");

    char frequency_point_path[256]{};
    std::snprintf(
        frequency_point_path,
        sizeof(frequency_point_path),
        "%s/response/frequency_points/frequency_0000.json",
        output_directory);
    const std::string frequency_point = read_text_file(frequency_point_path);
    check(
        contains(frequency_point.c_str(), "\"demag_contribution\":{\"status\":\"solved\""),
        "C ABI explicit coupled block writes solved demag contribution");
    check(
        contains(frequency_point.c_str(), "\"delta_phi_complex\""),
        "C ABI explicit coupled block writes delta_phi response");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_floquet_airbox_dynamic_demag_solves_explicit_coupled_block_and_validates_delta_phi_phase()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    constexpr double phase_rad = -1.0;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    fullmag_fem_frequency_domain_floquet_periodic_pair floquet_pair{};
    floquet_pair.pair_id = "x_faces";
    floquet_pair.node_a = 0;
    floquet_pair.node_b = 1;
    floquet_pair.has_translation = 1;
    floquet_pair.translation_m[0] = 1.0e-6;
    floquet_pair.has_phase = 1;
    floquet_pair.phase_rad = phase_rad;
    const fullmag_fem_frequency_domain_periodic_node_pair magnetostatic_pair{
        0,
        1,
    };
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-c-abi-floquet-airbox-coupled-block-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&frequencies_hz)));

    const double c = std::cos(phase_rad);
    const double s = std::sin(phase_rad);
    const double stiffness_matrix[] = {
        2.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 3.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 2.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 3.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0, 1.0, 0.0,
        0.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    };
    const double mass_matrix[] = {
        0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
    };
    const double drive_real[] = {1.0, 0.5, 0.0, 0.0, 1.0, c};
    const double drive_imag[] = {0.0, 0.0, 0.0, 0.0, 0.0, s};

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 2;
    request.tangent_dof_count = 4;
    request.alpha = 0.01;
    request.gamma0 = 2.211e5;
    request.requested_execution_lane = FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.has_floquet_k_vector = 1;
    request.floquet_k_vector_rad_per_m[0] = 1.0e6;
    request.mfem_floquet_periodic_pairs = &floquet_pair;
    request.mfem_floquet_periodic_pair_count = 1;
    request.requires_floquet_airbox_dynamic_demag = 1;
    request.magnetic_periodic_constraint_set_count = 1;
    request.magnetostatic_periodic_constraint_set_count = 1;
    request.periodic_airbox_delta_m_tangent_dof_count = 4;
    request.periodic_airbox_delta_phi_dof_count = 2;
    request.periodic_airbox_magnetostatic_periodic_node_pairs = &magnetostatic_pair;
    request.periodic_airbox_magnetostatic_periodic_node_pair_count = 1;
    request.periodic_airbox_coupled_block_enabled = 1;
    request.periodic_airbox_coupled_block_delta_m_tangent_dof_count = 4;
    request.periodic_airbox_coupled_block_delta_phi_dof_count = 2;
    request.periodic_airbox_coupled_block_stiffness_matrix_row_major = stiffness_matrix;
    request.periodic_airbox_coupled_block_mass_matrix_row_major = mass_matrix;
    request.periodic_airbox_coupled_block_drive_real = drive_real;
    request.periodic_airbox_coupled_block_drive_imag = drive_imag;
    request.output_directory = output_directory;
    request.write_partial_artifacts = 1;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI Floquet-airbox explicit coupled block boundary call succeeds");
    char ok_status_message[384]{};
    std::snprintf(
        ok_status_message,
        sizeof(ok_status_message),
        "C ABI Floquet-airbox explicit coupled block reports ok (status=%d, error=%s)",
        result.status,
        result.error_message == nullptr ? "" : result.error_message);
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK,
        ok_status_message);
    check(
        contains(result.diagnostics_json, "\"requested_magnetostatic_bc\":\"floquet_airbox\""),
        "C ABI Floquet-airbox coupled block diagnostics preserve requested magnetostatic BC");
    check(
        contains(result.diagnostics_json, "\"delta_phi_phase_validation_status\":\"ok\""),
        "C ABI Floquet-airbox coupled block diagnostics validate delta_phi phase");
    check(
        contains(result.diagnostics_json, "\"delta_phi_flux_validation_status\":\"not_evaluated\""),
        "C ABI Floquet-airbox coupled block diagnostics record unevaluated delta_phi flux validation");

    char manifest_path[256]{};
    char frequency_point_path[256]{};
    std::snprintf(
        manifest_path,
        sizeof(manifest_path),
        "%s/frequency_domain/manifest.v1.json",
        output_directory);
    std::snprintf(
        frequency_point_path,
        sizeof(frequency_point_path),
        "%s/response/frequency_points/frequency_0000.json",
        output_directory);
    const std::string manifest = read_text_file(manifest_path);
    const std::string frequency_point = read_text_file(frequency_point_path);
    check(
        contains(manifest.c_str(), "\"requested_magnetostatic_bc\":\"floquet_airbox\""),
        "C ABI Floquet-airbox coupled block manifest records Floquet-airbox BC");
    check(
        contains(manifest.c_str(), "\"dynamic_demag_operator_source\":\"explicit_floquet_airbox_coupled_block_payload\""),
        "C ABI Floquet-airbox coupled block manifest records explicit Floquet-airbox operator source");
    check(
        contains(manifest.c_str(), "\"delta_phi_flux_validation_status\":\"not_evaluated\""),
        "C ABI Floquet-airbox coupled block manifest records unevaluated delta_phi flux validation");
    check(
        contains(frequency_point.c_str(), "\"requested_magnetostatic_bc\":\"floquet_airbox\""),
        "C ABI Floquet-airbox coupled block frequency point records Floquet-airbox BC");
    check(
        contains(frequency_point.c_str(), "\"delta_phi_phase_validation_status\":\"ok\""),
        "C ABI Floquet-airbox coupled block frequency point records delta_phi phase validation");
    check(
        contains(frequency_point.c_str(), "\"delta_phi_flux_validation_status\":\"not_evaluated\""),
        "C ABI Floquet-airbox coupled block frequency point records unevaluated delta_phi flux validation");
    check(
        contains(frequency_point.c_str(), "\"delta_phi_complex\""),
        "C ABI Floquet-airbox coupled block writes delta_phi complex response");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_floquet_airbox_dynamic_demag_rejects_explicit_coupled_block_delta_phi_phase_mismatch()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    constexpr double phase_rad = -1.0;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    fullmag_fem_frequency_domain_floquet_periodic_pair floquet_pair{};
    floquet_pair.pair_id = "x_faces";
    floquet_pair.node_a = 0;
    floquet_pair.node_b = 1;
    floquet_pair.has_translation = 1;
    floquet_pair.translation_m[0] = 1.0e-6;
    floquet_pair.has_phase = 1;
    floquet_pair.phase_rad = phase_rad;
    const fullmag_fem_frequency_domain_periodic_node_pair magnetostatic_pair{
        0,
        1,
    };
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-c-abi-floquet-airbox-phase-mismatch-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&frequencies_hz)));

    const double c = std::cos(phase_rad);
    const double s = std::sin(phase_rad);
    const double stiffness_matrix[] = {
        2.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 3.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 2.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 3.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0, 1.0, 0.0,
        0.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    };
    const double mass_matrix[] = {
        0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
    };
    const double drive_real[] = {1.0, 0.5, 0.0, 0.0, 1.0, c + 0.25};
    const double drive_imag[] = {0.0, 0.0, 0.0, 0.0, 0.0, s};

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 2;
    request.tangent_dof_count = 4;
    request.alpha = 0.01;
    request.gamma0 = 2.211e5;
    request.requested_execution_lane = FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.has_floquet_k_vector = 1;
    request.floquet_k_vector_rad_per_m[0] = 1.0e6;
    request.mfem_floquet_periodic_pairs = &floquet_pair;
    request.mfem_floquet_periodic_pair_count = 1;
    request.requires_floquet_airbox_dynamic_demag = 1;
    request.magnetic_periodic_constraint_set_count = 1;
    request.magnetostatic_periodic_constraint_set_count = 1;
    request.periodic_airbox_delta_m_tangent_dof_count = 4;
    request.periodic_airbox_delta_phi_dof_count = 2;
    request.periodic_airbox_magnetostatic_periodic_node_pairs = &magnetostatic_pair;
    request.periodic_airbox_magnetostatic_periodic_node_pair_count = 1;
    request.periodic_airbox_coupled_block_enabled = 1;
    request.periodic_airbox_coupled_block_delta_m_tangent_dof_count = 4;
    request.periodic_airbox_coupled_block_delta_phi_dof_count = 2;
    request.periodic_airbox_coupled_block_stiffness_matrix_row_major = stiffness_matrix;
    request.periodic_airbox_coupled_block_mass_matrix_row_major = mass_matrix;
    request.periodic_airbox_coupled_block_drive_real = drive_real;
    request.periodic_airbox_coupled_block_drive_imag = drive_imag;
    request.output_directory = output_directory;
    request.write_partial_artifacts = 1;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI Floquet-airbox phase-mismatch coupled block call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR,
        "C ABI Floquet-airbox rejects solved delta_phi phase mismatch");
    check(
        contains(result.diagnostics_json, "\"validation_error\":\"floquet_airbox_delta_phi_phase_mismatch\""),
        "C ABI Floquet-airbox phase mismatch diagnostics name validation error");
    check(
        contains(result.diagnostics_json, "\"requested_magnetostatic_bc\":\"floquet_airbox\""),
        "C ABI Floquet-airbox phase mismatch diagnostics preserve requested magnetostatic BC");
    check(
        contains(result.diagnostics_json, "\"delta_phi_phase_validation_status\":\"mismatch\""),
        "C ABI Floquet-airbox phase mismatch diagnostics record phase validation status");
    check(
        contains(result.diagnostics_json, "\"delta_phi_phase_max_residual\":"),
        "C ABI Floquet-airbox phase mismatch diagnostics record phase residual");
    check(
        contains(result.error_message, "violates Bloch phase constraints"),
        "C ABI Floquet-airbox phase mismatch error names Bloch phase constraint");
    check(
        contains(result.artifact_manifest_path, "frequency_domain/manifest.v1.json"),
        "C ABI Floquet-airbox phase mismatch reports a manifest path");

    const std::string manifest = read_text_file(result.artifact_manifest_path);
    check(
        contains(manifest.c_str(), "\"validation_error\":\"floquet_airbox_delta_phi_phase_mismatch\""),
        "C ABI Floquet-airbox phase mismatch manifest records validation error");
    check(
        contains(manifest.c_str(), "\"requested_magnetostatic_bc\":\"floquet_airbox\""),
        "C ABI Floquet-airbox phase mismatch manifest preserves requested magnetostatic BC");
    check(
        contains(manifest.c_str(), "\"delta_phi_phase_validation_status\":\"mismatch\""),
        "C ABI Floquet-airbox phase mismatch manifest records phase validation status");
    check(
        contains(manifest.c_str(), "\"delta_phi_phase_max_residual\":"),
        "C ABI Floquet-airbox phase mismatch manifest records phase residual");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_floquet_airbox_dynamic_demag_gpu_rejects_explicit_coupled_block_without_cpu_fallback()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    constexpr double phase_rad = -1.0;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    fullmag_fem_frequency_domain_floquet_periodic_pair floquet_pair{};
    floquet_pair.pair_id = "x_faces";
    floquet_pair.node_a = 0;
    floquet_pair.node_b = 1;
    floquet_pair.has_translation = 1;
    floquet_pair.translation_m[0] = 1.0e-6;
    floquet_pair.has_phase = 1;
    floquet_pair.phase_rad = phase_rad;
    const fullmag_fem_frequency_domain_periodic_node_pair magnetostatic_pair{
        0,
        1,
    };
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-c-abi-floquet-airbox-gpu-coupled-block-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&frequencies_hz)));

    const double c = std::cos(phase_rad);
    const double s = std::sin(phase_rad);
    const double stiffness_matrix[] = {
        2.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 3.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 2.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 3.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0, 1.0, 0.0,
        0.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    };
    const double mass_matrix[] = {
        0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
    };
    const double drive_real[] = {1.0, 0.5, 0.0, 0.0, 1.0, c};
    const double drive_imag[] = {0.0, 0.0, 0.0, 0.0, 0.0, s};

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 2;
    request.tangent_dof_count = 4;
    request.alpha = 0.01;
    request.gamma0 = 2.211e5;
    request.requested_execution_lane = FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_GPU;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.has_floquet_k_vector = 1;
    request.floquet_k_vector_rad_per_m[0] = 1.0e6;
    request.mfem_floquet_periodic_pairs = &floquet_pair;
    request.mfem_floquet_periodic_pair_count = 1;
    request.requires_floquet_airbox_dynamic_demag = 1;
    request.magnetic_periodic_constraint_set_count = 1;
    request.magnetostatic_periodic_constraint_set_count = 1;
    request.periodic_airbox_delta_m_tangent_dof_count = 4;
    request.periodic_airbox_delta_phi_dof_count = 2;
    request.periodic_airbox_magnetostatic_periodic_node_pairs = &magnetostatic_pair;
    request.periodic_airbox_magnetostatic_periodic_node_pair_count = 1;
    request.periodic_airbox_coupled_block_enabled = 1;
    request.periodic_airbox_coupled_block_delta_m_tangent_dof_count = 4;
    request.periodic_airbox_coupled_block_delta_phi_dof_count = 2;
    request.periodic_airbox_coupled_block_stiffness_matrix_row_major = stiffness_matrix;
    request.periodic_airbox_coupled_block_mass_matrix_row_major = mass_matrix;
    request.periodic_airbox_coupled_block_drive_real = drive_real;
    request.periodic_airbox_coupled_block_drive_imag = drive_imag;
    request.output_directory = output_directory;
    request.write_partial_artifacts = 1;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI Floquet-airbox GPU coupled-block rejection call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_UNAVAILABLE,
        "C ABI Floquet-airbox GPU rejects supplied CPU coupled block as unavailable");
    check(
        contains(result.error_message, "production GPU"),
        "C ABI Floquet-airbox GPU rejection names production GPU lane");
    check(
        contains(result.diagnostics_json, "\"unsupported_reason\":\"floquet_airbox_explicit_cpu_coupled_block_gpu_unsupported\""),
        "C ABI Floquet-airbox GPU diagnostics reject explicit CPU coupled-block payload");
    check(
        contains(result.diagnostics_json, "\"requested_magnetostatic_bc\":\"floquet_airbox\""),
        "C ABI Floquet-airbox GPU diagnostics preserve requested magnetostatic BC");
    check(
        !contains(result.diagnostics_json, "explicit_floquet_airbox_coupled_block_payload"),
        "C ABI Floquet-airbox GPU diagnostics do not claim CPU explicit-block solver source");

    char diagnostics_path[256]{};
    std::snprintf(
        diagnostics_path,
        sizeof(diagnostics_path),
        "%s/response/diagnostics/solver.v1.json",
        output_directory);
    const std::string manifest = read_text_file(result.artifact_manifest_path);
    const std::string diagnostics = read_text_file(diagnostics_path);
    check(
        contains(manifest.c_str(), "\"unsupported_reason\":\"floquet_airbox_explicit_cpu_coupled_block_gpu_unsupported\""),
        "C ABI Floquet-airbox GPU manifest rejects explicit CPU coupled-block payload");
    check(
        contains(manifest.c_str(), "\"requested_magnetostatic_bc\":\"floquet_airbox\""),
        "C ABI Floquet-airbox GPU manifest preserves requested magnetostatic BC");
    check(
        contains(diagnostics.c_str(), "\"requested_execution_lane\":\"production_gpu\""),
        "C ABI Floquet-airbox GPU artifact diagnostics preserve requested GPU lane");
    check(
        contains(diagnostics.c_str(), "\"validation_fallback_used\":false"),
        "C ABI Floquet-airbox GPU artifact diagnostics record no validation fallback");
    check(
        !contains(manifest.c_str(), "explicit_floquet_airbox_coupled_block_payload"),
        "C ABI Floquet-airbox GPU manifest does not claim CPU explicit-block solver source");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_floquet_airbox_dynamic_demag_gpu_accepts_complex_matrix_free_coupled_block()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    constexpr double phase_rad = -1.0;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    fullmag_fem_frequency_domain_floquet_periodic_pair floquet_pair{};
    floquet_pair.pair_id = "x_faces";
    floquet_pair.node_a = 0;
    floquet_pair.node_b = 1;
    floquet_pair.has_translation = 1;
    floquet_pair.translation_m[0] = 1.0e-6;
    floquet_pair.has_phase = 1;
    floquet_pair.phase_rad = phase_rad;
    const fullmag_fem_frequency_domain_periodic_node_pair magnetostatic_pair{
        0,
        1,
    };
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-c-abi-floquet-airbox-gpu-complex-coupled-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&frequencies_hz)));

    const double c = std::cos(phase_rad);
    const double s = std::sin(phase_rad);
    const double stiffness_diagonal[] = {2.0, 3.0, 2.0, 3.0, 1.0, 1.0};
    const double mass_diagonal[] = {0.0, 0.0, 0.0, 0.0, 0.0, 0.0};
    const double drive_real[] = {1.0, 0.5, 0.0, 0.0, 1.0, c};
    const double drive_imag[] = {0.0, 0.0, 0.0, 0.0, 0.0, s};
    DiagonalProductionOperator coupled_operator{
        stiffness_diagonal,
        mass_diagonal,
        6,
        0,
        0,
    };

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 2;
    request.tangent_dof_count = 4;
    request.alpha = 0.01;
    request.gamma0 = 2.211e5;
    request.requested_execution_lane = FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_GPU;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.has_floquet_k_vector = 1;
    request.floquet_k_vector_rad_per_m[0] = 1.0e6;
    request.mfem_floquet_periodic_pairs = &floquet_pair;
    request.mfem_floquet_periodic_pair_count = 1;
    request.requires_floquet_airbox_dynamic_demag = 1;
    request.magnetic_periodic_constraint_set_count = 1;
    request.magnetostatic_periodic_constraint_set_count = 1;
    request.periodic_airbox_delta_m_tangent_dof_count = 4;
    request.periodic_airbox_delta_phi_dof_count = 2;
    request.periodic_airbox_magnetostatic_periodic_node_pairs = &magnetostatic_pair;
    request.periodic_airbox_magnetostatic_periodic_node_pair_count = 1;
    request.periodic_airbox_coupled_block_enabled = 1;
    request.periodic_airbox_coupled_block_delta_m_tangent_dof_count = 4;
    request.periodic_airbox_coupled_block_delta_phi_dof_count = 2;
    request.periodic_airbox_coupled_block_apply_complex_stiffness =
        c_abi_apply_complex_diagonal_stiffness;
    request.periodic_airbox_coupled_block_apply_complex_mass =
        c_abi_apply_complex_diagonal_mass;
    request.periodic_airbox_coupled_block_operator_user_data = &coupled_operator;
    request.periodic_airbox_coupled_block_drive_real = drive_real;
    request.periodic_airbox_coupled_block_drive_imag = drive_imag;
    request.output_directory = output_directory;
    request.write_partial_artifacts = 1;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI Floquet-airbox GPU complex coupled-block call succeeds");
#if FULLMAG_HAS_CUDA_RUNTIME
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK,
        "C ABI Floquet-airbox GPU accepts complex matrix-free coupled block");
    check(
        coupled_operator.stiffness_call_count > 0,
        "C ABI Floquet-airbox GPU complex coupled block calls stiffness provider");
    check(
        coupled_operator.mass_call_count > 0,
        "C ABI Floquet-airbox GPU complex coupled block calls mass provider");
    check(
        contains(result.diagnostics_json, "\"dynamic_demag_operator_source\":\"matrix_free_floquet_airbox_coupled_block_provider\""),
        "C ABI Floquet-airbox GPU diagnostics record complex matrix-free provider source");
    check(
        contains(result.diagnostics_json, "\"requested_execution_lane\":\"production_gpu\""),
        "C ABI Floquet-airbox GPU diagnostics preserve requested GPU lane");
    check(
        contains(result.diagnostics_json, "\"delta_phi_phase_validation_status\":\"ok\""),
        "C ABI Floquet-airbox GPU complex coupled block validates delta_phi phase");
#else
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_UNAVAILABLE,
        "C ABI Floquet-airbox GPU complex coupled block requires CUDA runtime when CUDA is absent");
    check(
        contains(result.diagnostics_json, "\"unsupported_reason\":\"production_gpu_requires_cuda_runtime\""),
        "C ABI Floquet-airbox GPU complex coupled block reports missing CUDA runtime");
#endif

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_periodic_airbox_dynamic_demag_solves_matrix_free_coupled_block_provider()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const fullmag_fem_frequency_domain_periodic_node_pair magnetostatic_pair{
        0,
        1,
    };
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-c-abi-periodic-airbox-matrix-free-coupled-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&frequencies_hz)));
    const double stiffness_diagonal[] = {2.0, 3.0, 4.0, 5.0};
    const double mass_diagonal[] = {1.0, 1.5, 0.0, 0.0};
    const double drive_real[] = {1.0, 0.5, 0.0, 0.0};
    const double drive_imag[] = {0.0, 0.0, 0.0, 0.0};
    DiagonalProductionOperator coupled_operator{
        stiffness_diagonal,
        mass_diagonal,
        4,
        0,
        0,
    };

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 1;
    request.tangent_dof_count = 2;
    request.alpha = 0.01;
    request.gamma0 = 2.211e5;
    request.requested_execution_lane = FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.requires_periodic_airbox_dynamic_demag = 1;
    request.magnetic_periodic_constraint_set_count = 1;
    request.magnetostatic_periodic_constraint_set_count = 1;
    request.periodic_airbox_delta_m_tangent_dof_count = 2;
    request.periodic_airbox_delta_phi_dof_count = 2;
    request.periodic_airbox_magnetostatic_periodic_node_pairs = &magnetostatic_pair;
    request.periodic_airbox_magnetostatic_periodic_node_pair_count = 1;
    request.periodic_airbox_coupled_block_enabled = 1;
    request.periodic_airbox_coupled_block_delta_m_tangent_dof_count = 2;
    request.periodic_airbox_coupled_block_delta_phi_dof_count = 2;
    request.periodic_airbox_coupled_block_apply_stiffness = c_abi_apply_diagonal_stiffness;
    request.periodic_airbox_coupled_block_apply_mass = c_abi_apply_diagonal_mass;
    request.periodic_airbox_coupled_block_operator_user_data = &coupled_operator;
    request.periodic_airbox_coupled_block_drive_real = drive_real;
    request.periodic_airbox_coupled_block_drive_imag = drive_imag;
    request.output_directory = output_directory;
    request.write_partial_artifacts = 1;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI matrix-free coupled block boundary call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK,
        "C ABI periodic-airbox matrix-free coupled block reports ok");
    check(result.completed_frequency_count == 1, "C ABI matrix-free coupled block solves one point");
    check(coupled_operator.stiffness_call_count > 0, "C ABI matrix-free coupled block calls stiffness provider");
    check(coupled_operator.mass_call_count > 0, "C ABI matrix-free coupled block calls mass provider");
    check(
        contains(result.diagnostics_json, "\"dynamic_demag_operator_source\":\"matrix_free_coupled_block_provider\""),
        "C ABI matrix-free coupled block diagnostics report provider operator source");

    char frequency_point_path[256]{};
    std::snprintf(
        frequency_point_path,
        sizeof(frequency_point_path),
        "%s/response/frequency_points/frequency_0000.json",
        output_directory);
    const std::string frequency_point = read_text_file(frequency_point_path);
    check(
        contains(frequency_point.c_str(), "\"operator_source\":\"matrix_free_coupled_block_provider\""),
        "C ABI matrix-free coupled block frequency point records provider source");
    check(
        contains(frequency_point.c_str(), "\"delta_phi_complex\""),
        "C ABI matrix-free coupled block writes delta_phi response");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_production_cpu_lane_runs_mfem_dmi_matrix_free_response_problem()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    constexpr double volume = 1.0 / 6.0;
    constexpr double lumped_mass = volume * 0.25;
    constexpr double ms = 800000.0;
    constexpr double d = 2.0e-3;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    const double drive_real[] = {1.0, 0.0, 0.5, 0.0, -0.25, 0.0, 0.125, 0.0};
    const double lumped_mass_per_node[] = {lumped_mass, lumped_mass, lumped_mass, lumped_mass};
    fullmag_fem_frequency_domain_dmi_element dmi_element{};
    dmi_element.kind = FULLMAG_FEM_FREQUENCY_DOMAIN_DMI_BULK;
    dmi_element.node_indices[0] = 0;
    dmi_element.node_indices[1] = 1;
    dmi_element.node_indices[2] = 2;
    dmi_element.node_indices[3] = 3;
    dmi_element.shape[0] = 0.25;
    dmi_element.shape[1] = 0.25;
    dmi_element.shape[2] = 0.25;
    dmi_element.shape[3] = 0.25;
    const double grad_shape[] = {
        -1.0, -1.0, -1.0,
        1.0, 0.0, 0.0,
        0.0, 1.0, 0.0,
        0.0, 0.0, 1.0,
    };
    for (int index = 0; index < 12; ++index) {
        dmi_element.grad_shape[index] = grad_shape[index];
    }
    dmi_element.weight = volume;
    dmi_element.d = d;
    dmi_element.normal[2] = 1.0;

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 4;
    request.tangent_dof_count = 8;
    request.alpha = 0.01;
    request.gamma0 = 1.0;
    request.requested_execution_lane = FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.mfem_operator_enabled = 1;
    request.mfem_equilibrium_m = equilibrium;
    request.mfem_drive_real = drive_real;
    request.mfem_dmi_elements = &dmi_element;
    request.mfem_dmi_element_count = 1;
    request.mfem_dmi_lumped_mass = lumped_mass_per_node;
    request.mfem_dmi_uniform_ms = ms;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI production CPU DMI solve boundary call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK,
        "C ABI production CPU DMI lane solves through MFEM payload");
    check(result.completed_frequency_count == 1, "C ABI production CPU DMI lane completes frequency");
    check(
        contains(result.diagnostics_json, "\"matrix_free_solver\":true"),
        "C ABI production CPU DMI diagnostics report matrix-free solver");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "C ABI production CPU DMI diagnostics reject validation fallback");
    check(
        contains(result.result_json, "\"requested_execution_lane\":\"production_cpu\""),
        "C ABI production CPU DMI result reports lane");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_production_cpu_lane_rejects_unknown_dmi_kind()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    constexpr double volume = 1.0 / 6.0;
    constexpr double lumped_mass = volume * 0.25;
    constexpr double ms = 800000.0;
    constexpr double d = 2.0e-3;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    const double drive_real[] = {1.0, 0.0, 0.5, 0.0, -0.25, 0.0, 0.125, 0.0};
    const double lumped_mass_per_node[] = {lumped_mass, lumped_mass, lumped_mass, lumped_mass};
    fullmag_fem_frequency_domain_dmi_element dmi_element{};
    dmi_element.kind = static_cast<fullmag_fem_frequency_domain_dmi_kind>(99);
    dmi_element.node_indices[0] = 0;
    dmi_element.node_indices[1] = 1;
    dmi_element.node_indices[2] = 2;
    dmi_element.node_indices[3] = 3;
    dmi_element.shape[0] = 0.25;
    dmi_element.shape[1] = 0.25;
    dmi_element.shape[2] = 0.25;
    dmi_element.shape[3] = 0.25;
    const double grad_shape[] = {
        -1.0, -1.0, -1.0,
        1.0, 0.0, 0.0,
        0.0, 1.0, 0.0,
        0.0, 0.0, 1.0,
    };
    for (int index = 0; index < 12; ++index) {
        dmi_element.grad_shape[index] = grad_shape[index];
    }
    dmi_element.weight = volume;
    dmi_element.d = d;
    dmi_element.normal[2] = 1.0;

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 4;
    request.tangent_dof_count = 8;
    request.alpha = 0.01;
    request.gamma0 = 1.0;
    request.requested_execution_lane = FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.mfem_operator_enabled = 1;
    request.mfem_equilibrium_m = equilibrium;
    request.mfem_drive_real = drive_real;
    request.mfem_dmi_elements = &dmi_element;
    request.mfem_dmi_element_count = 1;
    request.mfem_dmi_lumped_mass = lumped_mass_per_node;
    request.mfem_dmi_uniform_ms = ms;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI unknown DMI kind solve boundary call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR,
        "C ABI unknown DMI kind reports validation error");
    check(result.completed_frequency_count == 0, "C ABI unknown DMI kind completes no frequency");
    check(contains(result.error_message, "kind"), "C ABI unknown DMI kind error names kind");
    check(
        contains(result.diagnostics_json, "\"requested_execution_lane\":\"production_cpu\""),
        "C ABI unknown DMI kind diagnostics keep production CPU lane");
    check(
        contains(result.diagnostics_json, "\"validation_fallback_used\":false"),
        "C ABI unknown DMI kind rejects validation fallback");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_driven_response_solve_reports_unavailable_failure_artifacts()
{
    const double frequencies_hz[] = {3.0e9};
    char output_directory[192]{};
    std::snprintf(
        output_directory,
        sizeof(output_directory),
        "/tmp/fullmag-frequency-domain-c-abi-unavailable-%llu",
        static_cast<unsigned long long>(reinterpret_cast<std::uintptr_t>(&frequencies_hz)));

    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 2;
    request.tangent_dof_count = 4;
    request.alpha = 0.02;
    request.gamma0 = 2.211e5;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.output_directory = output_directory;
    request.write_partial_artifacts = 1;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI unavailable artifact solve boundary call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_UNAVAILABLE,
        "C ABI unavailable artifact solve reports unavailable");
    check(result.completed_frequency_count == 0, "C ABI unavailable artifact solve completes no frequencies");
    check(
        result.written_frequency_point_artifacts == 0,
        "C ABI unavailable artifact solve writes no point artifacts");
    check(
        contains(result.artifact_manifest_path, "frequency_domain/manifest.v1.json"),
        "C ABI unavailable artifact solve reports manifest path");
    check(
        contains(result.result_json, "frequency_domain/manifest.v1.json"),
        "C ABI unavailable artifact solve reports manifest path in result JSON");

    const std::string manifest = read_text_file(result.artifact_manifest_path);
    check(contains(manifest.c_str(), "\"status\":\"unavailable\""), "C ABI failure manifest records unavailable");
    check(
        contains(manifest.c_str(), "\"frequency_count\":1"),
        "C ABI failure manifest records requested frequency count");
    check(
        contains(manifest.c_str(), "\"response_diagnostics_v1_path\":\"response/diagnostics/solver.v1.json\""),
        "C ABI failure manifest links diagnostics");
    check(
        contains(manifest.c_str(), "\"solver_diagnostics_path\":\"response/diagnostics/solver.v1.json\""),
        "C ABI failure manifest links solver diagnostics");

    char diagnostics_path[256]{};
    std::snprintf(
        diagnostics_path,
        sizeof(diagnostics_path),
        "%s/response/diagnostics/solver.v1.json",
        output_directory);
    const std::string diagnostics = read_text_file(diagnostics_path);
    check(
        contains(diagnostics.c_str(), "\"solver_kind\":\"production_unavailable\""),
        "C ABI failure diagnostics records unavailable solver kind");
    check(
        contains(diagnostics.c_str(), "\"requested_frequency_count\":1"),
        "C ABI failure diagnostics records requested frequency count");
    char progress_path[256]{};
    std::snprintf(
        progress_path,
        sizeof(progress_path),
        "%s/response/progress.v1.json",
        output_directory);
    const std::string progress = read_text_file(progress_path);
    check(contains(progress.c_str(), "\"state\":\"unavailable\""), "C ABI failure progress records unavailable state");
    check(
        contains(progress.c_str(), "\"total_frequency_points\":1"),
        "C ABI failure progress records requested frequency count");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void c_abi_driven_response_solve_interrupts_before_start()
{
    const double frequencies_hz[] = {3.0e9};
    fullmag_fem_frequency_domain_driven_response_request request{};
    request.node_count = 2;
    request.tangent_dof_count = 4;
    request.alpha = 0.02;
    request.gamma0 = 2.211e5;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 1;
    request.cancel_requested = c_abi_cancel_immediately;

    fullmag_fem_frequency_domain_solve_result result{};
    const int status =
        fullmag_fem_frequency_domain_solve_driven_response(&request, &result);

    check(status == FULLMAG_FEM_OK, "C ABI pre-start cancel boundary call succeeds");
    check(
        result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_INTERRUPTED,
        "C ABI pre-start cancel reports interrupted");
    check(result.completed_frequency_count == 0, "C ABI pre-start cancel completes no frequencies");
    check(
        result.written_frequency_point_artifacts == 0,
        "C ABI pre-start cancel writes no point artifacts");
    check(contains(result.result_json, "\"status\":\"interrupted\""), "C ABI pre-start cancel result JSON reports interrupted");
    check(
        contains(result.result_json, "\"partial_artifacts_available\":false"),
        "C ABI pre-start cancel result JSON reports no partial artifacts");

    fullmag_fem_frequency_domain_solve_result_release(&result);
}

void mfem_operator_context_descriptor_accepts_consistent_tetra_mesh()
{
    const double nodes_xyz[] = {
        0.0, 0.0, 0.0,
        1.0, 0.0, 0.0,
        0.0, 1.0, 0.0,
        0.0, 0.0, 1.0,
    };
    const std::uint32_t elements[] = {0, 1, 2, 3};
    const std::uint32_t element_material_ids[] = {7};
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    fd::TangentFrameNode tangent_nodes[4]{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 4, tangent_nodes, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "MFEM operator context test tangent frame succeeds");

    fd::FrequencyDomainOperatorRequest operator_request{};
    operator_request.node_count = 4;
    operator_request.tangent_dof_count = 8;
    operator_request.boundary_kind = fd::FrequencyDomainBoundaryKind::open_boundary;
    operator_request.demag_kind = fd::FrequencyDomainDemagKind::none;
    operator_request.alpha = 0.01;
    operator_request.gamma0 = 2.211e5;
    operator_request.include_exchange = true;
    operator_request.include_zeeman = true;

    fd::MfemOperatorContextRequest request{};
    request.node_count = 4;
    request.element_count = 1;
    request.element_node_count = 4;
    request.material_region_count = 1;
    request.nodes_xyz = nodes_xyz;
    request.elements = elements;
    request.element_material_ids = element_material_ids;
    request.tangent_nodes = tangent_nodes;
    request.operator_request = operator_request;
    request.has_mfem_mesh = true;

    fd::MfemOperatorContextDescriptor descriptor{};
    fd::MfemOperatorContextDiagnostics diagnostics{};
    const fd::FrequencyDomainStatus status =
        fd::build_mfem_operator_context_descriptor(request, &descriptor, &diagnostics);

    check(status == fd::FrequencyDomainStatus::ok, "MFEM operator context descriptor succeeds");
    check(descriptor.node_count == 4, "MFEM descriptor keeps node count");
    check(descriptor.element_count == 1, "MFEM descriptor keeps element count");
    check(descriptor.full_dof_count == 12, "MFEM descriptor reports full vector DOFs");
    check(descriptor.tangent_dof_count == 8, "MFEM descriptor reports tangent DOFs");
    check(descriptor.material_region_count == 1, "MFEM descriptor reports material regions");
    check(descriptor.exchange_enabled, "MFEM descriptor records exchange flag");
    check(descriptor.zeeman_enabled, "MFEM descriptor records zeeman flag");
    check(!descriptor.demag_enabled, "MFEM descriptor records demag disabled");
    check(diagnostics.node_count == 4, "MFEM diagnostics keep node count");
    check(diagnostics.element_count == 1, "MFEM diagnostics keep element count");
    check(diagnostics.tangent_dof_count == 8, "MFEM diagnostics keep tangent DOFs");
    check(diagnostics.mfem_mesh_available, "MFEM diagnostics record mesh availability");
}

void mfem_operator_context_descriptor_rejects_inconsistent_tangent_dofs()
{
    const double nodes_xyz[] = {
        0.0, 0.0, 0.0,
        1.0, 0.0, 0.0,
        0.0, 1.0, 0.0,
        0.0, 0.0, 1.0,
    };
    const std::uint32_t elements[] = {0, 1, 2, 3};
    fd::TangentFrameNode tangent_nodes[4]{};
    fd::FrequencyDomainOperatorRequest operator_request{};
    operator_request.node_count = 4;
    operator_request.tangent_dof_count = 7;
    operator_request.alpha = 0.01;
    operator_request.gamma0 = 2.211e5;

    fd::MfemOperatorContextRequest request{};
    request.node_count = 4;
    request.element_count = 1;
    request.element_node_count = 4;
    request.material_region_count = 1;
    request.nodes_xyz = nodes_xyz;
    request.elements = elements;
    request.tangent_nodes = tangent_nodes;
    request.operator_request = operator_request;
    request.has_mfem_mesh = true;

    fd::MfemOperatorContextDescriptor descriptor{};
    fd::MfemOperatorContextDiagnostics diagnostics{};
    const fd::FrequencyDomainStatus status =
        fd::build_mfem_operator_context_descriptor(request, &descriptor, &diagnostics);

    check(
        status == fd::FrequencyDomainStatus::validation_error,
        "MFEM operator context rejects inconsistent tangent DOFs");
    check(contains(diagnostics.error_message, "tangent"), "MFEM context error names tangent DOFs");
}

void mfem_tangent_space_layout_uses_two_dofs_per_node()
{
    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 4;
    descriptor.element_count = 1;
    descriptor.element_node_count = 4;
    descriptor.full_dof_count = 12;
    descriptor.tangent_dof_count = 8;
    descriptor.material_region_count = 1;
    descriptor.mfem_mesh_available = true;

    fd::MfemTangentSpaceLayout layout{};
    fd::MfemTangentSpaceDiagnostics diagnostics{};
    const fd::FrequencyDomainStatus status =
        fd::build_mfem_tangent_space_layout(descriptor, &layout, &diagnostics);

    check(status == fd::FrequencyDomainStatus::ok, "MFEM tangent space layout succeeds");
    check(layout.node_count == 4, "MFEM tangent layout keeps node count");
    check(layout.full_dof_count == 12, "MFEM tangent layout keeps full DOFs");
    check(layout.tangent_dof_count == 8, "MFEM tangent layout keeps tangent DOFs");
    check(layout.full_components_per_node == 3, "MFEM tangent layout records full components");
    check(layout.tangent_components_per_node == 2, "MFEM tangent layout records tangent components");
    check(layout.tangent_stride == 2, "MFEM tangent layout uses compact tangent stride");
    check(layout.e1_component_offset == 0, "MFEM tangent layout e1 offset");
    check(layout.e2_component_offset == 1, "MFEM tangent layout e2 offset");
    check(diagnostics.node_count == 4, "MFEM tangent diagnostics keep node count");
    check(diagnostics.tangent_dof_count == 8, "MFEM tangent diagnostics keep tangent DOFs");
}

void mfem_tangent_space_layout_rejects_inconsistent_full_dofs()
{
    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 4;
    descriptor.full_dof_count = 11;
    descriptor.tangent_dof_count = 8;
    descriptor.mfem_mesh_available = true;

    fd::MfemTangentSpaceLayout layout{};
    fd::MfemTangentSpaceDiagnostics diagnostics{};
    const fd::FrequencyDomainStatus status =
        fd::build_mfem_tangent_space_layout(descriptor, &layout, &diagnostics);

    check(status == fd::FrequencyDomainStatus::validation_error, "MFEM tangent layout rejects inconsistent full DOFs");
    check(contains(diagnostics.error_message, "full"), "MFEM tangent layout error names full DOFs");
}

void mfem_exchange_operator_applies_edge_graph_in_tangent_layout()
{
    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 2;
    descriptor.element_count = 1;
    descriptor.element_node_count = 2;
    descriptor.full_dof_count = 6;
    descriptor.tangent_dof_count = 4;
    descriptor.material_region_count = 1;
    descriptor.exchange_enabled = true;
    descriptor.mfem_mesh_available = true;

    fd::MfemTangentSpaceLayout layout{};
    fd::MfemTangentSpaceDiagnostics layout_diagnostics{};
    check(
        fd::build_mfem_tangent_space_layout(descriptor, &layout, &layout_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "MFEM exchange test tangent layout succeeds");

    const fd::TangentOperatorEdgeBlock edge{
        fd::FrequencyDomainOperatorTermKind::exchange,
        0,
        1,
        2.0,
    };
    const double tangent_in[] = {1.0, 2.0, -3.0, 4.0};
    double tangent_out[4]{};
    fd::MfemExchangeOperatorDiagnostics diagnostics{};
    const fd::TangentFrameNode nodes[] = {
        {{0.0, 0.0, 1.0}, {1.0, 0.0, 0.0}, {0.0, 1.0, 0.0}},
        {{0.0, 0.0, 1.0}, {1.0, 0.0, 0.0}, {0.0, 1.0, 0.0}},
    };

    const fd::FrequencyDomainStatus status = fd::apply_mfem_exchange_operator(
        descriptor,
        layout,
        nodes,
        &edge,
        1,
        tangent_in,
        tangent_out,
        &diagnostics);

    check(status == fd::FrequencyDomainStatus::ok, "MFEM exchange operator adapter succeeds");
    check(diagnostics.node_count == 2, "MFEM exchange diagnostics keep node count");
    check(diagnostics.tangent_dof_count == 4, "MFEM exchange diagnostics keep tangent DOFs");
    check(diagnostics.edge_count == 1, "MFEM exchange diagnostics keep edge count");
    check(diagnostics.max_abs_output == 8.0, "MFEM exchange diagnostics report max output");
    check(std::abs(tangent_out[0] - 8.0) < 1.0e-12, "MFEM exchange output node0 e1");
    check(std::abs(tangent_out[1] + 4.0) < 1.0e-12, "MFEM exchange output node0 e2");
    check(std::abs(tangent_out[2] + 8.0) < 1.0e-12, "MFEM exchange output node1 e1");
    check(std::abs(tangent_out[3] - 4.0) < 1.0e-12, "MFEM exchange output node1 e2");
}

void mfem_exchange_operator_rejects_disabled_exchange_descriptor()
{
    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 2;
    descriptor.full_dof_count = 6;
    descriptor.tangent_dof_count = 4;
    descriptor.exchange_enabled = false;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 2;
    layout.full_dof_count = 6;
    layout.tangent_dof_count = 4;
    const fd::TangentOperatorEdgeBlock edge{
        fd::FrequencyDomainOperatorTermKind::exchange,
        0,
        1,
        1.0,
    };
    const double tangent_in[] = {1.0, 0.0, 0.0, 1.0};
    double tangent_out[4]{};
    fd::MfemExchangeOperatorDiagnostics diagnostics{};
    const fd::TangentFrameNode nodes[] = {
        {{0.0, 0.0, 1.0}, {1.0, 0.0, 0.0}, {0.0, 1.0, 0.0}},
        {{0.0, 0.0, 1.0}, {1.0, 0.0, 0.0}, {0.0, 1.0, 0.0}},
    };

    const fd::FrequencyDomainStatus status = fd::apply_mfem_exchange_operator(
        descriptor,
        layout,
        nodes,
        &edge,
        1,
        tangent_in,
        tangent_out,
        &diagnostics);

    check(status == fd::FrequencyDomainStatus::unavailable, "MFEM exchange operator rejects disabled descriptor");
    check(contains(diagnostics.error_message, "exchange"), "MFEM exchange disabled error names exchange");
}

void mfem_zeeman_operator_applies_parallel_field_blocks_in_tangent_layout()
{
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        1.0, 0.0, 0.0,
    };
    fd::TangentFrameNode nodes[2]{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 2, nodes, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "MFEM Zeeman test tangent frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 2;
    descriptor.element_count = 1;
    descriptor.element_node_count = 2;
    descriptor.full_dof_count = 6;
    descriptor.tangent_dof_count = 4;
    descriptor.material_region_count = 1;
    descriptor.zeeman_enabled = true;
    descriptor.mfem_mesh_available = true;

    fd::MfemTangentSpaceLayout layout{};
    fd::MfemTangentSpaceDiagnostics layout_diagnostics{};
    check(
        fd::build_mfem_tangent_space_layout(descriptor, &layout, &layout_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "MFEM Zeeman test tangent layout succeeds");

    const double h_ext_a_per_m[] = {-2.0, 0.0, 3.0};
    fd::TangentOperatorLocalBlock workspace_blocks[2]{};
    const double tangent_in[] = {2.0, -1.0, 3.0, 4.0};
    double tangent_out[4]{};
    fd::MfemZeemanOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_mfem_zeeman_operator(
        descriptor,
        layout,
        nodes,
        h_ext_a_per_m,
        workspace_blocks,
        tangent_in,
        tangent_out,
        &diagnostics);

    check(status == fd::FrequencyDomainStatus::ok, "MFEM Zeeman operator adapter succeeds");
    check(diagnostics.node_count == 2, "MFEM Zeeman diagnostics keep node count");
    check(diagnostics.tangent_dof_count == 4, "MFEM Zeeman diagnostics keep tangent DOFs");
    check(std::abs(diagnostics.max_parallel_field_abs - 3.0) < 1.0e-12, "MFEM Zeeman diagnostics max parallel");
    check(std::abs(diagnostics.max_abs_output + 0.0 - 8.0) < 1.0e-12, "MFEM Zeeman diagnostics max output");
    check(std::abs(tangent_out[0] + 6.0) < 1.0e-12, "MFEM Zeeman output node0 e1");
    check(std::abs(tangent_out[1] - 3.0) < 1.0e-12, "MFEM Zeeman output node0 e2");
    check(std::abs(tangent_out[2] - 6.0) < 1.0e-12, "MFEM Zeeman output node1 e1");
    check(std::abs(tangent_out[3] - 8.0) < 1.0e-12, "MFEM Zeeman output node1 e2");
}

void mfem_zeeman_operator_rejects_disabled_zeeman_descriptor()
{
    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.zeeman_enabled = false;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 1;
    layout.full_dof_count = 3;
    layout.tangent_dof_count = 2;
    fd::TangentFrameNode node{};
    const double h_ext_a_per_m[] = {0.0, 0.0, 1.0};
    fd::TangentOperatorLocalBlock workspace_block{};
    const double tangent_in[] = {1.0, 0.0};
    double tangent_out[2]{};
    fd::MfemZeemanOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_mfem_zeeman_operator(
        descriptor,
        layout,
        &node,
        h_ext_a_per_m,
        &workspace_block,
        tangent_in,
        tangent_out,
        &diagnostics);

    check(status == fd::FrequencyDomainStatus::unavailable, "MFEM Zeeman operator rejects disabled descriptor");
    check(contains(diagnostics.error_message, "Zeeman"), "MFEM Zeeman disabled error names Zeeman");
}

void compute_tangent_gradients_for_tetra(
    const double tangent[8],
    const double grad_shape[4][3],
    double out_q[3],
    double out_grad[3][3])
{
    for (int comp = 0; comp < 3; ++comp) {
        out_q[comp] = 0.0;
        for (int dir = 0; dir < 3; ++dir) {
            out_grad[comp][dir] = 0.0;
        }
    }
    for (int node = 0; node < 4; ++node) {
        const double value[3] = {
            tangent[node * 2],
            tangent[node * 2 + 1],
            0.0,
        };
        for (int comp = 0; comp < 3; ++comp) {
            out_q[comp] += 0.25 * value[comp];
            for (int dir = 0; dir < 3; ++dir) {
                out_grad[comp][dir] += value[comp] * grad_shape[node][dir];
            }
        }
    }
}

double bulk_dmi_weak_action_for_tangent_tetra(
    const double delta_tangent[8],
    const double test_tangent[8],
    const double grad_shape[4][3],
    double d,
    double volume)
{
    double delta_q[3]{};
    double test_q[3]{};
    double grad_delta[3][3]{};
    double grad_test[3][3]{};
    compute_tangent_gradients_for_tetra(delta_tangent, grad_shape, delta_q, grad_delta);
    compute_tangent_gradients_for_tetra(test_tangent, grad_shape, test_q, grad_test);

    const double curl_delta[3] = {
        grad_delta[2][1] - grad_delta[1][2],
        grad_delta[0][2] - grad_delta[2][0],
        grad_delta[1][0] - grad_delta[0][1],
    };
    const double curl_test[3] = {
        grad_test[2][1] - grad_test[1][2],
        grad_test[0][2] - grad_test[2][0],
        grad_test[1][0] - grad_test[0][1],
    };
    return d * volume * (
        test_q[0] * curl_delta[0] +
        test_q[1] * curl_delta[1] +
        test_q[2] * curl_delta[2] +
        delta_q[0] * curl_test[0] +
        delta_q[1] * curl_test[1] +
        delta_q[2] * curl_test[2]);
}

double interfacial_dmi_weak_action_for_tangent_tetra(
    const double delta_tangent[8],
    const double test_tangent[8],
    const double grad_shape[4][3],
    const double normal[3],
    double d,
    double volume)
{
    double delta_q[3]{};
    double test_q[3]{};
    double grad_delta[3][3]{};
    double grad_test[3][3]{};
    compute_tangent_gradients_for_tetra(delta_tangent, grad_shape, delta_q, grad_delta);
    compute_tangent_gradients_for_tetra(test_tangent, grad_shape, test_q, grad_test);

    const double div_delta = grad_delta[0][0] + grad_delta[1][1] + grad_delta[2][2];
    const double delta_dot_n =
        delta_q[0] * normal[0] + delta_q[1] * normal[1] + delta_q[2] * normal[2];
    double value_action = 0.0;
    double gradient_action = 0.0;
    for (int comp = 0; comp < 3; ++comp) {
        const double grad_delta_dot_n =
            normal[0] * grad_delta[0][comp] +
            normal[1] * grad_delta[1][comp] +
            normal[2] * grad_delta[2][comp];
        const double dw_dm = d * (normal[comp] * div_delta - grad_delta_dot_n);
        value_action += dw_dm * test_q[comp];
        for (int dir = 0; dir < 3; ++dir) {
            const double delta = comp == dir ? 1.0 : 0.0;
            const double dw_dg = d * (delta_dot_n * delta - normal[comp] * delta_q[dir]);
            gradient_action += dw_dg * grad_test[comp][dir];
        }
    }
    return volume * (value_action + gradient_action);
}

double tangent_dmi_virtual_action(
    const double h_tangent[8],
    const double test_tangent[8],
    double lumped_mass,
    double ms)
{
    constexpr double mu0 = 4.0e-7 * 3.14159265358979323846;
    double action = 0.0;
    for (int node = 0; node < 4; ++node) {
        action -= mu0 * ms * lumped_mass *
            (h_tangent[node * 2] * test_tangent[node * 2] +
             h_tangent[node * 2 + 1] * test_tangent[node * 2 + 1]);
    }
    return action;
}

void check_relative_close(double actual, double expected, double tolerance, const char *msg)
{
    const double denom = std::fmax(std::fmax(std::abs(actual), std::abs(expected)), 1.0e-30);
    check(std::abs(actual - expected) / denom <= tolerance, msg);
}

void fill_bulk_dmi_tetra_element(fd::MfemDmiElementTangentData &element, double d, double volume)
{
    const double grad_shape[4][3] = {
        {-1.0, -1.0, -1.0},
        {1.0, 0.0, 0.0},
        {0.0, 1.0, 0.0},
        {0.0, 0.0, 1.0},
    };
    element = fd::MfemDmiElementTangentData{};
    element.kind = fd::MfemDmiInteractionKind::bulk;
    element.node_indices[0] = 0;
    element.node_indices[1] = 1;
    element.node_indices[2] = 2;
    element.node_indices[3] = 3;
    element.weight = volume;
    element.d = d;
    for (int node = 0; node < 4; ++node) {
        element.shape[node] = 0.25;
        for (int dir = 0; dir < 3; ++dir) {
            element.grad_shape[node][dir] = grad_shape[node][dir];
        }
    }
}

void mfem_dmi_operator_applies_preassembled_tangent_blocks()
{
    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.dmi_enabled = true;
    descriptor.mfem_mesh_available = true;

    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 1;
    layout.full_dof_count = 3;
    layout.tangent_dof_count = 2;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;

    fd::TangentOperatorLocalBlock dmi_block{
        fd::FrequencyDomainOperatorTermKind::dmi,
        2.0,
        -1.0,
        3.0,
        4.0,
    };
    const double tangent_in[] = {5.0, 7.0};
    double dmi_tangent[2]{};
    fd::MfemDmiOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_mfem_dmi_operator(
        descriptor,
        layout,
        &dmi_block,
        tangent_in,
        dmi_tangent,
        &diagnostics);

    check(status == fd::FrequencyDomainStatus::ok, "MFEM DMI operator accepts DMI tangent block");
    check(diagnostics.node_count == 1, "MFEM DMI diagnostics keep node count");
    check(diagnostics.tangent_dof_count == 2, "MFEM DMI diagnostics keep tangent DOFs");
    check(std::abs(dmi_tangent[0] - 3.0) < 1.0e-12, "MFEM DMI output e1");
    check(std::abs(dmi_tangent[1] - 43.0) < 1.0e-12, "MFEM DMI output e2");
    check(std::abs(diagnostics.max_abs_output - 43.0) < 1.0e-12, "MFEM DMI diagnostics max output");
}

void mfem_dmi_operator_rejects_non_dmi_blocks()
{
    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.dmi_enabled = true;
    descriptor.mfem_mesh_available = true;

    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 1;
    layout.full_dof_count = 3;
    layout.tangent_dof_count = 2;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;

    fd::TangentOperatorLocalBlock not_dmi_block{
        fd::FrequencyDomainOperatorTermKind::zeeman,
        1.0,
        0.0,
        0.0,
        1.0,
    };
    const double tangent_in[] = {1.0, 2.0};
    double dmi_tangent[2]{};
    fd::MfemDmiOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_mfem_dmi_operator(
        descriptor,
        layout,
        &not_dmi_block,
        tangent_in,
        dmi_tangent,
        &diagnostics);

    check(status == fd::FrequencyDomainStatus::validation_error, "MFEM DMI operator rejects non-DMI block");
    check(contains(diagnostics.error_message, "DMI tangent blocks"), "MFEM DMI block error names DMI blocks");
}

void mfem_dmi_element_tangent_operator_matches_bulk_weak_action()
{
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    fd::TangentFrameNode nodes[4]{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 4, nodes, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "MFEM bulk DMI tangent frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 4;
    descriptor.element_count = 1;
    descriptor.element_node_count = 4;
    descriptor.full_dof_count = 12;
    descriptor.tangent_dof_count = 8;
    descriptor.dmi_enabled = true;
    descriptor.mfem_mesh_available = true;

    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 4;
    layout.full_dof_count = 12;
    layout.tangent_dof_count = 8;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;

    constexpr double volume = 1.0 / 6.0;
    constexpr double lumped_mass = volume * 0.25;
    constexpr double ms = 800000.0;
    constexpr double d = 2.0e-3;
    const double grad_shape[4][3] = {
        {-1.0, -1.0, -1.0},
        {1.0, 0.0, 0.0},
        {0.0, 1.0, 0.0},
        {0.0, 0.0, 1.0},
    };
    fd::MfemDmiElementTangentData element{};
    element.kind = fd::MfemDmiInteractionKind::bulk;
    element.node_indices[0] = 0;
    element.node_indices[1] = 1;
    element.node_indices[2] = 2;
    element.node_indices[3] = 3;
    element.weight = volume;
    element.d = d;
    for (int node = 0; node < 4; ++node) {
        element.shape[node] = 0.25;
        for (int dir = 0; dir < 3; ++dir) {
            element.grad_shape[node][dir] = grad_shape[node][dir];
        }
    }

    const double tangent_in[] = {0.03, 0.04, -0.08, 0.01, 0.06, -0.07, -0.01, 0.05};
    const double test_tangent[] = {0.10, -0.03, -0.04, 0.08, 0.05, 0.02, -0.02, -0.06};
    const double lumped_mass_per_node[] = {lumped_mass, lumped_mass, lumped_mass, lumped_mass};
    double workspace_delta_xyz[12]{};
    double workspace_residual_xyz[12]{};
    double workspace_field_xyz[12]{};
    double out_tangent[8]{};
    fd::MfemDmiOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_mfem_dmi_element_tangent_operator(
        descriptor,
        layout,
        nodes,
        &element,
        1,
        lumped_mass_per_node,
        nullptr,
        ms,
        tangent_in,
        workspace_delta_xyz,
        workspace_residual_xyz,
        workspace_field_xyz,
        out_tangent,
        &diagnostics);

    check(status == fd::FrequencyDomainStatus::ok, "MFEM bulk DMI element tangent operator succeeds");
    check(diagnostics.element_count == 1, "MFEM bulk DMI diagnostics keep element count");
    check(diagnostics.max_abs_output > 0.0, "MFEM bulk DMI diagnostics report nonzero tangent output");
    const double actual = tangent_dmi_virtual_action(out_tangent, test_tangent, lumped_mass, ms);
    const double expected =
        bulk_dmi_weak_action_for_tangent_tetra(tangent_in, test_tangent, grad_shape, d, volume);
    check_relative_close(actual, expected, 1.0e-12, "MFEM bulk DMI tangent action matches weak residual");
}

void mfem_dmi_element_tangent_operator_rejects_nonfinite_geometry()
{
    constexpr double volume = 1.0 / 6.0;
    constexpr double lumped_mass = volume * 0.25;
    constexpr double ms = 800000.0;
    constexpr double d = 2.0e-3;
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    fd::TangentFrameNode nodes[4]{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 4, nodes, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "MFEM DMI non-finite geometry frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 4;
    descriptor.element_count = 1;
    descriptor.element_node_count = 4;
    descriptor.full_dof_count = 12;
    descriptor.tangent_dof_count = 8;
    descriptor.dmi_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 4;
    layout.full_dof_count = 12;
    layout.tangent_dof_count = 8;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;
    fd::MfemDmiElementTangentData element{};
    fill_bulk_dmi_tetra_element(element, d, volume);
    element.grad_shape[0][0] = std::numeric_limits<double>::infinity();
    const double lumped_mass_per_node[] = {lumped_mass, lumped_mass, lumped_mass, lumped_mass};
    const double tangent_in[] = {1.0, 0.0, 0.5, 0.0, -0.25, 0.0, 0.125, 0.0};
    double delta_xyz[12]{};
    double residual_xyz[12]{};
    double field_xyz[12]{};
    double dmi_tangent[8]{};
    fd::MfemDmiOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_mfem_dmi_element_tangent_operator(
        descriptor,
        layout,
        nodes,
        &element,
        1,
        lumped_mass_per_node,
        nullptr,
        ms,
        tangent_in,
        delta_xyz,
        residual_xyz,
        field_xyz,
        dmi_tangent,
        &diagnostics);

    check(
        status == fd::FrequencyDomainStatus::validation_error,
        "MFEM DMI element tangent operator rejects non-finite geometry");
    check(
        contains(diagnostics.error_message, "finite"),
        "MFEM DMI non-finite geometry rejection explains finite geometry requirement");
    check(diagnostics.max_abs_output == 0.0, "MFEM DMI non-finite geometry publishes no output diagnostic");
    for (double value : dmi_tangent) {
        check(value == 0.0, "MFEM DMI non-finite geometry leaves tangent output untouched");
    }
}

void mfem_dmi_element_tangent_operator_rejects_unknown_kind()
{
    constexpr double volume = 1.0 / 6.0;
    constexpr double lumped_mass = volume * 0.25;
    constexpr double ms = 800000.0;
    constexpr double d = 2.0e-3;
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    fd::TangentFrameNode nodes[4]{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 4, nodes, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "MFEM DMI unknown kind frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 4;
    descriptor.element_count = 1;
    descriptor.element_node_count = 4;
    descriptor.full_dof_count = 12;
    descriptor.tangent_dof_count = 8;
    descriptor.dmi_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 4;
    layout.full_dof_count = 12;
    layout.tangent_dof_count = 8;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;
    fd::MfemDmiElementTangentData element{};
    fill_bulk_dmi_tetra_element(element, d, volume);
    element.kind = static_cast<fd::MfemDmiInteractionKind>(99);
    const double lumped_mass_per_node[] = {lumped_mass, lumped_mass, lumped_mass, lumped_mass};
    const double tangent_in[] = {1.0, 0.0, 0.5, 0.0, -0.25, 0.0, 0.125, 0.0};
    double delta_xyz[12]{};
    double residual_xyz[12]{};
    double field_xyz[12]{};
    double dmi_tangent[8]{};
    fd::MfemDmiOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_mfem_dmi_element_tangent_operator(
        descriptor,
        layout,
        nodes,
        &element,
        1,
        lumped_mass_per_node,
        nullptr,
        ms,
        tangent_in,
        delta_xyz,
        residual_xyz,
        field_xyz,
        dmi_tangent,
        &diagnostics);

    check(
        status == fd::FrequencyDomainStatus::validation_error,
        "MFEM DMI element tangent operator rejects unknown interaction kind");
    check(
        contains(diagnostics.error_message, "kind"),
        "MFEM DMI unknown interaction kind rejection names kind");
    for (double value : dmi_tangent) {
        check(value == 0.0, "MFEM DMI unknown kind leaves tangent output untouched");
    }
}

void mfem_dmi_element_tangent_operator_matches_interfacial_weak_action()
{
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    fd::TangentFrameNode nodes[4]{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 4, nodes, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "MFEM interfacial DMI tangent frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 4;
    descriptor.element_count = 1;
    descriptor.element_node_count = 4;
    descriptor.full_dof_count = 12;
    descriptor.tangent_dof_count = 8;
    descriptor.dmi_enabled = true;
    descriptor.mfem_mesh_available = true;

    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 4;
    layout.full_dof_count = 12;
    layout.tangent_dof_count = 8;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;

    constexpr double volume = 1.0 / 6.0;
    constexpr double lumped_mass = volume * 0.25;
    constexpr double ms = 800000.0;
    constexpr double d = 3.0e-3;
    const double grad_shape[4][3] = {
        {-1.0, -1.0, -1.0},
        {1.0, 0.0, 0.0},
        {0.0, 1.0, 0.0},
        {0.0, 0.0, 1.0},
    };
    const double normal[3] = {0.0, 0.0, 1.0};
    fd::MfemDmiElementTangentData element{};
    element.kind = fd::MfemDmiInteractionKind::interfacial;
    element.node_indices[0] = 0;
    element.node_indices[1] = 1;
    element.node_indices[2] = 2;
    element.node_indices[3] = 3;
    element.weight = volume;
    element.d = d;
    for (int node = 0; node < 4; ++node) {
        element.shape[node] = 0.25;
        for (int dir = 0; dir < 3; ++dir) {
            element.grad_shape[node][dir] = grad_shape[node][dir];
        }
    }
    for (int dir = 0; dir < 3; ++dir) {
        element.normal[dir] = normal[dir];
    }

    const double tangent_in[] = {0.03, 0.04, -0.08, 0.01, 0.06, -0.07, -0.01, 0.05};
    const double test_tangent[] = {0.10, -0.03, -0.04, 0.08, 0.05, 0.02, -0.02, -0.06};
    const double lumped_mass_per_node[] = {lumped_mass, lumped_mass, lumped_mass, lumped_mass};
    double workspace_delta_xyz[12]{};
    double workspace_residual_xyz[12]{};
    double workspace_field_xyz[12]{};
    double out_tangent[8]{};
    fd::MfemDmiOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_mfem_dmi_element_tangent_operator(
        descriptor,
        layout,
        nodes,
        &element,
        1,
        lumped_mass_per_node,
        nullptr,
        ms,
        tangent_in,
        workspace_delta_xyz,
        workspace_residual_xyz,
        workspace_field_xyz,
        out_tangent,
        &diagnostics);

    check(status == fd::FrequencyDomainStatus::ok, "MFEM interfacial DMI element tangent operator succeeds");
    check(diagnostics.max_abs_full_field > 0.0, "MFEM interfacial DMI diagnostics report nonzero field");
    const double actual = tangent_dmi_virtual_action(out_tangent, test_tangent, lumped_mass, ms);
    const double expected = interfacial_dmi_weak_action_for_tangent_tetra(
        tangent_in,
        test_tangent,
        grad_shape,
        normal,
        d,
        volume);
    check_relative_close(actual, expected, 1.0e-12, "MFEM interfacial DMI tangent action matches weak residual");
}

void mfem_linearized_operator_combines_exchange_zeeman_precession_and_mass()
{
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    fd::TangentFrameNode nodes[2]{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 2, nodes, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "MFEM linearized operator test tangent frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 2;
    descriptor.element_count = 1;
    descriptor.element_node_count = 2;
    descriptor.full_dof_count = 6;
    descriptor.tangent_dof_count = 4;
    descriptor.material_region_count = 1;
    descriptor.exchange_enabled = true;
    descriptor.zeeman_enabled = true;
    descriptor.mfem_mesh_available = true;

    fd::MfemTangentSpaceLayout layout{};
    fd::MfemTangentSpaceDiagnostics layout_diagnostics{};
    check(
        fd::build_mfem_tangent_space_layout(descriptor, &layout, &layout_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "MFEM linearized operator test tangent layout succeeds");

    const fd::TangentOperatorEdgeBlock exchange_edge{
        fd::FrequencyDomainOperatorTermKind::exchange,
        0,
        1,
        2.0,
    };
    const double h_ext_a_per_m[] = {0.0, 0.0, 3.0};
    const double tangent_in[] = {1.0, 2.0, -3.0, 4.0};
    fd::TangentOperatorLocalBlock zeeman_blocks[2]{};
    fd::TangentOperatorLocalBlock anisotropy_blocks[2]{};
    double exchange_workspace[4]{};
    double zeeman_workspace[4]{};
    double anisotropy_workspace[4]{};
    double effective_field_workspace[4]{};
    fd::MfemLinearizedOperatorWorkspace workspace{
        zeeman_blocks,
        anisotropy_blocks,
        exchange_workspace,
        zeeman_workspace,
        anisotropy_workspace,
        effective_field_workspace,
    };
    double stiffness_rhs[4]{};
    double mass_rhs[4]{};
    fd::MfemLinearizedOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_mfem_linearized_cpu_operator(
        descriptor,
        layout,
        nodes,
        &exchange_edge,
        1,
        h_ext_a_per_m,
        nullptr,
        0.0,
        nullptr,
        10.0,
        0.1,
        workspace,
        tangent_in,
        stiffness_rhs,
        mass_rhs,
        &diagnostics);

    check(status == fd::FrequencyDomainStatus::ok, "MFEM linearized CPU operator succeeds");
    check(diagnostics.node_count == 2, "MFEM linearized diagnostics keep node count");
    check(diagnostics.tangent_dof_count == 4, "MFEM linearized diagnostics keep tangent DOFs");
    check(diagnostics.exchange_edge_count == 1, "MFEM linearized diagnostics keep exchange edge count");
    check(std::abs(diagnostics.max_abs_effective_field - 17.0) < 1.0e-12, "MFEM linearized diagnostics effective field max");
    check(std::abs(diagnostics.max_abs_stiffness_rhs - 170.0) < 1.0e-12, "MFEM linearized diagnostics stiffness max");
    check(std::abs(diagnostics.max_abs_mass_rhs - 4.3) < 1.0e-12, "MFEM linearized diagnostics mass max");
    check(std::abs(effective_field_workspace[0] + 11.0) < 1.0e-12, "MFEM linearized effective node0 e1");
    check(std::abs(effective_field_workspace[1] + 2.0) < 1.0e-12, "MFEM linearized effective node0 e2");
    check(std::abs(effective_field_workspace[2] - 17.0) < 1.0e-12, "MFEM linearized effective node1 e1");
    check(std::abs(effective_field_workspace[3] + 16.0) < 1.0e-12, "MFEM linearized effective node1 e2");
    check(std::abs(stiffness_rhs[0] + 20.0) < 1.0e-12, "MFEM linearized stiffness node0 e1");
    check(std::abs(stiffness_rhs[1] - 110.0) < 1.0e-12, "MFEM linearized stiffness node0 e2");
    check(std::abs(stiffness_rhs[2] + 160.0) < 1.0e-12, "MFEM linearized stiffness node1 e1");
    check(std::abs(stiffness_rhs[3] + 170.0) < 1.0e-12, "MFEM linearized stiffness node1 e2");
    check(std::abs(mass_rhs[0] - 1.2) < 1.0e-12, "MFEM linearized mass node0 e1");
    check(std::abs(mass_rhs[1] - 1.9) < 1.0e-12, "MFEM linearized mass node0 e2");
    check(std::abs(mass_rhs[2] + 2.6) < 1.0e-12, "MFEM linearized mass node1 e1");
    check(std::abs(mass_rhs[3] - 4.3) < 1.0e-12, "MFEM linearized mass node1 e2");
}

void mfem_open_p1_rows_match_cartesian_torque_derivative()
{
    // One signed off-diagonal K_ij, different lumped masses, nonparallel local frames.
    const double equilibrium[] = {0., 0., 1., 0.6, 0., 0.8};
    fd::TangentFrameNode nodes[2]{};
    fd::TangentFrameDiagnostics frame{};
    check(fd::build_tangent_frame(equilibrium, 2, nodes, &frame) == fd::FrequencyDomainStatus::ok,
          "P1 derivative frames");
    fd::MfemOperatorContextDescriptor d{};
    d.node_count = 2;
    d.element_count = 1;
    d.element_node_count = 2;
    d.full_dof_count = 6;
    d.tangent_dof_count = 4;
    d.material_region_count = 1;
    d.exchange_enabled = true;
    d.zeeman_enabled = true;
    d.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    fd::MfemTangentSpaceDiagnostics layout_info{};
    check(fd::build_mfem_tangent_space_layout(d, &layout, &layout_info) == fd::FrequencyDomainStatus::ok,
          "P1 derivative layout");
    // ABI v15 stores -2 K_ij and 1/(mu0 Ms V_i); K_01 = -2 in this test.
    const fd::TangentOperatorEdgeBlock edge{fd::FrequencyDomainOperatorTermKind::exchange, 0, 1, 4.};
    const double inverse_mass[] = {1.5, 2.5};
    const double scale[] = {3., 5.};
    const double internal[] = {-1.2, -2.}; // -2 scale_i (1 - dot(m0, m1))
    const double ext[] = {1., 2., 3.};
    const double q[] = {0.25, -0.5, 0.75, 0.125};
    fd::TangentOperatorLocalBlock zeeman[2]{}, ani[2]{};
    double ex[4]{}, hz[4]{}, ha[4]{}, field[4]{}, l[4]{}, b[4]{};
    fd::MfemLinearizedOperatorWorkspace w{zeeman, ani, ex, hz, ha, field};
    w.exchange_inv_mu0_ms_volume = inverse_mass;
    w.static_h_eff_parallel_a_per_m = internal;
    fd::MfemLinearizedOperatorDiagnostics diagnostics{};
    check(fd::apply_mfem_linearized_cpu_operator(d, layout, nodes, &edge, 1, ext, nullptr,
          0., nullptr, 10., 0.1, w, q, l, b, &diagnostics) == fd::FrequencyDomainStatus::ok,
          "open P1 operator applies row masses and longitudinal field");
    // Difference the nonlinear Cartesian torque with the projection frame held fixed.
    auto sample = [&](double epsilon, double *out) {
        double m[2][3]{};
        for (int i = 0; i < 2; ++i) {
            double length2 = 0.;
            for (int k = 0; k < 3; ++k) {
                m[i][k] = equilibrium[3*i+k] + epsilon *
                    (q[2*i] * nodes[i].e1[k] + q[2*i+1] * nodes[i].e2[k]);
                length2 += m[i][k] * m[i][k];
            }
            for (double &v : m[i]) v /= std::sqrt(length2);
        }
        for (int i = 0; i < 2; ++i) {
            double h[3]{};
            for (int k = 0; k < 3; ++k)
                h[k] = ext[k] + 2. * scale[i] * (m[1-i][k] - m[i][k]);
            for (int k = 0; k < 3; ++k) {
                const int a = (k+1)%3, c = (k+2)%3;
                const double torque = -10. * (m[i][a]*h[c] - m[i][c]*h[a]);
                out[2*i] += nodes[i].e1[k] * torque;
                out[2*i+1] += nodes[i].e2[k] * torque;
            }
        }
    };
    constexpr double eps = 1.e-5;
    double plus[4]{}, minus[4]{};
    sample(eps, plus);
    sample(-eps, minus);
    for (int i = 0; i < 4; ++i) {
        check(std::abs((plus[i] - minus[i]) / (2.*eps) - l[i]) < 5.e-8,
              "open P1 JVP matches the independently differenced Cartesian torque");
    }
}

void mfem_linearized_operator_adds_preassembled_dmi_field()
{
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "MFEM DMI linearized frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.dmi_enabled = true;
    descriptor.mfem_mesh_available = true;

    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 1;
    layout.full_dof_count = 3;
    layout.tangent_dof_count = 2;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;

    fd::TangentOperatorLocalBlock dmi_block{
        fd::FrequencyDomainOperatorTermKind::dmi,
        2.0,
        -1.0,
        3.0,
        4.0,
    };
    const double tangent_in[] = {5.0, 7.0};
    double dmi_workspace[2]{};
    double effective_field_workspace[2]{};
    fd::MfemLinearizedOperatorWorkspace workspace{};
    workspace.effective_field_tangent = effective_field_workspace;
    workspace.dmi_blocks = &dmi_block;
    workspace.dmi_tangent = dmi_workspace;
    double stiffness_rhs[2]{};
    double mass_rhs[2]{};
    fd::MfemLinearizedOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_mfem_linearized_cpu_operator(
        descriptor,
        layout,
        &node,
        nullptr,
        0,
        nullptr,
        nullptr,
        0.0,
        nullptr,
        1.0,
        0.0,
        workspace,
        tangent_in,
        stiffness_rhs,
        mass_rhs,
        &diagnostics);

    check(status == fd::FrequencyDomainStatus::ok, "MFEM DMI linearized operator succeeds");
    check(std::abs(diagnostics.max_abs_dmi_field - 43.0) < 1.0e-12, "MFEM DMI linearized diagnostics");
    check(std::abs(effective_field_workspace[0] - 3.0) < 1.0e-12, "MFEM DMI effective e1");
    check(std::abs(effective_field_workspace[1] - 43.0) < 1.0e-12, "MFEM DMI effective e2");
    check(std::abs(stiffness_rhs[0] - 43.0) < 1.0e-12, "MFEM DMI stiffness e1");
    check(std::abs(stiffness_rhs[1] + 3.0) < 1.0e-12, "MFEM DMI stiffness e2");
    check(std::abs(mass_rhs[0] - 5.0) < 1.0e-12, "MFEM DMI mass e1");
    check(std::abs(mass_rhs[1] - 7.0) < 1.0e-12, "MFEM DMI mass e2");
}

void mfem_linearized_operator_adds_element_dmi_field()
{
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    fd::TangentFrameNode nodes[4]{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 4, nodes, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "MFEM linearized element DMI tangent frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 4;
    descriptor.element_count = 1;
    descriptor.element_node_count = 4;
    descriptor.full_dof_count = 12;
    descriptor.tangent_dof_count = 8;
    descriptor.dmi_enabled = true;
    descriptor.mfem_mesh_available = true;

    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 4;
    layout.full_dof_count = 12;
    layout.tangent_dof_count = 8;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;

    constexpr double volume = 1.0 / 6.0;
    constexpr double lumped_mass = volume * 0.25;
    constexpr double ms = 800000.0;
    constexpr double d = 2.0e-3;
    const double grad_shape[4][3] = {
        {-1.0, -1.0, -1.0},
        {1.0, 0.0, 0.0},
        {0.0, 1.0, 0.0},
        {0.0, 0.0, 1.0},
    };
    fd::MfemDmiElementTangentData element{};
    element.kind = fd::MfemDmiInteractionKind::bulk;
    element.node_indices[0] = 0;
    element.node_indices[1] = 1;
    element.node_indices[2] = 2;
    element.node_indices[3] = 3;
    element.weight = volume;
    element.d = d;
    for (int node = 0; node < 4; ++node) {
        element.shape[node] = 0.25;
        for (int dir = 0; dir < 3; ++dir) {
            element.grad_shape[node][dir] = grad_shape[node][dir];
        }
    }

    const double tangent_in[] = {0.03, 0.04, -0.08, 0.01, 0.06, -0.07, -0.01, 0.05};
    const double test_tangent[] = {0.10, -0.03, -0.04, 0.08, 0.05, 0.02, -0.02, -0.06};
    const double lumped_mass_per_node[] = {lumped_mass, lumped_mass, lumped_mass, lumped_mass};
    double dmi_workspace[8]{};
    double dmi_delta_xyz[12]{};
    double dmi_residual_xyz[12]{};
    double dmi_field_xyz[12]{};
    double effective_field_workspace[8]{};
    fd::MfemLinearizedOperatorWorkspace workspace{};
    workspace.effective_field_tangent = effective_field_workspace;
    workspace.dmi_tangent = dmi_workspace;
    workspace.dmi_elements = &element;
    workspace.dmi_element_count = 1;
    workspace.dmi_lumped_mass = lumped_mass_per_node;
    workspace.dmi_uniform_ms = ms;
    workspace.dmi_delta_xyz = dmi_delta_xyz;
    workspace.dmi_residual_xyz = dmi_residual_xyz;
    workspace.dmi_field_xyz = dmi_field_xyz;
    double stiffness_rhs[8]{};
    double mass_rhs[8]{};
    fd::MfemLinearizedOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_mfem_linearized_cpu_operator(
        descriptor,
        layout,
        nodes,
        nullptr,
        0,
        nullptr,
        nullptr,
        0.0,
        nullptr,
        1.0,
        0.0,
        workspace,
        tangent_in,
        stiffness_rhs,
        mass_rhs,
        &diagnostics);

    check(status == fd::FrequencyDomainStatus::ok, "MFEM linearized element DMI operator succeeds");
    check(diagnostics.max_abs_dmi_field > 0.0, "MFEM linearized element DMI diagnostics");
    const double actual = tangent_dmi_virtual_action(effective_field_workspace, test_tangent, lumped_mass, ms);
    const double expected =
        bulk_dmi_weak_action_for_tangent_tetra(tangent_in, test_tangent, grad_shape, d, volume);
    check_relative_close(actual, expected, 1.0e-12, "MFEM linearized element DMI action matches weak residual");
}

void mfem_linearized_operator_adds_uniaxial_anisotropy_field()
{
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "MFEM uniaxial anisotropy linearized frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.zeeman_enabled = true;
    descriptor.uniaxial_anisotropy_enabled = true;
    descriptor.mfem_mesh_available = true;

    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 1;
    layout.full_dof_count = 3;
    layout.tangent_dof_count = 2;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;

    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    const double anisotropy_axis[] = {1.0, 0.0, 0.0};
    const double tangent_in[] = {3.0, 5.0};
    fd::TangentOperatorLocalBlock zeeman_block{};
    fd::TangentOperatorLocalBlock anisotropy_block{};
    double zeeman_workspace[2]{};
    double anisotropy_workspace[2]{};
    double effective_field_workspace[2]{};
    fd::MfemLinearizedOperatorWorkspace workspace{};
    workspace.zeeman_blocks = &zeeman_block;
    workspace.uniaxial_anisotropy_blocks = &anisotropy_block;
    workspace.zeeman_tangent = zeeman_workspace;
    workspace.uniaxial_anisotropy_tangent = anisotropy_workspace;
    workspace.effective_field_tangent = effective_field_workspace;
    double stiffness_rhs[2]{};
    double mass_rhs[2]{};
    fd::MfemLinearizedOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_mfem_linearized_cpu_operator(
        descriptor,
        layout,
        &node,
        nullptr,
        0,
        h_ext_a_per_m,
        anisotropy_axis,
        4.0,
        nullptr,
        1.0,
        0.0,
        workspace,
        tangent_in,
        stiffness_rhs,
        mass_rhs,
        &diagnostics);

    check(status == fd::FrequencyDomainStatus::ok, "MFEM uniaxial anisotropy linearized operator succeeds");
    check(
        std::abs(diagnostics.max_abs_uniaxial_anisotropy_field - 12.0) < 1.0e-12,
        "MFEM uniaxial anisotropy diagnostics report anisotropy field");
    check(std::abs(effective_field_workspace[0] - 6.0) < 1.0e-12, "MFEM uniaxial anisotropy effective e1");
    check(std::abs(effective_field_workspace[1] + 10.0) < 1.0e-12, "MFEM uniaxial anisotropy effective e2");
    check(std::abs(stiffness_rhs[0] + 10.0) < 1.0e-12, "MFEM uniaxial anisotropy stiffness e1");
    check(std::abs(stiffness_rhs[1] + 6.0) < 1.0e-12, "MFEM uniaxial anisotropy stiffness e2");
}

void mfem_linearized_operator_uses_nodewise_alpha_mass()
{
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    fd::TangentFrameNode nodes[2]{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 2, nodes, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "MFEM nodewise alpha frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 2;
    descriptor.full_dof_count = 6;
    descriptor.tangent_dof_count = 4;
    descriptor.zeeman_enabled = true;
    descriptor.mfem_mesh_available = true;

    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 2;
    layout.full_dof_count = 6;
    layout.tangent_dof_count = 4;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;

    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    const double tangent_in[] = {2.0, -3.0, 4.0, 5.0};
    const double alpha_per_node[] = {0.1, 0.3};
    fd::TangentOperatorLocalBlock zeeman_blocks[2]{};
    double zeeman_workspace[4]{};
    double effective_field_workspace[4]{};
    fd::MfemLinearizedOperatorWorkspace workspace{};
    workspace.zeeman_blocks = zeeman_blocks;
    workspace.zeeman_tangent = zeeman_workspace;
    workspace.effective_field_tangent = effective_field_workspace;
    double stiffness_rhs[4]{};
    double mass_rhs[4]{};
    fd::MfemLinearizedOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_mfem_linearized_cpu_operator(
        descriptor,
        layout,
        nodes,
        nullptr,
        0,
        h_ext_a_per_m,
        nullptr,
        0.0,
        alpha_per_node,
        1.0,
        0.0,
        workspace,
        tangent_in,
        stiffness_rhs,
        mass_rhs,
        &diagnostics);

    check(status == fd::FrequencyDomainStatus::ok, "MFEM nodewise alpha operator succeeds");
    check(std::abs(diagnostics.max_abs_mass_rhs - 5.5) < 1.0e-12, "MFEM nodewise alpha mass diagnostic");
    check(std::abs(mass_rhs[0] - 1.7) < 1.0e-12, "MFEM nodewise alpha mass node0 e1");
    check(std::abs(mass_rhs[1] + 3.2) < 1.0e-12, "MFEM nodewise alpha mass node0 e2");
    check(std::abs(mass_rhs[2] - 5.5) < 1.0e-12, "MFEM nodewise alpha mass node1 e1");
    check(std::abs(mass_rhs[3] - 3.8) < 1.0e-12, "MFEM nodewise alpha mass node1 e2");
}

void mfem_linearized_operator_adds_explicit_demag_field()
{
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "MFEM explicit demag linearized frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.demag_kind = fd::FrequencyDomainDemagKind::static_k0;
    descriptor.demag_enabled = true;
    descriptor.mfem_mesh_available = true;

    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 1;
    layout.full_dof_count = 3;
    layout.tangent_dof_count = 2;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;

    const double tangent_in[] = {2.0, 3.0};
    const double demag_tangent[] = {7.0, -11.0};
    double effective_field_workspace[2]{};
    fd::MfemLinearizedOperatorWorkspace workspace{};
    workspace.effective_field_tangent = effective_field_workspace;
    workspace.demag_tangent = demag_tangent;
    double stiffness_rhs[2]{};
    double mass_rhs[2]{};
    fd::MfemLinearizedOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_mfem_linearized_cpu_operator(
        descriptor,
        layout,
        &node,
        nullptr,
        0,
        nullptr,
        nullptr,
        0.0,
        nullptr,
        1.0,
        0.0,
        workspace,
        tangent_in,
        stiffness_rhs,
        mass_rhs,
        &diagnostics);

    check(status == fd::FrequencyDomainStatus::ok, "MFEM linearized operator accepts explicit demag field");
    check(std::abs(diagnostics.max_abs_demag_field - 11.0) < 1.0e-12, "MFEM explicit demag diagnostics");
    check(std::abs(effective_field_workspace[0] - 7.0) < 1.0e-12, "MFEM explicit demag effective e1");
    check(std::abs(effective_field_workspace[1] + 11.0) < 1.0e-12, "MFEM explicit demag effective e2");
    check(std::abs(stiffness_rhs[0] + 11.0) < 1.0e-12, "MFEM explicit demag stiffness e1");
    check(std::abs(stiffness_rhs[1] + 7.0) < 1.0e-12, "MFEM explicit demag stiffness e2");
    check(std::abs(mass_rhs[0] - 2.0) < 1.0e-12, "MFEM explicit demag mass e1");
    check(std::abs(mass_rhs[1] - 3.0) < 1.0e-12, "MFEM explicit demag mass e2");
}

void mfem_linearized_operator_rejects_unassembled_demag()
{
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "MFEM demag linearized frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.demag_kind = fd::FrequencyDomainDemagKind::static_k0;
    descriptor.demag_enabled = true;
    descriptor.zeeman_enabled = true;
    descriptor.mfem_mesh_available = true;

    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 1;
    layout.full_dof_count = 3;
    layout.tangent_dof_count = 2;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;

    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    const double tangent_in[] = {3.0, 5.0};
    fd::TangentOperatorLocalBlock zeeman_block{};
    double zeeman_workspace[2]{};
    double effective_field_workspace[2]{};
    fd::MfemLinearizedOperatorWorkspace workspace{};
    workspace.zeeman_blocks = &zeeman_block;
    workspace.zeeman_tangent = zeeman_workspace;
    workspace.effective_field_tangent = effective_field_workspace;
    double stiffness_rhs[2]{};
    double mass_rhs[2]{};
    fd::MfemLinearizedOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_mfem_linearized_cpu_operator(
        descriptor,
        layout,
        &node,
        nullptr,
        0,
        h_ext_a_per_m,
        nullptr,
        0.0,
        nullptr,
        1.0,
        0.0,
        workspace,
        tangent_in,
        stiffness_rhs,
        mass_rhs,
        &diagnostics);

    check(
        status == fd::FrequencyDomainStatus::validation_error,
        "MFEM linearized operator rejects demag without a tangent payload");
    check(
        contains(diagnostics.error_message, "demag"),
        "MFEM linearized demag rejection names demag");
    check(
        contains(diagnostics.error_message, "payload"),
        "MFEM linearized demag rejection names missing payload");
}

void mfem_linearized_operator_rejects_missing_workspace()
{
    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.zeeman_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 1;
    layout.full_dof_count = 3;
    layout.tangent_dof_count = 2;
    const fd::TangentFrameNode node{};
    const double h_ext_a_per_m[] = {0.0, 0.0, 1.0};
    const double tangent_in[] = {1.0, 0.0};
    double stiffness_rhs[2]{};
    double mass_rhs[2]{};
    fd::MfemLinearizedOperatorWorkspace workspace{};
    fd::MfemLinearizedOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_mfem_linearized_cpu_operator(
        descriptor,
        layout,
        &node,
        nullptr,
        0,
        h_ext_a_per_m,
        nullptr,
        0.0,
        nullptr,
        1.0,
        0.0,
        workspace,
        tangent_in,
        stiffness_rhs,
        mass_rhs,
        &diagnostics);

    check(status == fd::FrequencyDomainStatus::validation_error, "MFEM linearized operator rejects missing workspace");
    check(contains(diagnostics.error_message, "workspace"), "MFEM linearized missing workspace error names workspace");
}

void mfem_linearized_operator_rejects_missing_exchange_workspace()
{
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    fd::TangentFrameNode nodes[2]{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 2, nodes, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "MFEM linearized missing exchange workspace frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 2;
    descriptor.element_count = 1;
    descriptor.element_node_count = 2;
    descriptor.full_dof_count = 6;
    descriptor.tangent_dof_count = 4;
    descriptor.material_region_count = 1;
    descriptor.exchange_enabled = true;
    descriptor.mfem_mesh_available = true;

    fd::MfemTangentSpaceLayout layout{};
    fd::MfemTangentSpaceDiagnostics layout_diagnostics{};
    check(
        fd::build_mfem_tangent_space_layout(descriptor, &layout, &layout_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "MFEM linearized missing exchange workspace layout succeeds");

    const fd::TangentOperatorEdgeBlock exchange_edge{
        fd::FrequencyDomainOperatorTermKind::exchange,
        0,
        1,
        1.0,
    };
    const double tangent_in[] = {1.0, 0.0, -1.0, 0.0};
    double effective_field_workspace[4]{};
    fd::MfemLinearizedOperatorWorkspace workspace{};
    workspace.effective_field_tangent = effective_field_workspace;
    double stiffness_rhs[4]{};
    double mass_rhs[4]{};
    fd::MfemLinearizedOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_mfem_linearized_cpu_operator(
        descriptor,
        layout,
        nodes,
        &exchange_edge,
        1,
        nullptr,
        nullptr,
        0.0,
        nullptr,
        1.0,
        0.0,
        workspace,
        tangent_in,
        stiffness_rhs,
        mass_rhs,
        &diagnostics);

    check(status == fd::FrequencyDomainStatus::validation_error, "MFEM linearized rejects missing exchange workspace");
    check(contains(diagnostics.error_message, "exchange workspace"), "MFEM linearized missing exchange workspace names exchange");
}

void mfem_linearized_operator_rejects_invalid_gamma()
{
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "MFEM linearized invalid gamma frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.zeeman_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 1;
    layout.full_dof_count = 3;
    layout.tangent_dof_count = 2;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;
    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    const double tangent_in[] = {1.0, 0.0};
    fd::TangentOperatorLocalBlock zeeman_block{};
    double zeeman_workspace[2]{};
    double effective_field_workspace[2]{};
    fd::MfemLinearizedOperatorWorkspace workspace{};
    workspace.zeeman_blocks = &zeeman_block;
    workspace.zeeman_tangent = zeeman_workspace;
    workspace.effective_field_tangent = effective_field_workspace;
    double stiffness_rhs[2]{};
    double mass_rhs[2]{};
    fd::MfemLinearizedOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_mfem_linearized_cpu_operator(
        descriptor,
        layout,
        &node,
        nullptr,
        0,
        h_ext_a_per_m,
        nullptr,
        0.0,
        nullptr,
        0.0,
        0.0,
        workspace,
        tangent_in,
        stiffness_rhs,
        mass_rhs,
        &diagnostics);

    check(status == fd::FrequencyDomainStatus::validation_error, "MFEM linearized rejects invalid gamma");
    check(contains(diagnostics.error_message, "gamma0"), "MFEM linearized invalid gamma error names gamma0");
}

void mfem_linearized_operator_rejects_invalid_alpha()
{
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "MFEM linearized invalid alpha frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.zeeman_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 1;
    layout.full_dof_count = 3;
    layout.tangent_dof_count = 2;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;
    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    const double tangent_in[] = {1.0, 0.0};
    fd::TangentOperatorLocalBlock zeeman_block{};
    double zeeman_workspace[2]{};
    double effective_field_workspace[2]{};
    fd::MfemLinearizedOperatorWorkspace workspace{};
    workspace.zeeman_blocks = &zeeman_block;
    workspace.zeeman_tangent = zeeman_workspace;
    workspace.effective_field_tangent = effective_field_workspace;
    double stiffness_rhs[2]{};
    double mass_rhs[2]{};
    fd::MfemLinearizedOperatorDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::apply_mfem_linearized_cpu_operator(
        descriptor,
        layout,
        &node,
        nullptr,
        0,
        h_ext_a_per_m,
        nullptr,
        0.0,
        nullptr,
        1.0,
        -0.1,
        workspace,
        tangent_in,
        stiffness_rhs,
        mass_rhs,
        &diagnostics);

    check(status == fd::FrequencyDomainStatus::validation_error, "MFEM linearized rejects invalid alpha");
    check(contains(diagnostics.error_message, "alpha"), "MFEM linearized invalid alpha error names alpha");
}

void mfem_driven_response_validation_assembles_linearized_operator_columns()
{
    constexpr double one_over_two_pi_hz = 0.15915494309189535;
    const double frequencies_hz[] = {one_over_two_pi_hz};
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "MFEM driven response validation frame succeeds");

    fd::MfemOperatorContextDescriptor descriptor{};
    descriptor.node_count = 1;
    descriptor.full_dof_count = 3;
    descriptor.tangent_dof_count = 2;
    descriptor.zeeman_enabled = true;
    descriptor.mfem_mesh_available = true;
    fd::MfemTangentSpaceLayout layout{};
    layout.node_count = 1;
    layout.full_dof_count = 3;
    layout.tangent_dof_count = 2;
    layout.tangent_components_per_node = 2;
    layout.tangent_stride = 2;
    const double h_ext_a_per_m[] = {0.0, 0.0, 2.0};
    const double drive_real[] = {1.0, 0.0};
    fd::MfemDrivenResponseValidationProblem problem{};
    problem.descriptor = descriptor;
    problem.layout = layout;
    problem.nodes = &node;
    problem.h_ext_a_per_m = h_ext_a_per_m;
    problem.gamma0 = 1.0;
    problem.alpha = 0.0;
    problem.frequencies_hz = frequencies_hz;
    problem.frequency_count = 1;
    problem.drive_real = drive_real;
    fd::MfemDrivenResponseValidationResult result{};

    const fd::FrequencyDomainStatus status =
        fd::solve_mfem_driven_response_validation_problem(problem, &result);

    check(status == fd::FrequencyDomainStatus::ok, "MFEM driven response validation solve succeeds");
    check(result.completed_frequency_count == 1, "MFEM driven response validation completes one frequency");
    check(std::abs(result.max_abs_response - (2.0 / 3.0)) < 1.0e-12, "MFEM driven response validation max response");
    check(std::abs(result.max_abs_stiffness_matrix - 2.0) < 1.0e-12, "MFEM driven response validation stiffness diagnostic");
    check(std::abs(result.max_abs_mass_matrix - 1.0) < 1.0e-12, "MFEM driven response validation mass diagnostic");
}

void equilibrium_state_reports_stationary_residuals()
{
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        1.0, 0.0, 0.0,
    };
    const double static_field[] = {
        0.0, 0.0, 5.0,
        3.0, 0.0, 0.0,
    };
    fd::TangentFrameNode nodes[2]{};
    fd::EquilibriumStateDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status =
        fd::build_equilibrium_state(equilibrium, static_field, 2, 1.0e-9, nodes, &diagnostics);

    check(status == fd::FrequencyDomainStatus::ok, "stationary equilibrium state succeeds");
    check(diagnostics.node_count == 2, "equilibrium diagnostics keep node count");
    check(diagnostics.max_norm_error < 1.0e-12, "equilibrium diagnostics report unit vectors");
    check(diagnostics.max_m_cross_h_abs < 1.0e-12, "stationary equilibrium has zero max torque");
    check(diagnostics.rms_m_cross_h_abs < 1.0e-12, "stationary equilibrium has zero RMS torque");
    check(std::abs(nodes[0].m[2] - 1.0) < 1.0e-12, "equilibrium state writes tangent node");
}

void equilibrium_state_rejects_large_static_torque()
{
    const double equilibrium[] = {0.0, 0.0, 1.0};
    const double static_field[] = {2.0, 0.0, 0.0};
    fd::TangentFrameNode node{};
    fd::EquilibriumStateDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status =
        fd::build_equilibrium_state(equilibrium, static_field, 1, 1.0, &node, &diagnostics);

    check(status == fd::FrequencyDomainStatus::validation_error, "nonstationary equilibrium is rejected");
    check(std::abs(diagnostics.max_m_cross_h_abs - 2.0) < 1.0e-12, "torque diagnostic reports max m cross H");
    check(std::abs(diagnostics.rms_m_cross_h_abs - 2.0) < 1.0e-12, "torque diagnostic reports RMS m cross H");
    check(contains(diagnostics.error_message, "equilibrium"), "torque rejection explains equilibrium");
}

void excitation_projects_uniform_field_into_tangent_space()
{
    const double equilibrium[] = {
        0.0, 0.0, 1.0,
        1.0, 0.0, 0.0,
    };
    fd::TangentFrameNode nodes[2]{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 2, nodes, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "excitation test frame build succeeds");

    const double uniform_drive_a_per_m[] = {1.0, 2.0, 3.0};
    double tangent_drive[4]{};
    fd::TangentExcitationDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::build_uniform_field_tangent_excitation(
        nodes,
        2,
        uniform_drive_a_per_m,
        tangent_drive,
        &diagnostics);

    check(status == fd::FrequencyDomainStatus::ok, "uniform field excitation projection succeeds");
    check(diagnostics.node_count == 2, "excitation diagnostics keep node count");
    check(diagnostics.tangent_dof_count == 4, "excitation diagnostics keep tangent DOFs");
    check(std::abs(diagnostics.max_abs_tangent_drive - 3.0) < 1.0e-12, "excitation diagnostics report max tangent drive");
    check(std::abs(tangent_drive[0] - 1.0) < 1.0e-12, "excitation node0 e1");
    check(std::abs(tangent_drive[1] - 2.0) < 1.0e-12, "excitation node0 e2");
    check(std::abs(tangent_drive[2] - 2.0) < 1.0e-12, "excitation node1 e1");
    check(std::abs(tangent_drive[3] - 3.0) < 1.0e-12, "excitation node1 e2");
}

void dynamic_field_drive_projection_applies_llg_torque_sign()
{
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "dynamic drive projection frame build succeeds");

    const double hx_re[] = {2.0};
    const double hy_re[] = {3.0};
    const double hz_re[] = {5.0};
    const double hx_im[] = {7.0};
    const double hy_im[] = {11.0};
    const double hz_im[] = {13.0};
    const double gamma0 = 4.0;
    double rhs_real[2]{};
    double rhs_imag[2]{};
    fd::TangentExcitationDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status =
        fd::project_dynamic_field_drive_to_tangent_rhs(
            &node,
            1,
            gamma0,
            fd::FrequencyDomainPhaseConvention::exp_i_omega_t,
            fd::DynamicFieldPhasorView{
                hx_re,
                hy_re,
                hz_re,
                hx_im,
                hy_im,
                hz_im,
                1,
            },
            fd::TangentComplexVectorView{rhs_real, rhs_imag, 2},
            &diagnostics);

    check(status == fd::FrequencyDomainStatus::ok, "dynamic field drive projection succeeds");
    check(diagnostics.node_count == 1, "dynamic drive projection diagnostics keep node count");
    check(diagnostics.tangent_dof_count == 2, "dynamic drive projection diagnostics keep tangent DOFs");
    check(
        std::abs(rhs_real[0] - gamma0 * hy_re[0]) < 1.0e-12,
        "dynamic drive real e1 uses -gamma m cross h sign");
    check(
        std::abs(rhs_real[1] + gamma0 * hx_re[0]) < 1.0e-12,
        "dynamic drive real e2 uses -gamma m cross h sign");
    check(
        std::abs(rhs_imag[0] - gamma0 * hy_im[0]) < 1.0e-12,
        "dynamic drive imag e1 uses -gamma m cross h sign");
    check(
        std::abs(rhs_imag[1] + gamma0 * hx_im[0]) < 1.0e-12,
        "dynamic drive imag e2 uses -gamma m cross h sign");
    check(
        diagnostics.max_abs_tangent_drive == gamma0 * hy_im[0],
        "dynamic drive projection diagnostics report max RHS magnitude");
}

void dynamic_field_drive_projection_accepts_zero_physical_drive_with_warning()
{
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "zero physical drive projection frame build succeeds");

    const double hx_re[] = {0.0};
    const double hy_re[] = {0.0};
    const double hz_re[] = {5.0};
    const double hx_im[] = {0.0};
    const double hy_im[] = {0.0};
    const double hz_im[] = {-7.0};
    double rhs_real[] = {99.0, 99.0};
    double rhs_imag[] = {99.0, 99.0};
    fd::TangentExcitationDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status =
        fd::project_dynamic_field_drive_to_tangent_rhs(
            &node,
            1,
            4.0,
            fd::FrequencyDomainPhaseConvention::exp_i_omega_t,
            fd::DynamicFieldPhasorView{
                hx_re,
                hy_re,
                hz_re,
                hx_im,
                hy_im,
                hz_im,
                1,
            },
            fd::TangentComplexVectorView{rhs_real, rhs_imag, 2},
            &diagnostics);

    check(status == fd::FrequencyDomainStatus::ok, "zero physical dynamic field drive is accepted");
    check(diagnostics.zero_drive_warning, "zero physical dynamic field drive reports warning");
    check(diagnostics.max_abs_tangent_drive == 0.0, "zero physical dynamic field drive diagnostic is zero");
    check(contains(diagnostics.error_message, "zero"), "zero physical dynamic field drive warning names zero response");
    check(rhs_real[0] == 0.0 && rhs_real[1] == 0.0, "zero physical dynamic field drive real RHS is zero");
    check(rhs_imag[0] == 0.0 && rhs_imag[1] == 0.0, "zero physical dynamic field drive imag RHS is zero");
}

void dynamic_field_drive_projection_treats_missing_imaginary_buffers_as_zero()
{
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "real-only physical drive projection frame build succeeds");

    const double hx_re[] = {2.0};
    const double hy_re[] = {3.0};
    const double hz_re[] = {5.0};
    double rhs_real[2]{};
    double rhs_imag[] = {99.0, 99.0};

    const fd::FrequencyDomainStatus status =
        fd::project_dynamic_field_drive_to_tangent_rhs(
            &node,
            1,
            4.0,
            fd::FrequencyDomainPhaseConvention::exp_i_omega_t,
            fd::DynamicFieldPhasorView{
                hx_re,
                hy_re,
                hz_re,
                nullptr,
                nullptr,
                nullptr,
                1,
            },
            fd::TangentComplexVectorView{rhs_real, rhs_imag, 2},
            nullptr);

    check(status == fd::FrequencyDomainStatus::ok, "real-only physical dynamic field drive is accepted");
    check(std::abs(rhs_real[0] - 12.0) < 1.0e-12, "real-only physical drive real e1");
    check(std::abs(rhs_real[1] + 8.0) < 1.0e-12, "real-only physical drive real e2");
    check(rhs_imag[0] == 0.0 && rhs_imag[1] == 0.0, "real-only physical drive missing imaginary buffers project as zero");
}

void excitation_rejects_zero_tangent_drive()
{
    const double equilibrium[] = {0.0, 0.0, 1.0};
    fd::TangentFrameNode node{};
    fd::TangentFrameDiagnostics frame_diagnostics{};
    check(
        fd::build_tangent_frame(equilibrium, 1, &node, &frame_diagnostics) ==
            fd::FrequencyDomainStatus::ok,
        "zero excitation test frame build succeeds");

    const double uniform_drive_a_per_m[] = {0.0, 0.0, 5.0};
    double tangent_drive[2]{};
    fd::TangentExcitationDiagnostics diagnostics{};

    const fd::FrequencyDomainStatus status = fd::build_uniform_field_tangent_excitation(
        &node,
        1,
        uniform_drive_a_per_m,
        tangent_drive,
        &diagnostics);

    check(status == fd::FrequencyDomainStatus::validation_error, "zero tangent excitation is rejected");
    check(diagnostics.max_abs_tangent_drive < 1.0e-12, "zero tangent excitation diagnostic");
    check(contains(diagnostics.error_message, "excitation"), "zero tangent excitation explains rejection");
}

} // namespace

int main()
{
    enum_strings_are_stable();
    availability_probe_is_noexcept();
    solver_progress_json_buffer_is_noexcept_and_escapes_strings();
    solver_progress_json_buffer_rejects_too_small_buffer();
    initial_sweep_progress_reports_not_started_contract();
    interrupted_sweep_progress_preserves_partial_artifacts();
    interrupted_sweep_progress_reports_no_partial_artifacts_before_first_point();
    cancelling_sweep_progress_preserves_cancel_request_state();
    cancelling_sweep_progress_reports_no_partial_artifacts_before_first_point();
    completed_sweep_progress_preserves_completed_artifacts();
    driven_response_cpu_slice_is_available();
    static_periodic_driven_response_is_explicitly_available();
    driven_response_solver_accepts_fmr_env_aliases_source_contract();
    periodic_airbox_reduced_response_keeps_block_jacobi_fallback_source_contract();
    periodic_airbox_reduced_response_uses_schur_residual_preconditioner_source_contract();
    frequency_solve_plan_names_solver_tree_lanes_without_runtime_side_effects();
    frequency_solve_planner_selects_first_real_backend_without_runtime_side_effects();
    driven_response_diagnostics_publish_honest_krylov_residency();
    gpu_device_krylov_api_names_device_resident_vectors_and_callbacks();
    gpu_device_krylov_transfer_diagnostics_reject_per_iteration_readback();
    fgmres_device_engine_requires_fused_aomega_device_operator_contract();
    fgmres_device_engine_requires_callbacks_workspace_and_residency_contract();
    fgmres_device_engine_requires_device_algebra_callbacks_for_orthogonalization_contract();
    fgmres_device_engine_requires_bounded_residual_trend_contract();
    fgmres_device_engine_requires_owned_device_workspace_contract();
    driven_response_gamma_floquet_boundary_maps_to_static_periodic_slice();
    driven_response_floquet_k_metadata_reports_projected_response_slice();
    driven_response_gamma_floquet_k_metadata_keeps_response_available();
    modal_solver_is_explicitly_unavailable();
    floquet_dynamic_demag_k_is_blocked();
    strict_gpu_lane_reports_no_demag_capability_when_cuda_runtime_is_available();
    strict_gpu_static_periodic_response_is_available_when_cuda_runtime_is_available();
    c_abi_reports_frequency_domain_availability();
    c_abi_reports_floquet_k_metadata_as_projected_response_slice();
    c_abi_reports_gamma_floquet_k_metadata_as_available_static_periodic();
    c_abi_reports_strict_gpu_no_demag_availability();
    c_abi_frequency_domain_availability_rejects_unknown_study_kind();
    c_abi_frequency_domain_availability_rejects_unknown_phase_convention();
    c_abi_frequency_domain_abi_layout_reports_solver_option_offsets();
    driven_response_drive_policy_names_comsol_physical_drive_and_benchmark_rhs();
    c_abi_rejects_null_arguments();
    c_abi_reports_frequency_domain_progress();
    c_abi_periodic_airbox_dynamic_demag_solves_matrix_free_coupled_block_provider();
    c_abi_floquet_airbox_dynamic_demag_gpu_accepts_complex_matrix_free_coupled_block();
    tangent_frame_builds_orthonormal_basis_and_projects_vectors();
    tangent_frame_lifts_and_projects_complex_cartesian_delta_m();
    dense_full_coupled_oracle_builds_explicit_schur_and_reconstructs_full_residual();
    dense_full_coupled_oracle_handles_pinned_phi_gauge();
    tangent_frame_rejects_non_unit_equilibrium();
    tangent_operator_applies_local_blocks_and_reports_diagnostics();
    tangent_operator_rejects_unsupported_terms();
    tangent_operator_rejects_nonfinite_local_block_coefficients();
    zeeman_tangent_block_uses_parallel_field_and_reports_transverse_residual();
    zeeman_tangent_block_rejects_nonfinite_external_field();
    uniaxial_anisotropy_tangent_blocks_project_axis_into_tangent_space();
    exchange_edge_operator_applies_tangent_graph_laplacian();
    exchange_edge_operator_rejects_out_of_range_nodes();
    exchange_edge_operator_rejects_nonfinite_stiffness();
    tangent_operator_applies_combined_nodewise_and_edge_terms();
    tangent_operator_rejects_nonfinite_combined_edge_stiffness();
    tangent_nodewise_operator_rejects_nonfinite_local_block_coefficients();
    tangent_combined_operator_rejects_nonfinite_local_block_coefficients();
    tangent_precession_operator_rotates_effective_field_variation();
    tangent_damping_operator_rotates_perturbation_by_alpha();
    tangent_frequency_mass_operator_combines_identity_and_damping_rotation();
    tangent_frequency_mass_operator_uses_nodewise_alpha();
    operator_contract_validates_driven_and_modal_requests_separately();
    operator_contract_rejects_invalid_frequency_sweep();
    operator_contract_rejects_invalid_driven_phase_convention();
    driven_response_solver_boundary_returns_structured_unavailable_result();
    driven_response_solver_boundary_rejects_unsupported_struct_size();
    driven_response_solver_boundary_rejects_stale_abi_version();
    driven_response_solver_boundary_ignores_identity_for_legacy_prefix();
    driven_response_solver_boundary_rejects_mismatched_phase_conventions();
    driven_response_solver_boundary_rejects_ambiguous_tiny_operator_source();
    driven_response_solver_boundary_rejects_nonzero_length_without_buffer();
    driven_response_solver_boundary_rejects_nonfinite_tiny_drive();
    driven_response_solver_boundary_rejects_ambiguous_periodic_airbox_operator_source();
    driven_response_solver_boundary_rejects_nonfinite_periodic_airbox_drive();
    driven_response_solver_writes_failure_artifacts_for_unavailable_run();
    production_gpu_unavailable_artifact_reports_gpu_lane();
    production_gpu_static_periodic_no_demag_runs_mfem_response_problem();
    production_cpu_floquet_local_no_demag_runs_phase_constrained_response_problem();
    production_gpu_floquet_local_no_demag_runs_phase_constrained_response_problem();
    production_cpu_floquet_exchange_no_demag_runs_phase_constrained_response_problem();
    production_gpu_floquet_exchange_no_demag_runs_phase_constrained_response_problem();
    driven_response_solver_respects_disabled_partial_failure_artifacts();
    driven_response_solver_boundary_validates_request_before_unavailable_solve();
    driven_response_solver_runs_tiny_diagonal_validation_problem();
    driven_response_solver_runs_tiny_dense_validation_problem();
    driven_response_solver_rejects_zero_tangent_rhs_when_required();
    driven_response_solver_allows_zero_physical_drive_as_zero_response();
    driven_response_solver_preserves_tiny_dense_solve_error_status();
    cpu_sparse_direct_engine_matches_dense_tiny_and_reports_true_residual();
    modal_response_diagonal_validation_matches_dense_direct();
    modal_basis_policy_and_cache_key_cover_required_signatures();
    modal_basis_completeness_certificate_gates_modal_response_use();
    full_coupled_field_split_prototype_improves_residual_and_reuses_poisson_setup();
    production_cpu_matrix_free_solver_solves_diagonal_harmonic_response();
    production_cpu_preflights_the_active_gmres_bases();
    production_cpu_converts_allocation_failures_to_status();
    production_cpu_reports_per_point_moment_norm_without_changing_gmres();
    production_cpu_matrix_free_solver_skips_zero_initial_residual_operator();
    production_cpu_matrix_free_solver_solves_complex_drive();
    production_cpu_matrix_free_solver_counts_complex_operator_path();
    production_cpu_matrix_free_solver_preserves_nonconvergence_diagnostics();
    production_cpu_matrix_free_solver_stops_stagnated_run_at_256_iterations();
    production_cpu_matrix_free_solver_honors_absolute_tolerance();
    production_cpu_matrix_free_solver_uses_right_preconditioner();
    production_cpu_matrix_free_solver_auto_disables_harmful_right_preconditioner();
    production_cpu_matrix_free_solver_falls_back_after_harmful_right_preconditioner_probe();
    production_cpu_matrix_free_solver_pilot_keeps_useful_right_preconditioner();
    production_cpu_matrix_free_solver_disables_harmful_fallback_preconditioner();
    production_cpu_matrix_free_solver_requires_recomputed_residual_for_convergence();
    production_cpu_matrix_free_solver_restarts_after_unpreconditioned_residual_gap();
    production_cpu_matrix_free_solver_flags_right_preconditioner_residual_inconsistency();
    production_cpu_lane_writes_failure_artifacts_for_nonconverged_gmres();
    production_cpu_matrix_free_solver_respects_temporal_phase_convention_sign();
    production_cpu_matrix_free_solver_rejects_invalid_phase_convention_sign();
    production_cpu_matrix_free_solver_reports_progress();
    production_cpu_matrix_free_solver_throttles_nonconverged_progress();
    production_cpu_matrix_free_solver_keeps_residual_history_tail();
    production_cpu_matrix_free_solver_reuses_previous_frequency_solution_as_warm_start();
    production_cpu_matrix_free_solver_honors_pre_start_cancel_without_operator_work();
    production_cpu_matrix_free_solver_honors_mid_frequency_cancel_without_completion();
    production_cpu_matrix_free_solver_rejects_overflowing_problem_size();
    production_cpu_matrix_free_solver_rejects_nonfinite_operator_output();
    production_cpu_lane_does_not_fallback_to_tiny_validation_solver();
    production_cpu_periodic_airbox_dynamic_demag_is_explicitly_unavailable();
    production_cpu_periodic_airbox_dynamic_demag_writes_bc_artifacts();
    production_cpu_periodic_airbox_dynamic_demag_solves_explicit_coupled_block();
    production_cpu_periodic_airbox_dynamic_demag_requires_constraint_sets_before_coupled_block();
    production_cpu_periodic_airbox_dynamic_demag_requires_delta_phi_dofs();
    production_cpu_periodic_airbox_dynamic_demag_rejects_coupled_block_layout_mismatch();
    production_cpu_periodic_airbox_dynamic_demag_rejects_delta_m_tangent_dof_mismatch();
    production_cpu_periodic_airbox_dynamic_demag_solves_matrix_free_coupled_block_provider();
    production_cpu_periodic_airbox_dynamic_demag_solves_mfem_demag_tangent_provider();
    production_cpu_periodic_airbox_dynamic_demag_can_force_demag_coarse_preconditioner();
    production_cpu_periodic_airbox_dynamic_demag_writes_phi_consistency_artifacts_without_exchange_graph();
    production_cpu_periodic_airbox_dynamic_demag_reports_k0_delta_phi_seam_mismatch_residual();
    production_gpu_periodic_airbox_dynamic_demag_solves_mfem_demag_tangent_provider();
    production_cpu_periodic_airbox_phi_consistency_solve_error_writes_bounded_artifacts();
    production_gpu_periodic_airbox_dynamic_demag_rejects_explicit_coupled_block();
    production_cpu_periodic_airbox_dynamic_demag_applies_mean_zero_gauge_for_phi_nullspace();
    driven_response_solver_runs_assembled_mfem_validation_problem();
    driven_response_solver_allows_zero_physical_drive_in_assembled_mfem_validation();
    driven_response_solver_runs_assembled_mfem_dmi_validation_problem();
    production_cpu_lane_runs_mfem_matrix_free_response_problem();
    production_gpu_lane_runs_mfem_no_demag_response_problem();
    production_gpu_lane_runs_mfem_explicit_demag_response_problem();
    production_gpu_lane_rejects_potential_only_demag_provider();
    production_cpu_lane_runs_mfem_matrix_free_explicit_demag_response_problem();
    production_cpu_lane_runs_mfem_matrix_free_demag_callback_response_problem();
    production_cpu_lane_rejects_nonfinite_zeeman_field_before_matrix_free_solve();
    production_cpu_lane_runs_mfem_matrix_free_dmi_response_problem();
    production_cpu_lane_accepts_more_than_sixteen_frequency_points();
    production_cpu_lane_writes_matrix_free_response_artifacts();
    production_cpu_lane_writes_large_matrix_free_field_payload();
    production_cpu_lane_writes_multi_point_matrix_free_response_artifacts();
    production_cpu_lane_interruption_preserves_partial_artifacts();
    driven_response_solver_writes_minimal_assembled_validation_artifacts();
    driven_response_solver_respects_disabled_response_field_payloads();
    driven_response_solver_interruption_preserves_partial_validation_artifacts();
    c_abi_driven_response_solve_reports_structured_unavailable_result();
    c_abi_driven_response_solve_rejects_floquet_metadata();
    c_abi_driven_response_solve_reports_floquet_airbox_unsupported_with_artifacts();
    c_abi_driven_response_solve_rejects_floquet_airbox_missing_delta_phi_pairs();
    c_abi_driven_response_solve_rejects_invalid_floquet_airbox_delta_phi_pairs();
    c_abi_driven_response_solve_rejects_floquet_airbox_delta_phi_pair_without_phase_metadata();
    c_abi_driven_response_solve_rejects_inconsistent_floquet_phase_metadata();
    c_abi_driven_response_solve_rejects_inconsistent_floquet_phase_loop();
    c_abi_driven_response_solve_rejects_nonperiodic_floquet_drive_before_unsupported_path();
    c_abi_driven_response_solve_rejects_floquet_tangent_frame_mismatch_before_unsupported_path();
    c_abi_driven_response_solve_treats_gamma_floquet_metadata_as_zero_phase_periodic();
    c_abi_driven_response_solve_rejects_unknown_execution_lane();
    c_abi_driven_response_solve_rejects_unknown_phase_convention();
    c_abi_driven_response_solve_runs_tiny_validation_problem();
    c_abi_driven_response_solve_runs_complex_tiny_validation_problem();
    c_abi_driven_response_manifest_preserves_temporal_phase_convention();
    c_abi_production_cpu_lane_runs_mfem_matrix_free_response_problem();
    c_abi_gamma_floquet_production_cpu_matches_static_periodic_response();
    c_abi_production_cpu_lane_runs_mfem_matrix_free_explicit_demag_response_problem();
    c_abi_production_cpu_lane_runs_mfem_matrix_free_demag_provider_response_problem();
    c_abi_production_cpu_lane_rejects_invalid_static_periodic_requests();
    c_abi_production_cpu_lane_rejects_invalid_equilibrium_before_solve();
    c_abi_production_cpu_lane_interruption_preserves_partial_artifacts();
    c_abi_production_cpu_lane_does_not_fallback_to_tiny_validation_solver();
    c_abi_periodic_airbox_dynamic_demag_request_is_explicitly_unavailable();
    c_abi_periodic_airbox_dynamic_demag_requires_magnetostatic_periodic_node_pairs();
    c_abi_periodic_airbox_dynamic_demag_rejects_degenerate_magnetostatic_periodic_pair();
    c_abi_periodic_airbox_dynamic_demag_rejects_out_of_range_magnetostatic_periodic_pair();
    c_abi_periodic_airbox_dynamic_demag_rejects_ambiguous_coupled_block_operator_provider();
    c_abi_periodic_airbox_dynamic_demag_solves_explicit_coupled_block();
    c_abi_floquet_airbox_dynamic_demag_solves_explicit_coupled_block_and_validates_delta_phi_phase();
    c_abi_floquet_airbox_dynamic_demag_rejects_explicit_coupled_block_delta_phi_phase_mismatch();
    c_abi_floquet_airbox_dynamic_demag_gpu_rejects_explicit_coupled_block_without_cpu_fallback();
    c_abi_production_cpu_lane_runs_mfem_dmi_matrix_free_response_problem();
    c_abi_production_cpu_lane_rejects_unknown_dmi_kind();
    c_abi_driven_response_solve_reports_unavailable_failure_artifacts();
    c_abi_driven_response_solve_interrupts_before_start();
    mfem_operator_context_descriptor_accepts_consistent_tetra_mesh();
    mfem_operator_context_descriptor_rejects_inconsistent_tangent_dofs();
    mfem_tangent_space_layout_uses_two_dofs_per_node();
    mfem_tangent_space_layout_rejects_inconsistent_full_dofs();
    mfem_exchange_operator_applies_edge_graph_in_tangent_layout();
    mfem_exchange_operator_rejects_disabled_exchange_descriptor();
    mfem_zeeman_operator_applies_parallel_field_blocks_in_tangent_layout();
    mfem_zeeman_operator_rejects_disabled_zeeman_descriptor();
    mfem_dmi_operator_applies_preassembled_tangent_blocks();
    mfem_dmi_operator_rejects_non_dmi_blocks();
    mfem_dmi_element_tangent_operator_matches_bulk_weak_action();
    mfem_dmi_element_tangent_operator_rejects_nonfinite_geometry();
    mfem_dmi_element_tangent_operator_rejects_unknown_kind();
    mfem_dmi_element_tangent_operator_matches_interfacial_weak_action();
    mfem_linearized_operator_combines_exchange_zeeman_precession_and_mass();
    mfem_open_p1_rows_match_cartesian_torque_derivative();
    mfem_linearized_operator_adds_preassembled_dmi_field();
    mfem_linearized_operator_adds_element_dmi_field();
    mfem_linearized_operator_adds_uniaxial_anisotropy_field();
    mfem_linearized_operator_uses_nodewise_alpha_mass();
    mfem_linearized_operator_adds_explicit_demag_field();
    mfem_linearized_operator_rejects_unassembled_demag();
    mfem_linearized_operator_rejects_missing_workspace();
    mfem_linearized_operator_rejects_missing_exchange_workspace();
    mfem_linearized_operator_rejects_invalid_gamma();
    mfem_linearized_operator_rejects_invalid_alpha();
    mfem_driven_response_validation_assembles_linearized_operator_columns();
    equilibrium_state_reports_stationary_residuals();
    equilibrium_state_rejects_large_static_torque();
    accepted_equilibrium_builds_linearization_state_with_tangent_diagnostics();
    linearization_state_reports_v5_reject_reasons_and_signature_mismatches();
    symmetric_mesh_certificate_accepts_bijective_periodic_pairs_and_rejects_duplicates();
    symmetric_mesh_certificate_records_nonidentity_tangent_frame_transfer();
    symmetric_mesh_certificate_rejects_m0_seam_mismatch();
    symmetric_mesh_certificate_checks_static_demag_seam_and_gauge_policy();
    symmetric_mesh_certificate_records_stable_pair_map_fingerprints_and_schema();
    symmetric_mesh_certificate_verifies_canonical_map_binding_before_native_assembly();
    excitation_projects_uniform_field_into_tangent_space();
    dynamic_field_drive_projection_applies_llg_torque_sign();
    dynamic_field_drive_projection_accepts_zero_physical_drive_with_warning();
    dynamic_field_drive_projection_treats_missing_imaginary_buffers_as_zero();
    excitation_rejects_zero_tangent_drive();
    std::puts("PASS: fem_frequency_domain_contract");
    return 0;
}
